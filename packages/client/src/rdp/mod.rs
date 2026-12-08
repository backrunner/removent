//! RDP over TLS/CredSSP, decoded into the same frame and input channels as VNC.

use anyhow::{Context, Result, bail, ensure};
use ironrdp::connector::connection_activation::ConnectionActivationState;
use ironrdp::connector::{self, ConnectionResult, Credentials, Sequence};
use ironrdp::core::WriteBuf;
use ironrdp::graphics::image_processing::PixelFormat;
use ironrdp::pdu::gcc::KeyboardType;
use ironrdp::pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp::pdu::rdp::client_info::{CompressionType, PerformanceFlags, TimezoneInfo};
use ironrdp::session::{
    ActiveStageBuilder, ActiveStageOutput, GracefulDisconnectReason, image::DecodedImage,
};
use ironrdp_tokio::{FramedWrite, TokioFramed};
use removent_proto::ControlMsg;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tracing::Instrument;
use x509_cert::der::Decode;

use crate::DecodedFrame;
use crate::connection::{ConnectionProgress, ConnectionRequest, ConnectionStage, report_progress};

mod input;
mod tls;
use tls::RdpStream;

pub struct RdpSession {
    pub cmd_tx: mpsc::Sender<ControlMsg>,
    pub decoded_bgra_rx: removent_core::latest::Receiver<DecodedFrame>,
    pub cursor_rx: removent_core::latest::Receiver<crate::CursorUpdate>,
    pub completion: oneshot::Receiver<Result<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for RdpSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn connect_rdp(request: ConnectionRequest) -> Result<RdpSession> {
    connect_rdp_with_progress(request, None).await
}

pub async fn connect_rdp_with_progress(
    request: ConnectionRequest,
    progress: Option<ConnectionProgress>,
) -> Result<RdpSession> {
    connect_rdp_with_options(request, progress, true).await
}

pub async fn connect_rdp_with_options(
    request: ConnectionRequest,
    progress: Option<ConnectionProgress>,
    pointer_software_rendering: bool,
) -> Result<RdpSession> {
    let (result, stream) = tokio::time::timeout(
        Duration::from_secs(30),
        handshake(request, progress.as_ref(), pointer_software_rendering),
    )
    .await
    .context("RDP connection timed out after 30 seconds")??;
    report_progress(progress.as_ref(), ConnectionStage::PreparingDesktop);
    let image = new_image(result.desktop_size)?;
    let (cmd_tx, cmd_rx) = mpsc::channel(128);
    let (frame_tx, decoded_bgra_rx) = removent_core::latest::channel();
    let (cursor_tx, cursor_rx) = removent_core::latest::channel();
    let (done_tx, completion) = oneshot::channel();
    let task = tokio::spawn(
        async move {
            let result = run(result, stream, image, cmd_rx, frame_tx, cursor_tx).await;
            let _ = done_tx.send(result);
        }
        .in_current_span(),
    );
    Ok(RdpSession {
        cmd_tx,
        decoded_bgra_rx,
        cursor_rx,
        completion,
        task,
    })
}

async fn handshake(
    request: ConnectionRequest,
    progress: Option<&ConnectionProgress>,
    pointer_software_rendering: bool,
) -> Result<(ConnectionResult, RdpStream)> {
    report_progress(progress, ConnectionStage::Connecting);
    let host = request.address.host.clone();
    let accept_invalid_certificate = request.accept_invalid_certificate;
    let tcp = TcpStream::connect((host.as_str(), request.address.port))
        .await
        .context("RDP TCP connection")?;
    tcp.set_nodelay(true)?;
    let local_addr = tcp.local_addr()?;
    let mut connector = connector::ClientConnector::new(
        connector_config(request, pointer_software_rendering),
        local_addr,
    );
    let mut framed = TokioFramed::new(tcp);
    report_progress(progress, ConnectionStage::Negotiating);
    let upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
        .await
        .context("RDP negotiation")?;
    let (tcp, leftover) = framed.into_inner();
    ensure!(
        leftover.is_empty(),
        "Unexpected data before RDP TLS handshake"
    );
    report_progress(progress, ConnectionStage::Authenticating);
    let (mut framed, cert_der) = tls::upgrade_tls(&host, tcp, accept_invalid_certificate).await?;
    let cert = x509_cert::Certificate::from_der(&cert_der)?;
    let public_key = cert
        .tbs_certificate()
        .subject_public_key_info()
        .subject_public_key
        .as_bytes()
        .context("RDP server public key is not byte-aligned")?
        .to_vec();
    let upgraded = ironrdp_tokio::mark_as_upgraded(upgrade, &mut connector);
    let result = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut tls::new_network_client(),
        host.into(),
        public_key,
        None,
    )
    .await
    .context("RDP authentication or session negotiation failed")?;
    Ok((result, framed))
}

fn connector_config(
    request: ConnectionRequest,
    pointer_software_rendering: bool,
) -> connector::Config {
    connector::Config {
        credentials: Credentials::UsernamePassword {
            username: request.username,
            password: request.password,
        },
        domain: (!request.domain.is_empty()).then_some(request.domain),
        enable_tls: true,
        enable_credssp: true,
        keyboard_type: KeyboardType::IbmEnhanced,
        keyboard_subtype: 0,
        keyboard_layout: 0x0409,
        keyboard_functional_keys_count: 12,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: connector::DesktopSize {
            width: 1600,
            height: 900,
        },
        bitmap: None,
        client_build: 0,
        client_name: "Removent".into(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".into(),
        platform: if cfg!(target_os = "android") {
            MajorPlatformType::ANDROID
        } else if cfg!(target_os = "ios") {
            MajorPlatformType::IOS
        } else if cfg!(windows) {
            MajorPlatformType::WINDOWS
        } else if cfg!(target_os = "macos") {
            MajorPlatformType::MACINTOSH
        } else {
            MajorPlatformType::UNIX
        },
        enable_server_pointer: true,
        request_data: None,
        autologon: true,
        enable_audio_playback: false,
        compression_type: Some(CompressionType::Rdp61),
        pointer_software_rendering,
        multitransport_flags: None,
        performance_flags: PerformanceFlags::default(),
        desktop_scale_factor: 100,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        alternate_shell: String::new(),
        work_dir: String::new(),
    }
}

fn new_image(size: connector::DesktopSize) -> Result<DecodedImage> {
    ensure!(
        size.width > 0
            && size.height > 0
            && usize::from(size.width) * usize::from(size.height) <= 16 * 1024 * 1024,
        "Unsupported RDP desktop size: {}x{}",
        size.width,
        size.height
    );
    Ok(DecodedImage::new(
        PixelFormat::BgrA32,
        size.width,
        size.height,
    ))
}

fn snapshot(image: &DecodedImage, started: Instant) -> DecodedFrame {
    let mut data = image.data().to_vec();
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    DecodedFrame {
        surface: None,
        data,
        width: u32::from(image.width()),
        height: u32::from(image.height()),
        pts_us: started.elapsed().as_micros() as i64,
    }
}

async fn run(
    result: ConnectionResult,
    mut stream: RdpStream,
    mut image: DecodedImage,
    mut commands: mpsc::Receiver<ControlMsg>,
    frames: removent_core::latest::Sender<DecodedFrame>,
    cursors: removent_core::latest::Sender<crate::CursorUpdate>,
) -> Result<()> {
    let activation_factory = result.activation_factory;
    let compression_type = result.compression_type;
    let mut stage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();
    let mut input = input::InputState::default();
    let started = Instant::now();
    loop {
        // Framed keeps partial reads in its own buffer, so this select is cancel-safe.
        let outputs = tokio::select! {
            pdu = stream.read_pdu() => {
                let (action, payload) = pdu.context("RDP receive")?;
                stage.process(&mut image, action, &payload).context("RDP decode")?
            }
            command = commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                let events = input.translate(command, image.width(), image.height());
                stage.process_fastpath_input(&mut image, &events).context("RDP input")?
            }
        };
        let mut changed = false;
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(bytes) => {
                    if !bytes.is_empty() {
                        stream.write_all(&bytes).await.context("RDP send")?;
                    }
                }
                ActiveStageOutput::GraphicsUpdate(_) => changed = true,
                ActiveStageOutput::PointerBitmap(pointer) => {
                    let w = pointer.width;
                    let h = pointer.height;
                    if w > 0
                        && h > 0
                        && w <= 256
                        && h <= 256
                        && pointer.bitmap_data.len() == usize::from(w) * usize::from(h) * 4
                    {
                        let _ = cursors.send(crate::CursorUpdate::Bitmap {
                            width: w,
                            height: h,
                            hotspot_x: pointer.hotspot_x.min(w - 1),
                            hotspot_y: pointer.hotspot_y.min(h - 1),
                            rgba: pointer.bitmap_data.clone(),
                        });
                    }
                }
                ActiveStageOutput::PointerDefault => {
                    let _ = cursors.send(crate::CursorUpdate::Default);
                }
                ActiveStageOutput::PointerHidden => {
                    let _ = cursors.send(crate::CursorUpdate::Hidden);
                }
                ActiveStageOutput::Terminate(reason) => {
                    tracing::info!(reason = %reason.description(), "RDP session ended");
                    if let GracefulDisconnectReason::Other(description) = reason {
                        bail!("RDP server ended the session: {description}");
                    }
                    return Ok(());
                }
                ActiveStageOutput::DeactivateAll => {
                    let mut sequence = activation_factory.create();
                    let mut buf = WriteBuf::new();
                    tokio::time::timeout(Duration::from_secs(30), async {
                        while !sequence.state().is_terminal() {
                            ironrdp_tokio::single_sequence_step(
                                &mut stream,
                                &mut sequence,
                                &mut buf,
                            )
                            .await?;
                        }
                        Ok::<_, anyhow::Error>(())
                    })
                    .await
                    .context("RDP reactivation timed out")??;
                    let ConnectionActivationState::Finalized {
                        desktop_size,
                        share_id,
                        enable_server_pointer,
                        pointer_software_rendering,
                    } = sequence.connection_activation_state()
                    else {
                        bail!("RDP reactivation did not finish");
                    };
                    stage.set_share_id(share_id);
                    // A new activation also needs a new graphics context: frame ACKs
                    // carry the share ID, and pointer/RemoteFX state belongs to the
                    // previous desktop. Updating only x224 leaves stale fast-path state.
                    let bulk_decompressor = compression_type
                        .map(|compression| {
                            use ironrdp_bulk::{BulkCompressor, CompressionType as BulkType};
                            BulkCompressor::new(match compression {
                                CompressionType::K8 => BulkType::Rdp4,
                                CompressionType::K64 => BulkType::Rdp5,
                                CompressionType::Rdp6 => BulkType::Rdp6,
                                CompressionType::Rdp61 => BulkType::Rdp61,
                            })
                        })
                        .transpose()
                        .map_err(|e| anyhow::anyhow!("RDP decompressor: {e}"))?;
                    stage.set_fastpath_processor(
                        ironrdp::session::fast_path::ProcessorBuilder {
                            io_channel_id: activation_factory.io_channel_id(),
                            user_channel_id: activation_factory.user_channel_id(),
                            share_id,
                            enable_server_pointer,
                            pointer_software_rendering,
                            bulk_decompressor,
                        }
                        .build(),
                    );
                    stage.set_enable_server_pointer(enable_server_pointer);
                    image = new_image(desktop_size)?;
                    changed = true;
                }
                _ => {}
            }
        }
        if changed && frames.send(snapshot(&image, started)).is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_oversized_desktops_and_publishes_opaque_bgra() {
        assert!(
            new_image(connector::DesktopSize {
                width: 65535,
                height: 65535
            })
            .is_err()
        );
        assert!(
            new_image(connector::DesktopSize {
                width: 0,
                height: 900
            })
            .is_err()
        );
        let image = new_image(connector::DesktopSize {
            width: 2,
            height: 1,
        })
        .unwrap();
        let frame = snapshot(&image, Instant::now());
        assert_eq!(frame.data, vec![0, 0, 0, 255, 0, 0, 0, 255]);
    }
}
