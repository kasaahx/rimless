use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rimless_proto::{InputDatagram, InputEvent, ReplayWindow};
use tokio::net::{ToSocketAddrs, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{sleep_until, Instant};

#[cfg(all(target_os = "macos", feature = "awdl"))]
use crate::awdl::AwdlUdpConnection;
use crate::coalesce::{CoalesceConfig, CoalesceStats, InputCoalescer};
use crate::crypto::{NoiseSession, AEAD_TAG_LEN};
use crate::error::{NetError, Result};

/// Fixed clear-text UDP header: 4-byte `session_id` + 8-byte `seq`.
pub const UDP_HEADER_LEN: usize = 12;
const UDP_RECV_BUF_SIZE: usize = 4096;

/// Reason an incoming UDP datagram was discarded before reaching the input pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UdpDropReason {
    TooShort,
    SessionMismatch,
    ReplayedOrStale,
    AuthFailed,
    DecodeFailed,
    SequenceMismatch,
}

/// Receive-side diagnostic counters for the encrypted UDP input channel.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UdpRecvStats {
    pub datagrams_received: u64,
    pub events_received: u64,
    pub bytes_received: u64,
    pub too_short: u64,
    pub session_mismatches: u64,
    pub replay_drops: u64,
    pub auth_failures: u64,
    pub decode_failures: u64,
}

/// Send-side diagnostic counters for the encrypted UDP input channel.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UdpSendStats {
    pub datagrams_sent: u64,
    pub events_sent: u64,
    pub bytes_sent: u64,
}

#[derive(Clone)]
enum UdpBackend {
    Ip(Arc<UdpSocket>),
    #[cfg(all(target_os = "macos", feature = "awdl"))]
    Awdl(Arc<AwdlUdpConnection>),
}

/// Bound UDP socket paired with a [`NoiseSession`] for encrypted low-latency input transport.
pub struct UdpInputChannel {
    socket: Arc<UdpSocket>,
    session: NoiseSession,
}

impl UdpInputChannel {
    pub async fn bind<A: ToSocketAddrs>(bind_addr: A, session: NoiseSession) -> Result<Self> {
        let socket = UdpSocket::bind(bind_addr).await?;
        Ok(Self {
            socket: Arc::new(socket),
            session,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    /// Splits into concurrent sender (targeting `remote_addr`) and anti-replay receiver halves.
    pub fn split(self, remote_addr: SocketAddr) -> (UdpInputSender, UdpInputReceiver) {
        let backend = UdpBackend::Ip(self.socket);
        build_udp_pair(backend, remote_addr, self.session)
    }
}

/// Splits an established macOS AWDL P2P UDP connection into encrypted sender and receiver halves.
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub(crate) fn split_awdl_udp(
    conn: AwdlUdpConnection,
    session: NoiseSession,
) -> (UdpInputSender, UdpInputReceiver) {
    let remote_addr = conn.remote_addr();
    let backend = UdpBackend::Awdl(Arc::new(conn));
    build_udp_pair(backend, remote_addr, session)
}

fn build_udp_pair(
    backend: UdpBackend,
    remote_addr: SocketAddr,
    session: NoiseSession,
) -> (UdpInputSender, UdpInputReceiver) {
    let sender = UdpInputSender {
        backend: backend.clone(),
        remote_addr,
        session: session.clone(),
        next_seq: Arc::new(AtomicU64::new(1)),
        datagrams_sent: Arc::new(AtomicU64::new(0)),
        events_sent: Arc::new(AtomicU64::new(0)),
        bytes_sent: Arc::new(AtomicU64::new(0)),
    };
    let receiver = UdpInputReceiver {
        backend,
        session,
        replay_window: ReplayWindow::new(),
        stats: UdpRecvStats::default(),
        recv_buf: vec![0u8; UDP_RECV_BUF_SIZE],
        plain_buf: Vec::with_capacity(1500),
    };
    (sender, receiver)
}

/// Encrypted UDP sender for coalesced [`InputDatagram`] batches.
#[derive(Clone)]
pub struct UdpInputSender {
    backend: UdpBackend,
    remote_addr: SocketAddr,
    session: NoiseSession,
    next_seq: Arc<AtomicU64>,
    datagrams_sent: Arc<AtomicU64>,
    events_sent: Arc<AtomicU64>,
    bytes_sent: Arc<AtomicU64>,
}

impl UdpInputSender {
    pub fn remote_addr(&self) -> SocketAddr {
        self.remote_addr
    }

    pub fn stats(&self) -> UdpSendStats {
        UdpSendStats {
            datagrams_sent: self.datagrams_sent.load(Ordering::Relaxed),
            events_sent: self.events_sent.load(Ordering::Relaxed),
            bytes_sent: self.bytes_sent.load(Ordering::Relaxed),
        }
    }

    /// Encodes and encrypts one [`InputDatagram`] into wire bytes (useful for tests & metrics).
    pub fn encode_packet(&self, events: Vec<InputEvent>) -> Result<(u64, Vec<u8>)> {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let datagram = InputDatagram { seq, events };
        let plaintext = datagram.encode()?;

        let mut packet = Vec::with_capacity(UDP_HEADER_LEN + plaintext.len() + AEAD_TAG_LEN);
        packet.extend_from_slice(&self.session.session_id().to_be_bytes());
        packet.extend_from_slice(&seq.to_be_bytes());
        self.session
            .encrypt_udp_payload(seq, &plaintext, &mut packet)?;
        Ok((seq, packet))
    }

    /// Sends one encrypted [`InputDatagram`] batch over UDP, returning its sequence number.
    pub async fn send_events(&self, events: Vec<InputEvent>) -> Result<u64> {
        let event_count = events.len() as u64;
        let (seq, packet) = self.encode_packet(events)?;
        let sent = match &self.backend {
            UdpBackend::Ip(socket) => socket.send_to(&packet, self.remote_addr).await?,
            #[cfg(all(target_os = "macos", feature = "awdl"))]
            UdpBackend::Awdl(conn) => conn.send_datagram(&packet).await?,
        };
        if event_count > 0 {
            self.datagrams_sent.fetch_add(1, Ordering::Relaxed);
            self.events_sent.fetch_add(event_count, Ordering::Relaxed);
            self.bytes_sent.fetch_add(sent as u64, Ordering::Relaxed);
        }
        Ok(seq)
    }
}

/// Encrypted UDP receiver with AEAD authentication and 64-slot sliding-window anti-replay.
pub struct UdpInputReceiver {
    backend: UdpBackend,
    session: NoiseSession,
    replay_window: ReplayWindow,
    stats: UdpRecvStats,
    recv_buf: Vec<u8>,
    plain_buf: Vec<u8>,
}

impl UdpInputReceiver {
    pub fn stats(&self) -> UdpRecvStats {
        self.stats
    }

    /// Receives the next authenticated, non-replayed, non-empty [`InputDatagram`].
    ///
    /// Stray, tampered, or replayed packets are counted in [`Self::stats`] and ignored so
    /// spoofed LAN traffic cannot abort the receive loop. Authenticated empty-event punch/ACK
    /// datagrams used during P2P setup are consumed silently.
    pub async fn recv_datagram(&mut self) -> Result<(InputDatagram, SocketAddr)> {
        loop {
            let (dgram, from) = self.recv_any_datagram().await?;
            if dgram.events.is_empty() {
                continue;
            }
            return Ok((dgram, from));
        }
    }

    /// Receives the next authenticated [`InputDatagram`], including empty-event P2P punch/ACK packets.
    pub(crate) async fn recv_any_datagram(&mut self) -> Result<(InputDatagram, SocketAddr)> {
        self.recv_any_datagram_inner().await
    }

    async fn recv_any_datagram_inner(&mut self) -> Result<(InputDatagram, SocketAddr)> {
        loop {
            let (packet, from) = match &self.backend {
                UdpBackend::Ip(socket) => {
                    let (len, from) = socket.recv_from(&mut self.recv_buf).await?;
                    (self.recv_buf[..len].to_vec(), from)
                }
                #[cfg(all(target_os = "macos", feature = "awdl"))]
                UdpBackend::Awdl(conn) => conn.recv_datagram().await?,
            };
            match self.decode_packet(&packet) {
                Ok(datagram) => return Ok((datagram, from)),
                Err(reason) => {
                    tracing::debug!(?reason, %from, len = packet.len(), "dropped invalid UDP input datagram");
                }
            }
        }
    }

    /// Authenticates, checks anti-replay, and decodes a raw UDP datagram.
    ///
    /// Crucially checks [`ReplayWindow::would_accept`] *before* AEAD verification and commits
    /// [`ReplayWindow::check_and_accept`] only *after* Poly1305 verification succeeds, so
    /// unauthenticated spoofed sequence numbers can never advance the replay window.
    pub fn decode_packet(
        &mut self,
        raw: &[u8],
    ) -> std::result::Result<InputDatagram, UdpDropReason> {
        if raw.len() < UDP_HEADER_LEN + AEAD_TAG_LEN {
            self.stats.too_short += 1;
            return Err(UdpDropReason::TooShort);
        }

        let session_id = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]);
        if session_id != self.session.session_id() {
            self.stats.session_mismatches += 1;
            return Err(UdpDropReason::SessionMismatch);
        }

        let seq = u64::from_be_bytes([
            raw[4], raw[5], raw[6], raw[7], raw[8], raw[9], raw[10], raw[11],
        ]);
        if !self.replay_window.would_accept(seq) {
            self.stats.replay_drops += 1;
            return Err(UdpDropReason::ReplayedOrStale);
        }

        let ciphertext = &raw[UDP_HEADER_LEN..];
        if self
            .session
            .decrypt_udp_payload(seq, ciphertext, &mut self.plain_buf)
            .is_err()
        {
            self.stats.auth_failures += 1;
            return Err(UdpDropReason::AuthFailed);
        }

        // AEAD authenticated — now safe to commit into sliding replay window.
        if !self.replay_window.check_and_accept(seq) {
            self.stats.replay_drops += 1;
            return Err(UdpDropReason::ReplayedOrStale);
        }

        let datagram = InputDatagram::decode(&self.plain_buf).map_err(|_| {
            self.stats.decode_failures += 1;
            UdpDropReason::DecodeFailed
        })?;
        if datagram.seq != seq {
            self.stats.decode_failures += 1;
            return Err(UdpDropReason::SequenceMismatch);
        }

        if !datagram.events.is_empty() {
            self.stats.datagrams_received += 1;
            self.stats.events_received += datagram.events.len() as u64;
            self.stats.bytes_received += raw.len() as u64;
        }
        Ok(datagram)
    }
}

/// Spawns an async coalescing UDP sender task that reads raw [`InputEvent`]s from `rx`,
/// coalesces them according to `config`, and transmits encrypted datagrams via `sender`.
///
/// When `rx` closes, all remaining buffered events are flushed before the task returns.
pub fn spawn_coalesced_sender(
    sender: UdpInputSender,
    mut rx: mpsc::Receiver<InputEvent>,
    config: CoalesceConfig,
) -> JoinHandle<Result<CoalesceStats>> {
    tokio::spawn(async move {
        let mut coalescer = InputCoalescer::new(config);
        let mut ready_batches = Vec::with_capacity(4);
        let mut deadline: Option<Instant> = None;

        loop {
            if let Some(flush_at) = deadline {
                tokio::select! {
                    biased;
                    _ = sleep_until(flush_at) => {
                        if let Some(batch) = coalescer.flush() {
                            if let Err(err) = sender.send_events(batch).await {
                                tracing::warn!(%err, "transient UDP input flush error; continuing");
                            }
                        }
                        deadline = None;
                    }
                    maybe_ev = rx.recv() => {
                        match maybe_ev {
                            Some(ev) => {
                                coalescer.push(ev, &mut ready_batches);
                                for batch in ready_batches.drain(..) {
                                    if let Err(err) = sender.send_events(batch).await {
                                        tracing::warn!(%err, "transient UDP input send error; continuing");
                                    }
                                }
                                if coalescer.is_empty() {
                                    deadline = None;
                                } else if Instant::now() >= flush_at {
                                    if let Some(batch) = coalescer.flush() {
                                        if let Err(err) = sender.send_events(batch).await {
                                            tracing::warn!(%err, "transient UDP input flush error; continuing");
                                        }
                                    }
                                    deadline = None;
                                }
                            }
                            None => break,
                        }
                    }
                }
            } else {
                match rx.recv().await {
                    Some(ev) => {
                        coalescer.push(ev, &mut ready_batches);
                        for batch in ready_batches.drain(..) {
                            if let Err(err) = sender.send_events(batch).await {
                                tracing::warn!(%err, "transient UDP input send error; continuing");
                            }
                        }
                        if !coalescer.is_empty() {
                            if config.window.is_zero() {
                                if let Some(batch) = coalescer.flush() {
                                    if let Err(err) = sender.send_events(batch).await {
                                        tracing::warn!(%err, "transient UDP immediate flush error; continuing");
                                    }
                                }
                            } else {
                                deadline = Some(Instant::now() + config.window);
                            }
                        }
                    }
                    None => break,
                }
            }
        }

        if let Some(batch) = coalescer.flush() {
            let _ = sender.send_events(batch).await;
        }
        Ok(coalescer.stats())
    })
}

/// Validates that a remote UDP port is usable.
pub fn validate_udp_port(port: u16) -> Result<u16> {
    if port == 0 {
        Err(NetError::InvalidDatagram("peer reported UDP port 0"))
    } else {
        Ok(port)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rimless_proto::{KeyCode, KeyState, PhysicalKey};

    use super::*;
    use crate::crypto::{build_initiator, build_responder, PairingAuth, StaticKeypair};

    fn make_paired_sessions() -> (NoiseSession, NoiseSession) {
        let ikp = StaticKeypair::generate().unwrap();
        let rkp = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::from_code("909090");
        let mut init = build_initiator(&ikp, &auth).unwrap();
        let mut resp = build_responder(&rkp, &auth).unwrap();
        let mut buf = vec![0u8; 1024];
        let mut out = vec![0u8; 1024];
        let n1 = init.write_message(&[], &mut buf).unwrap();
        resp.read_message(&buf[..n1], &mut out).unwrap();
        let n2 = resp.write_message(&[], &mut buf).unwrap();
        init.read_message(&buf[..n2], &mut out).unwrap();
        let n3 = init.write_message(&[], &mut buf).unwrap();
        resp.read_message(&buf[..n3], &mut out).unwrap();
        (
            NoiseSession::from_handshake(init).unwrap(),
            NoiseSession::from_handshake(resp).unwrap(),
        )
    }

    #[tokio::test]
    async fn udp_channel_anti_replay_and_spoofed_seq_protection() {
        let (init_sess, resp_sess) = make_paired_sessions();
        let ch_a = UdpInputChannel::bind("127.0.0.1:0", init_sess)
            .await
            .unwrap();
        let ch_b = UdpInputChannel::bind("127.0.0.1:0", resp_sess)
            .await
            .unwrap();
        let addr_a = ch_a.local_addr().unwrap();
        let addr_b = ch_b.local_addr().unwrap();

        let (sender_a, _rx_a) = ch_a.split(addr_b);
        let (_tx_b, mut receiver_b) = ch_b.split(addr_a);

        let (seq1, pkt1) = sender_a
            .encode_packet(vec![InputEvent::MouseMoveRel { dx: 1.0, dy: 2.0 }])
            .unwrap();
        let (seq2, pkt2) = sender_a
            .encode_packet(vec![InputEvent::MouseMoveRel { dx: 3.0, dy: 4.0 }])
            .unwrap();
        assert_eq!((seq1, seq2), (1, 2));

        // Craft spoofed packet with huge seq = 999_999 and invalid ciphertext.
        let mut spoofed = pkt2.clone();
        spoofed[4..12].copy_from_slice(&999_999u64.to_be_bytes());
        assert_eq!(
            receiver_b.decode_packet(&spoofed),
            Err(UdpDropReason::AuthFailed)
        );

        // Out-of-order legitimate packets 2 then 1 MUST STILL be accepted!
        let d2 = receiver_b.decode_packet(&pkt2).unwrap();
        assert_eq!(d2.seq, 2);
        let d1 = receiver_b.decode_packet(&pkt1).unwrap();
        assert_eq!(d1.seq, 1);

        // Replay of packet 1 is rejected.
        assert_eq!(
            receiver_b.decode_packet(&pkt1),
            Err(UdpDropReason::ReplayedOrStale)
        );
        assert_eq!(receiver_b.stats().auth_failures, 1);
        assert_eq!(receiver_b.stats().replay_drops, 1);
    }

    #[tokio::test]
    async fn coalesced_udp_sender_batches_high_rate_moves_end_to_end() {
        let (init_sess, resp_sess) = make_paired_sessions();
        let ch_a = UdpInputChannel::bind("127.0.0.1:0", init_sess)
            .await
            .unwrap();
        let ch_b = UdpInputChannel::bind("127.0.0.1:0", resp_sess)
            .await
            .unwrap();
        let addr_a = ch_a.local_addr().unwrap();
        let addr_b = ch_b.local_addr().unwrap();

        let (sender_a, _) = ch_a.split(addr_b);
        let (_, mut receiver_b) = ch_b.split(addr_a);

        let (tx, rx) = mpsc::channel(256);
        let handle = spawn_coalesced_sender(
            sender_a,
            rx,
            CoalesceConfig {
                window: Duration::from_millis(5),
                flush_on_discrete: true,
                ..Default::default()
            },
        );

        // Push 10 relative moves followed by a discrete key press -> should coalesce into 1 datagram!
        for _ in 0..10 {
            tx.send(InputEvent::MouseMoveRel { dx: 1.5, dy: -0.5 })
                .await
                .unwrap();
        }
        tx.send(InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::KeyK),
            state: KeyState::Pressed,
        })
        .await
        .unwrap();
        drop(tx);

        let stats = handle.await.unwrap().unwrap();
        assert_eq!(stats.events_in, 11);
        assert!(stats.datagrams_out <= 2);

        let mut total_dx = 0.0f32;
        let mut saw_key = false;
        while !saw_key {
            let (dgram, _) =
                tokio::time::timeout(Duration::from_secs(2), receiver_b.recv_datagram())
                    .await
                    .unwrap()
                    .unwrap();
            for ev in dgram.events {
                match ev {
                    InputEvent::MouseMoveRel { dx, .. } => total_dx += dx,
                    InputEvent::Key {
                        key: PhysicalKey::Code(KeyCode::KeyK),
                        state: KeyState::Pressed,
                    } => saw_key = true,
                    _ => {}
                }
            }
        }
        assert!((total_dx - 15.0).abs() < 1e-4);
    }

    #[tokio::test]
    async fn coalesced_udp_sender_flushes_on_deadline_under_continuous_high_rate_stream() {
        let (init_sess, resp_sess) = make_paired_sessions();
        let ch_a = UdpInputChannel::bind("127.0.0.1:0", init_sess)
            .await
            .unwrap();
        let ch_b = UdpInputChannel::bind("127.0.0.1:0", resp_sess)
            .await
            .unwrap();
        let addr_a = ch_a.local_addr().unwrap();
        let addr_b = ch_b.local_addr().unwrap();

        let (sender_a, _) = ch_a.split(addr_b);
        let (_, mut receiver_b) = ch_b.split(addr_a);

        let (tx, rx) = mpsc::channel(4096);
        let handle = spawn_coalesced_sender(
            sender_a,
            rx,
            CoalesceConfig {
                window: Duration::from_millis(2),
                flush_on_discrete: true,
                ..Default::default()
            },
        );

        // Keep `rx` continuously saturated for ~100ms without sending any discrete key/button:
        // deadline-first select must flush multiple datagrams BEFORE `tx` drops instead of
        // starving `sleep_until` until the stream stops.
        let producer = tokio::spawn(async move {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(100) {
                for _ in 0..8 {
                    let _ = tx.try_send(InputEvent::MouseMoveRel { dx: 1.0, dy: 0.0 });
                }
                tokio::task::yield_now().await;
            }
        });

        let mut received_datagrams = 0usize;
        let collect_deadline = Instant::now() + Duration::from_millis(85);
        while Instant::now() < collect_deadline && received_datagrams < 3 {
            if let Ok(Ok(_)) =
                tokio::time::timeout(Duration::from_millis(40), receiver_b.recv_datagram()).await
            {
                received_datagrams += 1;
            }
        }
        assert!(
            received_datagrams >= 3,
            "coalescer starved flush deadline under continuous stream (only {received_datagrams} datagrams)"
        );

        producer.await.unwrap();
        let _ = handle.await.unwrap().unwrap();
    }
}
