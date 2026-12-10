//! Pure-Rust zero-JS-import WASM protocol & E2EE micro-kernel for `web-remote.kukuvm.com`
//! (`docs/19-KUKU-WEB-REMOTE-CONTROLLER-ARCHITECTURE.md` §2).
//!
//! Provides 100% byte-identical wire interoperability with `kuku_remote::e2ee` (`ring`):
//! - RFC 7748 `X25519` ephemeral key exchange (`[0x7E, 0x01, pub32]` / `[0x7E, 0x02, pub32]`)
//! - RFC 5869 `HKDF-SHA256` directional key & `transcript_id` derivation + `0..16` media lane derivation
//! - RFC 8439 `ChaCha20-Poly1305` unidirectional AEAD stream cipher (`[0x7F, seq_le(8B), op(1B), ct..., tag(16B)]`)
//! - `HMAC-SHA256` channel-bound PIN/token proofs & `Ed25519` controller/host transcript signatures
//! - `ZlibRgb565` / `ZlibRgb565Delta` / `ZlibRgba` / `RawRgba` software fallback video decoding
//! - Incremental `SHA-256` & pure-Rust `.apk` / `.apks` inspection via `kuku-apk`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;

use curve25519_dalek::montgomery::MontgomeryPoint;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use flate2::read::ZlibDecoder;
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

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

const HOST_TRANSCRIPT_SIG_DOMAIN: &[u8] = b"kuku-host-id-v1:";
const CTRL_TRANSCRIPT_SIG_DOMAIN: &[u8] = b"kuku-ctrl-auth-v2:";
const OP_VIDEO_FRAME: u8 = 0x10;
const VIDEO_HEADER_LEN: usize = 24;

// =============================================================================
// 1. RFC 2104 HMAC-SHA256 & RFC 5869 HKDF-SHA256
// =============================================================================

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    k_block.zeroize();

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out_digest = outer.finalize();

    let mut out = [0u8; 32];
    out.copy_from_slice(&out_digest);
    out
}

pub fn hkdf_sha256_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    hmac_sha256(salt, ikm)
}

pub fn hkdf_sha256_expand_32(prk: &[u8; 32], info: &[u8]) -> [u8; 32] {
    let mut input = Vec::with_capacity(info.len() + 1);
    input.extend_from_slice(info);
    input.push(0x01);
    hmac_sha256(prk, &input)
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(raw: &str) -> Result<Vec<u8>, String> {
    let clean = raw.trim();
    if !clean.len().is_multiple_of(2) {
        return Err("odd-length hex string".into());
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    let bytes = clean.as_bytes();
    for &pair in bytes.as_chunks::<2>().0 {
        let hi = decode_hex_nibble(pair[0]).ok_or_else(|| "invalid hex character".to_owned())?;
        let lo = decode_hex_nibble(pair[1]).ok_or_else(|| "invalid hex character".to_owned())?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// =============================================================================
// 2. RFC 8439 ChaCha20-Poly1305 AEAD (Constant-Time Pure Rust)
// =============================================================================

#[inline]
fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(16);

    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(12);

    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(8);

    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        let off = i * 4;
        state[4 + i] = u32::from_le_bytes([key[off], key[off + 1], key[off + 2], key[off + 3]]);
    }
    state[12] = counter;
    state[13] = u32::from_le_bytes([nonce[0], nonce[1], nonce[2], nonce[3]]);
    state[14] = u32::from_le_bytes([nonce[4], nonce[5], nonce[6], nonce[7]]);
    state[15] = u32::from_le_bytes([nonce[8], nonce[9], nonce[10], nonce[11]]);

    let mut working = state;
    for _ in 0..10 {
        quarter_round(&mut working, 0, 4, 8, 12);
        quarter_round(&mut working, 1, 5, 9, 13);
        quarter_round(&mut working, 2, 6, 10, 14);
        quarter_round(&mut working, 3, 7, 11, 15);

        quarter_round(&mut working, 0, 5, 10, 15);
        quarter_round(&mut working, 1, 6, 11, 12);
        quarter_round(&mut working, 2, 7, 8, 13);
        quarter_round(&mut working, 3, 4, 9, 14);
    }

    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = working[i].wrapping_add(state[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    working.zeroize();
    state.zeroize();
    out
}

fn chacha20_xor_in_place(key: &[u8; 32], initial_counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    let mut counter = initial_counter;
    for chunk in data.chunks_mut(64) {
        let mut ks = chacha20_block(key, counter, nonce);
        for (dst, &k) in chunk.iter_mut().zip(ks.iter()) {
            *dst ^= k;
        }
        ks.zeroize();
        counter = counter.wrapping_add(1);
    }
}

/// Constant-time 26-bit limb Poly1305 authenticator (RFC 8439 §2.5, Donna 32/64 algorithm).
struct Poly1305State {
    r: [u64; 5],
    h: [u64; 5],
    pad: [u32; 4],
}

impl Poly1305State {
    fn new(key: &[u8; 32]) -> Self {
        let t0 = u32::from_le_bytes([key[0], key[1], key[2], key[3]]) as u64;
        let t1 = u32::from_le_bytes([key[4], key[5], key[6], key[7]]) as u64;
        let t2 = u32::from_le_bytes([key[8], key[9], key[10], key[11]]) as u64;
        let t3 = u32::from_le_bytes([key[12], key[13], key[14], key[15]]) as u64;

        let r0 = t0 & 0x03ff_ffff;
        let r1 = ((t0 >> 26) | (t1 << 6)) & 0x03ff_ff03;
        let r2 = ((t1 >> 20) | (t2 << 12)) & 0x03ff_c0ff;
        let r3 = ((t2 >> 14) | (t3 << 18)) & 0x03f0_3fff;
        let r4 = (t3 >> 8) & 0x000f_ffff;

        let pad = [
            u32::from_le_bytes([key[16], key[17], key[18], key[19]]),
            u32::from_le_bytes([key[20], key[21], key[22], key[23]]),
            u32::from_le_bytes([key[24], key[25], key[26], key[27]]),
            u32::from_le_bytes([key[28], key[29], key[30], key[31]]),
        ];

        Self {
            r: [r0, r1, r2, r3, r4],
            h: [0; 5],
            pad,
        }
    }

    fn process_block(&mut self, block: &[u8; 16], hibit: u64) {
        let r0 = self.r[0];
        let r1 = self.r[1];
        let r2 = self.r[2];
        let r3 = self.r[3];
        let r4 = self.r[4];

        let s1 = r1 * 5;
        let s2 = r2 * 5;
        let s3 = r3 * 5;
        let s4 = r4 * 5;

        let t0 = u32::from_le_bytes([block[0], block[1], block[2], block[3]]) as u64;
        let t1 = u32::from_le_bytes([block[4], block[5], block[6], block[7]]) as u64;
        let t2 = u32::from_le_bytes([block[8], block[9], block[10], block[11]]) as u64;
        let t3 = u32::from_le_bytes([block[12], block[13], block[14], block[15]]) as u64;

        let mut h0 = self.h[0] + (t0 & 0x03ff_ffff);
        let mut h1 = self.h[1] + (((t0 >> 26) | (t1 << 6)) & 0x03ff_ffff);
        let mut h2 = self.h[2] + (((t1 >> 20) | (t2 << 12)) & 0x03ff_ffff);
        let mut h3 = self.h[3] + (((t2 >> 14) | (t3 << 18)) & 0x03ff_ffff);
        let mut h4 = self.h[4] + (t3 >> 8) + (hibit << 24);

        let d0 = h0 * r0 + h1 * s4 + h2 * s3 + h3 * s2 + h4 * s1;
        let mut d1 = h0 * r1 + h1 * r0 + h2 * s4 + h3 * s3 + h4 * s2;
        let mut d2 = h0 * r2 + h1 * r1 + h2 * r0 + h3 * s4 + h4 * s3;
        let mut d3 = h0 * r3 + h1 * r2 + h2 * r1 + h3 * r0 + h4 * s4;
        let mut d4 = h0 * r4 + h1 * r3 + h2 * r2 + h3 * r1 + h4 * r0;

        let mut c = d0 >> 26;
        h0 = d0 & 0x03ff_ffff;
        d1 += c;
        c = d1 >> 26;
        h1 = d1 & 0x03ff_ffff;
        d2 += c;
        c = d2 >> 26;
        h2 = d2 & 0x03ff_ffff;
        d3 += c;
        c = d3 >> 26;
        h3 = d3 & 0x03ff_ffff;
        d4 += c;
        c = d4 >> 26;
        h4 = d4 & 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;

        self.h = [h0, h1, h2, h3, h4];
    }

    fn update_padded(&mut self, data: &[u8]) {
        for chunk in data.chunks(16) {
            let mut block = [0u8; 16];
            block[..chunk.len()].copy_from_slice(chunk);
            self.process_block(&block, 1);
        }
    }

    fn finalize(mut self) -> [u8; 16] {
        let mut h0 = self.h[0];
        let mut h1 = self.h[1];
        let mut h2 = self.h[2];
        let mut h3 = self.h[3];
        let mut h4 = self.h[4];

        let mut c = h1 >> 26;
        h1 &= 0x03ff_ffff;
        h2 += c;
        c = h2 >> 26;
        h2 &= 0x03ff_ffff;
        h3 += c;
        c = h3 >> 26;
        h3 &= 0x03ff_ffff;
        h4 += c;
        c = h4 >> 26;
        h4 &= 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;

        // Compute h + 5 and select h - (2^130 - 5) if h >= 2^130 - 5
        let mut g0 = h0.wrapping_add(5);
        c = g0 >> 26;
        g0 &= 0x03ff_ffff;
        let mut g1 = h1.wrapping_add(c);
        c = g1 >> 26;
        g1 &= 0x03ff_ffff;
        let mut g2 = h2.wrapping_add(c);
        c = g2 >> 26;
        g2 &= 0x03ff_ffff;
        let mut g3 = h3.wrapping_add(c);
        c = g3 >> 26;
        g3 &= 0x03ff_ffff;
        let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);

        // If g4 top bit is 0, h >= 2^130 - 5 -> mask = all 1s; else mask = 0
        let mask = (g4 >> 63).wrapping_sub(1);
        h0 = (h0 & !mask) | (g0 & mask);
        h1 = (h1 & !mask) | (g1 & mask);
        h2 = (h2 & !mask) | (g2 & mask);
        h3 = (h3 & !mask) | (g3 & mask);
        h4 = (h4 & !mask) | (g4 & mask);

        let w0 = ((h0) | (h1 << 26)) & 0xffff_ffff;
        let w1 = ((h1 >> 6) | (h2 << 20)) & 0xffff_ffff;
        let w2 = ((h2 >> 12) | (h3 << 14)) & 0xffff_ffff;
        let w3 = ((h3 >> 18) | (h4 << 8)) & 0xffff_ffff;

        let mut f = w0 + (self.pad[0] as u64);
        let out0 = (f as u32).to_le_bytes();
        f = w1 + (self.pad[1] as u64) + (f >> 32);
        let out1 = (f as u32).to_le_bytes();
        f = w2 + (self.pad[2] as u64) + (f >> 32);
        let out2 = (f as u32).to_le_bytes();
        f = w3 + (self.pad[3] as u64) + (f >> 32);
        let out3 = (f as u32).to_le_bytes();

        self.r.zeroize();
        self.h.zeroize();
        self.pad.zeroize();

        let mut tag = [0u8; 16];
        tag[0..4].copy_from_slice(&out0);
        tag[4..8].copy_from_slice(&out1);
        tag[8..12].copy_from_slice(&out2);
        tag[12..16].copy_from_slice(&out3);
        tag
    }
}

fn poly1305_aead_tag(otk: &[u8; 32], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    let mut mac = Poly1305State::new(otk);
    mac.update_padded(aad);
    mac.update_padded(ciphertext);
    let mut lens = [0u8; 16];
    lens[..8].copy_from_slice(&(aad.len() as u64).to_le_bytes());
    lens[8..16].copy_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    mac.process_block(&lens, 1);
    mac.finalize()
}

pub fn chacha20_poly1305_seal_in_place(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    in_out: &mut [u8],
) -> [u8; 16] {
    let mut block0 = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&block0[..32]);
    block0.zeroize();

    chacha20_xor_in_place(key, 1, nonce, in_out);
    let tag = poly1305_aead_tag(&otk, aad, in_out);
    otk.zeroize();
    tag
}

pub fn chacha20_poly1305_open_in_place(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    ciphertext: &mut [u8],
    tag: &[u8; 16],
) -> Result<(), String> {
    let mut block0 = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&block0[..32]);
    block0.zeroize();

    let expected = poly1305_aead_tag(&otk, aad, ciphertext);
    otk.zeroize();
    if expected.ct_eq(tag).unwrap_u8() != 1 {
        return Err("E2EE authentication tag mismatch (tampered relay packet)".into());
    }
    chacha20_xor_in_place(key, 1, nonce, ciphertext);
    Ok(())
}

// =============================================================================
// 3. KRP v1 E2EE Session, Media Lanes & Software RGB565 Decoder
// =============================================================================

pub struct WebKrpHalfCipher {
    key: [u8; 32],
    seq: u64,
}

impl Drop for WebKrpHalfCipher {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl WebKrpHalfCipher {
    pub fn from_raw_key(raw: &[u8; 32]) -> Self {
        Self { key: *raw, seq: 0 }
    }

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

        let mut nonce = [0u8; 12];
        nonce[4..12].copy_from_slice(&seq.to_le_bytes());

        let mut aad = [0u8; E2EE_HEADER_LEN];
        aad[0] = E2EE_SEALED_FRAME_MAGIC;
        aad[1..9].copy_from_slice(&seq.to_le_bytes());
        aad[9] = inner_opcode;

        out.clear();
        out.reserve(E2EE_HEADER_LEN + plaintext.len() + E2EE_TAG_LEN);
        out.extend_from_slice(&aad);
        out.extend_from_slice(plaintext);

        let tag = chacha20_poly1305_seal_in_place(&self.key, &nonce, &aad, &mut out[E2EE_HEADER_LEN..]);
        out.extend_from_slice(&tag);
        Ok(())
    }

    pub fn open_into(&mut self, frame: &[u8], out: &mut Vec<u8>) -> Result<u8, String> {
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
        let aad = &frame[..E2EE_HEADER_LEN];
        let ct_end = frame.len() - E2EE_TAG_LEN;
        let mut tag = [0u8; E2EE_TAG_LEN];
        tag.copy_from_slice(&frame[ct_end..]);

        let mut nonce = [0u8; 12];
        nonce[4..12].copy_from_slice(&wire_seq.to_le_bytes());

        out.clear();
        out.extend_from_slice(&frame[E2EE_HEADER_LEN..ct_end]);
        if let Err(e) = chacha20_poly1305_open_in_place(&self.key, &nonce, aad, out, &tag) {
            out.clear();
            return Err(e);
        }
        self.seq = next_seq;
        Ok(inner_opcode)
    }
}

fn is_all_zero_32(buf: &[u8; 32]) -> bool {
    buf.ct_eq(&[0u8; 32]).unwrap_u8() == 1
}

pub type DirectionalKeys = ([u8; 32], [u8; 32], [u8; 32]);
pub type MediaBindPair = ([u8; E2EE_HANDSHAKE_LEN], [u8; E2EE_HANDSHAKE_LEN]);

pub fn derive_directional_keys(
    shared_secret: &[u8; 32],
    client_pub: &[u8; 32],
    host_pub: &[u8; 32],
) -> Result<DirectionalKeys, String> {
    if is_all_zero_32(shared_secret) {
        return Err("X25519 rejected low-order peer public key".into());
    }
    if client_pub.ct_eq(host_pub).unwrap_u8() == 1 {
        return Err("E2EE key reflection detected (client_pub == host_pub)".into());
    }
    let mut salt_material = Vec::with_capacity(22 + 64);
    salt_material.extend_from_slice(b"kuku-krp-e2ee-v1-salt:");
    salt_material.extend_from_slice(client_pub);
    salt_material.extend_from_slice(host_pub);
    let prk = hkdf_sha256_extract(&salt_material, shared_secret);

    let c2h = hkdf_sha256_expand_32(&prk, b"kuku-krp-e2ee-v1-c2h");
    let h2c = hkdf_sha256_expand_32(&prk, b"kuku-krp-e2ee-v1-h2c");
    let transcript_id = hkdf_sha256_expand_32(&prk, b"kuku-krp-e2ee-v1-transcript");
    Ok((c2h, h2c, transcript_id))
}

pub struct WebKrpSession {
    ephemeral_priv: Option<[u8; 32]>,
    client_pub: [u8; 32],
    tx: Option<WebKrpHalfCipher>,
    rx: Option<WebKrpHalfCipher>,
    transcript_id: Option<[u8; 32]>,
    media_rx: HashMap<u8, WebKrpHalfCipher>,
    prev_rgb565: Option<(u32, u32, Vec<u8>)>,
}

impl Drop for WebKrpSession {
    fn drop(&mut self) {
        if let Some(ref mut sk) = self.ephemeral_priv {
            sk.zeroize();
        }
    }
}

impl WebKrpSession {
    pub fn start(random_seed_32: &[u8; 32]) -> (Self, [u8; E2EE_HANDSHAKE_LEN]) {
        let pub_pt = MontgomeryPoint::mul_base_clamped(*random_seed_32);
        let client_pub = pub_pt.to_bytes();
        let mut init_frame = [0u8; E2EE_HANDSHAKE_LEN];
        init_frame[0] = E2EE_HANDSHAKE_MAGIC;
        init_frame[1] = E2EE_HANDSHAKE_CLIENT_INIT;
        init_frame[2..34].copy_from_slice(&client_pub);
        (
            Self {
                ephemeral_priv: Some(*random_seed_32),
                client_pub,
                tx: None,
                rx: None,
                transcript_id: None,
                media_rx: HashMap::new(),
                prev_rgb565: None,
            },
            init_frame,
        )
    }

    pub fn finish_handshake(&mut self, host_accept_frame: &[u8]) -> Result<[u8; 32], String> {
        if host_accept_frame.len() != E2EE_HANDSHAKE_LEN
            || host_accept_frame[0] != E2EE_HANDSHAKE_MAGIC
            || host_accept_frame[1] != E2EE_HANDSHAKE_HOST_ACCEPT
        {
            return Err("invalid E2EE host handshake response".into());
        }
        let mut priv_scalar = self
            .ephemeral_priv
            .take()
            .ok_or_else(|| "E2EE handshake already finalized".to_owned())?;
        let mut host_pub = [0u8; 32];
        host_pub.copy_from_slice(&host_accept_frame[2..34]);
        let mut shared = MontgomeryPoint(host_pub).mul_clamped(priv_scalar).to_bytes();
        priv_scalar.zeroize();

        let res = derive_directional_keys(&shared, &self.client_pub, &host_pub);
        shared.zeroize();
        let (mut c2h, mut h2c, tid) = res?;
        self.tx = Some(WebKrpHalfCipher::from_raw_key(&c2h));
        self.rx = Some(WebKrpHalfCipher::from_raw_key(&h2c));
        c2h.zeroize();
        h2c.zeroize();
        self.transcript_id = Some(tid);
        Ok(tid)
    }

    pub fn init_media_lane(&mut self, lane_idx: u8) -> Result<MediaBindPair, String> {
        if lane_idx >= 16 {
            return Err(format!("invalid E2EE media lane index {lane_idx}"));
        }
        let tid = self
            .transcript_id
            .as_ref()
            .ok_or_else(|| "primary E2EE session not yet established".to_owned())?;
        if is_all_zero_32(tid) {
            return Err("refusing to derive media lane keys from all-zero transcript_id".into());
        }
        let prk = hkdf_sha256_extract(b"kuku-krp-e2ee-v1-media-salt", tid);
        let (mut media_h2c_key, c_mac, h_mac) = if lane_idx == 0 {
            (
                hkdf_sha256_expand_32(&prk, b"kuku-krp-e2ee-v1-media-h2c"),
                hkdf_sha256_expand_32(&prk, b"kuku-krp-e2ee-v1-media-cbind"),
                hkdf_sha256_expand_32(&prk, b"kuku-krp-e2ee-v1-media-hbind"),
            )
        } else {
            (
                hkdf_sha256_expand_32(&prk, format!("kuku-krp-e2ee-v2-media-h2c-{lane_idx}").as_bytes()),
                hkdf_sha256_expand_32(&prk, format!("kuku-krp-e2ee-v2-media-cbind-{lane_idx}").as_bytes()),
                hkdf_sha256_expand_32(&prk, format!("kuku-krp-e2ee-v2-media-hbind-{lane_idx}").as_bytes()),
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

        self.media_rx
            .insert(lane_idx, WebKrpHalfCipher::from_raw_key(&media_h2c_key));
        media_h2c_key.zeroize();
        Ok((client_bind, host_bind))
    }

    pub fn decode_rgb_video_into(&mut self, packet: &[u8], out: &mut Vec<u8>) -> Result<(), String> {
        if packet.len() < VIDEO_HEADER_LEN || packet[0] != OP_VIDEO_FRAME {
            return Err("invalid video packet header".into());
        }
        let codec = packet[1];
        let width = u32::from_le_bytes([packet[8], packet[9], packet[10], packet[11]]);
        let height = u32::from_le_bytes([packet[12], packet[13], packet[14], packet[15]]);
        let seq = u32::from_le_bytes([packet[16], packet[17], packet[18], packet[19]]);
        let payload_len = u32::from_le_bytes([packet[20], packet[21], packet[22], packet[23]]) as usize;
        if packet.len() < VIDEO_HEADER_LEN + payload_len {
            return Err("truncated video payload".into());
        }
        if width == 0 || height == 0 || width > 16384 || height > 16384 {
            return Err("invalid video dimensions".into());
        }
        let expected_rgba = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| "video dimensions overflow".to_owned())?;
        let body = &packet[VIDEO_HEADER_LEN..VIDEO_HEADER_LEN + payload_len];

        out.clear();
        out.reserve(12 + expected_rgba);
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&seq.to_le_bytes());

        match codec {
            1 => {
                // RawRgba
                if body.len() != expected_rgba {
                    out.clear();
                    return Err("RawRgba length mismatch".into());
                }
                out.extend_from_slice(body);
            }
            2 => {
                // ZlibRgba
                ZlibDecoder::new(body)
                    .take((expected_rgba as u64) + 1)
                    .read_to_end(out)
                    .map_err(|_| "ZlibRgba inflate failed".to_owned())?;
                if out.len() != 12 + expected_rgba {
                    out.clear();
                    return Err("ZlibRgba inflated length mismatch".into());
                }
            }
            6 => {
                // ZlibRgb565
                let expected_565 = expected_rgba / 2;
                let mut buf565 = Vec::with_capacity(expected_565);
                ZlibDecoder::new(body)
                    .take((expected_565 as u64) + 1)
                    .read_to_end(&mut buf565)
                    .map_err(|_| "ZlibRgb565 inflate failed".to_owned())?;
                if buf565.len() != expected_565 {
                    out.clear();
                    return Err("ZlibRgb565 length mismatch".into());
                }
                append_rgb565_as_rgba(&buf565, out);
                self.prev_rgb565 = Some((width, height, buf565));
            }
            7 => {
                // ZlibRgb565Delta
                let expected_565 = expected_rgba / 2;
                let mut delta = Vec::with_capacity(expected_565);
                ZlibDecoder::new(body)
                    .take((expected_565 as u64) + 1)
                    .read_to_end(&mut delta)
                    .map_err(|_| "ZlibRgb565Delta inflate failed".to_owned())?;
                if delta.len() != expected_565 {
                    out.clear();
                    return Err("ZlibRgb565Delta length mismatch".into());
                }
                let Some((pw, ph, ref mut prev)) = self.prev_rgb565 else {
                    out.clear();
                    return Err("NEED_KEYFRAME".into());
                };
                if pw != width || ph != height || prev.len() != delta.len() {
                    out.clear();
                    return Err("NEED_KEYFRAME".into());
                }
                for (p, &d) in prev.iter_mut().zip(delta.iter()) {
                    *p ^= d;
                }
                append_rgb565_as_rgba(prev, out);
            }
            other => {
                out.clear();
                return Err(format!("unsupported software RGB codec {other}"));
            }
        }
        Ok(())
    }
}

fn append_rgb565_as_rgba(rgb565: &[u8], dst_vec: &mut Vec<u8>) {
    for &pair in rgb565.as_chunks::<2>().0 {
        let px = u16::from_le_bytes([pair[0], pair[1]]);
        let r5 = ((px >> 11) & 0x1f) as u8;
        let g6 = ((px >> 5) & 0x3f) as u8;
        let b5 = (px & 0x1f) as u8;
        let r = (r5 << 3) | (r5 >> 2);
        let g = (g6 << 2) | (g6 >> 4);
        let b = (b5 << 3) | (b5 >> 2);
        dst_vec.extend_from_slice(&[r, g, b, 0xff]);
    }
}

// =============================================================================
// 4. Stateless Crypto & APK Helpers
// =============================================================================

fn normalize_dynamic_token_secret(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn compute_pin_channel_binding(transcript_id: &[u8; 32], raw_secret: &str) -> String {
    let exact = raw_secret.trim();
    if exact.is_empty() || is_all_zero_32(transcript_id) {
        return String::new();
    }
    let mac_exact = hex_encode(&hmac_sha256(transcript_id, exact.as_bytes()));
    let norm = normalize_dynamic_token_secret(exact);
    if !norm.is_empty() && norm != exact {
        let mac_norm = hex_encode(&hmac_sha256(transcript_id, norm.as_bytes()));
        format!("{mac_exact}:{mac_norm}")
    } else {
        mac_exact
    }
}

pub fn ctrl_pubkey_hex_from_seed(seed_32: &[u8; 32]) -> String {
    let sk = SigningKey::from_bytes(seed_32);
    hex_encode(sk.verifying_key().as_bytes())
}

pub fn ctrl_sign_transcript(seed_32: &[u8; 32], transcript_id: &[u8; 32], client_id: &str) -> String {
    let sk = SigningKey::from_bytes(seed_32);
    let clean_cid = client_id.trim();
    let mut msg = Vec::with_capacity(CTRL_TRANSCRIPT_SIG_DOMAIN.len() + 32 + 1 + clean_cid.len());
    msg.extend_from_slice(CTRL_TRANSCRIPT_SIG_DOMAIN);
    msg.extend_from_slice(transcript_id);
    msg.push(b':');
    msg.extend_from_slice(clean_cid.as_bytes());
    let sig = sk.sign(&msg);
    hex_encode(&sig.to_bytes())
}

pub fn verify_host_transcript_signature(
    pubkey_hex: &str,
    transcript_id: &[u8; 32],
    sig_hex: &str,
) -> bool {
    if is_all_zero_32(transcript_id) {
        return false;
    }
    let Ok(pk_vec) = hex_decode(pubkey_hex) else {
        return false;
    };
    let Ok(sig_vec) = hex_decode(sig_hex) else {
        return false;
    };
    let Ok(pk_arr): Result<[u8; 32], _> = pk_vec.try_into() else {
        return false;
    };
    let Ok(sig_arr): Result<[u8; 64], _> = sig_vec.try_into() else {
        return false;
    };
    let Ok(vk) = VerifyingKey::from_bytes(&pk_arr) else {
        return false;
    };
    let sig = Signature::from_bytes(&sig_arr);
    let mut msg = [0u8; HOST_TRANSCRIPT_SIG_DOMAIN.len() + 32];
    msg[..HOST_TRANSCRIPT_SIG_DOMAIN.len()].copy_from_slice(HOST_TRANSCRIPT_SIG_DOMAIN);
    msg[HOST_TRANSCRIPT_SIG_DOMAIN.len()..].copy_from_slice(transcript_id);
    vk.verify(&msg, &sig).is_ok()
}

pub fn ed25519_pubkey_fingerprint(pubkey_hex: &str) -> String {
    let Ok(raw) = hex_decode(pubkey_hex) else {
        return "INVALID-KEY".to_owned();
    };
    if raw.len() != 32 {
        return "INVALID-KEY".to_owned();
    }
    let digest = Sha256::digest(&raw);
    let h = hex_encode(&digest[..6]).to_ascii_uppercase();
    format!("{}-{}-{}", &h[0..4], &h[4..8], &h[8..12])
}

#[derive(Serialize)]
struct WebPackagePreviewDto {
    path: String,
    file_name: String,
    size_bytes: u64,
    sha256: String,
    is_split_bundle: bool,
    split_count: usize,
    package_name: String,
    app_label: String,
    version_name: String,
    version_code: u32,
    arm64_compatible: bool,
    is_game: bool,
    native_abis: Vec<String>,
    recommended_orientation: String,
    icon_data_url: Option<String>,
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn inspect_apk_to_json(bytes: &[u8], file_name: &str, virtual_path: &str) -> Result<String, String> {
    let pkg = kuku_apk::inspect_package_bytes(bytes, file_name).map_err(|e| e.to_string())?;
    let icon_data_url = match (&pkg.icon_bytes, &pkg.icon_mime) {
        (Some(raw), Some(mime)) if !raw.is_empty() => {
            Some(format!("data:{mime};base64,{}", base64_encode(raw)))
        }
        _ => None,
    };
    let dto = WebPackagePreviewDto {
        path: virtual_path.to_owned(),
        file_name: pkg.file_name,
        size_bytes: pkg.size_bytes,
        sha256: pkg.sha256,
        is_split_bundle: pkg.is_split_bundle,
        split_count: pkg.split_count,
        package_name: pkg.package_name,
        app_label: pkg.app_label,
        version_name: pkg.version_name,
        version_code: pkg.version_code,
        arm64_compatible: pkg.arm64_compatible,
        is_game: pkg.is_game,
        native_abis: pkg.native_abis,
        recommended_orientation: pkg.recommended_orientation,
        icon_data_url,
    };
    serde_json::to_string(&dto).map_err(|e| e.to_string())
}

// =============================================================================
// 5. Flat C-ABI WASM Exports (Zero External JS Imports)
// =============================================================================

struct WasmRuntimeTable {
    next_session_id: u32,
    sessions: HashMap<u32, WebKrpSession>,
    next_hash_id: u32,
    hashers: HashMap<u32, Sha256>,
    out_buf: Vec<u8>,
}

impl Default for WasmRuntimeTable {
    fn default() -> Self {
        Self {
            next_session_id: 1,
            sessions: HashMap::new(),
            next_hash_id: 1,
            hashers: HashMap::new(),
            out_buf: Vec::with_capacity(65536),
        }
    }
}

thread_local! {
    static RT: RefCell<WasmRuntimeTable> = RefCell::new(WasmRuntimeTable::default());
}

fn set_out_bytes(data: &[u8]) {
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        g.out_buf.clear();
        g.out_buf.extend_from_slice(data);
    });
}

fn set_out_str(s: &str) {
    set_out_bytes(s.as_bytes());
}

/// # Safety
/// Standard WASM linear-memory bump/heap allocation paired with [`wasm_free`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::NonNull::<u8>::dangling().as_ptr();
    }
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// # Safety
/// `ptr` and `cap` must match a prior [`wasm_alloc`] call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, cap: usize) {
    if cap == 0 || ptr.is_null() {
        return;
    }
    drop(unsafe { Vec::from_raw_parts(ptr, 0, cap) });
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_result_ptr() -> *const u8 {
    RT.with(|rt| rt.borrow().out_buf.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_result_len() -> usize {
    RT.with(|rt| rt.borrow().out_buf.len())
}

/// # Safety
/// `ptr` must reference `len` valid initialized bytes in WASM linear memory.
unsafe fn slice_from_raw<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// Creates a new client E2EE session from a 32-byte CSPRNG seed, returning `sid (> 0)` and writing
/// the 34-byte `[0x7E, 0x01, client_pub]` handshake init packet into `wasm_result_ptr()`.
///
/// # Safety
/// `seed32_ptr` must point to 32 valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_session_create(seed32_ptr: *const u8) -> u32 {
    let raw = unsafe { slice_from_raw(seed32_ptr, 32) };
    let Ok(seed): Result<[u8; 32], _> = raw.try_into() else {
        set_out_str("invalid 32-byte seed");
        return 0;
    };
    let (sess, init_frame) = WebKrpSession::start(&seed);
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        let sid = g.next_session_id;
        g.next_session_id = g.next_session_id.wrapping_add(1).max(1);
        g.sessions.insert(sid, sess);
        g.out_buf.clear();
        g.out_buf.extend_from_slice(&init_frame);
        sid
    })
}

/// Consumes the host's 34-byte `[0x7E, 0x02, host_pub]` packet. Returns `0` on success (writing
/// the 32-byte `transcript_id` to `wasm_result_ptr()`) or `1` on error.
///
/// # Safety
/// `accept_ptr` must point to `accept_len` valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_session_finish_handshake(
    sid: u32,
    accept_ptr: *const u8,
    accept_len: usize,
) -> u32 {
    let accept = unsafe { slice_from_raw(accept_ptr, accept_len) };
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        let res = match g.sessions.get_mut(&sid) {
            Some(s) => s.finish_handshake(accept),
            None => Err("unknown KRP WASM session id".into()),
        };
        match res {
            Ok(tid) => {
                g.out_buf.clear();
                g.out_buf.extend_from_slice(&tid);
                0
            }
            Err(e) => {
                g.out_buf.clear();
                g.out_buf.extend_from_slice(e.as_bytes());
                1
            }
        }
    })
}

/// Seals `plaintext` onto the session's `c2h` stream cipher. Returns `0` on success.
///
/// # Safety
/// `plain_ptr` must point to `plain_len` valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_session_seal(
    sid: u32,
    inner_op: u8,
    plain_ptr: *const u8,
    plain_len: usize,
) -> u32 {
    let plain = unsafe { slice_from_raw(plain_ptr, plain_len) };
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        let mut tmp = std::mem::take(&mut g.out_buf);
        let res = match g.sessions.get_mut(&sid).and_then(|s| s.tx.as_mut()) {
            Some(tx) => tx.seal_into(inner_op, plain, &mut tmp),
            None => Err("KRP session tx cipher not ready".into()),
        };
        match res {
            Ok(()) => {
                g.out_buf = tmp;
                0
            }
            Err(e) => {
                tmp.clear();
                tmp.extend_from_slice(e.as_bytes());
                g.out_buf = tmp;
                1
            }
        }
    })
}

/// Decrypts a primary `h2c` E2EE frame, returning `inner_opcode as i32` (`1` or `2`) on success,
/// or `-1` on authentication/sequence failure.
///
/// # Safety
/// `frame_ptr` must point to `frame_len` valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_session_open(
    sid: u32,
    frame_ptr: *const u8,
    frame_len: usize,
) -> i32 {
    let frame = unsafe { slice_from_raw(frame_ptr, frame_len) };
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        let mut tmp = std::mem::take(&mut g.out_buf);
        let res = match g.sessions.get_mut(&sid).and_then(|s| s.rx.as_mut()) {
            Some(rx) => rx.open_into(frame, &mut tmp),
            None => Err("KRP session rx cipher not ready".into()),
        };
        match res {
            Ok(op) => {
                g.out_buf = tmp;
                i32::from(op)
            }
            Err(e) => {
                tmp.clear();
                tmp.extend_from_slice(e.as_bytes());
                g.out_buf = tmp;
                -1
            }
        }
    })
}

/// Initializes striped media lane `lane_idx` (`0..16`), writing `client_bind(34B) || expected_host_bind(34B)`
/// (68 bytes) to `wasm_result_ptr()`. Returns `0` on success.
#[unsafe(no_mangle)]
pub extern "C" fn krp_session_init_media_lane(sid: u32, lane_idx: u8) -> u32 {
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        let res = match g.sessions.get_mut(&sid) {
            Some(s) => s.init_media_lane(lane_idx),
            None => Err("unknown KRP session".into()),
        };
        match res {
            Ok((cbind, hbind)) => {
                g.out_buf.clear();
                g.out_buf.extend_from_slice(&cbind);
                g.out_buf.extend_from_slice(&hbind);
                0
            }
            Err(e) => {
                g.out_buf.clear();
                g.out_buf.extend_from_slice(e.as_bytes());
                1
            }
        }
    })
}

/// Decrypts an E2EE frame on media lane `lane_idx`, returning `inner_opcode as i32` or `-1` on error.
///
/// # Safety
/// `frame_ptr` must point to `frame_len` valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_session_open_media(
    sid: u32,
    lane_idx: u8,
    frame_ptr: *const u8,
    frame_len: usize,
) -> i32 {
    let frame = unsafe { slice_from_raw(frame_ptr, frame_len) };
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        let mut tmp = std::mem::take(&mut g.out_buf);
        let res = match g
            .sessions
            .get_mut(&sid)
            .and_then(|s| s.media_rx.get_mut(&lane_idx))
        {
            Some(rx) => rx.open_into(frame, &mut tmp),
            None => Err("media lane rx cipher not initialized".into()),
        };
        match res {
            Ok(op) => {
                g.out_buf = tmp;
                i32::from(op)
            }
            Err(e) => {
                tmp.clear();
                tmp.extend_from_slice(e.as_bytes());
                g.out_buf = tmp;
                -1
            }
        }
    })
}

/// Decodes a `ZlibRgb565` / `ZlibRgb565Delta` / `ZlibRgba` / `RawRgba` `OP_VIDEO_FRAME` into
/// `[width(4B), height(4B), seq(4B), rgba...]` inside `wasm_result_ptr()`. Returns `0` on success.
///
/// # Safety
/// `pkt_ptr` must point to `pkt_len` valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_session_decode_rgb_video(
    sid: u32,
    pkt_ptr: *const u8,
    pkt_len: usize,
) -> u32 {
    let pkt = unsafe { slice_from_raw(pkt_ptr, pkt_len) };
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        let mut tmp = std::mem::take(&mut g.out_buf);
        let res = match g.sessions.get_mut(&sid) {
            Some(s) => s.decode_rgb_video_into(pkt, &mut tmp),
            None => Err("unknown KRP session".into()),
        };
        match res {
            Ok(()) => {
                g.out_buf = tmp;
                0
            }
            Err(e) => {
                tmp.clear();
                tmp.extend_from_slice(e.as_bytes());
                g.out_buf = tmp;
                1
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn krp_session_destroy(sid: u32) {
    RT.with(|rt| {
        rt.borrow_mut().sessions.remove(&sid);
    });
}

/// # Safety
/// `tid32_ptr` must point to 32 bytes; `secret_ptr` must point to `secret_len` UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_compute_pin_binding(
    tid32_ptr: *const u8,
    secret_ptr: *const u8,
    secret_len: usize,
) -> u32 {
    let Ok(tid): Result<[u8; 32], _> = unsafe { slice_from_raw(tid32_ptr, 32) }.try_into() else {
        set_out_str("invalid transcript_id");
        return 1;
    };
    let Ok(secret) = std::str::from_utf8(unsafe { slice_from_raw(secret_ptr, secret_len) }) else {
        set_out_str("invalid UTF-8 secret");
        return 1;
    };
    let bound = compute_pin_channel_binding(&tid, secret);
    set_out_str(&bound);
    0
}

/// # Safety
/// `seed32_ptr` must point to 32 valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_ctrl_pubkey_from_seed(seed32_ptr: *const u8) -> u32 {
    let Ok(seed): Result<[u8; 32], _> = unsafe { slice_from_raw(seed32_ptr, 32) }.try_into() else {
        set_out_str("invalid seed");
        return 1;
    };
    let pk = ctrl_pubkey_hex_from_seed(&seed);
    set_out_str(&pk);
    0
}

/// # Safety
/// `seed32_ptr` and `tid32_ptr` must point to 32 bytes; `cid_ptr` must point to `cid_len` UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_ctrl_sign_transcript(
    seed32_ptr: *const u8,
    tid32_ptr: *const u8,
    cid_ptr: *const u8,
    cid_len: usize,
) -> u32 {
    let Ok(seed): Result<[u8; 32], _> = unsafe { slice_from_raw(seed32_ptr, 32) }.try_into() else {
        set_out_str("invalid seed");
        return 1;
    };
    let Ok(tid): Result<[u8; 32], _> = unsafe { slice_from_raw(tid32_ptr, 32) }.try_into() else {
        set_out_str("invalid transcript_id");
        return 1;
    };
    let Ok(cid) = std::str::from_utf8(unsafe { slice_from_raw(cid_ptr, cid_len) }) else {
        set_out_str("invalid client_id");
        return 1;
    };
    let sig = ctrl_sign_transcript(&seed, &tid, cid);
    set_out_str(&sig);
    0
}

/// Returns `1` if valid, `0` if invalid.
///
/// # Safety
/// Pointers must reference valid slices of the given lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_verify_host_transcript(
    pk_ptr: *const u8,
    pk_len: usize,
    tid32_ptr: *const u8,
    sig_ptr: *const u8,
    sig_len: usize,
) -> u32 {
    let Ok(pk) = std::str::from_utf8(unsafe { slice_from_raw(pk_ptr, pk_len) }) else {
        return 0;
    };
    let Ok(tid): Result<[u8; 32], _> = unsafe { slice_from_raw(tid32_ptr, 32) }.try_into() else {
        return 0;
    };
    let Ok(sig) = std::str::from_utf8(unsafe { slice_from_raw(sig_ptr, sig_len) }) else {
        return 0;
    };
    u32::from(verify_host_transcript_signature(pk, &tid, sig))
}

/// # Safety
/// `pk_ptr` must reference `pk_len` valid UTF-8 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_ed25519_fingerprint(pk_ptr: *const u8, pk_len: usize) -> u32 {
    let Ok(pk) = std::str::from_utf8(unsafe { slice_from_raw(pk_ptr, pk_len) }) else {
        set_out_str("INVALID-KEY");
        return 1;
    };
    set_out_str(&ed25519_pubkey_fingerprint(pk));
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn krp_sha256_create() -> u32 {
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        let hid = g.next_hash_id;
        g.next_hash_id = g.next_hash_id.wrapping_add(1).max(1);
        g.hashers.insert(hid, Sha256::new());
        hid
    })
}

/// # Safety
/// `ptr` must point to `len` valid bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_sha256_update(hid: u32, ptr: *const u8, len: usize) -> u32 {
    let chunk = unsafe { slice_from_raw(ptr, len) };
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        if let Some(h) = g.hashers.get_mut(&hid) {
            h.update(chunk);
            0
        } else {
            1
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn krp_sha256_finalize(hid: u32) -> u32 {
    RT.with(|rt| {
        let mut g = rt.borrow_mut();
        if let Some(h) = g.hashers.remove(&hid) {
            let digest = h.finalize();
            let hex = hex_encode(&digest);
            g.out_buf.clear();
            g.out_buf.extend_from_slice(hex.as_bytes());
            0
        } else {
            g.out_buf.clear();
            g.out_buf.extend_from_slice(b"unknown sha256 state");
            1
        }
    })
}

/// Inspects an `.apk` or `.apks` buffer in memory and writes `LocalPackagePreview` JSON into `wasm_result_ptr()`.
///
/// # Safety
/// All pointers must reference valid slices of their declared lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krp_inspect_apk(
    apk_ptr: *const u8,
    apk_len: usize,
    name_ptr: *const u8,
    name_len: usize,
    path_ptr: *const u8,
    path_len: usize,
) -> u32 {
    let bytes = unsafe { slice_from_raw(apk_ptr, apk_len) };
    let name = std::str::from_utf8(unsafe { slice_from_raw(name_ptr, name_len) }).unwrap_or("app.apk");
    let vpath = std::str::from_utf8(unsafe { slice_from_raw(path_ptr, path_len) }).unwrap_or(name);
    match inspect_apk_to_json(bytes, name, vpath) {
        Ok(json) => {
            set_out_str(&json);
            0
        }
        Err(e) => {
            set_out_str(&e);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc8439_chacha20_poly1305_official_vector() {
        let key: [u8; 32] = [
            0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d,
            0x8e, 0x8f, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b,
            0x9c, 0x9d, 0x9e, 0x9f,
        ];
        let nonce: [u8; 12] = [
            0x07, 0x00, 0x00, 0x00, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47,
        ];
        let aad: [u8; 12] = [
            0x50, 0x51, 0x52, 0x53, 0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
        ];
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let mut buf = plaintext.to_vec();
        let tag = chacha20_poly1305_seal_in_place(&key, &nonce, &aad, &mut buf);
        assert_eq!(
            hex_encode(&tag),
            "1ae10b594f09e26a7e902ecbd0600691",
            "RFC 8439 §2.8.2 tag must match byte-for-byte"
        );
        chacha20_poly1305_open_in_place(&key, &nonce, &aad, &mut buf, &tag).unwrap();
        assert_eq!(&buf, plaintext);
    }

    #[test]
    fn wasm_e2ee_interoperates_byte_for_byte_with_native_ring_host() {
        let seed = [0x42u8; 32];
        let (mut web_sess, client_init) = WebKrpSession::start(&seed);

        // Native host (`ring` X25519 + HKDF-SHA256 + ChaCha20-Poly1305) accepts client_init
        let (host_accept, mut host_rx, mut host_tx, host_tid) =
            kuku_remote::e2ee::accept_client_e2ee_init(&client_init).unwrap();

        let web_tid = web_sess.finish_handshake(&host_accept).unwrap();
        assert_eq!(web_tid, host_tid, "transcript_id must match ring host");

        // 1. Web -> Host (`c2h`) across multiple sizes & monotonic sequence numbers
        let mut sealed = Vec::new();
        for sz in [0usize, 1, 15, 16, 17, 64, 1024, 65537] {
            let msg: Vec<u8> = (0..sz).map(|i| (i & 0xff) as u8).collect();
            web_sess
                .tx
                .as_mut()
                .unwrap()
                .seal_into(E2EE_INNER_BINARY, &msg, &mut sealed)
                .unwrap();
            let (op, plain) = host_rx.open(&sealed).unwrap();
            assert_eq!(op, E2EE_INNER_BINARY);
            assert_eq!(plain, msg);
        }

        // 2. Host -> Web (`h2c`) across multiple sizes + tamper rejection
        let mut opened = Vec::new();
        for sz in [0usize, 7, 16, 63, 64, 65, 4096] {
            let msg: Vec<u8> = (0..sz).map(|i| ((i * 7) & 0xff) as u8).collect();
            let host_frame = host_tx.seal(E2EE_INNER_TEXT, &msg).unwrap();
            let op = web_sess
                .rx
                .as_mut()
                .unwrap()
                .open_into(&host_frame, &mut opened)
                .unwrap();
            assert_eq!(op, E2EE_INNER_TEXT);
            assert_eq!(opened, msg);
        }

        let mut tampered = host_tx.seal(E2EE_INNER_BINARY, b"secret-frame").unwrap();
        let last_idx = tampered.len() - 1;
        tampered[last_idx] ^= 0x01;
        assert!(
            web_sess
                .rx
                .as_mut()
                .unwrap()
                .open_into(&tampered, &mut opened)
                .is_err()
        );

        // 3. Striped media lanes (lane 0 & lane 3) interoperability
        for lane in [0u8, 3u8] {
            let (web_cbind, web_hbind) = web_sess.init_media_lane(lane).unwrap();
            let (native_cbind, native_hbind, mut native_media_tx, _) =
                kuku_remote::e2ee::derive_media_lane_ciphers(&host_tid, lane).unwrap();
            assert_eq!(web_cbind, native_cbind);
            assert_eq!(web_hbind, native_hbind);

            let media_pkt = native_media_tx
                .seal(E2EE_INNER_BINARY, b"h264-annex-b-nalu")
                .unwrap();
            let op = web_sess
                .media_rx
                .get_mut(&lane)
                .unwrap()
                .open_into(&media_pkt, &mut opened)
                .unwrap();
            assert_eq!(op, E2EE_INNER_BINARY);
            assert_eq!(opened, b"h264-annex-b-nalu");
        }

        // 4. PIN channel binding & Ed25519 host/controller transcript signature parity
        assert_eq!(
            compute_pin_channel_binding(&web_tid, "k9f-42m"),
            kuku_remote::e2ee::compute_pin_channel_binding(&host_tid, "k9f-42m")
        );
        let host_kp = kuku_remote::e2ee::HostIdentityKeypair::generate_ephemeral();
        let host_sig = host_kp.sign_transcript(&host_tid);
        assert!(verify_host_transcript_signature(
            &host_kp.pubkey_hex(),
            &web_tid,
            &host_sig
        ));
        assert_eq!(
            ed25519_pubkey_fingerprint(&host_kp.pubkey_hex()),
            kuku_remote::e2ee::ed25519_pubkey_fingerprint(&host_kp.pubkey_hex())
        );
    }
}
