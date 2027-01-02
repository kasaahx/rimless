use std::net::SocketAddr;
#[cfg(all(target_os = "macos", feature = "awdl"))]
use std::net::{IpAddr, Ipv6Addr};
use std::time::Duration;

use rimless_proto::{
    is_supported_protocol_version, ControlFrame, ProtoError, PROTOCOL_MAGIC, PROTOCOL_VERSION,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream, ToSocketAddrs};

#[cfg(all(target_os = "macos", feature = "awdl"))]
use crate::awdl::{AwdlStreamReader, AwdlStreamWriter, AwdlTcpConnection};
use crate::crypto::{
    build_initiator_for, build_responder_for, NoiseSession, PairingAuth, StaticKeypair,
    MAX_NOISE_MESSAGE_LEN,
};
use crate::error::{NetError, Result};

enum ControlStreamRead {
    Ip(OwnedReadHalf),
    #[cfg(all(target_os = "macos", feature = "awdl"))]
    Awdl(AwdlStreamReader),
}

impl ControlStreamRead {
    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Ip(s) => s.read(buf).await,
            #[cfg(all(target_os = "macos", feature = "awdl"))]
            Self::Awdl(s) => s.read(buf).await,
        }
    }

    async fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        match self {
            Self::Ip(s) => {
                s.read_exact(buf).await?;
                Ok(())
            }
            #[cfg(all(target_os = "macos", feature = "awdl"))]
            Self::Awdl(s) => s.read_exact(buf).await,
        }
    }
}

enum ControlStreamWrite {
    Ip(OwnedWriteHalf),
    #[cfg(all(target_os = "macos", feature = "awdl"))]
    Awdl(AwdlStreamWriter),
}

impl ControlStreamWrite {
    async fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Ip(s) => s.write_all(buf).await,
            #[cfg(all(target_os = "macos", feature = "awdl"))]
            Self::Awdl(s) => s.write_all(buf).await,
        }
    }

    async fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Ip(s) => s.flush().await,
            #[cfg(all(target_os = "macos", feature = "awdl"))]
            Self::Awdl(s) => s.flush().await,
        }
    }

    async fn shutdown(&mut self) -> std::io::Result<()> {
        match self {
            Self::Ip(s) => s.shutdown().await,
            #[cfg(all(target_os = "macos", feature = "awdl"))]
            Self::Awdl(s) => s.flush().await,
        }
    }
}

/// Default timeout for completing TCP protocol header + Noise_XX 3-way handshake.
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Default maximum reassembled [`ControlFrame`] size (4 MiB).
pub const DEFAULT_MAX_CONTROL_FRAME_BYTES: usize = 4 * 1024 * 1024;

const CHUNK_FLAG_MORE: u8 = 0x00;
const CHUNK_FLAG_FINAL: u8 = 0x01;
/// Plaintext payload per encrypted TCP chunk (leaves room for 1-byte flag + 16-byte AEAD tag).
const MAX_TCP_CHUNK_PAYLOAD: usize = 65_500;

/// Configuration for encrypted TCP control connections.
#[derive(Debug, Clone)]
pub struct TcpControlConfig {
    pub handshake_timeout: Duration,
    pub max_frame_bytes: usize,
}

impl Default for TcpControlConfig {
    fn default() -> Self {
        Self {
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            max_frame_bytes: DEFAULT_MAX_CONTROL_FRAME_BYTES,
        }
    }
}

/// TCP listener accepting Noise_XX-encrypted Rimless control connections.
pub struct TcpControlListener {
    listener: TcpListener,
    local_keypair: StaticKeypair,
    auth: PairingAuth,
    config: TcpControlConfig,
}

impl TcpControlListener {
    pub async fn bind<A: ToSocketAddrs>(
        addr: A,
        local_keypair: StaticKeypair,
        auth: PairingAuth,
        config: TcpControlConfig,
    ) -> Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        Ok(Self {
            listener,
            local_keypair,
            auth,
            config,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.listener.local_addr()?)
    }

    pub fn auth(&self) -> &PairingAuth {
        &self.auth
    }

    pub fn handshake_timeout(&self) -> Duration {
        self.config.handshake_timeout
    }

    pub(crate) fn local_keypair(&self) -> &StaticKeypair {
        &self.local_keypair
    }

    pub(crate) fn config(&self) -> &TcpControlConfig {
        &self.config
    }

    /// Accepts one raw TCP stream without blocking on the Noise handshake so callers can
    /// spawn the handshake concurrently.
    pub(crate) async fn accept_raw(&self) -> Result<(TcpStream, SocketAddr)> {
        let (stream, peer_addr) = self.listener.accept().await?;
        stream.set_nodelay(true)?;
        Ok((stream, peer_addr))
    }

    /// Accepts one incoming TCP client and completes the versioned `Noise_XX` handshake.
    pub async fn accept(&self) -> Result<TcpControlConnection> {
        self.accept_with_live_auth(|| self.auth.clone()).await
    }

    /// Accepts one incoming TCP client and resolves the live [`PairingAuth`] *after* a socket
    /// connects (so hot-reloaded pairing codes take effect immediately for the very next peer).
    pub async fn accept_with_live_auth<F>(&self, auth_fn: F) -> Result<TcpControlConnection>
    where
        F: FnOnce() -> PairingAuth,
    {
        let (stream, peer_addr) = self.accept_raw().await?;
        let auth = auth_fn();
        accept_ip_control(stream, peer_addr, &self.local_keypair, &auth, &self.config).await
    }
}

pub(crate) async fn accept_ip_control(
    stream: TcpStream,
    peer_addr: SocketAddr,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
) -> Result<TcpControlConnection> {
    let (read_half, write_half) = stream.into_split();
    accept_stream(
        ControlStreamRead::Ip(read_half),
        ControlStreamWrite::Ip(write_half),
        peer_addr,
        local_keypair,
        auth,
        config,
    )
    .await
}

/// Connects to a remote Rimless TCP control listener and completes the `Noise_XX` handshake,
/// automatically retrying once inside the safe rolling compatibility window when a peer
/// advertises a supported legacy protocol version.
pub async fn connect_control<A: ToSocketAddrs>(
    addr: A,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
) -> Result<TcpControlConnection> {
    connect_control_with_version(addr, local_keypair, auth, config, PROTOCOL_VERSION).await
}

/// Connects to a remote Rimless TCP control listener preferring `preferred_version` (clamped
/// into the supported rolling window), automatically retrying once on a supported peer version
/// notice so rolling upgrades never break active pairs.
pub async fn connect_control_with_version<A: ToSocketAddrs>(
    addr: A,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
    preferred_version: u16,
) -> Result<TcpControlConnection> {
    let initial_version = if is_supported_protocol_version(preferred_version) {
        preferred_version
    } else {
        PROTOCOL_VERSION
    };
    let stream = tokio::time::timeout(config.handshake_timeout, TcpStream::connect(addr))
        .await
        .map_err(|_| NetError::HandshakeTimeout)??;
    stream.set_nodelay(true)?;
    let peer_addr = stream.peer_addr()?;
    let (read_half, write_half) = stream.into_split();
    match initiate_stream(
        ControlStreamRead::Ip(read_half),
        ControlStreamWrite::Ip(write_half),
        peer_addr,
        local_keypair,
        auth,
        config,
        initial_version,
    )
    .await
    {
        Ok(conn) => Ok(conn),
        Err(NetError::Proto(ProtoError::UnsupportedVersion(remote_version)))
            if is_supported_protocol_version(remote_version)
                && remote_version != initial_version =>
        {
            tracing::info!(
                %peer_addr,
                initial_version,
                remote_version,
                "peer advertised supported protocol version; retrying control handshake"
            );
            let retry_stream =
                tokio::time::timeout(config.handshake_timeout, TcpStream::connect(peer_addr))
                    .await
                    .map_err(|_| NetError::HandshakeTimeout)??;
            retry_stream.set_nodelay(true)?;
            let (r2, w2) = retry_stream.into_split();
            initiate_stream(
                ControlStreamRead::Ip(r2),
                ControlStreamWrite::Ip(w2),
                peer_addr,
                local_keypair,
                auth,
                config,
                remote_version,
            )
            .await
        }
        Err(err) => Err(err),
    }
}

/// Completes the initiator-side versioned `Noise_XX` control handshake over an established
/// macOS AWDL P2P TCP connection.
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub(crate) async fn initiate_awdl_control(
    conn: AwdlTcpConnection,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
    protocol_version: u16,
) -> Result<TcpControlConnection> {
    let version = if is_supported_protocol_version(protocol_version) {
        protocol_version
    } else {
        PROTOCOL_VERSION
    };
    let peer_addr = conn
        .path_info()
        .remote_addr
        .unwrap_or_else(|| SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0));
    let (read_half, write_half) = conn.split();
    initiate_stream(
        ControlStreamRead::Awdl(read_half),
        ControlStreamWrite::Awdl(write_half),
        peer_addr,
        local_keypair,
        auth,
        config,
        version,
    )
    .await
}

/// Completes the responder-side versioned `Noise_XX` control handshake over an accepted
/// macOS AWDL P2P TCP connection.
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub(crate) async fn accept_awdl_control(
    conn: AwdlTcpConnection,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
) -> Result<TcpControlConnection> {
    let peer_addr = conn
        .path_info()
        .remote_addr
        .unwrap_or_else(|| SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0));
    let (read_half, write_half) = conn.split();
    accept_stream(
        ControlStreamRead::Awdl(read_half),
        ControlStreamWrite::Awdl(write_half),
        peer_addr,
        local_keypair,
        auth,
        config,
    )
    .await
}

async fn initiate_stream(
    mut reader: ControlStreamRead,
    mut writer: ControlStreamWrite,
    peer_addr: SocketAddr,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
    protocol_version: u16,
) -> Result<TcpControlConnection> {
    let session = tokio::time::timeout(config.handshake_timeout, async {
        // 1. Protocol magic + version preamble
        let mut preamble = [0u8; 6];
        preamble[0..4].copy_from_slice(&PROTOCOL_MAGIC);
        preamble[4..6].copy_from_slice(&protocol_version.to_be_bytes());
        writer.write_all(&preamble).await?;
        writer.flush().await?;

        // 2. Noise_XX 3-message handshake (cryptographically bound to `protocol_version` prologue)
        let mut hs = build_initiator_for(local_keypair, auth, protocol_version)?;
        let mut out_buf = vec![0u8; 2048];
        let mut payload_buf = vec![0u8; 2048];

        // -> e
        let n1 = hs.write_message(&[], &mut out_buf)?;
        write_handshake_msg(&mut writer, &out_buf[..n1]).await?;

        // <- e, ee, s, es
        let msg2 = read_handshake_msg(&mut reader, protocol_version).await?;
        hs.read_message(&msg2, &mut payload_buf)?;

        // -> s, se
        let n3 = hs.write_message(&[], &mut out_buf)?;
        write_handshake_msg(&mut writer, &out_buf[..n3]).await?;

        NoiseSession::from_handshake(hs)
    })
    .await
    .map_err(|_| NetError::HandshakeTimeout)??;

    Ok(TcpControlConnection::new(
        reader,
        writer,
        peer_addr,
        session,
        config.max_frame_bytes,
        protocol_version,
    ))
}

async fn accept_stream(
    mut reader: ControlStreamRead,
    mut writer: ControlStreamWrite,
    peer_addr: SocketAddr,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
) -> Result<TcpControlConnection> {
    let (session, protocol_version) = tokio::time::timeout(config.handshake_timeout, async {
        // 1. Validate protocol magic + version preamble inside the safe compatibility window
        let mut preamble = [0u8; 6];
        reader
            .read_exact(&mut preamble)
            .await
            .map_err(|err| map_eof(err, "protocol preamble"))?;
        if preamble[0..4] != PROTOCOL_MAGIC {
            return Err(NetError::Proto(ProtoError::InvalidMagic));
        }
        let version = u16::from_be_bytes([preamble[4], preamble[5]]);
        if !is_supported_protocol_version(version) {
            // A zero length (invalid for handshake messages) marks a terminal version notice.
            let mut notice = [0u8; 8];
            notice[2..6].copy_from_slice(&PROTOCOL_MAGIC);
            notice[6..].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
            let _ = writer.write_all(&notice).await;
            let _ = writer.flush().await;
            let _ = writer.shutdown().await;
            return Err(NetError::Proto(ProtoError::UnsupportedVersion(version)));
        }

        // 2. Noise_XX 3-message handshake (prologue binds `version` against preamble tampering)
        let mut hs = build_responder_for(local_keypair, auth, version)?;
        let mut out_buf = vec![0u8; 2048];
        let mut payload_buf = vec![0u8; 2048];

        // <- e
        let msg1 = read_handshake_msg(&mut reader, version).await?;
        hs.read_message(&msg1, &mut payload_buf)?;

        // -> e, ee, s, es
        let n2 = hs.write_message(&[], &mut out_buf)?;
        write_handshake_msg(&mut writer, &out_buf[..n2]).await?;

        // <- s, se
        let msg3 = read_handshake_msg(&mut reader, version).await?;
        hs.read_message(&msg3, &mut payload_buf)?;

        Ok((NoiseSession::from_handshake(hs)?, version))
    })
    .await
    .map_err(|_| NetError::HandshakeTimeout)??;

    Ok(TcpControlConnection::new(
        reader,
        writer,
        peer_addr,
        session,
        config.max_frame_bytes,
        protocol_version,
    ))
}

async fn write_handshake_msg(stream: &mut ControlStreamWrite, msg: &[u8]) -> Result<()> {
    let len = u16::try_from(msg.len()).map_err(|_| NetError::FrameTooLarge {
        size: msg.len(),
        max: MAX_NOISE_MESSAGE_LEN,
    })?;
    stream.write_all(&len.to_be_bytes()).await?;
    stream.write_all(msg).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_handshake_msg(
    stream: &mut ControlStreamRead,
    attempted_version: u16,
) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 2];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|err| map_eof(err, "noise handshake length"))?;
    let len = u16::from_be_bytes(len_buf) as usize;
    if len == 0 {
        let mut notice = [0u8; 6];
        stream.read_exact(&mut notice).await?;
        if notice[..4] != PROTOCOL_MAGIC {
            return Err(ProtoError::InvalidMagic.into());
        }
        let version = u16::from_be_bytes([notice[4], notice[5]]);
        if version == attempted_version {
            return Err(NetError::UnexpectedFrame("invalid protocol version notice"));
        }
        return Err(ProtoError::UnsupportedVersion(version).into());
    }
    if len > MAX_NOISE_MESSAGE_LEN {
        return Err(NetError::FrameTooLarge {
            size: len,
            max: MAX_NOISE_MESSAGE_LEN,
        });
    }
    let mut buf = vec![0u8; len];
    stream
        .read_exact(&mut buf)
        .await
        .map_err(|err| map_eof(err, "noise handshake payload"))?;
    Ok(buf)
}

fn map_eof(err: std::io::Error, stage: &'static str) -> NetError {
    if err.kind() == std::io::ErrorKind::UnexpectedEof {
        NetError::UnexpectedEof(stage)
    } else {
        NetError::Io(err)
    }
}

/// Authenticated, Noise-encrypted TCP control connection.
pub struct TcpControlConnection {
    reader: TcpControlReader,
    writer: TcpControlWriter,
    peer_addr: SocketAddr,
    session: NoiseSession,
    protocol_version: u16,
}

impl TcpControlConnection {
    fn new(
        read_half: ControlStreamRead,
        write_half: ControlStreamWrite,
        peer_addr: SocketAddr,
        session: NoiseSession,
        max_frame_bytes: usize,
        protocol_version: u16,
    ) -> Self {
        Self {
            reader: TcpControlReader {
                stream: read_half,
                session: session.clone(),
                rx_seq: 0,
                max_frame_bytes,
                protocol_version,
            },
            writer: TcpControlWriter {
                stream: write_half,
                session: session.clone(),
                tx_seq: 0,
                max_frame_bytes,
                protocol_version,
            },
            peer_addr,
            session,
            protocol_version,
        }
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer_addr
    }

    pub fn session(&self) -> &NoiseSession {
        &self.session
    }

    /// Wire protocol version negotiated and cryptographically bound into this connection.
    pub fn protocol_version(&self) -> u16 {
        self.protocol_version
    }

    pub async fn send(&mut self, frame: &ControlFrame) -> Result<()> {
        self.writer.send(frame).await
    }

    pub async fn recv(&mut self) -> Result<Option<ControlFrame>> {
        self.reader.recv().await
    }

    /// Splits the connection into concurrent reader and writer halves plus the shared `NoiseSession`.
    pub fn split(self) -> (TcpControlReader, TcpControlWriter, NoiseSession) {
        (self.reader, self.writer, self.session)
    }
}

/// Encrypted reader half of a [`TcpControlConnection`].
pub struct TcpControlReader {
    stream: ControlStreamRead,
    session: NoiseSession,
    rx_seq: u64,
    max_frame_bytes: usize,
    protocol_version: u16,
}

impl TcpControlReader {
    pub fn protocol_version(&self) -> u16 {
        self.protocol_version
    }

    /// Receives and decrypts the next known [`ControlFrame`], transparently skipping unknown
    /// future v6+ frame types and returning `Ok(None)` on clean EOF.
    pub async fn recv(&mut self) -> Result<Option<ControlFrame>> {
        let mut assembled = Vec::new();
        let mut first_chunk = true;

        loop {
            let Some(chunk_len) = self.read_chunk_len(first_chunk).await? else {
                return Ok(None);
            };
            first_chunk = false;

            if chunk_len == 0 || chunk_len > MAX_NOISE_MESSAGE_LEN {
                return Err(NetError::FrameTooLarge {
                    size: chunk_len,
                    max: MAX_NOISE_MESSAGE_LEN,
                });
            }

            let mut ciphertext = vec![0u8; chunk_len];
            self.stream
                .read_exact(&mut ciphertext)
                .await
                .map_err(|err| map_eof(err, "encrypted tcp chunk"))?;

            let plaintext = self.session.decrypt_tcp_chunk(self.rx_seq, &ciphertext)?;
            self.rx_seq += 1;

            let (&flag, payload) = plaintext
                .split_first()
                .ok_or(NetError::UnexpectedFrame("empty tcp chunk"))?;

            if assembled.len() + payload.len() > self.max_frame_bytes {
                return Err(NetError::FrameTooLarge {
                    size: assembled.len() + payload.len(),
                    max: self.max_frame_bytes,
                });
            }
            assembled.extend_from_slice(payload);

            match flag {
                CHUNK_FLAG_MORE => continue,
                CHUNK_FLAG_FINAL => {
                    let frame = ControlFrame::decode_for(self.protocol_version, &assembled)?;
                    if let ControlFrame::Unknown { frame_type } = frame {
                        tracing::debug!(
                            frame_type,
                            version = self.protocol_version,
                            "ignoring unknown control frame from newer peer"
                        );
                        assembled.clear();
                        first_chunk = true;
                        continue;
                    }
                    return Ok(Some(frame));
                }
                _ => return Err(NetError::UnexpectedFrame("unknown tcp chunk flag")),
            }
        }
    }

    async fn read_chunk_len(&mut self, allow_clean_eof: bool) -> Result<Option<usize>> {
        let mut first = [0u8; 1];
        let n = self.stream.read(&mut first).await?;
        if n == 0 {
            return if allow_clean_eof {
                Ok(None)
            } else {
                Err(NetError::UnexpectedEof("tcp chunk continuation"))
            };
        }
        let mut second = [0u8; 1];
        self.stream
            .read_exact(&mut second)
            .await
            .map_err(|err| map_eof(err, "tcp chunk length"))?;
        Ok(Some(u16::from_be_bytes([first[0], second[0]]) as usize))
    }
}

/// Encrypted writer half of a [`TcpControlConnection`].
pub struct TcpControlWriter {
    stream: ControlStreamWrite,
    session: NoiseSession,
    tx_seq: u64,
    max_frame_bytes: usize,
    protocol_version: u16,
}

impl TcpControlWriter {
    pub fn protocol_version(&self) -> u16 {
        self.protocol_version
    }

    /// Encodes, chunks, encrypts, and flushes a [`ControlFrame`] for this connection's version.
    pub async fn send(&mut self, frame: &ControlFrame) -> Result<()> {
        let encoded = frame.encode_for(self.protocol_version)?;
        if encoded.len() > self.max_frame_bytes {
            return Err(NetError::FrameTooLarge {
                size: encoded.len(),
                max: self.max_frame_bytes,
            });
        }

        let total_chunks = encoded.len().div_ceil(MAX_TCP_CHUNK_PAYLOAD).max(1);
        let mut plaintext = Vec::with_capacity(MAX_TCP_CHUNK_PAYLOAD.min(encoded.len()) + 1);
        let mut wire_buf = Vec::with_capacity(encoded.len().min(MAX_TCP_CHUNK_PAYLOAD) + 32);

        for (idx, slice) in encoded.chunks(MAX_TCP_CHUNK_PAYLOAD).enumerate() {
            let flag = if idx + 1 == total_chunks {
                CHUNK_FLAG_FINAL
            } else {
                CHUNK_FLAG_MORE
            };
            plaintext.clear();
            plaintext.push(flag);
            plaintext.extend_from_slice(slice);

            let ciphertext = self.session.encrypt_tcp_chunk(self.tx_seq, &plaintext)?;
            self.tx_seq += 1;

            let len = u16::try_from(ciphertext.len()).map_err(|_| NetError::FrameTooLarge {
                size: ciphertext.len(),
                max: MAX_NOISE_MESSAGE_LEN,
            })?;
            // Combine 2-byte length prefix and ciphertext into a single contiguous write so
            // TCP / Network.framework sends one segment with one completion callback per chunk.
            wire_buf.clear();
            wire_buf.extend_from_slice(&len.to_be_bytes());
            wire_buf.extend_from_slice(&ciphertext);
            self.stream.write_all(&wire_buf).await?;
        }
        self.stream.flush().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rimless_proto::{Edge, OsKind};

    use super::*;

    #[tokio::test]
    async fn incompatible_preamble_reports_both_versions_and_closes() {
        let listener = TcpControlListener::bind(
            "127.0.0.1:0",
            StaticKeypair::generate().unwrap(),
            PairingAuth::from_code("123456"),
            TcpControlConfig::default(),
        )
        .await
        .unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let task = tokio::spawn(async move {
            assert!(matches!(
                listener.accept().await,
                Err(NetError::Proto(ProtoError::UnsupportedVersion(1)))
            ));
        });
        client.write_all(b"RMLS\x00\x01").await.unwrap();
        let mut reply = Vec::new();
        client.read_to_end(&mut reply).await.unwrap();
        assert_eq!(&reply[..6], b"\x00\x00RMLS");
        assert_eq!(&reply[6..], &PROTOCOL_VERSION.to_be_bytes());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn dialer_recognizes_terminal_version_notice() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut preamble = [0; 6];
            conn.read_exact(&mut preamble).await.unwrap();
            let len = conn.read_u16().await.unwrap();
            conn.read_exact(&mut vec![0; len as usize]).await.unwrap();
            conn.write_all(b"\x00\x00RMLS\x00\x01").await.unwrap();
        });
        let result = connect_control(
            addr,
            &StaticKeypair::generate().unwrap(),
            &PairingAuth::from_code("123456"),
            &TcpControlConfig::default(),
        )
        .await;
        assert!(matches!(
            result,
            Err(NetError::Proto(ProtoError::UnsupportedVersion(1)))
        ));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn tcp_control_handshake_and_multi_chunk_clipboard_roundtrip() {
        let server_kp = StaticKeypair::generate().unwrap();
        let client_kp = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::from_code("739-204");

        let listener = TcpControlListener::bind(
            "127.0.0.1:0",
            server_kp,
            auth.clone(),
            TcpControlConfig::default(),
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let mut conn = listener.accept().await.unwrap();
            let frame1 = conn.recv().await.unwrap().unwrap();
            let frame2 = conn.recv().await.unwrap().unwrap();
            conn.send(&ControlFrame::Pong(99)).await.unwrap();
            let frame3 = conn.recv().await.unwrap().unwrap();
            let eof = conn.recv().await.unwrap();
            (conn.session().sas_code(), frame1, frame2, frame3, eof)
        });

        let mut client = connect_control(addr, &client_kp, &auth, &TcpControlConfig::default())
            .await
            .unwrap();

        // Large 180 KiB clipboard payload forces 3 Noise chunks (> 65500 bytes each)
        let big_clipboard = "Rimless-Clipboard-Line\n".repeat(8_000);
        assert!(big_clipboard.len() > MAX_TCP_CHUNK_PAYLOAD * 2);

        let hello = ControlFrame::Hello {
            version: PROTOCOL_VERSION,
            host_id: "mac-1".into(),
            host_name: "MacBook".into(),
            os: OsKind::MacOS,
            displays: vec![],
            pair_proof: None,
            capabilities: rimless_proto::ProtocolCapabilities::CURRENT,
        };
        let clip = ControlFrame::ClipboardText(big_clipboard.clone());
        let leave = ControlFrame::Leave {
            epoch: 1,
            source_display_id: "d1".into(),
            edge: Edge::Right,
            offset_mm: 120.5,
        };

        client.send(&hello).await.unwrap();
        client.send(&clip).await.unwrap();
        let pong = client.recv().await.unwrap().unwrap();
        assert_eq!(pong, ControlFrame::Pong(99));

        // Verify clean leave + EOF
        client.send(&leave).await.unwrap();
        let client_sas = client.session().sas_code();
        drop(client);

        let (server_sas, rx1, rx2, rx3, eof) = server_task.await.unwrap();
        assert_eq!(server_sas, client_sas);
        assert_eq!(rx1, hello);
        assert_eq!(rx2, ControlFrame::ClipboardText(big_clipboard));
        assert_eq!(rx3, leave);
        assert_eq!(eof, None);
    }

    #[tokio::test]
    async fn v5_client_interoperates_with_v6_listener() {
        let server_kp = StaticKeypair::generate().unwrap();
        let client_kp = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::from_code("112233");

        let listener = TcpControlListener::bind(
            "127.0.0.1:0",
            server_kp,
            auth.clone(),
            TcpControlConfig::default(),
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let mut conn = listener.accept().await.unwrap();
            assert_eq!(conn.protocol_version(), 5);
            let msg = conn.recv().await.unwrap().unwrap();
            conn.send(&ControlFrame::Pong(55)).await.unwrap();
            msg
        });

        let mut client =
            connect_control_with_version(addr, &client_kp, &auth, &TcpControlConfig::default(), 5)
                .await
                .unwrap();
        assert_eq!(client.protocol_version(), 5);
        client
            .send(&ControlFrame::ClipboardText("from-v5".into()))
            .await
            .unwrap();
        assert_eq!(client.recv().await.unwrap(), Some(ControlFrame::Pong(55)));
        assert_eq!(
            server_task.await.unwrap(),
            ControlFrame::ClipboardText("from-v5".into())
        );
    }

    #[tokio::test]
    async fn v6_client_retries_automatically_when_peer_advertises_v5() {
        let server_kp = StaticKeypair::generate().unwrap();
        let client_kp = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::from_code("445566");

        let raw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = raw_listener.local_addr().unwrap();

        // Simulate a real legacy v5-only server: rejects v6 with notice(5), then accepts v5.
        let server_task = tokio::spawn(async move {
            let (mut conn1, _) = raw_listener.accept().await.unwrap();
            let mut preamble = [0u8; 6];
            conn1.read_exact(&mut preamble).await.unwrap();
            assert_eq!(u16::from_be_bytes([preamble[4], preamble[5]]), 6);
            // Drain the pipelined Noise msg1 so Windows TCP sends FIN rather than RST on close.
            let len = conn1.read_u16().await.unwrap();
            conn1
                .read_exact(&mut vec![0u8; len as usize])
                .await
                .unwrap();
            conn1.write_all(b"\x00\x00RMLS\x00\x05").await.unwrap();
            let _ = conn1.shutdown().await;
            drop(conn1);

            let (conn2, peer_addr) = raw_listener.accept().await.unwrap();
            let mut v5_conn = accept_ip_control(
                conn2,
                peer_addr,
                &server_kp,
                &auth,
                &TcpControlConfig::default(),
            )
            .await
            .unwrap();
            assert_eq!(v5_conn.protocol_version(), 5);
            let msg = v5_conn.recv().await.unwrap().unwrap();
            v5_conn.send(&ControlFrame::Pong(500)).await.unwrap();
            msg
        });

        let mut client = connect_control(
            addr,
            &client_kp,
            &PairingAuth::from_code("445566"),
            &TcpControlConfig::default(),
        )
        .await
        .unwrap();
        assert_eq!(client.protocol_version(), 5);
        client.send(&ControlFrame::Ping(500)).await.unwrap();
        assert_eq!(client.recv().await.unwrap(), Some(ControlFrame::Pong(500)));
        assert_eq!(server_task.await.unwrap(), ControlFrame::Ping(500));
    }

    #[tokio::test]
    async fn v6_reader_skips_unknown_future_control_frames_transparently() {
        let server_kp = StaticKeypair::generate().unwrap();
        let client_kp = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::from_code("778899");

        let listener = TcpControlListener::bind(
            "127.0.0.1:0",
            server_kp,
            auth.clone(),
            TcpControlConfig::default(),
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let mut conn = listener.accept().await.unwrap();
            // Inject a raw encrypted v6 frame with an unknown future frame_type (0x9001),
            // followed by a normal Pong(42).
            let mut unknown_encoded = Vec::new();
            unknown_encoded.extend_from_slice(&PROTOCOL_MAGIC);
            unknown_encoded.extend_from_slice(&6u16.to_be_bytes());
            unknown_encoded.extend_from_slice(&0x9001u16.to_be_bytes());
            unknown_encoded.push(0xA0); // empty CBOR map {}

            let mut pt = Vec::with_capacity(unknown_encoded.len() + 1);
            pt.push(CHUNK_FLAG_FINAL);
            pt.extend_from_slice(&unknown_encoded);
            let ct = conn.writer.session.encrypt_tcp_chunk(0, &pt).unwrap();
            conn.writer.tx_seq = 1;
            let len = u16::try_from(ct.len()).unwrap();
            conn.writer
                .stream
                .write_all(&len.to_be_bytes())
                .await
                .unwrap();
            conn.writer.stream.write_all(&ct).await.unwrap();
            conn.writer.stream.flush().await.unwrap();

            conn.send(&ControlFrame::Pong(42)).await.unwrap();
        });

        let mut client = connect_control(addr, &client_kp, &auth, &TcpControlConfig::default())
            .await
            .unwrap();
        assert_eq!(client.recv().await.unwrap(), Some(ControlFrame::Pong(42)));
        server_task.await.unwrap();
    }
}
