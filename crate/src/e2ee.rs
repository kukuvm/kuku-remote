//! End-to-End Encrypted KRP Tunnel (`X25519` + `HKDF-SHA256` + `ChaCha20-Poly1305`).
//!
//! Ensures relay servers (both Official Managed Edge Nodes and Customer Self-Hosted Nodes) act as
//! strictly zero-knowledge blind packet forwarders:
//! 1. **Zero Screen / Input / Clipboard Exposure**: Every KRP RPC (`Hello`, `Welcome`, clipboard,
//!    file chunks) and every binary video/input packet is sealed end-to-end with `ChaCha20-Poly1305`.
//! 2. **Strict Monotonic Replay & Drop Protection**: Directional 64-bit sequence numbers prevent a
//!    compromised relay from replaying, reordering, injecting, or silently dropping frames.
//! 3. **Anti-Rogue-Relay MITM Channel Binding**: `Hello` never transmits plaintext `security_pin`
//!    over a relay; instead it sends `HMAC-SHA256(transcript_id, secret)`. Because an active X25519
//!    MITM relay produces two distinct `transcript_id` values on its two legs and does not know the
//!    user's security code/token, any MITM attempt deterministically fails authentication!

use kuku_proto::{hex_encode, hmac_sha256_hex};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::rand::SystemRandom;

pub const E2EE_HANDSHAKE_MAGIC: u8 = 0x7E;
pub const E2EE_HANDSHAKE_CLIENT_INIT: u8 = 0x01;
pub const E2EE_HANDSHAKE_HOST_ACCEPT: u8 = 0x02;
pub const E2EE_MEDIA_CLIENT_BIND: u8 = 0x11;
pub const E2EE_MEDIA_HOST_BIND: u8 = 0x12;
pub const E2EE_HANDSHAKE_LEN: usize = 34;

pub const E2EE_SEALED_FRAME_MAGIC: u8 = 0x7F;
pub const E2EE_INNER_TEXT: u8 = 0x01;
pub const E2EE_INNER_BINARY: u8 = 0x02;
const E2EE_HEADER_LEN: usize = 10;
const E2EE_TAG_LEN: usize = 16;

struct HkdfLen32;
impl KeyType for HkdfLen32 {
    fn len(&self) -> usize {
        32
    }
}

/// Unidirectional `ChaCha20-Poly1305` stream cipher with monotonic 64-bit sequence numbers.
/// Owned exclusively by a single reader or writer task (zero mutex lock overhead on the hot path).
pub struct KrpE2eeHalfCipher {
    key: LessSafeKey,
    seq: u64,
}

impl KrpE2eeHalfCipher {
    fn from_raw_key(raw: &[u8; 32]) -> Result<Self, String> {
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, raw)
            .map_err(|_| "failed to initialize ChaCha20-Poly1305 key".to_owned())?;
        Ok(Self {
            key: LessSafeKey::new(unbound),
            seq: 0,
        })
    }

    #[cfg(test)]
    fn set_seq_for_test(&mut self, seq: u64) {
        self.seq = seq;
    }

    /// Seals `plaintext` into a reusable `out` buffer (zero per-frame heap allocation on hot video loops):
    /// `[0x7F, seq_le(8B), inner_opcode(1B), ciphertext..., tag(16B)]`.
    pub fn seal_into(
        &mut self,
        inner_opcode: u8,
        plaintext: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let next_seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| "E2EE sequence counter exhausted".to_owned())?;
        let seq = self.seq;
        self.seq = next_seq;

        let mut nonce_bytes = [0u8; 12];
        nonce_bytes[4..12].copy_from_slice(&seq.to_le_bytes());

        let mut aad = [0u8; E2EE_HEADER_LEN];
        aad[0] = E2EE_SEALED_FRAME_MAGIC;
        aad[1..9].copy_from_slice(&seq.to_le_bytes());
        aad[9] = inner_opcode;

        out.clear();
        out.reserve(E2EE_HEADER_LEN + plaintext.len() + E2EE_TAG_LEN);
        out.extend_from_slice(&aad);
        out.extend_from_slice(plaintext);

        let tag = self
            .key
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(&aad),
                &mut out[E2EE_HEADER_LEN..],
            )
            .map_err(|_| "E2EE ChaCha20-Poly1305 seal failed".to_owned())?;
        out.extend_from_slice(tag.as_ref());
        Ok(())
    }

    /// Seals `plaintext` in a single allocation: `[0x7F, seq_le(8B), inner_opcode(1B), ciphertext..., tag(16B)]`.
    pub fn seal(&mut self, inner_opcode: u8, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(E2EE_HEADER_LEN + plaintext.len() + E2EE_TAG_LEN);
        self.seal_into(inner_opcode, plaintext, &mut out)?;
        Ok(out)
    }

    /// Verifies sequence monotonicity + AEAD tag and decrypts `(inner_opcode, plaintext)`.
    pub fn open(&mut self, frame: &[u8]) -> Result<(u8, Vec<u8>), String> {
        if frame.len() < E2EE_HEADER_LEN + E2EE_TAG_LEN || frame[0] != E2EE_SEALED_FRAME_MAGIC {
            return Err("malformed E2EE frame envelope".into());
        }
        let mut seq_bytes = [0u8; 8];
        seq_bytes.copy_from_slice(&frame[1..9]);
        let wire_seq = u64::from_le_bytes(seq_bytes);
        if wire_seq != self.seq {
            return Err(format!(
                "E2EE sequence mismatch (expected {}, got {wire_seq})",
                self.seq
            ));
        }
        let next_seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| "E2EE sequence counter exhausted".to_owned())?;

        let inner_opcode = frame[9];
        let mut aad = [0u8; E2EE_HEADER_LEN];
        aad.copy_from_slice(&frame[..E2EE_HEADER_LEN]);

        let mut nonce_bytes = [0u8; 12];
        nonce_bytes[4..12].copy_from_slice(&wire_seq.to_le_bytes());

        let mut buf = frame[E2EE_HEADER_LEN..].to_vec();
        let plain_len = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(&aad),
                &mut buf,
            )
            .map_err(|_| "E2EE authentication tag mismatch (tampered relay packet)".to_owned())?
            .len();
        buf.truncate(plain_len);
        self.seq = next_seq;
        Ok((inner_opcode, buf))
    }
}

fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_all_zero_32(buf: &[u8; 32]) -> bool {
    constant_time_eq_32(buf, &[0u8; 32])
}

#[allow(clippy::type_complexity)]
fn derive_directional_keys(
    shared_secret: &[u8],
    client_pub: &[u8; 32],
    host_pub: &[u8; 32],
) -> Result<([u8; 32], [u8; 32], [u8; 32]), String> {
    if constant_time_eq_32(client_pub, host_pub) {
        return Err("E2EE key reflection detected (client_pub == host_pub)".to_owned());
    }
    let mut salt_material = Vec::with_capacity(24 + 64);
    salt_material.extend_from_slice(b"kuku-krp-e2ee-v1-salt:");
    salt_material.extend_from_slice(client_pub);
    salt_material.extend_from_slice(host_pub);
    let prk = Salt::new(HKDF_SHA256, &salt_material).extract(shared_secret);

    let expand_32 = |label: &[u8]| -> Result<[u8; 32], String> {
        let info = [label];
        let okm = prk
            .expand(&info, HkdfLen32)
            .map_err(|_| "HKDF expand failed".to_owned())?;
        let mut out = [0u8; 32];
        okm.fill(&mut out)
            .map_err(|_| "HKDF fill failed".to_owned())?;
        Ok(out)
    };

    let c2h = expand_32(b"kuku-krp-e2ee-v1-c2h")?;
    let h2c = expand_32(b"kuku-krp-e2ee-v1-h2c")?;
    let transcript_id = expand_32(b"kuku-krp-e2ee-v1-transcript")?;
    Ok((c2h, h2c, transcript_id))
}

/// Ephemeral X25519 initiator state held by `KrpRemoteClient` during handshake.
pub struct E2eeClientHandshake {
    priv_key: EphemeralPrivateKey,
    client_pub: [u8; 32],
}

impl E2eeClientHandshake {
    /// Generates an ephemeral X25519 keypair and returns `(Self, 34-byte client_init_frame)`.
    pub fn start() -> Result<(Self, [u8; E2EE_HANDSHAKE_LEN]), String> {
        let rng = SystemRandom::new();
        let priv_key = EphemeralPrivateKey::generate(&X25519, &rng)
            .map_err(|_| "X25519 key generation failed".to_owned())?;
        let pub_key = priv_key
            .compute_public_key()
            .map_err(|_| "X25519 public key computation failed".to_owned())?;
        let mut client_pub = [0u8; 32];
        client_pub.copy_from_slice(pub_key.as_ref());

        let mut frame = [0u8; E2EE_HANDSHAKE_LEN];
        frame[0] = E2EE_HANDSHAKE_MAGIC;
        frame[1] = E2EE_HANDSHAKE_CLIENT_INIT;
        frame[2..34].copy_from_slice(&client_pub);
        Ok((Self { priv_key, client_pub }, frame))
    }

    /// Consumes the host's 34-byte `[0x7E, 0x02, host_pub(32B)]` reply and returns
    /// `(tx_cipher, rx_cipher, transcript_id)`.
    pub fn finish(
        self,
        host_accept_frame: &[u8],
    ) -> Result<(KrpE2eeHalfCipher, KrpE2eeHalfCipher, [u8; 32]), String> {
        if host_accept_frame.len() != E2EE_HANDSHAKE_LEN
            || host_accept_frame[0] != E2EE_HANDSHAKE_MAGIC
            || host_accept_frame[1] != E2EE_HANDSHAKE_HOST_ACCEPT
        {
            return Err("invalid E2EE host handshake response".into());
        }
        let mut host_pub = [0u8; 32];
        host_pub.copy_from_slice(&host_accept_frame[2..34]);
        let client_pub = self.client_pub;
        let peer_pub = UnparsedPublicKey::new(&X25519, &host_pub);
        let derived = agreement::agree_ephemeral(self.priv_key, &peer_pub, |shared| {
            derive_directional_keys(shared, &client_pub, &host_pub)
        })
        .map_err(|_| "X25519 key agreement failed (invalid peer public key)".to_owned())??;

        let (c2h, h2c, transcript_id) = derived;
        let tx_cipher = KrpE2eeHalfCipher::from_raw_key(&c2h)?;
        let rx_cipher = KrpE2eeHalfCipher::from_raw_key(&h2c)?;
        Ok((tx_cipher, rx_cipher, transcript_id))
    }
}

/// Returns `true` if `frame` is a 34-byte `[0x7E, 0x01, client_pub(32B)]` client E2EE init packet.
pub fn is_client_e2ee_init_frame(frame: &[u8]) -> bool {
    frame.len() == E2EE_HANDSHAKE_LEN
        && frame[0] == E2EE_HANDSHAKE_MAGIC
        && frame[1] == E2EE_HANDSHAKE_CLIENT_INIT
}

/// Responder handshake executed by `serve_krp_ws_stream` upon receiving `client_init_frame`.
/// Returns `(host_accept_frame(34B), rx_cipher, tx_cipher, transcript_id)`.
pub fn accept_client_e2ee_init(
    client_init_frame: &[u8],
) -> Result<
    (
        [u8; E2EE_HANDSHAKE_LEN],
        KrpE2eeHalfCipher,
        KrpE2eeHalfCipher,
        [u8; 32],
    ),
    String,
> {
    if !is_client_e2ee_init_frame(client_init_frame) {
        return Err("invalid E2EE client init frame".into());
    }
    let mut client_pub = [0u8; 32];
    client_pub.copy_from_slice(&client_init_frame[2..34]);

    let rng = SystemRandom::new();
    let priv_key = EphemeralPrivateKey::generate(&X25519, &rng)
        .map_err(|_| "X25519 host key generation failed".to_owned())?;
    let pub_key = priv_key
        .compute_public_key()
        .map_err(|_| "X25519 host pubkey failed".to_owned())?;
    let mut host_pub = [0u8; 32];
    host_pub.copy_from_slice(pub_key.as_ref());

    let peer_pub = UnparsedPublicKey::new(&X25519, &client_pub);
    let derived = agreement::agree_ephemeral(priv_key, &peer_pub, |shared| {
        derive_directional_keys(shared, &client_pub, &host_pub)
    })
    .map_err(|_| "X25519 host key agreement failed".to_owned())??;

    let (c2h, h2c, transcript_id) = derived;
    let rx_cipher = KrpE2eeHalfCipher::from_raw_key(&c2h)?;
    let tx_cipher = KrpE2eeHalfCipher::from_raw_key(&h2c)?;

    let mut reply = [0u8; E2EE_HANDSHAKE_LEN];
    reply[0] = E2EE_HANDSHAKE_MAGIC;
    reply[1] = E2EE_HANDSHAKE_HOST_ACCEPT;
    reply[2..34].copy_from_slice(&host_pub);
    Ok((reply, rx_cipher, tx_cipher, transcript_id))
}

/// Short 6-char uppercase hex Short Authentication String (`#A1B2C3`) for manual approval UI.
pub fn transcript_sas_code(transcript_id: &[u8; 32]) -> String {
    hex_encode(&transcript_id[..3]).to_ascii_uppercase()
}

fn normalize_dynamic_token_secret(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn constant_time_eq_str(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Computes a transcript-bound proof (`<exact_hmac>[:<normalized_token_hmac>]`) from a user-entered
/// static Security Code (`安全码`) or 5-minute dynamic token (`安全令牌`) without ever sending the
/// raw secret on the wire.
pub fn compute_pin_channel_binding(transcript_id: &[u8; 32], raw_secret: &str) -> String {
    let exact = raw_secret.trim();
    if exact.is_empty() || is_all_zero_32(transcript_id) {
        return String::new();
    }
    let mac_exact = hmac_sha256_hex(transcript_id, exact.as_bytes());
    let norm = normalize_dynamic_token_secret(exact);
    if !norm.is_empty() && norm != exact {
        let mac_norm = hmac_sha256_hex(transcript_id, norm.as_bytes());
        format!("{mac_exact}:{mac_norm}")
    } else {
        mac_exact
    }
}

/// Verifies `proof` against an exact static Security Code (`expected_pin`).
pub fn verify_exact_pin_channel_binding(
    transcript_id: &[u8; 32],
    proof: &str,
    expected_pin: &str,
) -> bool {
    let clean_expected = expected_pin.trim();
    let clean_proof = proof.trim();
    if clean_expected.is_empty()
        || clean_proof.is_empty()
        || clean_proof.len() > 256
        || is_all_zero_32(transcript_id)
    {
        return false;
    }
    let first = clean_proof.split(':').next().unwrap_or("");
    if first.len() != 64 || !first.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let expected_mac = hmac_sha256_hex(transcript_id, clean_expected.as_bytes());
    constant_time_eq_str(&first.to_ascii_lowercase(), &expected_mac)
}

/// Verifies `proof` against an active 5-minute dynamic token (`expected_upper_alnum_token`).
pub fn verify_dynamic_token_channel_binding(
    transcript_id: &[u8; 32],
    proof: &str,
    expected_token: &str,
) -> bool {
    let clean_tok = normalize_dynamic_token_secret(expected_token);
    let clean_proof = proof.trim();
    if clean_tok.is_empty()
        || clean_proof.is_empty()
        || clean_proof.len() > 256
        || is_all_zero_32(transcript_id)
    {
        return false;
    }
    let expected_mac = hmac_sha256_hex(transcript_id, clean_tok.as_bytes());
    let mut matched = false;
    for candidate in clean_proof.split(':').take(2) {
        if candidate.len() == 64
            && candidate.bytes().all(|b| b.is_ascii_hexdigit())
            && constant_time_eq_str(&candidate.to_ascii_lowercase(), &expected_mac)
        {
            matched = true;
        }
    }
    matched
}

/// Derives the companion dedicated video-stream WebSocket URL (`/v1/relay/{sid}__media?...`) from
/// a primary control relay WebSocket URL so video frames and mouse/keyboard input traverse
/// physically separate TCP sockets with zero head-of-line blocking.
pub fn derive_media_relay_ws_url(relay_ws_url: &str) -> Option<String> {
    derive_media_relay_lane_ws_url(relay_ws_url, 0)
}

/// Derives lane `lane_idx` (`0..16`) of the parallel striped video WebSocket pool:
/// - `lane_idx == 0` -> `/v1/relay/{sid}__media?...` (100% compatible with v0.1.8 relays & peers)
/// - `lane_idx >= 1` -> `/v1/relay/{sid}__media_{lane_idx}?...` (v0.1.9+ striped multi-lane)
pub fn derive_media_relay_lane_ws_url(relay_ws_url: &str, lane_idx: u8) -> Option<String> {
    if lane_idx >= 16 {
        return None;
    }
    let trimmed = relay_ws_url.trim();
    let (path_part, query_opt) = match trimmed.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (trimmed, None),
    };
    let clean_path = path_part.trim_end_matches('/');
    let (_, sid) = clean_path.rsplit_once("/v1/relay/")?;
    let (_, existing_sub) = kuku_proto::split_relay_substream_sid(sid);
    if sid.is_empty() || existing_sub.is_some() || sid.contains('/') {
        return None;
    }
    let suffix = if lane_idx == 0 {
        "__media".to_owned()
    } else {
        format!("__media_{lane_idx}")
    };
    match query_opt {
        Some(q) if !q.is_empty() => Some(format!("{clean_path}{suffix}?{q}")),
        _ => Some(format!("{clean_path}{suffix}")),
    }
}

/// Constant-time 34-byte proof comparison for dedicated media channel binding frames.
pub fn constant_time_eq_34(actual: &[u8], expected: &[u8; E2EE_HANDSHAKE_LEN]) -> bool {
    if actual.len() != E2EE_HANDSHAKE_LEN {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in actual.iter().zip(expected.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Deterministically derives `(client_bind_34B, host_bind_34B, host_tx_cipher, client_rx_cipher)`
/// from an authenticated primary channel's `transcript_id` (`0` extra X25519 keygen, `0.5` RTT bind,
/// cryptographic MITM binding to the primary E2EE session).
pub fn derive_media_channel_ciphers(
    transcript_id: &[u8; 32],
) -> Result<
    (
        [u8; E2EE_HANDSHAKE_LEN],
        [u8; E2EE_HANDSHAKE_LEN],
        KrpE2eeHalfCipher,
        KrpE2eeHalfCipher,
    ),
    String,
> {
    derive_media_lane_ciphers(transcript_id, 0)
}

/// Derives independent HKDF-SHA256 E2EE keys & mutual bind proofs for striped media lane `lane_idx` (`0..16`).
/// Lane `0` uses the exact v1 labels so cross-version interoperability is preserved seamlessly.
pub fn derive_media_lane_ciphers(
    transcript_id: &[u8; 32],
    lane_idx: u8,
) -> Result<
    (
        [u8; E2EE_HANDSHAKE_LEN],
        [u8; E2EE_HANDSHAKE_LEN],
        KrpE2eeHalfCipher,
        KrpE2eeHalfCipher,
    ),
    String,
> {
    if lane_idx >= 16 {
        return Err(format!("invalid E2EE media lane index {lane_idx} (max 15)"));
    }
    if is_all_zero_32(transcript_id) {
        return Err("refusing to derive media lane keys from all-zero transcript_id".to_owned());
    }
    let prk = Salt::new(HKDF_SHA256, b"kuku-krp-e2ee-v1-media-salt").extract(transcript_id);
    let expand_32 = |label: &[u8]| -> Result<[u8; 32], String> {
        let info = [label];
        let okm = prk
            .expand(&info, HkdfLen32)
            .map_err(|_| "HKDF media expand failed".to_owned())?;
        let mut out = [0u8; 32];
        okm.fill(&mut out)
            .map_err(|_| "HKDF media fill failed".to_owned())?;
        Ok(out)
    };
    let (media_h2c_key, c_mac, h_mac) = if lane_idx == 0 {
        (
            expand_32(b"kuku-krp-e2ee-v1-media-h2c")?,
            expand_32(b"kuku-krp-e2ee-v1-media-cbind")?,
            expand_32(b"kuku-krp-e2ee-v1-media-hbind")?,
        )
    } else {
        (
            expand_32(format!("kuku-krp-e2ee-v2-media-h2c-{lane_idx}").as_bytes())?,
            expand_32(format!("kuku-krp-e2ee-v2-media-cbind-{lane_idx}").as_bytes())?,
            expand_32(format!("kuku-krp-e2ee-v2-media-hbind-{lane_idx}").as_bytes())?,
        )
    };

    let mut client_bind = [0u8; E2EE_HANDSHAKE_LEN];
    client_bind[0] = E2EE_HANDSHAKE_MAGIC;
    client_bind[1] = E2EE_MEDIA_CLIENT_BIND;
    client_bind[2..34].copy_from_slice(&c_mac);

    let mut host_bind = [0u8; E2EE_HANDSHAKE_LEN];
    host_bind[0] = E2EE_HANDSHAKE_MAGIC;
    host_bind[1] = E2EE_MEDIA_HOST_BIND;
    host_bind[2..34].copy_from_slice(&h_mac);

    let host_tx = KrpE2eeHalfCipher::from_raw_key(&media_h2c_key)?;
    let client_rx = KrpE2eeHalfCipher::from_raw_key(&media_h2c_key)?;
    Ok((client_bind, host_bind, host_tx, client_rx))
}

/// Compiler-fence protected memory zeroization (`docs/11` §9.2).
pub fn zeroize_bytes(buf: &mut [u8]) {
    use zeroize::Zeroize;
    buf.zeroize();
}

/// Compiler-fence protected `String` zeroization (`docs/11` §9.2).
pub fn zeroize_string(s: &mut String) {
    use zeroize::Zeroize;
    s.zeroize();
}

const HOST_TRANSCRIPT_SIG_DOMAIN: &[u8] = b"kuku-host-id-v1:";

/// Persistent `Ed25519` host identity keypair stored with `0600` permissions (`docs/11` §4.1).
///
/// Signs `e2ee_transcript_id` during `Welcome` so controllers can cryptographically verify the
/// physical host's identity even over untrusted LANs or self-hosted relays.
#[derive(Clone)]
pub struct HostIdentityKeypair {
    signing_key: ed25519_dalek::SigningKey,
}

impl HostIdentityKeypair {
    /// Generates a fresh in-memory `Ed25519` host identity keypair (used for ephemeral test hosts
    /// or before persistent storage is initialized).
    pub fn generate_ephemeral() -> Self {
        let mut seed = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut seed);
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
        zeroize_bytes(&mut seed);
        Self { signing_key }
    }

    /// Loads `<data_dir>/host_ed25519.key` or atomically generates and persists it with `0600` mode.
    pub fn load_or_generate(data_dir: &std::path::Path) -> Result<Self, String> {
        let key_path = data_dir.join("host_ed25519.key");
        if let Ok(mut existing) = std::fs::read(&key_path) {
            if existing.len() == 32 {
                let mut seed = [0u8; 32];
                seed.copy_from_slice(&existing);
                zeroize_bytes(&mut existing);
                let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
                zeroize_bytes(&mut seed);
                return Ok(Self { signing_key });
            }
            if let Ok(txt) = std::str::from_utf8(&existing)
                && let Ok(mut decoded) = kuku_proto::hex_decode_vec(txt.trim()) {
                    if decoded.len() == 32 {
                        let mut seed = [0u8; 32];
                        seed.copy_from_slice(&decoded);
                        zeroize_bytes(&mut decoded);
                        zeroize_bytes(&mut existing);
                        let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
                        zeroize_bytes(&mut seed);
                        return Ok(Self { signing_key });
                    }
                    zeroize_bytes(&mut decoded);
                }
            zeroize_bytes(&mut existing);
        }

        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("unable to create host key directory: {e}"))?;
        // Adopt existing GUI `device-ed25519.key` if present so `MeshDeviceRegistration.public_key_hex`
        // and `Welcome.host_identity_pubkey_hex` share a single unified Ed25519 identity key!
        let mut seed = [0u8; 32];
        let legacy_device_key = data_dir.join("device-ed25519.key");
        let adopted = std::fs::read(&legacy_device_key)
            .ok()
            .filter(|b| b.len() == 32)
            .map(|mut b| {
                seed.copy_from_slice(&b);
                zeroize_bytes(&mut b);
            })
            .is_some();
        if !adopted {
            rand::RngCore::fill_bytes(&mut rand::rng(), &mut seed);
        }
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);

        let tmp_path = data_dir.join(format!(
            ".host_ed25519.key.tmp.{}",
            uuid::Uuid::new_v4().simple()
        ));
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)
                .map_err(|e| {
                    zeroize_bytes(&mut seed);
                    format!("unable to create host_ed25519.key: {e}")
                })?;
            if let Err(e) = f.write_all(&seed).and_then(|_| f.sync_all()) {
                zeroize_bytes(&mut seed);
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!("unable to write host_ed25519.key: {e}"));
            }
        }
        #[cfg(not(unix))]
        {
            if let Err(e) = std::fs::write(&tmp_path, seed) {
                zeroize_bytes(&mut seed);
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!("unable to write host_ed25519.key: {e}"));
            }
        }
        zeroize_bytes(&mut seed);
        std::fs::rename(&tmp_path, &key_path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("unable to finalize host_ed25519.key: {e}")
        })?;
        Ok(Self { signing_key })
    }

    pub fn pubkey_hex(&self) -> String {
        hex_encode(self.signing_key.verifying_key().as_bytes())
    }

    /// Signs `"kuku-host-id-v1:" || transcript_id` and returns the 128-char hex signature.
    pub fn sign_transcript(&self, transcript_id: &[u8; 32]) -> String {
        use ed25519_dalek::Signer;
        let mut msg = [0u8; HOST_TRANSCRIPT_SIG_DOMAIN.len() + 32];
        msg[..HOST_TRANSCRIPT_SIG_DOMAIN.len()].copy_from_slice(HOST_TRANSCRIPT_SIG_DOMAIN);
        msg[HOST_TRANSCRIPT_SIG_DOMAIN.len()..].copy_from_slice(transcript_id);
        let sig = self.signing_key.sign(&msg);
        hex_encode(&sig.to_bytes())
    }
}

/// Verifies `host_transcript_sig_hex` against `host_identity_pubkey_hex` and the active session's
/// `e2ee_transcript_id` (`docs/11` §4.1).
pub fn verify_host_transcript_signature(
    pubkey_hex: &str,
    transcript_id: &[u8; 32],
    sig_hex: &str,
) -> bool {
    use ed25519_dalek::Verifier;
    if is_all_zero_32(transcript_id) {
        return false;
    }
    let Ok(pk_vec) = kuku_proto::hex_decode_vec(pubkey_hex.trim()) else {
        return false;
    };
    let Ok(sig_vec) = kuku_proto::hex_decode_vec(sig_hex.trim()) else {
        return false;
    };
    let Ok(pk_arr): Result<[u8; 32], _> = pk_vec.try_into() else {
        return false;
    };
    let Ok(sig_arr): Result<[u8; 64], _> = sig_vec.try_into() else {
        return false;
    };
    let Ok(verifying_key) = ed25519_dalek::VerifyingKey::from_bytes(&pk_arr) else {
        return false;
    };
    let sig = ed25519_dalek::Signature::from_bytes(&sig_arr);
    let mut msg = [0u8; HOST_TRANSCRIPT_SIG_DOMAIN.len() + 32];
    msg[..HOST_TRANSCRIPT_SIG_DOMAIN.len()].copy_from_slice(HOST_TRANSCRIPT_SIG_DOMAIN);
    msg[HOST_TRANSCRIPT_SIG_DOMAIN.len()..].copy_from_slice(transcript_id);
    verifying_key.verify(&msg, &sig).is_ok()
}

const PIN_VAULT_PREFIX: &str = "enc:v1:";
const PIN_VAULT_AAD: &[u8] = b"kuku-pin-vault-v1";

/// Returns `true` if `stored` is already sealed by `seal_secret_at_rest` (`"enc:v1:<nonce>:<ct>"`).
pub fn is_sealed_secret_at_rest(stored: &str) -> bool {
    stored.trim().starts_with(PIN_VAULT_PREFIX)
}

/// Seals a UTF-8 secret (`security_pin`) with ChaCha20-Poly1305 AEAD using a 32-byte machine-local
/// master key, encoding as `"enc:v1:<hex_nonce_24>:<hex_ct_and_tag>"`.
pub fn seal_secret_at_rest(key_32: &[u8; 32], plaintext: &str) -> Result<String, String> {
    use ring::rand::SecureRandom;
    if is_sealed_secret_at_rest(plaintext) {
        return Ok(plaintext.trim().to_owned());
    }
    let rng = SystemRandom::new();
    let mut nonce_bytes = [0u8; 12];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| "failed to generate AEAD nonce".to_owned())?;
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key_32)
        .map_err(|_| "failed to initialize ChaCha20-Poly1305 vault key".to_owned())?;
    let key = LessSafeKey::new(unbound);
    let mut in_out = plaintext.as_bytes().to_vec();
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(PIN_VAULT_AAD),
            &mut in_out,
        )
        .map_err(|_| "ChaCha20-Poly1305 vault seal failed".to_owned())?;
    in_out.extend_from_slice(tag.as_ref());
    Ok(format!(
        "{PIN_VAULT_PREFIX}{}:{}",
        hex_encode(&nonce_bytes),
        hex_encode(&in_out)
    ))
}

/// Opens a secret previously sealed by `seal_secret_at_rest`.
pub fn open_secret_at_rest(key_32: &[u8; 32], encoded: &str) -> Result<String, String> {
    let trimmed = encoded.trim();
    let Some(rest) = trimmed.strip_prefix(PIN_VAULT_PREFIX) else {
        return Err("secret is not in enc:v1 format".to_owned());
    };
    let Some((nonce_hex, ct_hex)) = rest.split_once(':') else {
        return Err("malformed enc:v1 secret envelope".to_owned());
    };
    let nonce_vec = kuku_proto::hex_decode_vec(nonce_hex)
        .map_err(|_| "invalid hex nonce in enc:v1 secret".to_owned())?;
    let nonce_arr: [u8; 12] = nonce_vec
        .try_into()
        .map_err(|_| "invalid nonce length in enc:v1 secret".to_owned())?;
    let mut ct_and_tag = kuku_proto::hex_decode_vec(ct_hex)
        .map_err(|_| "invalid hex ciphertext in enc:v1 secret".to_owned())?;
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key_32)
        .map_err(|_| "failed to initialize ChaCha20-Poly1305 vault key".to_owned())?;
    let key = LessSafeKey::new(unbound);
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_arr),
            Aad::from(PIN_VAULT_AAD),
            &mut ct_and_tag,
        )
        .map_err(|_| "ChaCha20-Poly1305 vault authentication failed".to_owned())?;
    let out = String::from_utf8(plain.to_vec())
        .map_err(|_| "decrypted vault secret is not valid UTF-8".to_owned())?;
    zeroize_bytes(&mut ct_and_tag);
    Ok(out)
}

const CTRL_TRANSCRIPT_SIG_DOMAIN: &[u8] = b"kuku-ctrl-auth-v2:";
pub const DEFAULT_TRUSTED_CONTROLLER_IDLE_TTL_MS: u64 = 90 * 24 * 60 * 60 * 1000;

/// Returns a human-verifiable 14-char uppercase fingerprint (`A1B2-C3D4-E5F6`) of a 32-byte Ed25519 pubkey.
pub fn ed25519_pubkey_fingerprint(pubkey_hex: &str) -> String {
    use sha2::{Digest, Sha256};
    let Ok(raw) = kuku_proto::hex_decode_vec(pubkey_hex.trim()) else {
        return "INVALID-KEY".to_owned();
    };
    if raw.len() != 32 {
        return "INVALID-KEY".to_owned();
    }
    let digest = Sha256::digest(&raw);
    let h = hex_encode(&digest[..6]).to_ascii_uppercase();
    format!("{}-{}-{}", &h[0..4], &h[4..8], &h[8..12])
}

/// Persistent `Ed25519` controller identity keypair stored strictly on the local controller device
/// (`<data_dir>/controller_ed25519.key`, mode `0600`).
///
/// Zero Server-Trust Invariant: The private key NEVER leaves the local device and is NEVER uploaded
/// to `KuKu Cloud`. Even if Signaling Server is completely compromised, an attacker cannot forge a valid
/// controller transcript signature to bypass host authentication.
#[derive(Clone)]
pub struct ControllerIdentityKeypair {
    signing_key: ed25519_dalek::SigningKey,
}

impl ControllerIdentityKeypair {
    pub fn generate_ephemeral() -> Self {
        let mut seed = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut seed);
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
        zeroize_bytes(&mut seed);
        Self { signing_key }
    }

    pub fn load_or_generate(data_dir: &std::path::Path) -> Result<Self, String> {
        let key_path = data_dir.join("controller_ed25519.key");
        if let Ok(mut existing) = std::fs::read(&key_path) {
            if existing.len() == 32 {
                let mut seed = [0u8; 32];
                seed.copy_from_slice(&existing);
                zeroize_bytes(&mut existing);
                let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
                zeroize_bytes(&mut seed);
                return Ok(Self { signing_key });
            }
            if let Ok(txt) = std::str::from_utf8(&existing)
                && let Ok(mut decoded) = kuku_proto::hex_decode_vec(txt.trim())
            {
                if decoded.len() == 32 {
                    let mut seed = [0u8; 32];
                    seed.copy_from_slice(&decoded);
                    zeroize_bytes(&mut decoded);
                    zeroize_bytes(&mut existing);
                    let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);
                    zeroize_bytes(&mut seed);
                    return Ok(Self { signing_key });
                }
                zeroize_bytes(&mut decoded);
            }
            zeroize_bytes(&mut existing);
        }

        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("unable to create controller key directory: {e}"))?;
        let mut seed = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut seed);
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&seed);

        let tmp_path = data_dir.join(format!(
            ".controller_ed25519.key.tmp.{}",
            uuid::Uuid::new_v4().simple()
        ));
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)
                .map_err(|e| {
                    zeroize_bytes(&mut seed);
                    format!("unable to create controller_ed25519.key: {e}")
                })?;
            if let Err(e) = f.write_all(&seed).and_then(|_| f.sync_all()) {
                zeroize_bytes(&mut seed);
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!("unable to write controller_ed25519.key: {e}"));
            }
        }
        #[cfg(not(unix))]
        {
            if let Err(e) = std::fs::write(&tmp_path, seed) {
                zeroize_bytes(&mut seed);
                let _ = std::fs::remove_file(&tmp_path);
                return Err(format!("unable to write controller_ed25519.key: {e}"));
            }
        }
        zeroize_bytes(&mut seed);
        std::fs::rename(&tmp_path, &key_path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("unable to finalize controller_ed25519.key: {e}")
        })?;
        Ok(Self { signing_key })
    }

    pub fn pubkey_hex(&self) -> String {
        hex_encode(self.signing_key.verifying_key().as_bytes())
    }

    /// Signs `"kuku-ctrl-auth-v2:" || transcript_id || ":" || client_id`.
    pub fn sign_transcript(&self, transcript_id: &[u8; 32], client_id: &str) -> String {
        use ed25519_dalek::Signer;
        let clean_cid = client_id.trim();
        let mut msg = Vec::with_capacity(CTRL_TRANSCRIPT_SIG_DOMAIN.len() + 32 + 1 + clean_cid.len());
        msg.extend_from_slice(CTRL_TRANSCRIPT_SIG_DOMAIN);
        msg.extend_from_slice(transcript_id);
        msg.push(b':');
        msg.extend_from_slice(clean_cid.as_bytes());
        let sig = self.signing_key.sign(&msg);
        hex_encode(&sig.to_bytes())
    }
}

static GLOBAL_CONTROLLER_ID: std::sync::OnceLock<std::sync::RwLock<ControllerIdentityKeypair>> =
    std::sync::OnceLock::new();

tokio::task_local! {
    static SCOPED_CONTROLLER_ID: ControllerIdentityKeypair;
}

#[cfg(test)]
tokio::task_local! {
    static SCOPED_PINNED_HOSTS: std::sync::Arc<std::sync::RwLock<PinnedHostsSlot>>;
}

/// Runs `fut` with a task-local `ControllerIdentityKeypair`, isolating multi-connection tests
/// from concurrent `init_global_controller_identity` calls on sibling test threads.
pub async fn with_controller_identity_scope<F>(
    kp: ControllerIdentityKeypair,
    fut: F,
) -> F::Output
where
    F: std::future::Future,
{
    SCOPED_CONTROLLER_ID.scope(kp, fut).await
}

/// Initializes the process-wide persistent `ControllerIdentityKeypair` from `data_dir` at startup.
pub fn init_global_controller_identity(data_dir: &std::path::Path) -> ControllerIdentityKeypair {
    let kp = ControllerIdentityKeypair::load_or_generate(data_dir)
        .unwrap_or_else(|_| ControllerIdentityKeypair::generate_ephemeral());
    let lock = GLOBAL_CONTROLLER_ID
        .get_or_init(|| std::sync::RwLock::new(kp.clone()));
    if let Ok(mut g) = lock.write() {
        *g = kp.clone();
    }
    kp
}

/// Returns the active local `ControllerIdentityKeypair` (persistent after `init_global_controller_identity`,
/// or process-consistent ephemeral in pure library unit tests).
pub fn active_controller_identity() -> ControllerIdentityKeypair {
    if let Ok(scoped) = SCOPED_CONTROLLER_ID.try_with(Clone::clone) {
        return scoped;
    }
    let lock = GLOBAL_CONTROLLER_ID
        .get_or_init(|| std::sync::RwLock::new(ControllerIdentityKeypair::generate_ephemeral()));
    lock.read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| ControllerIdentityKeypair::generate_ephemeral())
}

/// Verifies `controller_transcript_sig_hex` against `controller_pubkey_hex`, `e2ee_transcript_id`, and `client_id`.
pub fn verify_controller_transcript_signature(
    pubkey_hex: &str,
    transcript_id: &[u8; 32],
    client_id: &str,
    sig_hex: &str,
) -> bool {
    use ed25519_dalek::Verifier;
    let clean_cid = client_id.trim();
    if is_all_zero_32(transcript_id) || clean_cid.is_empty() || clean_cid.len() > 256 {
        return false;
    }
    let Ok(pk_vec) = kuku_proto::hex_decode_vec(pubkey_hex.trim()) else {
        return false;
    };
    let Ok(sig_vec) = kuku_proto::hex_decode_vec(sig_hex.trim()) else {
        return false;
    };
    let Ok(pk_arr): Result<[u8; 32], _> = pk_vec.try_into() else {
        return false;
    };
    let Ok(sig_arr): Result<[u8; 64], _> = sig_vec.try_into() else {
        return false;
    };
    let Ok(verifying_key) = ed25519_dalek::VerifyingKey::from_bytes(&pk_arr) else {
        return false;
    };
    let sig = ed25519_dalek::Signature::from_bytes(&sig_arr);
    let mut msg = Vec::with_capacity(CTRL_TRANSCRIPT_SIG_DOMAIN.len() + 32 + 1 + clean_cid.len());
    msg.extend_from_slice(CTRL_TRANSCRIPT_SIG_DOMAIN);
    msg.extend_from_slice(transcript_id);
    msg.push(b':');
    msg.extend_from_slice(clean_cid.as_bytes());
    verifying_key.verify(&msg, &sig).is_ok()
}

fn load_or_create_local_vault_key(data_dir: &std::path::Path) -> Result<[u8; 32], String> {
    let _ = std::fs::create_dir_all(data_dir);
    let key_path = data_dir.join(".host_pin_master.key");
    if let Ok(mut raw) = std::fs::read(&key_path) {
        if raw.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&raw);
            zeroize_bytes(&mut raw);
            return Ok(key);
        }
        if let Ok(txt) = std::str::from_utf8(&raw)
            && let Ok(mut dec) = kuku_proto::hex_decode_vec(txt.trim())
        {
            if dec.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&dec);
                zeroize_bytes(&mut dec);
                zeroize_bytes(&mut raw);
                return Ok(key);
            }
            zeroize_bytes(&mut dec);
        }
        zeroize_bytes(&mut raw);
    }
    let mut key = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rng(), &mut key);
    let tmp = data_dir.join(format!(
        ".host_pin_master.key.tmp.{}",
        uuid::Uuid::new_v4().simple()
    ));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("create vault key failed: {e}"))?;
        f.write_all(&key)
            .and_then(|_| f.sync_all())
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("write vault key failed: {e}")
            })?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, key).map_err(|e| format!("write vault key failed: {e}"))?;
    }
    std::fs::rename(&tmp, &key_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("finalize vault key failed: {e}")
    })?;
    Ok(key)
}

fn write_atomic_private_text(dest: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = dest.with_file_name(format!(
        ".{}.tmp.{}",
        dest.file_name().and_then(|n| n.to_str()).unwrap_or("vault"),
        uuid::Uuid::new_v4().simple()
    ));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        f.write_all(text.as_bytes())
            .and_then(|_| f.sync_all())
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                e.to_string()
            })?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, text.as_bytes()).map_err(|e| e.to_string())?;
    }
    if std::fs::rename(&tmp, dest).is_err() {
        let _ = std::fs::remove_file(dest);
        std::fs::rename(&tmp, dest).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
    }
    Ok(())
}

/// Default full capability scope set granted to a personally paired trusted controller.
pub fn default_trusted_controller_scopes() -> Vec<String> {
    vec![
        "desktop_view".to_owned(),
        "desktop_control".to_owned(),
        "terminal_exec".to_owned(),
        "file_transfer".to_owned(),
    ]
}

struct TrustedVaultInner {
    entries: Vec<kuku_proto::TrustedControllerEntry>,
    last_persist_ms: u64,
}

/// ChaCha20-Poly1305 AEAD-sealed whitelist of authorized `Ed25519` controller public keys on a host
/// (`<data_dir>/trusted_controllers.json`).
pub struct TrustedControllerVault {
    file_path: Option<std::path::PathBuf>,
    master_key: [u8; 32],
    inner: std::sync::Mutex<TrustedVaultInner>,
}

impl Drop for TrustedControllerVault {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.master_key);
    }
}

impl TrustedControllerVault {
    pub fn in_memory() -> Self {
        let mut master_key = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut master_key);
        Self {
            file_path: None,
            master_key,
            inner: std::sync::Mutex::new(TrustedVaultInner {
                entries: Vec::new(),
                last_persist_ms: 0,
            }),
        }
    }

    pub fn load_or_create(data_dir: &std::path::Path) -> Result<Self, String> {
        let master_key = load_or_create_local_vault_key(data_dir)?;
        let file_path = data_dir.join("trusted_controllers.json");
        let entries = if let Ok(raw) = std::fs::read_to_string(&file_path) {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else if is_sealed_secret_at_rest(trimmed) {
                open_secret_at_rest(&master_key, trimmed)
                    .ok()
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .unwrap_or_default()
            } else {
                serde_json::from_str(trimmed).unwrap_or_default()
            }
        } else {
            Vec::new()
        };
        Ok(Self {
            file_path: Some(file_path),
            master_key,
            inner: std::sync::Mutex::new(TrustedVaultInner {
                entries,
                last_persist_ms: 0,
            }),
        })
    }

    fn persist_locked(&self, st: &mut TrustedVaultInner, now_ms: u64) {
        let Some(ref path) = self.file_path else {
            return;
        };
        if let Ok(json) = serde_json::to_string(&st.entries)
            && let Ok(sealed) = seal_secret_at_rest(&self.master_key, &json)
        {
            let _ = write_atomic_private_text(path, &sealed);
            st.last_persist_ms = now_ms;
        }
    }

    /// Checks whether `pubkey_hex` is actively trusted (`now_ms < expires_at_ms`), refreshing its
    /// 90-day sliding idle window on match.
    pub fn verify_and_touch(
        &self,
        pubkey_hex: &str,
        now_ms: u64,
    ) -> Option<kuku_proto::TrustedControllerEntry> {
        let clean_pk = pubkey_hex.trim().to_ascii_lowercase();
        if clean_pk.len() != 64 || !clean_pk.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let mut guard = self.inner.lock().ok()?;
        let prev_len = guard.entries.len();
        guard.entries.retain(|e| now_ms < e.expires_at_ms);
        let pruned = guard.entries.len() != prev_len;

        let mut matched: Option<kuku_proto::TrustedControllerEntry> = None;
        for entry in &mut guard.entries {
            if constant_time_eq_str(&entry.pubkey_hex, &clean_pk) {
                entry.last_used_at_ms = now_ms;
                entry.expires_at_ms = now_ms.saturating_add(DEFAULT_TRUSTED_CONTROLLER_IDLE_TTL_MS);
                matched = Some(entry.clone());
                break;
            }
        }
        if pruned
            || (matched.is_some() && now_ms.saturating_sub(guard.last_persist_ms) >= 60_000)
        {
            self.persist_locked(&mut guard, now_ms);
        }
        matched
    }

    /// Enrolls or refreshes a verified controller public key in the host's AEAD whitelist.
    pub fn enroll(
        &self,
        controller_id: &str,
        pubkey_hex: &str,
        display_name: &str,
        platform: &str,
        allowed_scopes: Vec<String>,
        now_ms: u64,
    ) -> Option<kuku_proto::TrustedControllerEntry> {
        let clean_pk = pubkey_hex.trim().to_ascii_lowercase();
        if clean_pk.len() != 64 || !clean_pk.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let Ok(pk_bytes) = kuku_proto::hex_decode_vec(&clean_pk) else {
            return None;
        };
        let Ok(pk_arr): Result<[u8; 32], _> = pk_bytes.try_into() else {
            return None;
        };
        if ed25519_dalek::VerifyingKey::from_bytes(&pk_arr).is_err() {
            return None;
        }
        let fp = ed25519_pubkey_fingerprint(&clean_pk);
        let clean_name: String = display_name.trim().chars().take(64).collect();
        let eff_name = if clean_name.is_empty() {
            "KuKu Controller".to_owned()
        } else {
            clean_name
        };
        let scopes = if allowed_scopes.is_empty() {
            default_trusted_controller_scopes()
        } else {
            allowed_scopes
        };
        let mut guard = self.inner.lock().ok()?;
        guard.entries.retain(|e| now_ms < e.expires_at_ms);
        if let Some(existing) = guard
            .entries
            .iter_mut()
            .find(|e| constant_time_eq_str(&e.pubkey_hex, &clean_pk))
        {
            if !controller_id.trim().is_empty() {
                existing.controller_id = controller_id.trim().to_owned();
            }
            existing.display_name = eff_name;
            existing.platform = platform.trim().to_ascii_lowercase();
            existing.allowed_scopes = scopes;
            existing.last_used_at_ms = now_ms;
            existing.expires_at_ms = now_ms.saturating_add(DEFAULT_TRUSTED_CONTROLLER_IDLE_TTL_MS);
            let out = existing.clone();
            self.persist_locked(&mut guard, now_ms);
            return Some(out);
        }

        if guard.entries.len() >= 64 {
            guard.entries.sort_by_key(|e| e.last_used_at_ms);
            guard.entries.remove(0);
        }
        let entry = kuku_proto::TrustedControllerEntry {
            controller_id: controller_id.trim().to_owned(),
            pubkey_hex: clean_pk,
            pubkey_fingerprint: fp,
            display_name: eff_name,
            platform: platform.trim().to_ascii_lowercase(),
            allowed_scopes: scopes,
            created_at_ms: now_ms,
            last_used_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(DEFAULT_TRUSTED_CONTROLLER_IDLE_TTL_MS),
        };
        guard.entries.push(entry.clone());
        self.persist_locked(&mut guard, now_ms);
        Some(entry)
    }

    pub fn list_active(&self, now_ms: u64) -> Vec<kuku_proto::TrustedControllerEntry> {
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        let prev = guard.entries.len();
        guard.entries.retain(|e| now_ms < e.expires_at_ms);
        if guard.entries.len() != prev {
            self.persist_locked(&mut guard, now_ms);
        }
        let mut out = guard.entries.clone();
        out.sort_by_key(|a| std::cmp::Reverse(a.last_used_at_ms));
        out
    }

    pub fn revoke(&self, id_or_pubkey: &str, now_ms: u64) -> bool {
        let target = id_or_pubkey.trim().to_ascii_lowercase();
        if target.is_empty() {
            return false;
        }
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        let prev = guard.entries.len();
        guard.entries.retain(|e| {
            e.pubkey_hex.to_ascii_lowercase() != target
                && e.controller_id.to_ascii_lowercase() != target
        });
        let removed = guard.entries.len() != prev;
        if removed {
            self.persist_locked(&mut guard, now_ms);
        }
        removed
    }

    pub fn clear_all(&self, now_ms: u64) -> usize {
        let Ok(mut guard) = self.inner.lock() else {
            return 0;
        };
        let n = guard.entries.len();
        if n > 0 {
            guard.entries.clear();
            self.persist_locked(&mut guard, now_ms);
        }
        n
    }
}

struct PinnedHostsSlot {
    initialized: bool,
    file_path: Option<std::path::PathBuf>,
    master_key: Option<[u8; 32]>,
    map: std::collections::HashMap<String, String>,
}

static GLOBAL_PINNED_HOSTS: std::sync::OnceLock<std::sync::RwLock<PinnedHostsSlot>> =
    std::sync::OnceLock::new();

fn pinned_hosts_slot() -> &'static std::sync::RwLock<PinnedHostsSlot> {
    GLOBAL_PINNED_HOSTS.get_or_init(|| {
        std::sync::RwLock::new(PinnedHostsSlot {
            initialized: false,
            file_path: None,
            master_key: None,
            map: std::collections::HashMap::new(),
        })
    })
}

fn with_active_pinned_hosts_slot<R>(
    f: impl FnOnce(&std::sync::RwLock<PinnedHostsSlot>) -> R,
) -> R {
    #[cfg(test)]
    if let Ok(scoped) = SCOPED_PINNED_HOSTS.try_with(std::sync::Arc::clone) {
        return f(&scoped);
    }
    f(pinned_hosts_slot())
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ScopedControllerSandbox {
    pinned: std::sync::Arc<std::sync::RwLock<PinnedHostsSlot>>,
    keypair: ControllerIdentityKeypair,
}

#[cfg(test)]
impl ScopedControllerSandbox {
    pub(crate) fn from_dir(data_dir: &std::path::Path) -> Self {
        let keypair = ControllerIdentityKeypair::load_or_generate(data_dir)
            .unwrap_or_else(|_| ControllerIdentityKeypair::generate_ephemeral());
        let key_opt = load_or_create_local_vault_key(data_dir).ok();
        let file_path = data_dir.join("pinned_hosts.json");
        let loaded: std::collections::HashMap<String, String> = std::fs::read_to_string(&file_path)
            .ok()
            .and_then(|raw| {
                let t = raw.trim();
                if t.is_empty() {
                    None
                } else if is_sealed_secret_at_rest(t) {
                    let k = key_opt.as_ref()?;
                    let plain = open_secret_at_rest(k, t).ok()?;
                    serde_json::from_str(&plain).ok()
                } else {
                    serde_json::from_str(t).ok()
                }
            })
            .unwrap_or_default();
        let mut map = std::collections::HashMap::new();
        for (k, v) in loaded {
            if !k.trim().is_empty() && v.trim().len() == 64 {
                map.insert(k.trim().to_owned(), v.trim().to_ascii_lowercase());
            }
        }
        Self {
            keypair,
            pinned: std::sync::Arc::new(std::sync::RwLock::new(PinnedHostsSlot {
                initialized: true,
                file_path: Some(file_path),
                master_key: key_opt,
                map,
            })),
        }
    }

    pub(crate) async fn run<F: std::future::Future>(&self, fut: F) -> F::Output {
        SCOPED_CONTROLLER_ID
            .scope(
                self.keypair.clone(),
                SCOPED_PINNED_HOSTS.scope(std::sync::Arc::clone(&self.pinned), fut),
            )
            .await
    }
}

/// Initializes the persistent TOFU `Ed25519` host public-key pinning table (`<data_dir>/pinned_hosts.json`).
pub fn init_global_pinned_hosts(data_dir: &std::path::Path) {
    let key_opt = load_or_create_local_vault_key(data_dir).ok();
    let file_path = data_dir.join("pinned_hosts.json");
    let loaded: std::collections::HashMap<String, String> = std::fs::read_to_string(&file_path)
        .ok()
        .and_then(|raw| {
            let t = raw.trim();
            if t.is_empty() {
                None
            } else if is_sealed_secret_at_rest(t) {
                let k = key_opt.as_ref()?;
                let plain = open_secret_at_rest(k, t).ok()?;
                serde_json::from_str(&plain).ok()
            } else {
                serde_json::from_str(t).ok()
            }
        })
        .unwrap_or_default();
    if let Ok(mut g) = pinned_hosts_slot().write() {
        g.initialized = true;
        g.file_path = Some(file_path);
        g.master_key = key_opt;
        for (k, v) in loaded {
            if !k.trim().is_empty() && v.trim().len() == 64 {
                g.map.insert(k.trim().to_owned(), v.trim().to_ascii_lowercase());
            }
        }
    }
}

fn persist_pinned_hosts_locked(g: &PinnedHostsSlot) {
    let Some(ref path) = g.file_path else {
        return;
    };
    let Ok(json) = serde_json::to_string(&g.map) else {
        return;
    };
    if let Some(ref key) = g.master_key
        && let Ok(sealed) = seal_secret_at_rest(key, &json)
    {
        let _ = write_atomic_private_text(path, &sealed);
        return;
    }
    let _ = write_atomic_private_text(path, &json);
}

/// Machine-readable marker appended to TOFU key-change errors so controller UIs can offer an explicit,
/// user-confirmed "re-trust this host" action (`[HOST_KEY_CHANGED host=<id> old=<fp> new=<fp>]`).
pub const HOST_KEY_CHANGED_TAG: &str = "HOST_KEY_CHANGED";

/// Verifies `presented_pubkey_hex` against `expected_hint` (if any) AND against the local TOFU
/// `pinned_hosts.json` store (when initialized), pinning on first trust.
pub fn verify_or_pin_global_host_key(
    host_id: &str,
    presented_pubkey_hex: &str,
    expected_hint: Option<&str>,
) -> Result<(), String> {
    let clean_hid = host_id.trim();
    let clean_presented = presented_pubkey_hex.trim().to_ascii_lowercase();
    if clean_presented.len() != 64 || !clean_presented.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("HOST_IDENTITY_MISMATCH: 被控端未返回有效的 Ed25519 主机身份公钥".into());
    }
    if let Some(hint) = expected_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let clean_hint = hint.to_ascii_lowercase();
        if clean_hint.len() == 64 && !constant_time_eq_str(&clean_presented, &clean_hint) {
            return Err(format!(
                "HOST_IDENTITY_MISMATCH: 被控设备公钥指纹不匹配（期望 {}，实际 {}），已自动阻断疑似中间人劫持连接！",
                ed25519_pubkey_fingerprint(&clean_hint),
                ed25519_pubkey_fingerprint(&clean_presented),
            ));
        }
    }
    if clean_hid.is_empty() {
        return Ok(());
    }
    with_active_pinned_hosts_slot(|slot| {
        if let Ok(g) = slot.read() {
            if !g.initialized {
                return Ok(());
            }
            if let Some(existing) = g.map.get(clean_hid) {
                if constant_time_eq_str(existing, &clean_presented) {
                    return Ok(());
                }
                let old_fp = ed25519_pubkey_fingerprint(existing);
                let new_fp = ed25519_pubkey_fingerprint(&clean_presented);
                return Err(format!(
                    "HOST_IDENTITY_MISMATCH: 设备 [{clean_hid}] 的本机公钥已发生异常变更（原指纹 {old_fp} -> 现指纹 {new_fp}），疑似遭受中间人攻击或重装系统！如需重新信任请先移除旧保存设备。 [{HOST_KEY_CHANGED_TAG} host={clean_hid} old={old_fp} new={new_fp}]",
                ));
            }
        }
        if let Ok(mut g) = slot.write()
            && g.initialized
        {
            if let Some(existing) = g.map.get(clean_hid) {
                if !constant_time_eq_str(existing, &clean_presented) {
                    return Err("HOST_IDENTITY_MISMATCH: 被控设备公钥指纹冲突，已阻断连接".into());
                }
                return Ok(());
            }
            g.map.insert(clean_hid.to_owned(), clean_presented);
            persist_pinned_hosts_locked(&g);
        }
        Ok(())
    })
}

/// Returns the locally pinned `Ed25519` public key hex for `host_id` if `init_global_pinned_hosts`
/// has been initialized and `host_id` is already pinned.
pub fn get_global_pinned_host_key(host_id: &str) -> Option<String> {
    let clean = host_id.trim();
    if clean.is_empty() {
        return None;
    }
    with_active_pinned_hosts_slot(|slot| {
        let g = slot.read().ok()?;
        if !g.initialized {
            return None;
        }
        g.map.get(clean).cloned()
    })
}

/// Removes a pinned host public key (invoked when the user explicitly deletes a saved bookmark or resets trust).
pub fn remove_global_pinned_host_key(host_id: &str) {
    let clean = host_id.trim();
    if clean.is_empty() {
        return;
    }
    with_active_pinned_hosts_slot(|slot| {
        if let Ok(mut g) = slot.write()
            && g.map.remove(clean).is_some()
        {
            persist_pinned_hosts_locked(&g);
        }
    });
}

/// Appends a scrubbed JSON-Lines security event to `<data_dir>/security_audit.jsonl` (`0600` on Unix,
/// rotating automatically at `2 MiB`).
pub fn append_security_audit_record(
    data_dir: &std::path::Path,
    event: &str,
    session_id: &str,
    detail: Option<&str>,
) {
    use std::io::Write;
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let clean_detail = detail.map(|d| {
        let mut s: String = d.chars().filter(|c| !c.is_control()).take(260).collect();
        for marker in ["pin=", "password=", "token=", "secret=", "Bearer "] {
            if let Some(pos) = s.find(marker) {
                s.replace_range(pos + marker.len().., "[REDACTED]");
            }
        }
        s
    });
    let rec = kuku_proto::SecurityAuditRecord {
        ts_ms,
        event: event.trim().to_owned(),
        session_id: session_id.trim().to_owned(),
        detail: clean_detail,
    };
    let Ok(mut line) = serde_json::to_string(&rec) else {
        return;
    };
    line.push('\n');
    let _ = std::fs::create_dir_all(data_dir);
    let audit_path = data_dir.join("security_audit.jsonl");
    if let Ok(meta) = std::fs::metadata(&audit_path)
        && meta.len() >= 2 * 1024 * 1024
    {
        let _ = std::fs::rename(&audit_path, data_dir.join("security_audit.jsonl.1"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&audit_path)
        {
            let _ = f.write_all(line.as_bytes());
        }
    }
    #[cfg(not(unix))]
    {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&audit_path)
        {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// Reads the newest `limit` records (newest first) from `<data_dir>/security_audit.jsonl`.
pub fn read_recent_security_audit_records(
    data_dir: &std::path::Path,
    limit: usize,
) -> Vec<kuku_proto::SecurityAuditRecord> {
    let cap = limit.clamp(1, 500);
    let Ok(raw) = std::fs::read_to_string(data_dir.join("security_audit.jsonl")) else {
        return Vec::new();
    };
    let mut out: Vec<kuku_proto::SecurityAuditRecord> = raw
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<kuku_proto::SecurityAuditRecord>(l.trim()).ok())
        .take(cap)
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.ts_ms));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x25519_chacha20_e2ee_roundtrip_and_mitm_pin_binding_defense() {
        let (c_hs, c_init) = E2eeClientHandshake::start().unwrap();
        let (h_reply, mut h_rx, mut h_tx, h_tid) = accept_client_e2ee_init(&c_init).unwrap();
        let (mut c_tx, mut c_rx, c_tid) = c_hs.finish(&h_reply).unwrap();
        assert_eq!(c_tid, h_tid);

        let sealed = c_tx.seal(E2EE_INNER_TEXT, b"{\"method\":\"hello\"}").unwrap();
        assert_eq!(sealed[0], E2EE_SEALED_FRAME_MAGIC);
        let (op, plain) = h_rx.open(&sealed).unwrap();
        assert_eq!(op, E2EE_INNER_TEXT);
        assert_eq!(plain, b"{\"method\":\"hello\"}");

        // Replay of the exact same frame must be rejected by monotonic seq check
        assert!(h_rx.open(&sealed).is_err());

        // Tampered byte must be rejected by Poly1305 tag check
        let mut sealed2 = h_tx.seal(E2EE_INNER_BINARY, &[1, 2, 3, 4]).unwrap();
        let last = sealed2.len() - 1;
        sealed2[last] ^= 0x55;
        assert!(c_rx.open(&sealed2).is_err());

        // Valid PIN & formatted dynamic token proofs verify cleanly on the authentic transcript
        let pin_proof = compute_pin_channel_binding(&c_tid, "My-Pin-8899");
        assert!(verify_exact_pin_channel_binding(&h_tid, &pin_proof, "My-Pin-8899"));
        assert!(!verify_exact_pin_channel_binding(&h_tid, &pin_proof, "Wrong-Pin"));

        let tok_proof = compute_pin_channel_binding(&c_tid, "7f3-k9a");
        assert!(verify_dynamic_token_channel_binding(&h_tid, &tok_proof, "7F3K9A"));

        // Simulated active X25519 MITM relay: client<->mitm has tid_1, mitm<->host has tid_2 != tid_1.
        let (mitm_hs, mitm_init) = E2eeClientHandshake::start().unwrap();
        let (h2_reply, _, _, h2_tid) = accept_client_e2ee_init(&mitm_init).unwrap();
        let (_, _, mitm_tid) = mitm_hs.finish(&h2_reply).unwrap();
        assert_eq!(mitm_tid, h2_tid);
        assert_ne!(c_tid, h2_tid);
        assert!(
            !verify_exact_pin_channel_binding(&h2_tid, &pin_proof, "My-Pin-8899"),
            "active MITM relay forwarding client's proof onto second X25519 leg MUST fail!"
        );

        assert_eq!(
            derive_media_relay_ws_url("ws://198.51.100.42:17690/v1/relay/sess-123?role=controller&token=abc"),
            Some("ws://198.51.100.42:17690/v1/relay/sess-123__media?role=controller&token=abc".into())
        );
        assert_eq!(
            derive_media_relay_ws_url("ws://198.51.100.42:17690/v1/relay/sess-123__media?role=host"),
            None
        );
        let (cb, hb, mut m_tx, mut m_rx) = derive_media_channel_ciphers(&c_tid).unwrap();
        assert!(constant_time_eq_34(&cb, &cb));
        assert!(!constant_time_eq_34(&cb, &hb));
        let m_sealed = m_tx.seal(E2EE_INNER_BINARY, &[0x01, 0xaa, 0xbb]).unwrap();
        let (m_op, m_plain) = m_rx.open(&m_sealed).unwrap();
        assert_eq!(m_op, E2EE_INNER_BINARY);
        assert_eq!(m_plain, vec![0x01, 0xaa, 0xbb]);
    }

    #[test]
    fn e2ee_guards_nonce_exhaustion_key_reflection_zero_transcript_and_lane_bounds() {
        let (c_hs, c_init) = E2eeClientHandshake::start().unwrap();
        // Reflected client public key as host response (`[0x7E, 0x02, client_pub]`) must fail!
        let mut reflected = c_init;
        reflected[1] = E2EE_HANDSHAKE_HOST_ACCEPT;
        assert!(c_hs.finish(&reflected).is_err());

        // Sequence counter at `u64::MAX - 1` seals & opens its final frame, then exhausts cleanly at `u64::MAX`
        let (c_hs2, c_init2) = E2eeClientHandshake::start().unwrap();
        let (h_reply2, mut h_rx2, _, tid2) = accept_client_e2ee_init(&c_init2).unwrap();
        let (mut c_tx2, _, _) = c_hs2.finish(&h_reply2).unwrap();
        c_tx2.set_seq_for_test(u64::MAX - 1);
        h_rx2.set_seq_for_test(u64::MAX - 1);
        let last_frame = c_tx2.seal(E2EE_INNER_BINARY, &[0x42]).unwrap();
        let (_, opened) = h_rx2.open(&last_frame).unwrap();
        assert_eq!(opened, vec![0x42]);
        assert!(c_tx2.seal(E2EE_INNER_BINARY, &[0x43]).is_err());

        // All-zero transcript ID and out-of-range media lane (`>= 16`) must be rejected
        let zero_tid = [0u8; 32];
        assert!(compute_pin_channel_binding(&zero_tid, "123456").is_empty());
        assert!(!verify_exact_pin_channel_binding(
            &zero_tid,
            &"a".repeat(64),
            "123456",
        ));
        assert!(derive_media_lane_ciphers(&zero_tid, 0).is_err());
        assert!(derive_media_lane_ciphers(&tid2, 16).is_err());
        assert!(derive_media_lane_ciphers(&tid2, 15).is_ok());
    }
}
