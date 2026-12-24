use rimless_proto::ProtoError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Proto(#[from] ProtoError),
    #[error("noise cryptographic error: {0}")]
    Crypto(#[from] snow::Error),
    #[error("handshake timed out")]
    HandshakeTimeout,
    #[error("connection closed unexpectedly during {0}")]
    UnexpectedEof(&'static str),
    #[error("frame size {size} exceeds maximum allowed {max}")]
    FrameTooLarge { size: usize, max: usize },
    #[error("nonce space exhausted")]
    NonceExhausted,
    #[error("invalid UDP datagram: {0}")]
    InvalidDatagram(&'static str),
    #[error("unexpected control frame: {0}")]
    UnexpectedFrame(&'static str),
    #[error("pairing code must not be empty")]
    EmptyPairingCode,
    #[error("mDNS error: {0}")]
    Mdns(String),
    #[error("AWDL P2P error: {0}")]
    Awdl(String),
}

pub type Result<T> = std::result::Result<T, NetError>;
