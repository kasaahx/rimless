use std::sync::Arc;

use rimless_proto::{PROTOCOL_MAGIC, PROTOCOL_VERSION};
use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState, StatelessTransportState};

use crate::error::{NetError, Result};

/// Unauthenticated Noise XX pattern (static keys exchanged and verified via SAS / pinning).
pub const NOISE_PATTERN_XX: &str = "Noise_XX_25519_ChaChaPoly_SHA256";
/// PSK-authenticated Noise XX pattern used with a 6-digit pairing code or 32-byte PSK.
pub const NOISE_PATTERN_XX_PSK3: &str = "Noise_XXpsk3_25519_ChaChaPoly_SHA256";

/// Maximum Noise transport message length defined by the Noise specification.
pub const MAX_NOISE_MESSAGE_LEN: usize = 65_535;
/// ChaCha20-Poly1305 authentication tag length in bytes.
pub const AEAD_TAG_LEN: usize = 16;
/// Maximum plaintext bytes carried in a single Noise message.
pub const MAX_NOISE_PLAINTEXT_LEN: usize = MAX_NOISE_MESSAGE_LEN - AEAD_TAG_LEN;

/// Bit 62 separates UDP datagram nonces from TCP control stream nonces under the same
/// Noise split keys, guaranteeing `(key, nonce)` pairs are never reused across transports.
pub const DOMAIN_UDP_BIT: u64 = 1u64 << 62;
/// Maximum sequence number permitted within either the TCP or UDP nonce domain.
pub const MAX_DOMAIN_SEQ: u64 = DOMAIN_UDP_BIT - 1;

const PSK_STRETCH_ROUNDS: usize = 10_000;

/// X25519 static identity keypair for Noise_XX handshakes.
#[derive(Clone)]
pub struct StaticKeypair {
    private: [u8; 32],
    public: [u8; 32],
}

impl std::fmt::Debug for StaticKeypair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaticKeypair")
            .field("public_fingerprint", &self.fingerprint_hex())
            .finish_non_exhaustive()
    }
}

impl StaticKeypair {
    /// Generates a fresh random X25519 static keypair.
    pub fn generate() -> Result<Self> {
        let params: snow::params::NoiseParams = NOISE_PATTERN_XX.parse()?;
        let kp = Builder::new(params).generate_keypair()?;
        let private: [u8; 32] = kp.private.try_into().map_err(|_| snow::Error::Input)?;
        let public: [u8; 32] = kp.public.try_into().map_err(|_| snow::Error::Input)?;
        Ok(Self { private, public })
    }

    /// Reconstructs a keypair from persisted raw 32-byte private and public keys.
    pub fn from_raw(private: [u8; 32], public: [u8; 32]) -> Self {
        Self { private, public }
    }

    pub fn private_key(&self) -> &[u8; 32] {
        &self.private
    }

    pub fn public_key(&self) -> &[u8; 32] {
        &self.public
    }

    /// Short hex fingerprint of the public key for display/logging.
    pub fn fingerprint_hex(&self) -> String {
        let digest = Sha256::digest(self.public);
        digest[0..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    }
}

/// Authentication mode for the `Noise_XX` handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingAuth {
    /// User-entered pairing code (typically 6 digits, whitespace and `-` ignored) mixed into Noise_XXpsk3.
    PairingCode(String),
    /// Direct 32-byte pre-shared key.
    RawPsk([u8; 32]),
    /// Pure `Noise_XX_25519_ChaChaPoly_SHA256` without a PSK (verify via SAS / static key pinning).
    Unauthenticated,
    /// Decoupled mesh mode: runs pure `Noise_XX` (trusted peers authenticate solely via their
    /// pinned X25519 static key) while attaching an encrypted `pair_proof` bound to the handshake
    /// hash inside `Hello` for one-time pairing of new devices.
    MeshPairCode(String),
}

impl PairingAuth {
    pub fn from_code(code: impl Into<String>) -> Self {
        Self::PairingCode(code.into())
    }

    pub fn mesh_code(code: impl Into<String>) -> Self {
        Self::MeshPairCode(code.into())
    }

    pub fn mesh_pair_code(&self) -> Option<&str> {
        match self {
            Self::MeshPairCode(code) => Some(code.as_str()),
            _ => None,
        }
    }

    fn resolve_psk(&self) -> Result<Option<[u8; 32]>> {
        match self {
            Self::PairingCode(code) => Ok(Some(derive_pairing_psk(code)?)),
            Self::RawPsk(psk) => Ok(Some(*psk)),
            Self::Unauthenticated | Self::MeshPairCode(_) => Ok(None),
        }
    }
}

/// Computes an unreplayable pairing-code proof bound to a specific Noise_XX `handshake_hash`.
pub fn compute_pair_proof(handshake_hash: &[u8; 32], code: &str) -> Result<[u8; 32]> {
    let psk = derive_pairing_psk(code)?;
    let mut h = Sha256::new();
    h.update(b"rimless:pair-proof:v1:");
    h.update(handshake_hash);
    h.update(psk);
    Ok(h.finalize().into())
}

/// Constant-time check verifying that `proof` matches `code` for the given `handshake_hash`.
pub fn verify_pair_proof(handshake_hash: &[u8; 32], code: &str, proof: &[u8; 32]) -> bool {
    let Ok(expected) = compute_pair_proof(handshake_hash, code) else {
        return false;
    };
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(proof.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Normalizes a user pairing code (trimming whitespace and hyphens) and stretches it
/// into a domain-separated 32-byte Noise PSK.
pub fn derive_pairing_psk(code: &str) -> Result<[u8; 32]> {
    let normalized: String = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if normalized.is_empty() {
        return Err(NetError::EmptyPairingCode);
    }

    let mut hasher = Sha256::new();
    hasher.update(b"rimless:noise-xx-psk:v1:");
    hasher.update(normalized.as_bytes());
    let mut state: [u8; 32] = hasher.finalize().into();

    for round in 0..PSK_STRETCH_ROUNDS {
        let mut h = Sha256::new();
        h.update(state);
        h.update((round as u32).to_be_bytes());
        state = h.finalize().into();
    }
    Ok(state)
}

/// Protocol prologue bound into every Noise handshake transcript.
pub fn handshake_prologue() -> [u8; 6] {
    let mut prologue = [0u8; 6];
    prologue[0..4].copy_from_slice(&PROTOCOL_MAGIC);
    prologue[4..6].copy_from_slice(&PROTOCOL_VERSION.to_be_bytes());
    prologue
}

/// Builds a Noise_XX / Noise_XXpsk3 initiator handshake state.
pub fn build_initiator(
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
) -> Result<HandshakeState> {
    let prologue = handshake_prologue();
    match auth.resolve_psk()? {
        Some(psk) => {
            let params: snow::params::NoiseParams = NOISE_PATTERN_XX_PSK3.parse()?;
            Ok(Builder::new(params)
                .local_private_key(local_keypair.private_key())
                .prologue(&prologue)
                .psk(3, &psk)
                .build_initiator()?)
        }
        None => {
            let params: snow::params::NoiseParams = NOISE_PATTERN_XX.parse()?;
            Ok(Builder::new(params)
                .local_private_key(local_keypair.private_key())
                .prologue(&prologue)
                .build_initiator()?)
        }
    }
}

/// Builds a Noise_XX / Noise_XXpsk3 responder handshake state.
pub fn build_responder(
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
) -> Result<HandshakeState> {
    let prologue = handshake_prologue();
    match auth.resolve_psk()? {
        Some(psk) => {
            let params: snow::params::NoiseParams = NOISE_PATTERN_XX_PSK3.parse()?;
            Ok(Builder::new(params)
                .local_private_key(local_keypair.private_key())
                .prologue(&prologue)
                .psk(3, &psk)
                .build_responder()?)
        }
        None => {
            let params: snow::params::NoiseParams = NOISE_PATTERN_XX.parse()?;
            Ok(Builder::new(params)
                .local_private_key(local_keypair.private_key())
                .prologue(&prologue)
                .build_responder()?)
        }
    }
}

/// Established Noise transport session shared safely across concurrent TCP and UDP halves.
#[derive(Clone)]
pub struct NoiseSession {
    transport: Arc<StatelessTransportState>,
    remote_static_key: [u8; 32],
    handshake_hash: [u8; 32],
    session_id: u32,
}

impl std::fmt::Debug for NoiseSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoiseSession")
            .field("session_id", &format_args!("0x{:08x}", self.session_id))
            .field("sas_code", &self.sas_code())
            .finish_non_exhaustive()
    }
}

impl NoiseSession {
    /// Finalizes a completed `HandshakeState` into a stateless transport session.
    pub fn from_handshake(handshake: HandshakeState) -> Result<Self> {
        let remote_static_slice = handshake.get_remote_static().ok_or(snow::Error::State(
            snow::error::StateProblem::MissingKeyMaterial,
        ))?;
        let remote_static_key: [u8; 32] = remote_static_slice
            .try_into()
            .map_err(|_| snow::Error::Input)?;

        let handshake_hash: [u8; 32] = handshake
            .get_handshake_hash()
            .try_into()
            .map_err(|_| snow::Error::Input)?;

        let mut sid_hasher = Sha256::new();
        sid_hasher.update(b"rimless:udp-session-id:v1:");
        sid_hasher.update(handshake_hash);
        let sid_digest = sid_hasher.finalize();
        let session_id =
            u32::from_be_bytes([sid_digest[0], sid_digest[1], sid_digest[2], sid_digest[3]]);

        let transport = handshake.into_stateless_transport_mode()?;
        Ok(Self {
            transport: Arc::new(transport),
            remote_static_key,
            handshake_hash,
            session_id,
        })
    }

    pub fn remote_static_key(&self) -> &[u8; 32] {
        &self.remote_static_key
    }

    pub fn handshake_hash(&self) -> &[u8; 32] {
        &self.handshake_hash
    }

    /// Deterministic 32-bit session identifier derived from the Noise handshake hash.
    pub fn session_id(&self) -> u32 {
        self.session_id
    }

    /// 6-digit Short Authentication String (SAS) derived from the handshake transcript.
    pub fn sas_code(&self) -> String {
        let mut h = Sha256::new();
        h.update(b"rimless:sas:v1:");
        h.update(self.handshake_hash);
        let digest = h.finalize();
        let raw = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
        format!("{:06}", raw % 1_000_000)
    }

    /// Encrypts a single TCP control chunk with a strictly monotonic TCP nonce (`< DOMAIN_UDP_BIT`).
    pub fn encrypt_tcp_chunk(&self, seq: u64, plaintext: &[u8]) -> Result<Vec<u8>> {
        if seq > MAX_DOMAIN_SEQ {
            return Err(NetError::NonceExhausted);
        }
        if plaintext.len() > MAX_NOISE_PLAINTEXT_LEN {
            return Err(NetError::FrameTooLarge {
                size: plaintext.len(),
                max: MAX_NOISE_PLAINTEXT_LEN,
            });
        }
        let mut out = vec![0u8; plaintext.len() + AEAD_TAG_LEN];
        let written = self.transport.write_message(seq, plaintext, &mut out)?;
        out.truncate(written);
        Ok(out)
    }

    /// Decrypts a single TCP control chunk with the expected TCP sequence nonce.
    pub fn decrypt_tcp_chunk(&self, seq: u64, ciphertext: &[u8]) -> Result<Vec<u8>> {
        if seq > MAX_DOMAIN_SEQ {
            return Err(NetError::NonceExhausted);
        }
        if ciphertext.len() < AEAD_TAG_LEN || ciphertext.len() > MAX_NOISE_MESSAGE_LEN {
            return Err(NetError::FrameTooLarge {
                size: ciphertext.len(),
                max: MAX_NOISE_MESSAGE_LEN,
            });
        }
        let mut out = vec![0u8; ciphertext.len() - AEAD_TAG_LEN];
        let written = self.transport.read_message(seq, ciphertext, &mut out)?;
        out.truncate(written);
        Ok(out)
    }

    /// Encrypts a UDP input datagram payload using the UDP nonce domain (`DOMAIN_UDP_BIT | seq`),
    /// appending the ciphertext directly into `out`.
    pub fn encrypt_udp_payload(
        &self,
        seq: u64,
        plaintext: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<usize> {
        if seq > MAX_DOMAIN_SEQ {
            return Err(NetError::NonceExhausted);
        }
        if plaintext.len() > MAX_NOISE_PLAINTEXT_LEN {
            return Err(NetError::FrameTooLarge {
                size: plaintext.len(),
                max: MAX_NOISE_PLAINTEXT_LEN,
            });
        }
        let start = out.len();
        out.resize(start + plaintext.len() + AEAD_TAG_LEN, 0);
        let nonce = DOMAIN_UDP_BIT | seq;
        let written = self
            .transport
            .write_message(nonce, plaintext, &mut out[start..])?;
        out.truncate(start + written);
        Ok(written)
    }

    /// Decrypts and authenticates a UDP input datagram payload using `DOMAIN_UDP_BIT | seq`.
    pub fn decrypt_udp_payload(
        &self,
        seq: u64,
        ciphertext: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<usize> {
        if seq > MAX_DOMAIN_SEQ {
            return Err(NetError::NonceExhausted);
        }
        if ciphertext.len() < AEAD_TAG_LEN || ciphertext.len() > MAX_NOISE_MESSAGE_LEN {
            return Err(NetError::InvalidDatagram("ciphertext length out of range"));
        }
        out.clear();
        out.resize(ciphertext.len() - AEAD_TAG_LEN, 0);
        let nonce = DOMAIN_UDP_BIT | seq;
        let written = self.transport.read_message(nonce, ciphertext, out)?;
        out.truncate(written);
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_in_memory_handshake(
        init_auth: &PairingAuth,
        resp_auth: &PairingAuth,
    ) -> Result<(NoiseSession, NoiseSession, StaticKeypair, StaticKeypair)> {
        let init_kp = StaticKeypair::generate()?;
        let resp_kp = StaticKeypair::generate()?;
        let mut init = build_initiator(&init_kp, init_auth)?;
        let mut resp = build_responder(&resp_kp, resp_auth)?;

        let mut buf = vec![0u8; 2048];
        let mut payload = vec![0u8; 2048];

        // -> e
        let n1 = init.write_message(&[], &mut buf)?;
        resp.read_message(&buf[..n1], &mut payload)?;

        // <- e, ee, s, es
        let n2 = resp.write_message(&[], &mut buf)?;
        init.read_message(&buf[..n2], &mut payload)?;

        // -> s, se (, psk)
        let n3 = init.write_message(&[], &mut buf)?;
        resp.read_message(&buf[..n3], &mut payload)?;

        let s_init = NoiseSession::from_handshake(init)?;
        let s_resp = NoiseSession::from_handshake(resp)?;
        Ok((s_init, s_resp, init_kp, resp_kp))
    }

    #[test]
    fn noise_xx_psk3_handshake_succeeds_and_separates_tcp_udp_domains() {
        let (init_sess, resp_sess, init_kp, resp_kp) = run_in_memory_handshake(
            &PairingAuth::from_code("482-910"),
            &PairingAuth::from_code("482910"),
        )
        .unwrap();

        assert_eq!(init_sess.remote_static_key(), resp_kp.public_key());
        assert_eq!(resp_sess.remote_static_key(), init_kp.public_key());
        assert_eq!(init_sess.handshake_hash(), resp_sess.handshake_hash());
        assert_eq!(init_sess.session_id(), resp_sess.session_id());
        assert_eq!(init_sess.sas_code(), resp_sess.sas_code());

        // TCP domain roundtrip (initiator -> responder and responder -> initiator)
        let tcp_ct = init_sess.encrypt_tcp_chunk(0, b"hello-tcp").unwrap();
        let tcp_pt = resp_sess.decrypt_tcp_chunk(0, &tcp_ct).unwrap();
        assert_eq!(tcp_pt, b"hello-tcp");

        // UDP domain roundtrip using the SAME seq number 0 must NOT cross-decrypt as TCP
        let mut udp_ct = Vec::new();
        init_sess
            .encrypt_udp_payload(0, b"hello-udp", &mut udp_ct)
            .unwrap();
        assert!(resp_sess.decrypt_tcp_chunk(0, &udp_ct).is_err());

        let mut udp_pt = Vec::new();
        resp_sess
            .decrypt_udp_payload(0, &udp_ct, &mut udp_pt)
            .unwrap();
        assert_eq!(udp_pt, b"hello-udp");

        // Tampering with seq causes Poly1305 authentication failure
        assert!(resp_sess
            .decrypt_udp_payload(1, &udp_ct, &mut udp_pt)
            .is_err());
    }

    #[test]
    fn noise_xx_psk3_rejects_mismatched_pairing_code() {
        let res = run_in_memory_handshake(
            &PairingAuth::from_code("123456"),
            &PairingAuth::from_code("654321"),
        );
        assert!(matches!(res, Err(NetError::Crypto(_))));
    }

    #[test]
    fn unauthenticated_noise_xx_handshake_works() {
        let (init_sess, resp_sess, _, _) =
            run_in_memory_handshake(&PairingAuth::Unauthenticated, &PairingAuth::Unauthenticated)
                .unwrap();
        assert_eq!(init_sess.sas_code(), resp_sess.sas_code());
    }
}
