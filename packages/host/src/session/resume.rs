use super::*;

/// Resume registry entry. The validity window is anchored to the last time the
/// peer was seen (`issued_at` is refreshed at session teardown, protocol.md §7.3),
/// and `prev_token` tolerates exactly one lost rotation reply (§7.4).
pub(super) struct ResumeEntry {
    pub(super) issued_at: u64,
    pub(super) token: [u8; 16],
    pub(super) prev_token: Option<[u8; 16]>,
    /// True while the session that owns `token` is still live on the host;
    /// prevents active sessions older than `RESUME_WINDOW_SECS` from expiring
    /// before teardown (enabling instant zombie-session preemption).
    pub(super) active: bool,
    /// True once the client proves receipt of `token` via post-handshake session
    /// traffic (or on initial issuance with no `prev_token`). Unconfirmed rotations
    /// caused by mid-handshake drops preserve `prev_token` across retries.
    pub(super) confirmed: bool,
    pub(super) ack: NegotiateAck,
    pub(super) caps: Caps,
    policy: Option<[u8; 32]>,
}

/// fp → resume entry.
pub(super) type ResumeMap = HashMap<String, ResumeEntry>;

pub(super) fn resume_store() -> &'static std::sync::Mutex<ResumeMap> {
    static STORE: std::sync::OnceLock<std::sync::Mutex<ResumeMap>> = std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Evict zombie entries older than RESUME_WINDOW_SECS (live sessions never expire).
pub(super) fn sweep_expired(store: &mut ResumeMap) {
    let now = now_unix();
    store.retain(|_, e| e.active || now.saturating_sub(e.issued_at) <= RESUME_WINDOW_SECS);
}

pub(super) fn remember_resume(
    fp: &str,
    token: &[u8; 16],
    ack: &NegotiateAck,
    caps: Caps,
    prev_token: Option<[u8; 16]>,
) {
    let mut store = resume_store().lock().unwrap();
    sweep_expired(&mut store);
    store.insert(
        fp.to_string(),
        ResumeEntry {
            issued_at: now_unix(),
            token: *token,
            prev_token,
            active: true,
            confirmed: prev_token.is_none(),
            ack: ack.clone(),
            caps,
            policy: None,
        },
    );
}

/// Two-phase resume rotation: preserves `presented_token` as `prev_token` whenever
/// the client presented the current token OR the previous rotated session dropped
/// mid-handshake before receiving post-handshake confirmation (`!was_confirmed`).
pub(super) fn stage_resume_rotation(
    fp: &str,
    new_token: &[u8; 16],
    ack: &NegotiateAck,
    caps: Caps,
    presented_token: &[u8; 16],
    matched_prev: bool,
    was_confirmed: bool,
) {
    let prev_token = if !matched_prev || !was_confirmed {
        Some(*presented_token)
    } else {
        None
    };
    let mut store = resume_store().lock().unwrap();
    sweep_expired(&mut store);
    store.insert(
        fp.to_string(),
        ResumeEntry {
            issued_at: now_unix(),
            token: *new_token,
            prev_token,
            active: true,
            confirmed: false,
            ack: ack.clone(),
            caps,
            policy: None,
        },
    );
}

/// Mark the latest rotated resume token confirmed once post-handshake traffic arrives.
pub(super) fn confirm_resume(fp: &str) {
    let mut store = resume_store().lock().unwrap();
    if let Some(e) = store.get_mut(fp) {
        e.confirmed = true;
        e.issued_at = now_unix();
    }
}

/// Re-anchor the validity window when a session ends: the window runs from
/// the last time the peer was seen, not from when the token was issued (a session
/// longer than the window must still be resumable after it ends).
pub fn refresh_resume(fp: &str) {
    let mut store = resume_store().lock().unwrap();
    if let Some(e) = store.get_mut(fp) {
        e.active = false;
        e.issued_at = now_unix();
    }
}

#[cfg(test)]
pub(super) fn invalidate_resume(fp: &str) {
    resume_store().lock().unwrap().remove(fp);
}

/// Returns `(ack, caps, matched_prev, was_confirmed)`.
pub(super) fn validate_resume_state(
    fp: &str,
    token: &[u8; 16],
) -> Option<(NegotiateAck, Caps, bool, bool)> {
    let mut store = resume_store().lock().unwrap();
    sweep_expired(&mut store);
    let e = store.get(fp)?;
    if !e.active && now_unix().saturating_sub(e.issued_at) > RESUME_WINDOW_SECS {
        return None;
    }
    if &e.token == token {
        Some((e.ack.clone(), e.caps, false, e.confirmed))
    } else if e.prev_token.as_ref() == Some(token) {
        Some((e.ack.clone(), e.caps, true, e.confirmed))
    } else {
        None
    }
}

/// The bool in the return value marks a match against the previous generation
/// (tolerated once for a lost rotation reply) rather than the current token.
pub(super) fn validate_resume_full(
    fp: &str,
    token: &[u8; 16],
) -> Option<(NegotiateAck, Caps, bool)> {
    validate_resume_state(fp, token).map(|(ack, caps, matched_prev, _)| (ack, caps, matched_prev))
}

pub fn validate_resume(fp: &str, token: &[u8; 16]) -> Option<NegotiateAck> {
    validate_resume_full(fp, token).map(|(ack, _, _)| ack)
}

pub(super) fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------- pairing Begin rate limit ----------------

/// Minimum interval between two pairing Begins from the same peer: a client
/// reconnecting in a tight loop must not spam the host with PIN popups.
pub(super) const PAIRING_BEGIN_MIN_INTERVAL: Duration = Duration::from_secs(5);

/// Per-peer-fingerprint rate limiter for pairing Begin. Process-wide: the
/// attack it defends against reconnects per attempt, so per-connection state
/// would never trigger.
pub(super) struct PairingBeginLimiter {
    pub(super) last_begin: HashMap<String, std::time::Instant>,
}

impl PairingBeginLimiter {
    /// Whether a Begin from `peer_fp` is allowed; records the attempt.
    pub(super) fn allow(&mut self, peer_fp: &str, now: std::time::Instant) -> bool {
        // Bound the map: entries older than 10 minutes cannot block anything.
        if self.last_begin.len() >= 256 {
            self.last_begin
                .retain(|_, t| now.duration_since(*t) <= Duration::from_secs(600));
        }
        match self.last_begin.get(peer_fp) {
            Some(t) if now.duration_since(*t) < PAIRING_BEGIN_MIN_INTERVAL => false,
            _ => {
                self.last_begin.insert(peer_fp.to_string(), now);
                true
            }
        }
    }
}

pub(super) fn pairing_begin_limiter() -> &'static std::sync::Mutex<PairingBeginLimiter> {
    static LIMITER: std::sync::OnceLock<std::sync::Mutex<PairingBeginLimiter>> =
        std::sync::OnceLock::new();
    LIMITER.get_or_init(|| {
        std::sync::Mutex::new(PairingBeginLimiter {
            last_begin: HashMap::new(),
        })
    })
}

// ---------------- main flow ----------------

pub(super) fn remember_resume_policy(fp: &str, auth: &removent_core::AuthenticationSettings) {
    if let Some(entry) = resume_store().lock().unwrap().get_mut(fp) {
        entry.policy = Some(auth.policy_fingerprint());
    }
}
pub(super) fn resume_policy_matches(
    fp: &str,
    auth: &removent_core::AuthenticationSettings,
) -> bool {
    if auth.mode == removent_core::AuthenticationMode::PairingCode
        && auth.pairing_policy == removent_core::authentication::PairingPolicy::EveryConnection
    {
        return false;
    }
    resume_store()
        .lock()
        .unwrap()
        .get(fp)
        .is_some_and(|entry| entry.policy == Some(auth.policy_fingerprint()))
}

pub fn clear_resume_registry() {
    resume_store().lock().unwrap().clear();
}
