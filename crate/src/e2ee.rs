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

    /// Seals `plaintext` into a reusable `out` buffer (zero per-frame heap allocation on hot video loops):
    /// `[0x7F, seq_le(8B), inner_opcode(1B), ciphertext..., tag(16B)]`.
    pub fn seal_into(
        &mut self,
        inner_opcode: u8,
        plaintext: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let seq = self.seq;
        self.seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| "E2EE sequence counter exhausted".to_owned())?;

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

#[allow(clippy::type_complexity)]
fn derive_directional_keys(
    shared_secret: &[u8],
    client_pub: &[u8; 32],
    host_pub: &[u8; 32],
) -> Result<([u8; 32], [u8; 32], [u8; 32]), String> {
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
    if clean_expected.is_empty() {
        return false;
    }
    let expected_mac = hmac_sha256_hex(transcript_id, clean_expected.as_bytes());
    let first = proof.trim().split(':').next().unwrap_or("");
    constant_time_eq_str(&first.to_ascii_lowercase(), &expected_mac)
}

/// Verifies `proof` against an active 5-minute dynamic token (`expected_upper_alnum_token`).
pub fn verify_dynamic_token_channel_binding(
    transcript_id: &[u8; 32],
    proof: &str,
    expected_token: &str,
) -> bool {
    let clean_tok = normalize_dynamic_token_secret(expected_token);
    if clean_tok.is_empty() {
        return false;
    }
    let expected_mac = hmac_sha256_hex(transcript_id, clean_tok.as_bytes());
    for candidate in proof.trim().split(':').take(2) {
        if constant_time_eq_str(&candidate.to_ascii_lowercase(), &expected_mac) {
            return true;
        }
    }
    false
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
}
