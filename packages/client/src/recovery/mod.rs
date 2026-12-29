//! Shared desktop/mobile recovery. Offline time never spends the retry budget.

use std::{
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

mod network;
#[cfg(target_os = "android")]
pub use network::set_android_network_online;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Connecting,
    Connected,
    Offline,
    /// Only recovery following a system outage needs a visible overlay.
    Reconnecting {
        after_offline: bool,
    },
    Failed(String),
    Ended,
}

/// The rotating token stays live even when the supervising future is cancelled
/// by an OS network outage. Resumption always pins the authenticated host.
#[derive(Clone)]
pub struct NativeResume {
    pub token: Arc<Mutex<Option<[u8; 16]>>>,
    pub negotiated: removent_proto::NegotiateAck,
    pub fingerprint: [u8; 32],
}

impl NativeResume {
    pub async fn reconnect(
        &self,
        address: std::net::SocketAddr,
        identity: &removent_core::DeviceIdentity,
        config: crate::ClientConfig,
    ) -> anyhow::Result<crate::ClientSession> {
        self.reconnect_with_pin(address, identity, config, None)
            .await
    }

    /// Reconnect using the pinned host certificate and quick-resume token.
    /// When `pin_request` is supplied, an expired resume token seamlessly falls
    /// back to full authentication (reusing Keychain credentials when saved).
    pub async fn reconnect_with_pin(
        &self,
        address: std::net::SocketAddr,
        identity: &removent_core::DeviceIdentity,
        config: crate::ClientConfig,
        pin_request: Option<crate::PinRequest>,
    ) -> anyhow::Result<crate::ClientSession> {
        self.reconnect_addrs_with_pin(&[address], identity, config, pin_request)
            .await
    }

    /// Reconnect across one or more candidate addresses (Happy Eyeballs dual-stack
    /// racing + 350ms staggered QUIC-to-TCP fallback) using the pinned host
    /// certificate and quick-resume token.
    pub async fn reconnect_addrs_with_pin(
        &self,
        addresses: &[std::net::SocketAddr],
        identity: &removent_core::DeviceIdentity,
        config: crate::ClientConfig,
        pin_request: Option<crate::PinRequest>,
    ) -> anyhow::Result<crate::ClientSession> {
        self.reconnect_addrs_dual_path(addresses, identity, config, pin_request, true, false)
            .await
    }

    /// Reconnect with explicit control over direct native TLS-1.3 TCP fallback
    /// (`allow_tcp_fallback`) and immediate TCP preference (`prefer_tcp`).
    pub async fn reconnect_addrs_dual_path(
        &self,
        addresses: &[std::net::SocketAddr],
        identity: &removent_core::DeviceIdentity,
        mut config: crate::ClientConfig,
        pin_request: Option<crate::PinRequest>,
        allow_tcp_fallback: bool,
        prefer_tcp: bool,
    ) -> anyhow::Result<crate::ClientSession> {
        config.pairing_code = None;
        let token = *self.token.lock().unwrap();
        let prev_ack = token.map(|_| self.negotiated.clone());
        let (session, _) = crate::connect_session_dual_path(
            addresses,
            removent_net::PinState::new([self.fingerprint], false),
            identity,
            config,
            token,
            prev_ack,
            pin_request,
            None,
            allow_tcp_fallback,
            prefer_tcp,
        )
        .await?;
        Ok(session)
    }
}

#[derive(Clone)]
pub struct Recovery {
    state: watch::Sender<State>,
    connections: Arc<AtomicU64>,
    connected_at: Arc<Mutex<Option<Instant>>>,
    prefer_tcp: Arc<AtomicBool>,
    quic_blackholes: Arc<AtomicU64>,
    pub native: Arc<Mutex<Option<NativeResume>>>,
    /// An invitation must resolve only once; retry the authenticated destination.
    pub destination: Arc<Mutex<Option<crate::connection::ConnectionRequest>>>,
}

impl Default for Recovery {
    fn default() -> Self {
        Self {
            state: watch::channel(State::Connecting).0,
            connections: Arc::new(AtomicU64::new(0)),
            connected_at: Arc::new(Mutex::new(None)),
            prefer_tcp: Arc::new(AtomicBool::new(false)),
            quic_blackholes: Arc::new(AtomicU64::new(0)),
            native: Arc::new(Mutex::new(None)),
            destination: Arc::new(Mutex::new(None)),
        }
    }
}

impl Recovery {
    pub fn subscribe(&self) -> watch::Receiver<State> {
        self.state.subscribe()
    }
    pub fn state(&self) -> State {
        self.state.borrow().clone()
    }
    pub fn prefers_tcp(&self) -> bool {
        self.prefer_tcp.load(Ordering::Acquire)
    }
    pub fn request_tcp_fallback(&self) {
        self.prefer_tcp.store(true, Ordering::Release);
    }
    /// Inspect an ending session to decide whether immediate recovery should
    /// hot-switch to TCP (sustained ISP UDP QoS loss or repeated UDP blackholes).
    pub fn observe_session_outcome(&self, session: &crate::ClientSession) {
        if session.quic_qos_degraded() {
            self.prefer_tcp.store(true, Ordering::Release);
        } else if session.quic_blackholed() {
            let streak = self.quic_blackholes.fetch_add(1, Ordering::AcqRel) + 1;
            if streak >= 2 {
                self.prefer_tcp.store(true, Ordering::Release);
            }
        } else if !session.is_tcp()
            && self
                .connected_at
                .lock()
                .unwrap()
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(25))
        {
            self.quic_blackholes.store(0, Ordering::Release);
        }
    }
    pub fn connected(&self) {
        *self.connected_at.lock().unwrap() = Some(Instant::now());
        self.connections.fetch_add(1, Ordering::SeqCst);
        self.state.send_replace(State::Connected);
    }
    pub fn has_connected(&self) -> bool {
        self.connections.load(Ordering::SeqCst) > 0
    }
    pub fn connection_epoch(&self) -> u64 {
        self.connections.load(Ordering::SeqCst)
    }
    pub fn finish(&self, error: Option<String>) {
        self.state
            .send_replace(error.map(State::Failed).unwrap_or(State::Ended));
    }

    /// run_once owns all transport resources. Dropping it on offline/cancel
    /// tears down the old sockets and relay bridge before any replacement starts.
    pub async fn run<F, Fut>(&self, run_once: F) -> anyhow::Result<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = anyhow::Result<()>>,
    {
        self.run_with_network(run_once, network::online).await
    }

    async fn run_with_network<F, Fut, N>(&self, mut run_once: F, online: N) -> anyhow::Result<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = anyhow::Result<()>>,
        N: Fn() -> bool,
    {
        const LIMIT: Duration = Duration::from_secs(45);
        const ATTEMPT_LIMIT: Duration = Duration::from_secs(12);
        // Sub-second initial retries recover rapidly after Wi-Fi/5G handoffs or
        // brief NAT blips while preserving the exact 15s cumulative backoff sum.
        const DELAY_MS: [u64; 6] = [0, 250, 750, 2000, 4000, 8000];
        let mut retries = 0;
        let mut deadline = None;
        let mut after_offline = false;
        let mut last_error = anyhow::anyhow!("Connection interrupted");
        loop {
            if !online() {
                self.state.send_replace(State::Offline);
                while !online() {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                // A fresh online window, including when the first connection
                // was interrupted. Do not expire while the user is offline.
                after_offline = true;
                retries = 0;
                deadline = Some(Instant::now() + LIMIT);
            }
            if let Some(end) = deadline {
                if retries == DELAY_MS.len() || Instant::now() >= end {
                    return Err(last_error
                        .context("Automatic reconnect exhausted its retry limit or timeout"));
                }
                self.state
                    .send_replace(State::Reconnecting { after_offline });
                let delay = Duration::from_millis(DELAY_MS[retries]);
                tokio::select! {
                    biased;
                    _ = wait_offline(&online) => continue,
                    _ = tokio::time::sleep_until((Instant::now() + delay).min(end)) => {}
                }
                if !online() {
                    continue;
                }
                if Instant::now() >= end {
                    continue;
                }
                retries += 1;
            }
            let epoch = self.connections.load(Ordering::SeqCst);
            let mut changes = self.subscribe();
            let attempt_deadline = deadline.map(|end| end.min(Instant::now() + ATTEMPT_LIMIT));
            let result = {
                let future = run_once();
                tokio::pin!(future);
                loop {
                    // Ready clears the connect deadline, so a healthy session
                    // can run indefinitely. A later drop gets a new budget.
                    let ready = self.connections.load(Ordering::SeqCst) != epoch;
                    tokio::select! {
                        biased;
                        _ = wait_offline(&online) => break None,
                        result = &mut future => break Some(result),
                        _ = changes.changed() => {},
                        _ = async { tokio::time::sleep_until(attempt_deadline.unwrap()).await },
                            if attempt_deadline.is_some() && !ready => {
                            break Some(Err(anyhow::anyhow!("Reconnect attempt timed out")));
                        }
                    }
                }
            }; // Drop the transport before retrying.
            let Some(result) = result else {
                self.state.send_replace(State::Offline);
                after_offline = true;
                retries = 0;
                deadline = Some(Instant::now() + LIMIT);
                continue;
            };
            match result {
                Ok(()) => return Ok(()), // Explicit peer/local shutdown.
                Err(error) => {
                    last_error = error;
                    if !online() {
                        continue;
                    }
                    if !self.has_connected() && deadline.is_none() {
                        return Err(last_error);
                    }
                    // Rapid handshake/drop loops must not replenish the retry
                    // budget indefinitely. Reset only after a stable session.
                    let stable = self.connections.load(Ordering::SeqCst) != epoch
                        && self
                            .connected_at
                            .lock()
                            .unwrap()
                            .is_some_and(|at| at.elapsed() >= Duration::from_secs(10));
                    if deadline.is_none() || stable {
                        retries = 0;
                        after_offline = false;
                        deadline = Some(Instant::now() + LIMIT);
                    }
                }
            }
        }
    }
}

async fn wait_offline(online: &impl Fn() -> bool) {
    while online() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
