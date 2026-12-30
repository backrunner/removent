//! removent-net: QUIC transport, mDNS discovery, SPAKE2 pairing, and session stream wrappers.

mod ack_rate;
pub mod clipboard;
pub mod control_writer;
pub mod discovery;
pub mod error;
pub mod happy_eyeballs;
mod input_copy;
pub mod pairing;
pub mod session;
pub mod tcp_mux;
pub mod tls;
pub mod transport;
pub mod trust;

pub use discovery::{
    Advertiser, DeviceEntry, DiscoveryBrowser, DiscoveryProtocol, LocalDiscoveryAddresses,
};
pub use error::{NetError, Result};
pub use happy_eyeballs::{
    HAPPY_EYEBALLS_DELAY, dial_quic_happy_eyeballs, dial_tcp_happy_eyeballs,
    interleave_happy_eyeballs,
};
pub use pairing::{
    PIN_TTL, PairingChallenge, PairingMsg, PairingProof, client_begin, client_confirm_check,
    client_verify, generate_pin, host_on_begin, host_on_begin_with_secret, host_verify,
};
pub use quinn;
pub use session::{
    ControlCodec, ControlItem, ControlSink, ControlSource, PairCodec, PreReadHandshake,
    RvpConnection, RvpInner, RvpRecvStream, RvpSendStream, TransportKind,
    reply_handshake_with_frames,
};
pub use tcp_mux::{
    StreamClosed, TCP_MAX_DATAGRAM_SIZE, TcpMuxConnection, TcpMuxRecvStream, TcpMuxSendStream,
};
pub use tls::{ALPN_RVP1, PinState};
pub use transport::{
    accept_tcp_connection, connect_tcp_rvp, make_client_endpoint, make_server_endpoint,
    make_tcp_server_listener,
};

pub use trust::{CertificateConfirmation, confirm_quic_peer, confirm_rvp_peer};

pub mod automation;
