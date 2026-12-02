//! Platform-specific TLS transport and KDC network client for RDP.

use anyhow::{Context, Result};
use ironrdp_tokio::TokioFramed;
use tokio::net::TcpStream;

#[cfg(not(target_os = "android"))]
pub(super) use native_tls_impl::{RdpNetworkClient, RdpStream, upgrade_tls};

#[cfg(target_os = "android")]
pub(super) use rustls_impl::{RdpNetworkClient, RdpStream, upgrade_tls};

#[cfg(not(target_os = "android"))]
mod native_tls_impl {
    use super::*;
    use tokio_native_tls::{TlsConnector, TlsStream, native_tls};

    pub(in crate::rdp) type RdpStream = TokioFramed<TlsStream<TcpStream>>;
    pub(in crate::rdp) type RdpNetworkClient = ironrdp_tokio::reqwest::ReqwestNetworkClient;

    pub(in crate::rdp) fn new_network_client() -> RdpNetworkClient {
        ironrdp_tokio::reqwest::ReqwestNetworkClient::new()
    }

    pub(in crate::rdp) async fn upgrade_tls(
        host: &str,
        tcp: TcpStream,
        accept_invalid_certificate: bool,
    ) -> Result<(RdpStream, Vec<u8>)> {
        let tls = native_tls::TlsConnector::builder()
            .min_protocol_version(Some(native_tls::Protocol::Tlsv12))
            .danger_accept_invalid_certs(accept_invalid_certificate)
            .danger_accept_invalid_hostnames(accept_invalid_certificate)
            .build()
            .context("RDP TLS configuration")?;
        let tls_stream = TlsConnector::from(tls)
            .connect(host, tcp)
            .await
            .context("RDP TLS handshake or server certificate validation failed")?;
        let cert = tls_stream
            .get_ref()
            .peer_certificate()?
            .context("RDP server certificate missing")?;
        let der = cert.to_der()?;
        Ok((TokioFramed::new(tls_stream), der))
    }
}

#[cfg(not(target_os = "android"))]
pub(in crate::rdp) fn new_network_client() -> RdpNetworkClient {
    native_tls_impl::new_network_client()
}

#[cfg(target_os = "android")]
mod rustls_impl {
    use super::*;
    use ironrdp::connector::sspi;
    use ironrdp::connector::{
        ConnectorError, ConnectorErrorKind, ConnectorResult, custom_err, general_err,
    };
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::crypto::{
        WebPkiSupportedAlgorithms, aws_lc_rs, verify_tls12_signature, verify_tls13_signature,
    };
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, Error as RustlsError, SignatureScheme};
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UdpSocket;
    use tokio_rustls::{TlsConnector, client::TlsStream};

    pub(in crate::rdp) type RdpStream = TokioFramed<TlsStream<TcpStream>>;

    #[derive(Debug)]
    struct AcceptAnyRdpCert {
        sig_algs: WebPkiSupportedAlgorithms,
    }

    impl AcceptAnyRdpCert {
        fn new(sig_algs: WebPkiSupportedAlgorithms) -> Self {
            Self { sig_algs }
        }
    }

    impl ServerCertVerifier for AcceptAnyRdpCert {
        fn verify_server_cert(
            &self,
            _end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> std::result::Result<ServerCertVerified, RustlsError> {
            Ok(ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, RustlsError> {
            verify_tls12_signature(message, cert, dss, &self.sig_algs)
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, RustlsError> {
            verify_tls13_signature(message, cert, dss, &self.sig_algs)
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.sig_algs.supported_schemes()
        }
    }

    pub(in crate::rdp) struct RdpNetworkClient;

    impl ironrdp_tokio::NetworkClient for RdpNetworkClient {
        async fn send(
            &mut self,
            network_request: &sspi::generator::NetworkRequest,
        ) -> ConnectorResult<Vec<u8>> {
            match &network_request.protocol {
                sspi::network_client::NetworkProtocol::Tcp => {
                    send_tcp(&network_request.url, &network_request.data).await
                }
                sspi::network_client::NetworkProtocol::Udp => {
                    send_udp(&network_request.url, &network_request.data).await
                }
                sspi::network_client::NetworkProtocol::Http
                | sspi::network_client::NetworkProtocol::Https => Err(ConnectorError::new(
                    "KDC HTTP proxy",
                    ConnectorErrorKind::General,
                )),
            }
        }
    }

    async fn send_tcp(url: &url::Url, data: &[u8]) -> ConnectorResult<Vec<u8>> {
        let addr = format!(
            "{}:{}",
            url.host_str().unwrap_or_default(),
            url.port().unwrap_or(88)
        );
        let mut stream = TcpStream::connect(addr)
            .await
            .map_err(|e| custom_err!("failed to send KDC request over TCP", e))?;
        stream
            .write_all(data)
            .await
            .map_err(|e| custom_err!("failed to send KDC request over TCP", e))?;
        let len = stream
            .read_u32()
            .await
            .map_err(|e| custom_err!("failed to read KDC response over TCP", e))?;
        let len =
            usize::try_from(len).map_err(|_| general_err!("KDC TCP response length overflow"))?;
        let mut buf = vec![0u8; len + 4];
        let len_u32 = u32::try_from(len)
            .map_err(|_| general_err!("KDC TCP response length overflows u32"))?;
        buf[0..4].copy_from_slice(&len_u32.to_be_bytes());
        stream
            .read_exact(&mut buf[4..])
            .await
            .map_err(|e| custom_err!("failed to read KDC response body", e))?;
        Ok(buf)
    }

    async fn send_udp(url: &url::Url, data: &[u8]) -> ConnectorResult<Vec<u8>> {
        let socket = UdpSocket::bind((IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
            .await
            .map_err(|e| custom_err!("cannot bind UDP socket for KDC", e))?;
        let addr = format!(
            "{}:{}",
            url.host_str().unwrap_or_default(),
            url.port().unwrap_or(88)
        );
        socket
            .send_to(data, addr)
            .await
            .map_err(|e| custom_err!("failed to send UDP KDC request", e))?;
        let mut buf = vec![0u8; 0xbb80];
        let n = socket
            .recv(&mut buf)
            .await
            .map_err(|e| custom_err!("failed to receive UDP KDC response", e))?;
        let n_u32 = u32::try_from(n).map_err(|_| general_err!("KDC UDP response too large"))?;
        let mut reply = Vec::with_capacity(n + 4);
        reply.extend_from_slice(&n_u32.to_be_bytes());
        reply.extend_from_slice(&buf[..n]);
        Ok(reply)
    }

    pub(in crate::rdp) async fn upgrade_tls(
        host: &str,
        tcp: TcpStream,
        accept_invalid_certificate: bool,
    ) -> Result<(RdpStream, Vec<u8>)> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let mut config = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .context("RDP TLS protocol configuration")?
            .with_root_certificates(roots)
            .with_no_client_auth();
        if accept_invalid_certificate {
            config
                .dangerous()
                .set_certificate_verifier(Arc::new(AcceptAnyRdpCert::new(
                    provider.signature_verification_algorithms,
                )));
        }
        let server_name = ServerName::try_from(host.to_string())
            .context("RDP server hostname or IP is invalid for TLS")?;
        let tls_stream = TlsConnector::from(Arc::new(config))
            .connect(server_name, tcp)
            .await
            .context("RDP TLS handshake or server certificate validation failed")?;
        let cert_der = tls_stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certs| certs.first())
            .context("RDP server certificate missing")?
            .as_ref()
            .to_vec();
        Ok((TokioFramed::new(tls_stream), cert_der))
    }
}

#[cfg(target_os = "android")]
pub(in crate::rdp) fn new_network_client() -> RdpNetworkClient {
    rustls_impl::RdpNetworkClient
}
