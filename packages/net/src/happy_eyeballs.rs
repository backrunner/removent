//! RFC 8305 Happy Eyeballs v2 dual-stack connection racing for QUIC and TCP.
//!
//! Interleaves IPv6 and IPv4 candidates and staggers concurrent connection
//! attempts by [`HAPPY_EYEBALLS_DELAY`] (200 ms), advancing immediately on
//! fast failure so a broken IPv6 route or dead primary DNS record adds at most
//! 200 ms instead of stalling for a 10–12 s connection timeout.

use crate::error::{NetError, Result};
use futures::stream::{FuturesUnordered, StreamExt};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Duration;

/// Stagger delay before starting the next candidate address while earlier
/// candidates remain in flight (RFC 8305 §5 recommends 150–250 ms).
pub const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(200);

/// Deduplicate and interleave candidate addresses across IPv6 and IPv4 families,
/// starting with the family of the first resolved address.
pub fn interleave_happy_eyeballs(addrs: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut v6 = VecDeque::new();
    let mut v4 = VecDeque::new();
    let mut first_is_v6 = None;
    for addr in addrs {
        if first_is_v6.is_none() {
            first_is_v6 = Some(addr.is_ipv6());
        }
        if addr.is_ipv6() {
            if !v6.contains(&addr) {
                v6.push_back(addr);
            }
        } else if !v4.contains(&addr) {
            v4.push_back(addr);
        }
    }
    let mut out = Vec::with_capacity(v6.len() + v4.len());
    let mut prefer_v6 = first_is_v6.unwrap_or(true);
    while !v6.is_empty() || !v4.is_empty() {
        let picked = if prefer_v6 {
            v6.pop_front().or_else(|| v4.pop_front())
        } else {
            v4.pop_front().or_else(|| v6.pop_front())
        };
        if let Some(addr) = picked {
            prefer_v6 = !addr.is_ipv6();
            out.push(addr);
        }
    }
    out
}

/// Race QUIC handshakes across interleaved candidate addresses using staggered
/// Happy Eyeballs attempts. Reuses at most one IPv4 and one IPv6 client endpoint.
pub async fn dial_quic_happy_eyeballs<F>(
    raw_addrs: &[SocketAddr],
    server_name: &str,
    total_timeout: Duration,
    mut make_endpoint: F,
) -> Result<(quinn::Endpoint, quinn::Connection, SocketAddr)>
where
    F: FnMut(SocketAddr) -> Result<quinn::Endpoint>,
{
    let candidates = interleave_happy_eyeballs(raw_addrs.iter().copied());
    let Some(&first) = candidates.first() else {
        return Err(NetError::Endpoint("no target addresses resolved".into()));
    };
    if candidates.len() == 1 {
        let ep = make_endpoint(first)?;
        let connecting = ep
            .connect(first, server_name)
            .map_err(|e| NetError::Endpoint(e.to_string()))?;
        let conn = tokio::time::timeout(total_timeout, connecting)
            .await
            .map_err(|_| NetError::Timeout)?
            .map_err(NetError::Quinn)?;
        return Ok((ep, conn, first));
    }

    let deadline = tokio::time::Instant::now() + total_timeout;
    let mut ep_v4: Option<quinn::Endpoint> = None;
    let mut ep_v6: Option<quinn::Endpoint> = None;
    let mut next_idx = 0usize;
    let mut last_err = NetError::Timeout;
    let mut inflight = FuturesUnordered::new();

    let mut launch_next = |next_idx: &mut usize,
                           ep_v4: &mut Option<quinn::Endpoint>,
                           ep_v6: &mut Option<quinn::Endpoint>,
                           inflight: &mut FuturesUnordered<_>,
                           last_err: &mut NetError|
     -> bool {
        while *next_idx < candidates.len() {
            let addr = candidates[*next_idx];
            *next_idx += 1;
            let slot = if addr.is_ipv6() {
                &mut *ep_v6
            } else {
                &mut *ep_v4
            };
            let ep = match slot {
                Some(ep) => ep.clone(),
                None => match make_endpoint(addr) {
                    Ok(ep) => {
                        *slot = Some(ep.clone());
                        ep
                    }
                    Err(e) => {
                        *last_err = e;
                        continue;
                    }
                },
            };
            match ep.connect(addr, server_name) {
                Ok(connecting) => {
                    inflight.push(async move {
                        connecting
                            .await
                            .map(|conn| (ep, conn, addr))
                            .map_err(NetError::Quinn)
                    });
                    return true;
                }
                Err(e) => {
                    *last_err = NetError::Endpoint(e.to_string());
                }
            }
        }
        false
    };

    let _ = launch_next(
        &mut next_idx,
        &mut ep_v4,
        &mut ep_v6,
        &mut inflight,
        &mut last_err,
    );

    loop {
        if inflight.is_empty() && next_idx >= candidates.len() {
            if let Some(ep) = ep_v4 {
                ep.close(0u32.into(), b"dial failed");
            }
            if let Some(ep) = ep_v6 {
                ep.close(0u32.into(), b"dial failed");
            }
            return Err(last_err);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            if let Some(ep) = ep_v4 {
                ep.close(0u32.into(), b"dial timeout");
            }
            if let Some(ep) = ep_v6 {
                ep.close(0u32.into(), b"dial timeout");
            }
            return Err(NetError::Timeout);
        }
        let stagger = (now + HAPPY_EYEBALLS_DELAY).min(deadline);
        tokio::select! {
            biased;
            Some(res) = inflight.next(), if !inflight.is_empty() => {
                match res {
                    Ok((win_ep, conn, win_addr)) => {
                        // Drop remaining in-flight futures and close the unused family endpoint.
                        drop(inflight);
                        if win_addr.is_ipv6() {
                            if let Some(ep) = ep_v4 {
                                ep.close(0u32.into(), b"happy eyeballs loser");
                            }
                        } else if let Some(ep) = ep_v6 {
                            ep.close(0u32.into(), b"happy eyeballs loser");
                        }
                        return Ok((win_ep, conn, win_addr));
                    }
                    Err(e) => {
                        // Stop immediately on definitive TLS certificate rejection.
                        let is_cert_err = matches!(&e, NetError::Quinn(quinn::ConnectionError::TransportError(te))
                            if u64::from(te.code) & 0xff00 == 0x0100);
                        last_err = e;
                        if is_cert_err {
                            if let Some(ep) = ep_v4 {
                                ep.close(0u32.into(), b"tls rejected");
                            }
                            if let Some(ep) = ep_v6 {
                                ep.close(0u32.into(), b"tls rejected");
                            }
                            return Err(last_err);
                        }
                        // Fast failure: immediately kick off the next candidate without waiting 200ms.
                        let _ = launch_next(
                            &mut next_idx,
                            &mut ep_v4,
                            &mut ep_v6,
                            &mut inflight,
                            &mut last_err,
                        );
                    }
                }
            }
            _ = tokio::time::sleep_until(stagger), if next_idx < candidates.len() => {
                let _ = launch_next(
                    &mut next_idx,
                    &mut ep_v4,
                    &mut ep_v6,
                    &mut inflight,
                    &mut last_err,
                );
            }
            _ = tokio::time::sleep_until(deadline) => {
                if let Some(ep) = ep_v4 {
                    ep.close(0u32.into(), b"dial timeout");
                }
                if let Some(ep) = ep_v6 {
                    ep.close(0u32.into(), b"dial timeout");
                }
                return Err(NetError::Timeout);
            }
        }
    }
}

/// Race TCP handshakes across interleaved candidate addresses using staggered
/// Happy Eyeballs attempts (`TCP_NODELAY` enabled on the winner).
pub async fn dial_tcp_happy_eyeballs(
    raw_addrs: &[SocketAddr],
    total_timeout: Duration,
) -> std::io::Result<(tokio::net::TcpStream, SocketAddr)> {
    let candidates = interleave_happy_eyeballs(raw_addrs.iter().copied());
    let Some(&first) = candidates.first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "no target addresses resolved",
        ));
    };
    if candidates.len() == 1 {
        let stream = tokio::time::timeout(total_timeout, tokio::net::TcpStream::connect(first))
            .await
            .map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "tcp connect timed out")
            })??;
        let _ = stream.set_nodelay(true);
        return Ok((stream, first));
    }

    let deadline = tokio::time::Instant::now() + total_timeout;
    let mut next_idx = 0usize;
    let mut last_err = std::io::Error::new(std::io::ErrorKind::TimedOut, "tcp connect timed out");
    let mut inflight = FuturesUnordered::new();

    let launch_next = |next_idx: &mut usize, inflight: &mut FuturesUnordered<_>| {
        if *next_idx < candidates.len() {
            let addr = candidates[*next_idx];
            *next_idx += 1;
            inflight.push(async move {
                let stream = tokio::net::TcpStream::connect(addr).await?;
                let _ = stream.set_nodelay(true);
                Ok::<_, std::io::Error>((stream, addr))
            });
        }
    };

    launch_next(&mut next_idx, &mut inflight);

    loop {
        if inflight.is_empty() && next_idx >= candidates.len() {
            return Err(last_err);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "tcp connect timed out",
            ));
        }
        let stagger = (now + HAPPY_EYEBALLS_DELAY).min(deadline);
        tokio::select! {
            biased;
            Some(res) = inflight.next(), if !inflight.is_empty() => {
                match res {
                    Ok(winner) => return Ok(winner),
                    Err(e) => {
                        last_err = e;
                        launch_next(&mut next_idx, &mut inflight);
                    }
                }
            }
            _ = tokio::time::sleep_until(stagger), if next_idx < candidates.len() => {
                launch_next(&mut next_idx, &mut inflight);
            }
            _ = tokio::time::sleep_until(deadline) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "tcp connect timed out",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PinState, make_client_endpoint, make_server_endpoint};
    use removent_core::{DataPaths, identity};

    #[test]
    fn interleaves_dual_stack_and_deduplicates() {
        let a6_1: SocketAddr = "[2001:db8::1]:48688".parse().unwrap();
        let a6_2: SocketAddr = "[2001:db8::2]:48688".parse().unwrap();
        let a4_1: SocketAddr = "192.0.2.1:48688".parse().unwrap();
        let a4_2: SocketAddr = "192.0.2.2:48688".parse().unwrap();
        assert_eq!(
            interleave_happy_eyeballs([a6_1, a6_2, a6_1, a4_1, a4_2]),
            vec![a6_1, a4_1, a6_2, a4_2]
        );
        assert_eq!(
            interleave_happy_eyeballs([a4_1, a4_2, a6_1]),
            vec![a4_1, a6_1, a4_2]
        );
    }

    #[tokio::test]
    async fn quic_happy_eyeballs_fails_over_past_blackhole_within_subsecond_stagger() {
        let dir = tempfile::tempdir().unwrap();
        let id = identity::load_or_create(
            &DataPaths {
                root: dir.path().into(),
            },
            "he-peer",
        )
        .unwrap();
        // Bind a dead UDP socket that drops everything (simulating a blackholed primary IP).
        let blackhole_sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let blackhole_addr = blackhole_sock.local_addr().unwrap();

        let (server, _) =
            make_server_endpoint("127.0.0.1:0".parse().unwrap(), &id, PinState::new([], true))
                .unwrap();
        let live_addr = server.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let conn = server.accept().await.unwrap().await.unwrap();
            conn.closed().await;
        });

        let started = std::time::Instant::now();
        let (ep, conn, chosen) = dial_quic_happy_eyeballs(
            &[blackhole_addr, live_addr],
            "removent",
            Duration::from_secs(5),
            |target| {
                let bind = if target.is_ipv6() {
                    "[::]:0"
                } else {
                    "0.0.0.0:0"
                }
                .parse()
                .unwrap();
                Ok(make_client_endpoint(bind, &id, PinState::new([id.fingerprint], false))?.0)
            },
        )
        .await
        .expect("happy eyeballs should fail over to live address");

        let elapsed = started.elapsed();
        assert_eq!(chosen, live_addr);
        assert!(
            elapsed < Duration::from_millis(1200),
            "expected ~200ms failover, got {elapsed:?}"
        );
        conn.close(0u32.into(), b"done");
        ep.close(0u32.into(), b"done");
        server_task.await.unwrap();
    }
}
