//! Low-latency H.264 Annex-B hardware/native video encoder for `kuku-remote` (`VideoFrameCodec::H264AnnexB`):
//! - **macOS**: Apple `VideoToolbox` (`kVTCompressionPropertyKey_RealTime = true`, zero B-frames,
//!   `DataRateLimits` 1.5x burst smoothing, Baseline AutoLevel).
//! - **Windows**: Microsoft `Media Foundation` (`CLSID_CMSH264EncoderMFT` / `MFT_CATEGORY_VIDEO_ENCODER`,
//!   `CODECAPI_AVLowLatencyMode = VARIANT_TRUE`, zero B-frames, Baseline Annex-B with cached SPS+PPS).
//! - **Other targets** (Android/Linux/iOS controllers): clean no-op stub (Android hosts use `MediaCodec`
//!   Surface encoding via `RemoteHostBackend::latest_h264_frame`).

/// Computes proportional even dimensions `(dst_w, dst_h)` bounded by `max_short_edge_px` on the
/// short edge (`0` = keep native even dimensions within the `4096`-px H.264 hardware encoder/decoder
/// single-axis silicon limit):
/// - `short_cap <= 1088`: bounds long edge to `(short_cap * 16 / 9).min(1920)` so 1080p streams stay
///   strictly within H.264 Level 4.2 (`<= 8,192` macroblocks) across all WebCodecs decoders.
/// - `short_cap > 1088` (Level 5.0/5.1/5.2 `2K` / `4K`): bounds long edge to `(short_cap * 22 / 9).min(4096)`
///   so `3440x1440` (21:9 2K ultrawide) and `3200x1440` (20:9 2K phone) stay `1:1` unscaled at `1440`,
///   and preserves 16:10 2.5K (`2560x1600` WQXGA) `1:1` unscaled whenever `short_cap >= 1440`.
pub fn compute_scaled_even_dims(src_w: u32, src_h: u32, max_short_edge_px: u32) -> (u32, u32) {
    const H264_HW_MAX_AXIS: u32 = 4096;
    let w = src_w.clamp(16, 16_384);
    let h = src_h.clamp(16, 16_384);
    if max_short_edge_px == 0 {
        let long_edge = w.max(h);
        if long_edge <= H264_HW_MAX_AXIS {
            return ((w & !1).max(16), (h & !1).max(16));
        }
        let num = u128::from(H264_HW_MAX_AXIS);
        let den = u128::from(long_edge);
        let dw = ((((u128::from(w) * num + (den / 2)) / den) as u32) & !1)
            .clamp(16, H264_HW_MAX_AXIS);
        let dh = ((((u128::from(h) * num + (den / 2)) / den) as u32) & !1)
            .clamp(16, H264_HW_MAX_AXIS);
        return (dw, dh);
    }
    let short_cap = max_short_edge_px.clamp(160, H264_HW_MAX_AXIS);
    let long_cap = if short_cap <= 1088 {
        // Strict H.264 Level 4.2 ceiling (`120 * 68 = 8,160 <= 8,192` macroblocks)
        (((u64::from(short_cap) * 16) / 9)
            .max(u64::from(short_cap))
            .min(1920)) as u32
    } else {
        (((u64::from(short_cap) * 22) / 9)
            .max(u64::from(short_cap))
            .min(u64::from(H264_HW_MAX_AXIS))) as u32
    };
    let short_edge = w.min(h);
    let long_edge = w.max(h);
    if (short_edge <= short_cap && long_edge <= long_cap)
        || (short_cap >= 1440 && short_edge <= 1600 && long_edge <= 2560)
    {
        return ((w & !1).max(16), (h & !1).max(16));
    }
    // Scale proportionally by the tighter of `short_cap / short_edge` and `long_cap / long_edge`.
    let (num, den) = if u128::from(short_cap) * u128::from(long_edge)
        <= u128::from(long_cap) * u128::from(short_edge)
    {
        (u128::from(short_cap), u128::from(short_edge))
    } else {
        (u128::from(long_cap), u128::from(long_edge))
    };
    let max_even = (long_cap & !1).max(16);
    let dw = ((((u128::from(w) * num + (den / 2)) / den) as u32) & !1).clamp(16, max_even);
    let dh = ((((u128::from(h) * num + (den / 2)) / den) as u32) & !1).clamp(16, max_even);
    (dw, dh)
}

/// Computes quality-coupled H.264 `(qp_min, qp_max, quality_pct)` bounds (`QP` in `0..=51`)
/// from coded dimensions and target bitrate (`ratio = bitrate_bps / base_bitrate(w, h)` in `[0.0, 2.0]`).
pub fn calc_h264_q_values(width: u32, height: u32, bitrate_bps: u32) -> (u32, u32, u32) {
    let pixels = u64::from(width.max(16)) * u64::from(height.max(16));
    let base_bps = ((pixels * 6_000_000) / (1920 * 1080)).clamp(800_000, 24_000_000) as f32;
    let ratio = (bitrate_bps as f32 / base_bps).clamp(0.0, 2.0);
    let t = (ratio * 0.5).clamp(0.0, 1.0);
    // Lerp `qp_min` (26 -> 12) and `qp_max` (42 -> 29) so high motion never degrades to QP 51 blocks.
    let qp_min = ((26.0 + (12.0 - 26.0) * t).round() as u32).clamp(10, 28);
    let qp_max = ((42.0 + (29.0 - 42.0) * t).round() as u32).clamp(qp_min + 6, 44);
    let quality_pct = ((35.0 + 60.0 * t).round() as u32).clamp(35, 95);
    (qp_min, qp_max, quality_pct)
}

#[cfg(any(target_os = "windows", test))]
#[inline]
fn bilinear_center_sample_coord(dst_idx: usize, src_len: usize, dst_len: usize) -> (usize, usize, u32) {
    if src_len <= 1 || dst_len == 0 {
        return (0, 0, 0);
    }
    let raw = (((2 * (dst_idx as u64) + 1) * (src_len as u64)) * 128) / (dst_len as u64);
    if raw <= 128 {
        return (0, 0, 0);
    }
    let pos = raw - 128;
    let max_idx = (src_len - 1) as u64;
    if (pos >> 8) >= max_idx {
        let last = src_len - 1;
        return (last, last, 0);
    }
    let s0 = (pos >> 8) as usize;
    let w = (pos & 0xff) as u32;
    let s1 = if w == 0 { s0 } else { s0 + 1 };
    (s0, s1, w)
}

#[cfg(any(target_os = "windows", test))]
#[inline]
fn blend_rgba_bilinear_scanline(
    sx0: &[usize],
    sx1: &[usize],
    wx: &[u32],
    row0: &[u8],
    row1: &[u8],
    wy: u32,
    dst_row: &mut [u8],
) {
    if wy == 0 {
        for (((out_px, &s0_px), &s1_px), &w_x) in dst_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(sx0.iter())
            .zip(sx1.iter())
            .zip(wx.iter())
        {
            let s0 = s0_px * 4;
            let s1 = s1_px * 4;
            let inv_wx = 256 - w_x;
            out_px[0] = ((u32::from(row0[s0]) * inv_wx + u32::from(row0[s1]) * w_x + 128) >> 8) as u8;
            out_px[1] =
                ((u32::from(row0[s0 + 1]) * inv_wx + u32::from(row0[s1 + 1]) * w_x + 128) >> 8) as u8;
            out_px[2] =
                ((u32::from(row0[s0 + 2]) * inv_wx + u32::from(row0[s1 + 2]) * w_x + 128) >> 8) as u8;
            out_px[3] = 255;
        }
        return;
    }

    let inv_wy = 256 - wy;
    for (((out_px, &s0_px), &s1_px), &w_x) in dst_row
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(sx0.iter())
        .zip(sx1.iter())
        .zip(wx.iter())
    {
        let s0 = s0_px * 4;
        let s1 = s1_px * 4;
        let inv_wx = 256 - w_x;

        let top_r = u32::from(row0[s0]) * inv_wx + u32::from(row0[s1]) * w_x;
        let bot_r = u32::from(row1[s0]) * inv_wx + u32::from(row1[s1]) * w_x;
        out_px[0] = ((top_r * inv_wy + bot_r * wy + 32_768) >> 16) as u8;

        let top_g = u32::from(row0[s0 + 1]) * inv_wx + u32::from(row0[s1 + 1]) * w_x;
        let bot_g = u32::from(row1[s0 + 1]) * inv_wx + u32::from(row1[s1 + 1]) * w_x;
        out_px[1] = ((top_g * inv_wy + bot_g * wy + 32_768) >> 16) as u8;

        let top_b = u32::from(row0[s0 + 2]) * inv_wx + u32::from(row0[s1 + 2]) * w_x;
        let bot_b = u32::from(row1[s0 + 2]) * inv_wx + u32::from(row1[s1 + 2]) * w_x;
        out_px[2] = ((top_b * inv_wy + bot_b * wy + 32_768) >> 16) as u8;

        out_px[3] = 255;
    }
}

/// Reusable L1-cached 2-row RGBA8 center-aligned bilinear / 2x2 area-box downscaler.
/// Guarantees each distinct source scanline is fetched/converted at most ONCE per frame while
/// preserving 1px ClearType & CJK UI strokes across `2x` (`4K -> 1080p`) and `1.5x` (`4K -> 2K`) scaling.
#[cfg(any(target_os = "windows", test))]
pub struct RgbaBilinearRowScaler {
    x_map_key: (u32, u32),
    sx0: Vec<usize>,
    sx1: Vec<usize>,
    wx: Vec<u32>,
    rgba_row_a: Vec<u8>,
    rgba_row_b: Vec<u8>,
}

#[cfg(any(target_os = "windows", test))]
impl Default for RgbaBilinearRowScaler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(target_os = "windows", test))]
impl RgbaBilinearRowScaler {
    pub const fn new() -> Self {
        Self {
            x_map_key: (0, 0),
            sx0: Vec::new(),
            sx1: Vec::new(),
            wx: Vec::new(),
            rgba_row_a: Vec::new(),
            rgba_row_b: Vec::new(),
        }
    }

    pub fn scale_rows_into<F>(
        &mut self,
        src_dims: (u32, u32),
        dst_dims: (u32, u32),
        dst_rgba: &mut [u8],
        mut load_rgba_row: F,
    ) where
        F: FnMut(usize, &mut [u8]),
    {
        let (src_w, src_h) = src_dims;
        let (dst_w, dst_h) = dst_dims;
        if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
            return;
        }
        let Some(src_row_rgba_bytes) = (src_w as usize).checked_mul(4) else {
            return;
        };
        let Some(dst_row_rgba_bytes) = (dst_w as usize).checked_mul(4) else {
            return;
        };
        let Some(total_dst_bytes) = dst_row_rgba_bytes.checked_mul(dst_h as usize) else {
            return;
        };
        if dst_rgba.len() < total_dst_bytes {
            return;
        }

        let dst_w_usize = dst_w as usize;
        if self.x_map_key != (src_w, dst_w) || self.wx.len() != dst_w_usize {
            self.x_map_key = (src_w, dst_w);
            self.sx0.clear();
            self.sx1.clear();
            self.wx.clear();
            self.sx0.reserve(dst_w_usize);
            self.sx1.reserve(dst_w_usize);
            self.wx.reserve(dst_w_usize);
            for dx in 0..dst_w_usize {
                let (s0, s1, w) = bilinear_center_sample_coord(dx, src_w as usize, dst_w_usize);
                self.sx0.push(s0);
                self.sx1.push(s1);
                self.wx.push(w);
            }
        }
        if self.rgba_row_a.len() < src_row_rgba_bytes {
            self.rgba_row_a.resize(src_row_rgba_bytes, 0);
        }
        if self.rgba_row_b.len() < src_row_rgba_bytes {
            self.rgba_row_b.resize(src_row_rgba_bytes, 0);
        }

        let mut cached_idx_a: Option<usize> = None;
        let mut cached_idx_b: Option<usize> = None;
        let src_h_usize = src_h as usize;
        let dst_h_usize = dst_h as usize;

        for (dy, dst_row) in dst_rgba[..total_dst_bytes]
            .chunks_exact_mut(dst_row_rgba_bytes)
            .enumerate()
        {
            let (sy0, sy1, wy) = bilinear_center_sample_coord(dy, src_h_usize, dst_h_usize);
            if sy0 == sy1 {
                let use_a = if cached_idx_a == Some(sy0) {
                    true
                } else if cached_idx_b == Some(sy0) {
                    false
                } else {
                    let pick_a = match (cached_idx_a, cached_idx_b) {
                        (None, _) => true,
                        (_, None) => false,
                        (Some(ia), Some(ib)) => ia <= ib,
                    };
                    if pick_a {
                        load_rgba_row(sy0, &mut self.rgba_row_a[..src_row_rgba_bytes]);
                        cached_idx_a = Some(sy0);
                        true
                    } else {
                        load_rgba_row(sy0, &mut self.rgba_row_b[..src_row_rgba_bytes]);
                        cached_idx_b = Some(sy0);
                        false
                    }
                };
                let row = if use_a {
                    &self.rgba_row_a[..src_row_rgba_bytes]
                } else {
                    &self.rgba_row_b[..src_row_rgba_bytes]
                };
                blend_rgba_bilinear_scanline(&self.sx0, &self.sx1, &self.wx, row, row, 0, dst_row);
            } else {
                let slot0_is_a = if cached_idx_a == Some(sy0) {
                    true
                } else if cached_idx_b == Some(sy0) {
                    false
                } else if cached_idx_b == Some(sy1) {
                    load_rgba_row(sy0, &mut self.rgba_row_a[..src_row_rgba_bytes]);
                    cached_idx_a = Some(sy0);
                    true
                } else if cached_idx_a == Some(sy1) {
                    load_rgba_row(sy0, &mut self.rgba_row_b[..src_row_rgba_bytes]);
                    cached_idx_b = Some(sy0);
                    false
                } else {
                    load_rgba_row(sy0, &mut self.rgba_row_a[..src_row_rgba_bytes]);
                    cached_idx_a = Some(sy0);
                    true
                };

                let (row0, row1) = if slot0_is_a {
                    if cached_idx_b != Some(sy1) {
                        load_rgba_row(sy1, &mut self.rgba_row_b[..src_row_rgba_bytes]);
                        cached_idx_b = Some(sy1);
                    }
                    (
                        &self.rgba_row_a[..src_row_rgba_bytes],
                        &self.rgba_row_b[..src_row_rgba_bytes],
                    )
                } else {
                    if cached_idx_a != Some(sy1) {
                        load_rgba_row(sy1, &mut self.rgba_row_a[..src_row_rgba_bytes]);
                        cached_idx_a = Some(sy1);
                    }
                    (
                        &self.rgba_row_b[..src_row_rgba_bytes],
                        &self.rgba_row_a[..src_row_rgba_bytes],
                    )
                };
                blend_rgba_bilinear_scanline(
                    &self.sx0,
                    &self.sx1,
                    &self.wx,
                    row0,
                    row1,
                    wy,
                    dst_row,
                );
            }
        }
    }
}

#[inline(always)]
fn convert_rgba_row_pair_to_nv12_scalar_tail(
    r0: &[u8],
    r1: &[u8],
    px_start: usize,
    ew: usize,
    y_row0: &mut [u8],
    y_row1: &mut [u8],
    uv_row: &mut [u8],
) {
    for px in (px_start..ew).step_by(2) {
        let b00 = px * 4;
        let b01 = b00 + 4;
        let r_00 = i32::from(r0[b00]);
        let g_00 = i32::from(r0[b00 + 1]);
        let b_00 = i32::from(r0[b00 + 2]);

        let r_01 = i32::from(r0[b01]);
        let g_01 = i32::from(r0[b01 + 1]);
        let b_01 = i32::from(r0[b01 + 2]);

        let r_10 = i32::from(r1[b00]);
        let g_10 = i32::from(r1[b00 + 1]);
        let b_10 = i32::from(r1[b00 + 2]);

        let r_11 = i32::from(r1[b01]);
        let g_11 = i32::from(r1[b01 + 1]);
        let b_11 = i32::from(r1[b01 + 2]);

        // BT.709 studio-swing luma & chroma (`Y` in 16..235, `U/V` in 16..240)
        y_row0[px] = (((47 * r_00 + 157 * g_00 + 16 * b_00 + 128) >> 8) + 16).clamp(16, 235) as u8;
        y_row0[px + 1] =
            (((47 * r_01 + 157 * g_01 + 16 * b_01 + 128) >> 8) + 16).clamp(16, 235) as u8;
        y_row1[px] = (((47 * r_10 + 157 * g_10 + 16 * b_10 + 128) >> 8) + 16).clamp(16, 235) as u8;
        y_row1[px + 1] =
            (((47 * r_11 + 157 * g_11 + 16 * b_11 + 128) >> 8) + 16).clamp(16, 235) as u8;

        let r_avg = (r_00 + r_01 + r_10 + r_11 + 2) >> 2;
        let g_avg = (g_00 + g_01 + g_10 + g_11 + 2) >> 2;
        let b_avg = (b_00 + b_01 + b_10 + b_11 + 2) >> 2;

        uv_row[px] =
            (((-26 * r_avg - 87 * g_avg + 112 * b_avg + 128) >> 8) + 128).clamp(16, 240) as u8;
        uv_row[px + 1] =
            (((112 * r_avg - 102 * g_avg - 10 * b_avg + 128) >> 8) + 128).clamp(16, 240) as u8;
    }
}

/// Bit-exact AVX2 BT.709 studio-swing `RGBA -> NV12` row-pair kernel (`16x2` pixels per step).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn convert_rgba_band_to_nv12_avx2(
    rgba: &[u8],
    src_stride: usize,
    ew: usize,
    y_start_row: usize,
    y_band: &mut [u8],
    uv_band: &mut [u8],
) {
    use std::arch::x86_64::{
        __m128i, __m256i, _mm_packus_epi16, _mm_storeu_si128, _mm256_add_epi16,
        _mm256_castsi256_si128, _mm256_extracti128_si256, _mm256_hadd_epi16, _mm256_loadu_si256,
        _mm256_maddubs_epi16, _mm256_max_epi16, _mm256_min_epi16, _mm256_packus_epi16,
        _mm256_permute4x64_epi64, _mm256_set1_epi8, _mm256_set1_epi16, _mm256_set1_epi32,
        _mm256_setr_epi8, _mm256_shuffle_epi8, _mm256_srai_epi16, _mm256_srli_epi16,
    };

    // Split G weight `157 = 78 + 79` across `[R, G, G, B]` so signed `i8` `pmaddubsw` never overflows!
    let shuf_rggb = _mm256_setr_epi8(
        0, 1, 1, 2, 4, 5, 5, 6, 8, 9, 9, 10, 12, 13, 13, 14,
        0, 1, 1, 2, 4, 5, 5, 6, 8, 9, 9, 10, 12, 13, 13, 14,
    );
    let weights_y = _mm256_set1_epi32(i32::from_le_bytes([47, 78, 79, 16]));
    let bias_y = _mm256_set1_epi16(128 + (16 << 8));

    // Group adjacent horizontal pixels into `[R0, R1, G0, G1, B0, B1, 0, 0]` for exact 2x2 box average.
    let shuf_pair = _mm256_setr_epi8(
        0, 4, 1, 5, 2, 6, -1, -1, 8, 12, 9, 13, 10, 14, -1, -1,
        0, 4, 1, 5, 2, 6, -1, -1, 8, 12, 9, 13, 10, 14, -1, -1,
    );
    let ones_i8 = _mm256_set1_epi8(1);
    let two_i16 = _mm256_set1_epi16(2);
    let weights_u = _mm256_set1_epi32(i32::from_le_bytes([-26i8 as u8, -87i8 as u8, 112, 0]));
    let weights_v = _mm256_set1_epi32(i32::from_le_bytes([112, -102i8 as u8, -10i8 as u8, 0]));
    let c128 = _mm256_set1_epi16(128);
    let c16 = _mm256_set1_epi16(16);
    let c240 = _mm256_set1_epi16(240);
    let shuf_uv = _mm256_setr_epi8(
        0, 8, 2, 10, 4, 12, 6, 14, -1, -1, -1, -1, -1, -1, -1, -1,
        0, 8, 2, 10, 4, 12, 6, 14, -1, -1, -1, -1, -1, -1, -1, -1,
    );

    let band_rows = y_band.len() / ew;
    for local_py in (0..band_rows).step_by(2) {
        let py = y_start_row + local_py;
        let r0 = &rgba[py * src_stride..py * src_stride + ew * 4];
        let r1 = &rgba[(py + 1) * src_stride..(py + 1) * src_stride + ew * 4];
        let (y_row0, y_row1) = y_band[local_py * ew..(local_py + 2) * ew].split_at_mut(ew);
        let uv_row = &mut uv_band[(local_py / 2) * ew..(local_py / 2 + 1) * ew];

        let mut px = 0usize;
        while px + 16 <= ew {
            let b_off = px * 4;
            let (r0_0, r0_1, r1_0, r1_1) = unsafe {
                let p0 = r0.as_ptr().add(b_off);
                let p1 = r1.as_ptr().add(b_off);
                (
                    _mm256_loadu_si256(p0.cast::<__m256i>()),
                    _mm256_loadu_si256(p0.add(32).cast::<__m256i>()),
                    _mm256_loadu_si256(p1.cast::<__m256i>()),
                    _mm256_loadu_si256(p1.add(32).cast::<__m256i>()),
                )
            };

            let y0_m0 = _mm256_maddubs_epi16(_mm256_shuffle_epi8(r0_0, shuf_rggb), weights_y);
            let y0_m1 = _mm256_maddubs_epi16(_mm256_shuffle_epi8(r0_1, shuf_rggb), weights_y);
            let y0_u16 = _mm256_srli_epi16(
                _mm256_add_epi16(_mm256_hadd_epi16(y0_m0, y0_m1), bias_y),
                8,
            );
            let y0_ord = _mm256_permute4x64_epi64(y0_u16, 0xD8);
            let y0_u8 = _mm_packus_epi16(
                _mm256_castsi256_si128(y0_ord),
                _mm256_extracti128_si256(y0_ord, 1),
            );

            let y1_m0 = _mm256_maddubs_epi16(_mm256_shuffle_epi8(r1_0, shuf_rggb), weights_y);
            let y1_m1 = _mm256_maddubs_epi16(_mm256_shuffle_epi8(r1_1, shuf_rggb), weights_y);
            let y1_u16 = _mm256_srli_epi16(
                _mm256_add_epi16(_mm256_hadd_epi16(y1_m0, y1_m1), bias_y),
                8,
            );
            let y1_ord = _mm256_permute4x64_epi64(y1_u16, 0xD8);
            let y1_u8 = _mm_packus_epi16(
                _mm256_castsi256_si128(y1_ord),
                _mm256_extracti128_si256(y1_ord, 1),
            );

            let h0_0 = _mm256_maddubs_epi16(_mm256_shuffle_epi8(r0_0, shuf_pair), ones_i8);
            let h1_0 = _mm256_maddubs_epi16(_mm256_shuffle_epi8(r1_0, shuf_pair), ones_i8);
            let avg_03 =
                _mm256_srli_epi16(_mm256_add_epi16(_mm256_add_epi16(h0_0, h1_0), two_i16), 2);

            let h0_1 = _mm256_maddubs_epi16(_mm256_shuffle_epi8(r0_1, shuf_pair), ones_i8);
            let h1_1 = _mm256_maddubs_epi16(_mm256_shuffle_epi8(r1_1, shuf_pair), ones_i8);
            let avg_47 =
                _mm256_srli_epi16(_mm256_add_epi16(_mm256_add_epi16(h0_1, h1_1), two_i16), 2);

            let rgb_avg = _mm256_permute4x64_epi64(_mm256_packus_epi16(avg_03, avg_47), 0xD8);
            let u_pairs = _mm256_maddubs_epi16(rgb_avg, weights_u);
            let v_pairs = _mm256_maddubs_epi16(rgb_avg, weights_v);
            let uv_sum = _mm256_hadd_epi16(u_pairs, v_pairs);
            let uv_scaled =
                _mm256_add_epi16(_mm256_srai_epi16(_mm256_add_epi16(uv_sum, c128), 8), c128);
            let uv_clamped = _mm256_min_epi16(_mm256_max_epi16(uv_scaled, c16), c240);
            let uv_ord = _mm256_permute4x64_epi64(_mm256_shuffle_epi8(uv_clamped, shuf_uv), 0xD8);

            unsafe {
                _mm_storeu_si128(y_row0.as_mut_ptr().add(px).cast::<__m128i>(), y0_u8);
                _mm_storeu_si128(y_row1.as_mut_ptr().add(px).cast::<__m128i>(), y1_u8);
                _mm_storeu_si128(
                    uv_row.as_mut_ptr().add(px).cast::<__m128i>(),
                    _mm256_castsi256_si128(uv_ord),
                );
            }
            px += 16;
        }
        if px < ew {
            convert_rgba_row_pair_to_nv12_scalar_tail(r0, r1, px, ew, y_row0, y_row1, uv_row);
        }
    }
}

/// Bit-exact SSSE3 BT.709 studio-swing `RGBA -> NV12` row-pair fallback (`8x2` pixels per step).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn convert_rgba_band_to_nv12_ssse3(
    rgba: &[u8],
    src_stride: usize,
    ew: usize,
    y_start_row: usize,
    y_band: &mut [u8],
    uv_band: &mut [u8],
) {
    use std::arch::x86_64::{
        __m128i, _mm_add_epi16, _mm_hadd_epi16, _mm_loadu_si128, _mm_maddubs_epi16, _mm_max_epi16,
        _mm_min_epi16, _mm_packus_epi16, _mm_set1_epi8, _mm_set1_epi16, _mm_set1_epi32,
        _mm_setr_epi8, _mm_shuffle_epi8, _mm_srai_epi16, _mm_srli_epi16, _mm_storel_epi64,
    };

    let shuf_rggb = _mm_setr_epi8(0, 1, 1, 2, 4, 5, 5, 6, 8, 9, 9, 10, 12, 13, 13, 14);
    let weights_y = _mm_set1_epi32(i32::from_le_bytes([47, 78, 79, 16]));
    let bias_y = _mm_set1_epi16(128 + (16 << 8));
    let shuf_pair = _mm_setr_epi8(0, 4, 1, 5, 2, 6, -1, -1, 8, 12, 9, 13, 10, 14, -1, -1);
    let ones_i8 = _mm_set1_epi8(1);
    let two_i16 = _mm_set1_epi16(2);
    let weights_u = _mm_set1_epi32(i32::from_le_bytes([-26i8 as u8, -87i8 as u8, 112, 0]));
    let weights_v = _mm_set1_epi32(i32::from_le_bytes([112, -102i8 as u8, -10i8 as u8, 0]));
    let c128 = _mm_set1_epi16(128);
    let c16 = _mm_set1_epi16(16);
    let c240 = _mm_set1_epi16(240);
    let shuf_uv = _mm_setr_epi8(0, 8, 2, 10, 4, 12, 6, 14, -1, -1, -1, -1, -1, -1, -1, -1);

    let band_rows = y_band.len() / ew;
    for local_py in (0..band_rows).step_by(2) {
        let py = y_start_row + local_py;
        let r0 = &rgba[py * src_stride..py * src_stride + ew * 4];
        let r1 = &rgba[(py + 1) * src_stride..(py + 1) * src_stride + ew * 4];
        let (y_row0, y_row1) = y_band[local_py * ew..(local_py + 2) * ew].split_at_mut(ew);
        let uv_row = &mut uv_band[(local_py / 2) * ew..(local_py / 2 + 1) * ew];

        let mut px = 0usize;
        while px + 8 <= ew {
            let b_off = px * 4;
            let (r0_0, r0_1, r1_0, r1_1) = unsafe {
                let p0 = r0.as_ptr().add(b_off);
                let p1 = r1.as_ptr().add(b_off);
                (
                    _mm_loadu_si128(p0.cast::<__m128i>()),
                    _mm_loadu_si128(p0.add(16).cast::<__m128i>()),
                    _mm_loadu_si128(p1.cast::<__m128i>()),
                    _mm_loadu_si128(p1.add(16).cast::<__m128i>()),
                )
            };

            let y0_m0 = _mm_maddubs_epi16(_mm_shuffle_epi8(r0_0, shuf_rggb), weights_y);
            let y0_m1 = _mm_maddubs_epi16(_mm_shuffle_epi8(r0_1, shuf_rggb), weights_y);
            let y0_u16 = _mm_srli_epi16(_mm_add_epi16(_mm_hadd_epi16(y0_m0, y0_m1), bias_y), 8);
            let y0_u8 = _mm_packus_epi16(y0_u16, y0_u16);

            let y1_m0 = _mm_maddubs_epi16(_mm_shuffle_epi8(r1_0, shuf_rggb), weights_y);
            let y1_m1 = _mm_maddubs_epi16(_mm_shuffle_epi8(r1_1, shuf_rggb), weights_y);
            let y1_u16 = _mm_srli_epi16(_mm_add_epi16(_mm_hadd_epi16(y1_m0, y1_m1), bias_y), 8);
            let y1_u8 = _mm_packus_epi16(y1_u16, y1_u16);

            let h0_0 = _mm_maddubs_epi16(_mm_shuffle_epi8(r0_0, shuf_pair), ones_i8);
            let h1_0 = _mm_maddubs_epi16(_mm_shuffle_epi8(r1_0, shuf_pair), ones_i8);
            let avg_01 = _mm_srli_epi16(_mm_add_epi16(_mm_add_epi16(h0_0, h1_0), two_i16), 2);

            let h0_1 = _mm_maddubs_epi16(_mm_shuffle_epi8(r0_1, shuf_pair), ones_i8);
            let h1_1 = _mm_maddubs_epi16(_mm_shuffle_epi8(r1_1, shuf_pair), ones_i8);
            let avg_23 = _mm_srli_epi16(_mm_add_epi16(_mm_add_epi16(h0_1, h1_1), two_i16), 2);

            let rgb_avg = _mm_packus_epi16(avg_01, avg_23);
            let u_pairs = _mm_maddubs_epi16(rgb_avg, weights_u);
            let v_pairs = _mm_maddubs_epi16(rgb_avg, weights_v);
            let uv_sum = _mm_hadd_epi16(u_pairs, v_pairs);
            let uv_scaled = _mm_add_epi16(_mm_srai_epi16(_mm_add_epi16(uv_sum, c128), 8), c128);
            let uv_clamped = _mm_min_epi16(_mm_max_epi16(uv_scaled, c16), c240);
            let uv_u8 = _mm_shuffle_epi8(uv_clamped, shuf_uv);

            unsafe {
                _mm_storel_epi64(y_row0.as_mut_ptr().add(px).cast::<__m128i>(), y0_u8);
                _mm_storel_epi64(y_row1.as_mut_ptr().add(px).cast::<__m128i>(), y1_u8);
                _mm_storel_epi64(uv_row.as_mut_ptr().add(px).cast::<__m128i>(), uv_u8);
            }
            px += 8;
        }
        if px < ew {
            convert_rgba_row_pair_to_nv12_scalar_tail(r0, r1, px, ew, y_row0, y_row1, uv_row);
        }
    }
}

fn convert_rgba_band_to_nv12(
    rgba: &[u8],
    src_stride: usize,
    ew: usize,
    y_start_row: usize,
    y_band: &mut [u8],
    uv_band: &mut [u8],
) {
    #[cfg(target_arch = "x86_64")]
    {
        if ew >= 16 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: Runtime `avx2` support verified above; slice bounds match scalar path.
            unsafe {
                convert_rgba_band_to_nv12_avx2(rgba, src_stride, ew, y_start_row, y_band, uv_band);
            }
            return;
        }
        if ew >= 8 && std::arch::is_x86_feature_detected!("ssse3") {
            // SAFETY: Runtime `ssse3` support verified above; slice bounds match scalar path.
            unsafe {
                convert_rgba_band_to_nv12_ssse3(rgba, src_stride, ew, y_start_row, y_band, uv_band);
            }
            return;
        }
    }
    let band_rows = y_band.len() / ew;
    for local_py in (0..band_rows).step_by(2) {
        let py = y_start_row + local_py;
        let r0 = &rgba[py * src_stride..py * src_stride + ew * 4];
        let r1 = &rgba[(py + 1) * src_stride..(py + 1) * src_stride + ew * 4];
        let (y_row0, y_row1) = y_band[local_py * ew..(local_py + 2) * ew].split_at_mut(ew);
        let uv_row = &mut uv_band[(local_py / 2) * ew..(local_py / 2 + 1) * ew];
        convert_rgba_row_pair_to_nv12_scalar_tail(r0, r1, 0, ew, y_row0, y_row1, uv_row);
    }
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
#[derive(Clone, Copy)]
enum Nv12BandKind {
    Unscaled {
        src_stride: usize,
        ew: usize,
        y_start_row: usize,
    },
    Scaled {
        params: ScaledNv12Params,
        dy_start: usize,
    },
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
struct Nv12BandTask {
    kind: Nv12BandKind,
    rgba_ptr: *const u8,
    rgba_len: usize,
    y_ptr: *mut u8,
    y_len: usize,
    uv_ptr: *mut u8,
    uv_len: usize,
    done: std::sync::mpsc::SyncSender<()>,
}

// SAFETY: Each band task operates on disjoint output `(y_ptr, uv_ptr)` slices and read-only
// `rgba_ptr`, and the submitting thread blocks on `done_rx` before returning so all slices outlive
// worker execution.
unsafe impl Send for Nv12BandTask {}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
struct Nv12WorkerPool {
    workers: [std::sync::mpsc::SyncSender<Nv12BandTask>; 3],
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
impl Nv12WorkerPool {
    fn global() -> &'static Self {
        static POOL: std::sync::OnceLock<Nv12WorkerPool> = std::sync::OnceLock::new();
        POOL.get_or_init(|| {
            let spawn_worker = |idx: usize| {
                let (tx, rx) = std::sync::mpsc::sync_channel::<Nv12BandTask>(1);
                let _ = std::thread::Builder::new()
                    .name(format!("kuku-nv12-{idx}"))
                    .spawn(move || {
                        while let Ok(task) = rx.recv() {
                            // SAFETY: Calling thread keeps `rgba`, `y`, and `uv` slices alive
                            // until `task.done.send(())` is observed, and bands are disjoint.
                            let rgba = unsafe {
                                std::slice::from_raw_parts(task.rgba_ptr, task.rgba_len)
                            };
                            let yb = unsafe {
                                std::slice::from_raw_parts_mut(task.y_ptr, task.y_len)
                            };
                            let uvb = unsafe {
                                std::slice::from_raw_parts_mut(task.uv_ptr, task.uv_len)
                            };
                            run_nv12_band_task(rgba, task.kind, yb, uvb);
                            let _ = task.done.send(());
                        }
                    });
                tx
            };
            Self {
                workers: [spawn_worker(0), spawn_worker(1), spawn_worker(2)],
            }
        })
    }
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn run_nv12_band_task(rgba: &[u8], kind: Nv12BandKind, yb: &mut [u8], uvb: &mut [u8]) {
    match kind {
        Nv12BandKind::Unscaled {
            src_stride,
            ew,
            y_start_row,
        } => convert_rgba_band_to_nv12(rgba, src_stride, ew, y_start_row, yb, uvb),
        Nv12BandKind::Scaled { params, dy_start } => {
            convert_rgba_scaled_band_to_nv12(rgba, params, dy_start, yb, uvb);
        }
    }
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn dispatch_nv12_bands(
    rgba: &[u8],
    w: usize,
    h: usize,
    y_plane: &mut [u8],
    uv_plane: &mut [u8],
    make_kind: impl Fn(usize) -> Nv12BandKind,
) {
    let first_kind = make_kind(0);
    let is_scaled = matches!(first_kind, Nv12BandKind::Scaled { .. });
    // Unscaled AVX2/SSSE3 converts `<= 1920x1088` in ~0.35ms in warm L2/L3 cache; fanning out to 3
    // `Nv12WorkerPool` threads via `sync_channel` costs 3 kernel event wakeups per frame (~180/sec
    // at 60fps). Reserve multi-thread fan-out for >1080p unscaled frames or scalar bilinear scaling.
    let should_fan_out = h >= 8
        && if is_scaled {
            w.saturating_mul(h) >= 1280 * 720
        } else {
            w.saturating_mul(h) > 1920 * 1088
        };
    if should_fan_out {
        let band_h = ((h / 4) & !1).max(2);
        let pool = Nv12WorkerPool::global();
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<()>(3);
        let mut dispatched = 0usize;
        let mut rem_y = y_plane;
        let mut rem_uv = uv_plane;
        let mut row = 0usize;
        for worker in &pool.workers {
            let rows = band_h.min(h - row);
            if rows == 0 {
                break;
            }
            let (yb, next_y) = rem_y.split_at_mut(rows * w);
            let (uvb, next_uv) = rem_uv.split_at_mut((rows / 2) * w);
            rem_y = next_y;
            rem_uv = next_uv;
            let start_row = row;
            row += rows;
            let kind = if start_row == 0 {
                first_kind
            } else {
                make_kind(start_row)
            };
            let task = Nv12BandTask {
                kind,
                rgba_ptr: rgba.as_ptr(),
                rgba_len: rgba.len(),
                y_ptr: yb.as_mut_ptr(),
                y_len: yb.len(),
                uv_ptr: uvb.as_mut_ptr(),
                uv_len: uvb.len(),
                done: done_tx.clone(),
            };
            if worker.send(task).is_ok() {
                dispatched += 1;
            } else {
                run_nv12_band_task(rgba, kind, yb, uvb);
            }
        }
        if row < h {
            run_nv12_band_task(rgba, make_kind(row), rem_y, rem_uv);
        }
        for _ in 0..dispatched {
            let _ = done_rx.recv();
        }
    } else {
        run_nv12_band_task(rgba, first_kind, y_plane, uv_plane);
    }
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(crate) fn rgba_to_nv12_into_slice(
    rgba: &[u8],
    src_w: u32,
    even_w: u32,
    even_h: u32,
    out_nv12: &mut [u8],
) -> Result<(), String> {
    let sw = src_w as usize;
    let ew = even_w as usize;
    let eh = even_h as usize;
    if ew < 2
        || eh < 2
        || sw < ew
        || sw > 32_768
        || eh > 32_768
        || (ew & 1) != 0
        || (eh & 1) != 0
    {
        return Err("invalid dimensions for NV12 conversion".into());
    }
    let src_stride = sw
        .checked_mul(4)
        .ok_or_else(|| "source stride overflow for NV12 conversion".to_owned())?;
    let needed = src_stride
        .checked_mul(eh)
        .ok_or_else(|| "RGBA buffer size overflow for NV12 conversion".to_owned())?;
    let y_size = ew
        .checked_mul(eh)
        .ok_or_else(|| "NV12 luma size overflow".to_owned())?;
    let total_nv12 = y_size
        .checked_add(y_size / 2)
        .ok_or_else(|| "NV12 total size overflow".to_owned())?;
    if rgba.len() < needed || out_nv12.len() < total_nv12 {
        return Err("invalid dimensions or short buffer for NV12 conversion".into());
    }
    let (y_plane, uv_plane) = out_nv12[..total_nv12].split_at_mut(y_size);
    dispatch_nv12_bands(rgba, ew, eh, y_plane, uv_plane, |y_start_row| {
        Nv12BandKind::Unscaled {
            src_stride,
            ew,
            y_start_row,
        }
    });
    Ok(())
}

#[derive(Clone, Copy)]
struct ScaledNv12Params {
    src_stride: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    x_taps_ptr: *const (usize, usize, i32),
    x_taps_len: usize,
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
#[inline(always)]
fn bilinear_sample_rgb(
    row_a: &[u8],
    row_b: &[u8],
    off0: usize,
    off1: usize,
    wx: i32,
    wy: i32,
) -> (i32, i32, i32) {
    let inv_wx = 256 - wx;
    let inv_wy = 256 - wy;

    let r0 = inv_wx * i32::from(row_a[off0]) + wx * i32::from(row_a[off1]);
    let g0 = inv_wx * i32::from(row_a[off0 + 1]) + wx * i32::from(row_a[off1 + 1]);
    let b0 = inv_wx * i32::from(row_a[off0 + 2]) + wx * i32::from(row_a[off1 + 2]);

    let r1 = inv_wx * i32::from(row_b[off0]) + wx * i32::from(row_b[off1]);
    let g1 = inv_wx * i32::from(row_b[off0 + 1]) + wx * i32::from(row_b[off1 + 1]);
    let b1 = inv_wx * i32::from(row_b[off0 + 2]) + wx * i32::from(row_b[off1 + 2]);

    let r = (inv_wy * r0 + wy * r1 + 32_768) >> 16;
    let g = (inv_wy * g0 + wy * g1 + 32_768) >> 16;
    let b = (inv_wy * b0 + wy * b1 + 32_768) >> 16;
    (r, g, b)
}

fn convert_rgba_scaled_band_to_nv12(
    rgba: &[u8],
    params: ScaledNv12Params,
    dy_start: usize,
    y_band: &mut [u8],
    uv_band: &mut [u8],
) {
    let ScaledNv12Params {
        src_stride,
        sh,
        dw,
        dh,
        x_taps_ptr,
        x_taps_len,
    } = params;
    // SAFETY: `rgba_to_nv12_scaled_into_slice` keeps `x_taps` alive on stack until all worker
    // bands signal `done_rx`.
    let x_taps = unsafe { std::slice::from_raw_parts(x_taps_ptr, x_taps_len) };

    let sh_u64 = sh as u64;
    let dh_u64 = dh as u64;
    let map_y = |dy: usize| -> (usize, usize, i32) {
        let num = ((dy as u64) * 2 + 1) * sh_u64 * 128;
        let fy = (num / dh_u64).saturating_sub(128);
        let iy0 = ((fy >> 8) as usize).min(sh - 1);
        let iy1 = (iy0 + 1).min(sh - 1);
        let wy = if num < dh_u64 * 128 {
            0
        } else {
            (fy & 0xff) as i32
        };
        (iy0, iy1, wy)
    };

    let band_rows = y_band.len() / dw;
    for local_dy in (0..band_rows).step_by(2) {
        let dy0 = dy_start + local_dy;
        let dy1 = dy0 + 1;
        let (sy0_a, sy0_b, wy0) = map_y(dy0);
        let (sy1_a, sy1_b, wy1) = map_y(dy1);

        let r0_a = &rgba[sy0_a * src_stride..sy0_a * src_stride + src_stride];
        let r0_b = &rgba[sy0_b * src_stride..sy0_b * src_stride + src_stride];
        let r1_a = &rgba[sy1_a * src_stride..sy1_a * src_stride + src_stride];
        let r1_b = &rgba[sy1_b * src_stride..sy1_b * src_stride + src_stride];

        let (y_row0, y_row1) = y_band[local_dy * dw..(local_dy + 2) * dw].split_at_mut(dw);
        let uv_row = &mut uv_band[(local_dy / 2) * dw..(local_dy / 2 + 1) * dw];

        for dx in (0..dw).step_by(2) {
            let (sx0_a, sx0_b, wx0) = x_taps[dx];
            let (sx1_a, sx1_b, wx1) = x_taps[dx + 1];

            let (r_00, g_00, b_00) = bilinear_sample_rgb(r0_a, r0_b, sx0_a, sx0_b, wx0, wy0);
            let (r_01, g_01, b_01) = bilinear_sample_rgb(r0_a, r0_b, sx1_a, sx1_b, wx1, wy0);
            let (r_10, g_10, b_10) = bilinear_sample_rgb(r1_a, r1_b, sx0_a, sx0_b, wx0, wy1);
            let (r_11, g_11, b_11) = bilinear_sample_rgb(r1_a, r1_b, sx1_a, sx1_b, wx1, wy1);

            y_row0[dx] =
                (((47 * r_00 + 157 * g_00 + 16 * b_00 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_row0[dx + 1] =
                (((47 * r_01 + 157 * g_01 + 16 * b_01 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_row1[dx] =
                (((47 * r_10 + 157 * g_10 + 16 * b_10 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_row1[dx + 1] =
                (((47 * r_11 + 157 * g_11 + 16 * b_11 + 128) >> 8) + 16).clamp(16, 235) as u8;

            let r_avg = (r_00 + r_01 + r_10 + r_11 + 2) >> 2;
            let g_avg = (g_00 + g_01 + g_10 + g_11 + 2) >> 2;
            let b_avg = (b_00 + b_01 + b_10 + b_11 + 2) >> 2;

            uv_row[dx] = (((-26 * r_avg - 87 * g_avg + 112 * b_avg + 128) >> 8) + 128)
                .clamp(16, 240) as u8;
            uv_row[dx + 1] = (((112 * r_avg - 102 * g_avg - 10 * b_avg + 128) >> 8) + 128)
                .clamp(16, 240) as u8;
        }
    }
}

/// Fused single-pass RGBA8888 (`src_w x src_h`) -> BT.709 NV12 (`dst_w x dst_h`) converter directly
/// into a preallocated `IMFMediaBuffer` slice (`0` intermediate heap allocations).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(crate) fn rgba_to_nv12_scaled_into_slice(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    out_nv12: &mut [u8],
) -> Result<(), String> {
    if src_w >= dst_w && src_h >= dst_h && (src_w & !1) == dst_w && (src_h & !1) == dst_h {
        return rgba_to_nv12_into_slice(rgba, src_w, dst_w, dst_h, out_nv12);
    }
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    if sw < 2
        || sh < 2
        || dw < 2
        || dh < 2
        || sw > 32_768
        || sh > 32_768
        || dw > 32_768
        || dh > 32_768
        || (dw & 1) != 0
        || (dh & 1) != 0
    {
        return Err("invalid dimensions for scaled NV12 conversion".into());
    }
    let src_stride = sw
        .checked_mul(4)
        .ok_or_else(|| "source stride overflow for scaled NV12 conversion".to_owned())?;
    let needed = src_stride
        .checked_mul(sh)
        .ok_or_else(|| "RGBA buffer size overflow for scaled NV12 conversion".to_owned())?;
    let y_size = dw
        .checked_mul(dh)
        .ok_or_else(|| "scaled NV12 luma size overflow".to_owned())?;
    let total_nv12 = y_size
        .checked_add(y_size / 2)
        .ok_or_else(|| "scaled NV12 total size overflow".to_owned())?;
    if rgba.len() < needed || out_nv12.len() < total_nv12 {
        return Err("invalid dimensions or short buffer for scaled NV12 conversion".into());
    }

    let (y_plane, uv_plane) = out_nv12[..total_nv12].split_at_mut(y_size);
    // Precompute horizontal 16.8 fixed-point pixel-center bilinear tap offsets & weights once per frame
    let mut x_taps: Vec<(usize, usize, i32)> = Vec::with_capacity(dw);
    let sw_u64 = sw as u64;
    let dw_u64 = dw as u64;
    for dx in 0..dw {
        let num = ((dx as u64) * 2 + 1) * sw_u64 * 128;
        let fx = (num / dw_u64).saturating_sub(128);
        let ix0 = ((fx >> 8) as usize).min(sw - 1);
        let ix1 = (ix0 + 1).min(sw - 1);
        let wx = if num < dw_u64 * 128 {
            0
        } else {
            (fx & 0xff) as i32
        };
        x_taps.push((ix0 * 4, ix1 * 4, wx));
    }
    let params = ScaledNv12Params {
        src_stride,
        sh,
        dw,
        dh,
        x_taps_ptr: x_taps.as_ptr(),
        x_taps_len: x_taps.len(),
    };

    dispatch_nv12_bands(rgba, dw, dh, y_plane, uv_plane, |dy_start| {
        Nv12BandKind::Scaled { params, dy_start }
    });
    Ok(())
}

/// Fast integer BT.709 studio-swing RGBA8888 -> NV12 (`Y` plane + interleaved `UV` plane) converter
/// used by unit tests to validate the NV12 conversion path.
#[cfg(test)]
pub(crate) fn rgba_to_nv12(
    rgba: &[u8],
    src_w: u32,
    even_w: u32,
    even_h: u32,
    out_nv12: &mut Vec<u8>,
) -> Result<(), String> {
    let sw = src_w as usize;
    let ew = even_w as usize;
    let eh = even_h as usize;
    if ew < 2
        || eh < 2
        || sw < ew
        || sw > 32_768
        || eh > 32_768
        || (ew & 1) != 0
        || (eh & 1) != 0
    {
        return Err("invalid dimensions for NV12 conversion".into());
    }
    let needed = sw
        .checked_mul(4)
        .and_then(|st| st.checked_mul(eh))
        .ok_or_else(|| "RGBA buffer size overflow for NV12 conversion".to_owned())?;
    if rgba.len() < needed {
        return Err("short RGBA buffer for NV12 conversion".into());
    }
    let y_size = ew
        .checked_mul(eh)
        .ok_or_else(|| "NV12 luma size overflow".to_owned())?;
    let total_nv12 = y_size
        .checked_add(y_size / 2)
        .ok_or_else(|| "NV12 total size overflow".to_owned())?;
    out_nv12.resize(total_nv12, 0);
    rgba_to_nv12_into_slice(rgba, src_w, even_w, even_h, out_nv12)
}

#[cfg(any(target_os = "windows", test))]
fn parse_annex_b_nal_spans(raw: &[u8]) -> Vec<(usize, usize, u8)> {
    let mut nal_spans: Vec<(usize, usize, u8)> = Vec::new();
    let mut i = 0usize;
    let len = raw.len();
    let mut cur_start: Option<usize> = None;

    while i + 3 <= len {
        let sc_len = if i + 4 <= len && raw[i..i + 4] == [0, 0, 0, 1] {
            4
        } else if raw[i..i + 3] == [0, 0, 1] {
            3
        } else {
            0
        };
        if sc_len > 0 {
            if let Some(s) = cur_start
                && s < i
            {
                let nal_type = raw[s] & 0x1f;
                nal_spans.push((s, i, nal_type));
            }
            cur_start = Some(i + sc_len);
            i += sc_len;
        } else {
            i += 1;
        }
    }
    if let Some(s) = cur_start
        && s < len
    {
        let nal_type = raw[s] & 0x1f;
        nal_spans.push((s, len, nal_type));
    }
    nal_spans
}

#[cfg(any(target_os = "windows", test))]
fn trim_trailing_rbsp_zeroes(slice: &[u8]) -> &[u8] {
    let mut end = slice.len();
    while end > 1 && slice[end - 1] == 0 {
        end -= 1;
    }
    &slice[..end]
}

/// Extracts and caches `SPS` (`NAL 7`) and `PPS` (`NAL 8`) units from an out-of-band Annex-B
/// sequence header blob (such as Media Foundation `MF_MT_MPEG_SEQUENCE_HEADER`).
#[cfg(any(target_os = "windows", test))]
pub(crate) fn extract_sps_pps_from_annex_b(
    raw: &[u8],
    cached_sps: &mut Vec<u8>,
    cached_pps: &mut Vec<u8>,
) {
    for (s, e, nt) in parse_annex_b_nal_spans(raw) {
        match nt {
            7 => {
                let trimmed = trim_trailing_rbsp_zeroes(&raw[s..e]);
                if !trimmed.is_empty() {
                    cached_sps.clear();
                    cached_sps.extend_from_slice(trimmed);
                }
            }
            8 => {
                let trimmed = trim_trailing_rbsp_zeroes(&raw[s..e]);
                if !trimmed.is_empty() {
                    cached_pps.clear();
                    cached_pps.extend_from_slice(trimmed);
                }
            }
            _ => {}
        }
    }
}

/// Normalizes an Annex-B H.264 byte buffer from Media Foundation:
/// - Caches any SPS (`NAL 7`) and PPS (`NAL 8`) units encountered,
/// - Detects whether the access unit is an IDR (`NAL 5`) or `MFSampleExtension_CleanPoint` keyframe,
/// - Prepends cached `SPS` + `PPS` (preserving leading `AUD` `NAL 9` per ITU-T H.264 §7.4.1.2.3)
///   whenever a hardware MFT (Intel QSV / AMD AMF / NVENC) omits in-band parameter sets on
///   mid-stream `CODECAPI_AVEncVideoForceKeyFrame` keyframes.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn normalize_mf_h264_annex_b_with_clean_point(
    raw: &[u8],
    cached_sps: &mut Vec<u8>,
    cached_pps: &mut Vec<u8>,
    force_clean_point: bool,
) -> Option<(Vec<u8>, bool)> {
    let nal_spans = parse_annex_b_nal_spans(raw);
    if nal_spans.is_empty() {
        return None;
    }

    let mut has_sps = false;
    let mut has_pps = false;
    let mut is_idr = false;
    let mut has_vcl = false;

    for &(s, e, nt) in &nal_spans {
        match nt {
            7 => {
                let trimmed = trim_trailing_rbsp_zeroes(&raw[s..e]);
                if !trimmed.is_empty() {
                    has_sps = true;
                    cached_sps.clear();
                    cached_sps.extend_from_slice(trimmed);
                }
            }
            8 => {
                let trimmed = trim_trailing_rbsp_zeroes(&raw[s..e]);
                if !trimmed.is_empty() {
                    has_pps = true;
                    cached_pps.clear();
                    cached_pps.extend_from_slice(trimmed);
                }
            }
            5 => {
                is_idr = true;
                has_vcl = true;
            }
            1 | 2 => {
                has_vcl = true;
            }
            _ => {}
        }
    }
    if !has_vcl {
        return None;
    }

    let is_keyframe = is_idr || force_clean_point;
    let mut out = Vec::with_capacity(raw.len() + cached_sps.len() + cached_pps.len() + 32);
    if is_keyframe {
        let mut span_idx = 0usize;
        // Keep Access Unit Delimiter (`NAL 9`) strictly first per ITU-T H.264 §7.4.1.2.3.
        if nal_spans.first().is_some_and(|&(_, _, nt)| nt == 9) {
            let (s, e, _) = nal_spans[0];
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&raw[s..e]);
            span_idx = 1;
        }
        // Emit `SPS` -> `PPS` (inline or cached) unconditionally before any SEI or VCL slice!
        if !cached_sps.is_empty() {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(cached_sps);
        } else if has_sps
            && let Some(&(s, e, _)) = nal_spans.iter().find(|&&(_, _, nt)| nt == 7)
        {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&raw[s..e]);
        }
        if !cached_pps.is_empty() {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(cached_pps);
        } else if has_pps
            && let Some(&(s, e, _)) = nal_spans.iter().find(|&&(_, _, nt)| nt == 8)
        {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&raw[s..e]);
        }
        for &(s, e, nt) in &nal_spans[span_idx..] {
            if nt == 7 || nt == 8 {
                continue;
            }
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&raw[s..e]);
        }
    } else {
        for &(s, e, _) in &nal_spans {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&raw[s..e]);
        }
    }
    Some((out, is_keyframe))
}

#[cfg(test)]
pub(crate) fn normalize_mf_h264_annex_b(
    raw: &[u8],
    cached_sps: &mut Vec<u8>,
    cached_pps: &mut Vec<u8>,
) -> Option<(Vec<u8>, bool)> {
    normalize_mf_h264_annex_b_with_clean_point(raw, cached_sps, cached_pps, false)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod macos_vt {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::Mutex;

    type OSStatus = i32;
    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFBooleanRef = *const c_void;
    type CFNumberRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CVPixelBufferRef = *mut c_void;
    type CVImageBufferRef = *mut c_void;
    type VTCompressionSessionRef = *mut c_void;
    type VTSessionRef = *mut c_void;
    type CMSampleBufferRef = *mut c_void;
    type CMFormatDescriptionRef = *const c_void;
    type CMBlockBufferRef = *mut c_void;

    const K_CM_VIDEO_CODEC_TYPE_H264: u32 = 0x6176_6331; // 'avc1'
    const K_CM_VIDEO_CODEC_TYPE_HEVC: u32 = 0x6876_6331; // 'hvc1'
    const K_CV_PIXEL_FORMAT_TYPE_32BGRA: u32 = 0x4247_5241; // 'BGRA'
    const K_CF_NUMBER_SINT32_TYPE: isize = 3;
    const K_CF_NUMBER_FLOAT64_TYPE: isize = 6;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CMTime {
        value: i64,
        timescale: i32,
        flags: u32,
        epoch: i64,
    }

    type VTCompressionOutputCallback = extern "C" fn(
        output_callback_ref_con: *mut c_void,
        source_frame_ref_con: *mut c_void,
        status: OSStatus,
        info_flags: u32,
        sample_buffer: CMSampleBufferRef,
    );

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: CFBooleanRef;
        static kCFBooleanFalse: CFBooleanRef;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        static kCFTypeArrayCallBacks: c_void;

        fn CFRelease(cf: CFTypeRef);
        fn CFArrayCreate(
            allocator: CFAllocatorRef,
            values: *const *const c_void,
            num_values: isize,
            callbacks: *const c_void,
        ) -> CFArrayRef;
        fn CFNumberCreate(
            allocator: CFAllocatorRef,
            the_type: isize,
            value_ptr: *const c_void,
        ) -> CFNumberRef;
        fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: isize) -> *const c_void;
        fn CFDictionaryContainsKey(the_dict: CFDictionaryRef, key: *const c_void) -> u8;
        fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
        fn CFBooleanGetValue(boolean: CFBooleanRef) -> u8;
    }

    #[cfg(target_os = "macos")]
    #[link(name = "IOSurface", kind = "framework")]
    unsafe extern "C" {
        fn IOSurfaceLookup(csid: u32) -> *mut c_void;
        fn IOSurfaceGetWidth(surface: *const c_void) -> usize;
        fn IOSurfaceGetHeight(surface: *const c_void) -> usize;
    }

    #[link(name = "CoreVideo", kind = "framework")]
    unsafe extern "C" {
        fn CVPixelBufferCreate(
            allocator: CFAllocatorRef,
            width: usize,
            height: usize,
            pixel_format_type: u32,
            pixel_buffer_attributes: CFDictionaryRef,
            pixel_buffer_out: *mut CVPixelBufferRef,
        ) -> OSStatus;
        #[cfg(target_os = "macos")]
        fn CVPixelBufferCreateWithIOSurface(
            allocator: CFAllocatorRef,
            surface: *mut c_void,
            pixel_buffer_attributes: CFDictionaryRef,
            pixel_buffer_out: *mut CVPixelBufferRef,
        ) -> OSStatus;
        fn CVPixelBufferRelease(texture: CVPixelBufferRef);
        fn CVPixelBufferLockBaseAddress(pixel_buffer: CVPixelBufferRef, lock_flags: u64)
        -> OSStatus;
        fn CVPixelBufferUnlockBaseAddress(
            pixel_buffer: CVPixelBufferRef,
            unlock_flags: u64,
        ) -> OSStatus;
        fn CVPixelBufferGetBaseAddress(pixel_buffer: CVPixelBufferRef) -> *mut u8;
        fn CVPixelBufferGetBytesPerRow(pixel_buffer: CVPixelBufferRef) -> usize;
    }

    #[link(name = "CoreMedia", kind = "framework")]
    unsafe extern "C" {
        static kCMTimeInvalid: CMTime;
        static kCMSampleAttachmentKey_NotSync: CFStringRef;
        static kCMFormatDescriptionColorPrimaries_ITU_R_709_2: CFStringRef;
        static kCMFormatDescriptionTransferFunction_ITU_R_709_2: CFStringRef;
        static kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2: CFStringRef;

        fn CMSampleBufferGetFormatDescription(sbuf: CMSampleBufferRef) -> CMFormatDescriptionRef;
        fn CMSampleBufferGetSampleAttachmentsArray(
            sbuf: CMSampleBufferRef,
            create_if_necessary: u8,
        ) -> CFArrayRef;
        fn CMSampleBufferGetDataBuffer(sbuf: CMSampleBufferRef) -> CMBlockBufferRef;
        fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            video_desc: CMFormatDescriptionRef,
            parameter_set_index: usize,
            parameter_set_pointer_out: *mut *const u8,
            parameter_set_size_out: *mut usize,
            parameter_set_count_out: *mut usize,
            nal_unit_header_length_out: *mut i32,
        ) -> OSStatus;
        fn CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
            video_desc: CMFormatDescriptionRef,
            parameter_set_index: usize,
            parameter_set_pointer_out: *mut *const u8,
            parameter_set_size_out: *mut usize,
            parameter_set_count_out: *mut usize,
            nal_unit_header_length_out: *mut i32,
        ) -> OSStatus;
        fn CMBlockBufferGetDataPointer(
            the_buffer: CMBlockBufferRef,
            offset: usize,
            length_at_offset_out: *mut usize,
            total_length_out: *mut usize,
            data_pointer_out: *mut *mut u8,
        ) -> OSStatus;
        fn CMBlockBufferCopyDataBytes(
            the_source_buffer: CMBlockBufferRef,
            offset_to_data: usize,
            data_length: usize,
            destination: *mut u8,
        ) -> OSStatus;
    }

    #[link(name = "VideoToolbox", kind = "framework")]
    unsafe extern "C" {
        static kVTCompressionPropertyKey_RealTime: CFStringRef;
        static kVTCompressionPropertyKey_AllowFrameReordering: CFStringRef;
        static kVTCompressionPropertyKey_AllowOpenGOP: CFStringRef;
        static kVTCompressionPropertyKey_MaxFrameDelayCount: CFStringRef;
        static kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality: CFStringRef;
        static kVTCompressionPropertyKey_ProfileLevel: CFStringRef;
        static kVTCompressionPropertyKey_ColorPrimaries: CFStringRef;
        static kVTCompressionPropertyKey_TransferFunction: CFStringRef;
        static kVTCompressionPropertyKey_YCbCrMatrix: CFStringRef;
        static kVTCompressionPropertyKey_AverageBitRate: CFStringRef;
        static kVTCompressionPropertyKey_DataRateLimits: CFStringRef;
        static kVTCompressionPropertyKey_MaxKeyFrameInterval: CFStringRef;
        static kVTCompressionPropertyKey_ExpectedFrameRate: CFStringRef;
        static kVTProfileLevel_H264_High_AutoLevel: CFStringRef;
        static kVTProfileLevel_H264_Main_AutoLevel: CFStringRef;
        static kVTProfileLevel_H264_Baseline_AutoLevel: CFStringRef;
        static kVTEncodeFrameOptionKey_ForceKeyFrame: CFStringRef;

        fn VTCompressionSessionCreate(
            allocator: CFAllocatorRef,
            width: i32,
            height: i32,
            codec_type: u32,
            encoder_specification: CFDictionaryRef,
            source_image_buffer_attributes: CFDictionaryRef,
            compressed_data_allocator: CFAllocatorRef,
            output_callback: Option<VTCompressionOutputCallback>,
            output_callback_ref_con: *mut c_void,
            compression_session_out: *mut VTCompressionSessionRef,
        ) -> OSStatus;
        fn VTSessionSetProperty(
            session: VTSessionRef,
            property_key: CFStringRef,
            property_value: CFTypeRef,
        ) -> OSStatus;
        fn VTCompressionSessionPrepareToEncodeFrames(session: VTCompressionSessionRef) -> OSStatus;
        fn VTCompressionSessionEncodeFrame(
            session: VTCompressionSessionRef,
            image_buffer: CVImageBufferRef,
            presentation_time_stamp: CMTime,
            duration: CMTime,
            frame_properties: CFDictionaryRef,
            source_frame_refcon: *mut c_void,
            info_flags_out: *mut u32,
        ) -> OSStatus;
        fn VTCompressionSessionCompleteFrames(
            session: VTCompressionSessionRef,
            complete_until_presentation_time_stamp: CMTime,
        ) -> OSStatus;
        fn VTCompressionSessionInvalidate(session: VTCompressionSessionRef);
    }

    struct CallbackSlot {
        is_hevc: bool,
        #[allow(clippy::type_complexity)]
        output: Mutex<Option<Result<(Vec<u8>, bool), String>>>,
    }

    extern "C" fn vt_output_callback(
        output_callback_ref_con: *mut c_void,
        _source_frame_ref_con: *mut c_void,
        status: OSStatus,
        _info_flags: u32,
        sample_buffer: CMSampleBufferRef,
    ) {
        if output_callback_ref_con.is_null() {
            return;
        }
        let slot = unsafe { &*(output_callback_ref_con as *const CallbackSlot) };
        let res = if status != 0 {
            Err(format!("VideoToolbox encode callback status {status}"))
        } else if sample_buffer.is_null() {
            Err("VideoToolbox returned null CMSampleBuffer".into())
        } else {
            unsafe { extract_annex_b_from_sample_buffer(sample_buffer, slot.is_hevc) }
        };
        if let Ok(mut guard) = slot.output.lock() {
            *guard = Some(res);
        }
    }

    unsafe fn extract_annex_b_from_sample_buffer(
        sbuf: CMSampleBufferRef,
        is_hevc: bool,
    ) -> Result<(Vec<u8>, bool), String> {
        let mut is_keyframe = true;
        let attachments = unsafe { CMSampleBufferGetSampleAttachmentsArray(sbuf, 0) };
        if !attachments.is_null() && unsafe { CFArrayGetCount(attachments) } > 0 {
            let dict = unsafe { CFArrayGetValueAtIndex(attachments, 0) } as CFDictionaryRef;
            if !dict.is_null()
                && unsafe { CFDictionaryContainsKey(dict, kCMSampleAttachmentKey_NotSync) } != 0
            {
                let not_sync =
                    unsafe { CFDictionaryGetValue(dict, kCMSampleAttachmentKey_NotSync) }
                        as CFBooleanRef;
                if !not_sync.is_null() && unsafe { CFBooleanGetValue(not_sync) } != 0 {
                    is_keyframe = false;
                }
            }
        }

        let mut annex_b = Vec::with_capacity(8192);
        let mut nalu_len_bytes: usize = 4;

        let fmt_desc = unsafe { CMSampleBufferGetFormatDescription(sbuf) };
        if !fmt_desc.is_null() {
            let mut param_count: usize = 0;
            let mut nal_hdr_len: i32 = 4;
            let st = unsafe {
                if is_hevc {
                    CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                        fmt_desc,
                        0,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        &mut param_count,
                        &mut nal_hdr_len,
                    )
                } else {
                    CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                        fmt_desc,
                        0,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        &mut param_count,
                        &mut nal_hdr_len,
                    )
                }
            };
            if st == 0 && (1..=4).contains(&nal_hdr_len) {
                nalu_len_bytes = nal_hdr_len as usize;
            }
            if is_keyframe && st == 0 {
                for idx in 0..param_count {
                    let mut p_ptr: *const u8 = ptr::null();
                    let mut p_len: usize = 0;
                    let ps_st = unsafe {
                        if is_hevc {
                            CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                                fmt_desc,
                                idx,
                                &mut p_ptr,
                                &mut p_len,
                                ptr::null_mut(),
                                ptr::null_mut(),
                            )
                        } else {
                            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                                fmt_desc,
                                idx,
                                &mut p_ptr,
                                &mut p_len,
                                ptr::null_mut(),
                                ptr::null_mut(),
                            )
                        }
                    };
                    if ps_st == 0 && !p_ptr.is_null() && p_len > 0 {
                        annex_b.extend_from_slice(&[0, 0, 0, 1]);
                        let slice = unsafe { std::slice::from_raw_parts(p_ptr, p_len) };
                        annex_b.extend_from_slice(slice);
                    }
                }
            }
        }

        let block_buf = unsafe { CMSampleBufferGetDataBuffer(sbuf) };
        if block_buf.is_null() {
            return Err("CMSampleBuffer has no data buffer".into());
        }

        let mut len_at_offset: usize = 0;
        let mut total_len: usize = 0;
        let mut data_ptr: *mut u8 = ptr::null_mut();
        let st = unsafe {
            CMBlockBufferGetDataPointer(
                block_buf,
                0,
                &mut len_at_offset,
                &mut total_len,
                &mut data_ptr,
            )
        };
        if st != 0 || total_len == 0 {
            return Err(format!("CMBlockBufferGetDataPointer failed: {st}"));
        }

        let owned_copy: Vec<u8>;
        let avcc_bytes: &[u8] = if len_at_offset >= total_len && !data_ptr.is_null() {
            unsafe { std::slice::from_raw_parts(data_ptr, total_len) }
        } else {
            let mut tmp = vec![0u8; total_len];
            let cp = unsafe { CMBlockBufferCopyDataBytes(block_buf, 0, total_len, tmp.as_mut_ptr()) };
            if cp != 0 {
                return Err(format!("CMBlockBufferCopyDataBytes failed: {cp}"));
            }
            owned_copy = tmp;
            &owned_copy
        };

        let mut offset = 0usize;
        while offset + nalu_len_bytes <= avcc_bytes.len() {
            let mut nalu_len = 0usize;
            for &b in &avcc_bytes[offset..offset + nalu_len_bytes] {
                nalu_len = (nalu_len << 8) | (b as usize);
            }
            offset += nalu_len_bytes;
            if nalu_len == 0 || offset + nalu_len > avcc_bytes.len() {
                break;
            }
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(&avcc_bytes[offset..offset + nalu_len]);
            offset += nalu_len;
        }

        if annex_b.is_empty() {
            return Err("empty H.264 Annex-B output".into());
        }
        Ok((annex_b, is_keyframe))
    }

    pub struct VideoToolboxH264Encoder {
        session: VTCompressionSessionRef,
        pixel_buf: CVPixelBufferRef,
        slot: Box<CallbackSlot>,
        is_hevc: bool,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        frame_index: i64,
        next_pts_us: i64,
        last_encode_at: Option<std::time::Instant>,
    }

    // SAFETY: `VideoToolboxH264Encoder` owns its `VTCompressionSessionRef` and `CVPixelBufferRef`
    // exclusively and is only accessed behind `&mut self` (never concurrently from two threads).
    unsafe impl Send for VideoToolboxH264Encoder {}

    impl Drop for VideoToolboxH264Encoder {
        fn drop(&mut self) {
            unsafe {
                if !self.session.is_null() {
                    VTCompressionSessionInvalidate(self.session);
                    CFRelease(self.session as CFTypeRef);
                    self.session = ptr::null_mut();
                }
                if !self.pixel_buf.is_null() {
                    CVPixelBufferRelease(self.pixel_buf);
                    self.pixel_buf = ptr::null_mut();
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    struct CfRefGuard(*const c_void);
    #[cfg(target_os = "macos")]
    impl Drop for CfRefGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    #[cfg(target_os = "macos")]
    struct CvPixelBufGuard(CVPixelBufferRef);
    #[cfg(target_os = "macos")]
    impl Drop for CvPixelBufGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CVPixelBufferRelease(self.0) };
            }
        }
    }

    impl VideoToolboxH264Encoder {
        pub const fn supports_hevc() -> bool {
            true
        }

        pub fn new(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Result<Self, String> {
            Self::new_with_codec(width, height, fps, bitrate_bps, false)
        }

        pub fn new_with_codec(
            width: u32,
            height: u32,
            fps: u32,
            bitrate_bps: u32,
            prefer_hevc: bool,
        ) -> Result<Self, String> {
            let even_w = (width & !1).max(16);
            let even_h = (height & !1).max(16);
            let fps_clamped = fps.clamp(1, 144);
            let bps_clamped = bitrate_bps.clamp(100_000, 60_000_000);

            let mut slot = Box::new(CallbackSlot {
                is_hevc: prefer_hevc,
                output: Mutex::new(None),
            });
            let slot_ptr: *mut c_void = (&mut *slot as *mut CallbackSlot).cast();

            let mut session: VTCompressionSessionRef = ptr::null_mut();
            let mut active_hevc = prefer_hevc;
            let mut status = if prefer_hevc {
                unsafe {
                    VTCompressionSessionCreate(
                        ptr::null(),
                        even_w as i32,
                        even_h as i32,
                        K_CM_VIDEO_CODEC_TYPE_HEVC,
                        ptr::null(),
                        ptr::null(),
                        ptr::null(),
                        Some(vt_output_callback),
                        slot_ptr,
                        &mut session,
                    )
                }
            } else {
                -1
            };
            if status != 0 || session.is_null() {
                active_hevc = false;
                slot.is_hevc = false;
                session = ptr::null_mut();
                status = unsafe {
                    VTCompressionSessionCreate(
                        ptr::null(),
                        even_w as i32,
                        even_h as i32,
                        K_CM_VIDEO_CODEC_TYPE_H264,
                        ptr::null(),
                        ptr::null(),
                        ptr::null(),
                        Some(vt_output_callback),
                        slot_ptr,
                        &mut session,
                    )
                };
            }
            if status != 0 || session.is_null() {
                return Err(format!(
                    "VTCompressionSessionCreate({even_w}x{even_h}) failed: {status}"
                ));
            }

            let mut pixel_buf: CVPixelBufferRef = ptr::null_mut();
            let pb_status = unsafe {
                CVPixelBufferCreate(
                    ptr::null(),
                    even_w as usize,
                    even_h as usize,
                    K_CV_PIXEL_FORMAT_TYPE_32BGRA,
                    ptr::null(),
                    &mut pixel_buf,
                )
            };
            if pb_status != 0 || pixel_buf.is_null() {
                unsafe {
                    VTCompressionSessionInvalidate(session);
                    CFRelease(session as CFTypeRef);
                }
                return Err(format!("CVPixelBufferCreate failed: {pb_status}"));
            }

            let mut enc = Self {
                session,
                pixel_buf,
                slot,
                is_hevc: active_hevc,
                width: even_w,
                height: even_h,
                fps: fps_clamped,
                bitrate_bps: bps_clamped,
                frame_index: 0,
                next_pts_us: 0,
                last_encode_at: None,
            };
            enc.configure_properties()?;
            Ok(enc)
        }

        pub fn is_hevc(&self) -> bool {
            self.is_hevc
        }

        fn configure_properties(&mut self) -> Result<(), String> {
            unsafe {
                let _ = VTSessionSetProperty(
                    self.session as VTSessionRef,
                    kVTCompressionPropertyKey_RealTime,
                    kCFBooleanTrue,
                );
                let _ = VTSessionSetProperty(
                    self.session as VTSessionRef,
                    kVTCompressionPropertyKey_AllowFrameReordering,
                    kCFBooleanFalse,
                );
                let _ = VTSessionSetProperty(
                    self.session as VTSessionRef,
                    kVTCompressionPropertyKey_AllowOpenGOP,
                    kCFBooleanFalse,
                );
                let _ = VTSessionSetProperty(
                    self.session as VTSessionRef,
                    kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality,
                    kCFBooleanFalse,
                );
                // Tag explicit ITU-R BT.709 color space so Windows D3D11VA & Android MediaCodec
                // never misinterpret macOS Display P3 / unspecified YCbCr matrices on UI text!
                let _ = VTSessionSetProperty(
                    self.session as VTSessionRef,
                    kVTCompressionPropertyKey_ColorPrimaries,
                    kCMFormatDescriptionColorPrimaries_ITU_R_709_2,
                );
                let _ = VTSessionSetProperty(
                    self.session as VTSessionRef,
                    kVTCompressionPropertyKey_TransferFunction,
                    kCMFormatDescriptionTransferFunction_ITU_R_709_2,
                );
                let _ = VTSessionSetProperty(
                    self.session as VTSessionRef,
                    kVTCompressionPropertyKey_YCbCrMatrix,
                    kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2,
                );
                self.set_cf_int32(kVTCompressionPropertyKey_MaxFrameDelayCount, 0);
                if !self.is_hevc {
                    // Use H.264 High AutoLevel (CABAC + 8x8 DCT transform for ~30% sharper UI text)
                    // with strict `AllowFrameReordering = false` & `MaxFrameDelayCount = 0`
                    // (0 B-frames, 0 reorder latency), falling back to Main -> ConstrainedBaseline -> Baseline.
                    if VTSessionSetProperty(
                        self.session as VTSessionRef,
                        kVTCompressionPropertyKey_ProfileLevel,
                        kVTProfileLevel_H264_High_AutoLevel,
                    ) != 0
                        && VTSessionSetProperty(
                            self.session as VTSessionRef,
                            kVTCompressionPropertyKey_ProfileLevel,
                            kVTProfileLevel_H264_Main_AutoLevel,
                        ) != 0
                    {
                        // VideoToolbox added `kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel` in
                        // iOS 15.0 / macOS 12; resolve dynamically via `dlsym` so iOS 14.x does not abort
                        // during `dyld` launch binding.
                        let constrained_sym = libc::dlsym(
                            libc::RTLD_DEFAULT,
                            c"kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel".as_ptr(),
                        );
                        let constrained_level = if constrained_sym.is_null() {
                            ptr::null()
                        } else {
                            *(constrained_sym as *const CFStringRef)
                        };
                        let constrained_ok = !constrained_level.is_null()
                            && VTSessionSetProperty(
                                self.session as VTSessionRef,
                                kVTCompressionPropertyKey_ProfileLevel,
                                constrained_level,
                            ) == 0;
                        if !constrained_ok {
                            let _ = VTSessionSetProperty(
                                self.session as VTSessionRef,
                                kVTCompressionPropertyKey_ProfileLevel,
                                kVTProfileLevel_H264_Baseline_AutoLevel,
                            );
                        }
                    }
                }
                self.set_cf_int32(kVTCompressionPropertyKey_ExpectedFrameRate, self.fps as i32);
                // Ultra-long closed GOP (7,200 frames): eliminates periodic IDR bitrate spikes
                // because lost/late packets trigger an instant on-demand PLI keyframe in < 1 RTT!
                self.set_cf_int32(kVTCompressionPropertyKey_MaxKeyFrameInterval, 7_200);
                self.set_cf_int32(
                    kVTCompressionPropertyKey_AverageBitRate,
                    self.bitrate_bps as i32,
                );
                self.set_data_rate_limits(self.bitrate_bps);
                let prep = VTCompressionSessionPrepareToEncodeFrames(self.session);
                if prep != 0 {
                    return Err(format!("VTCompressionSessionPrepareToEncodeFrames failed: {prep}"));
                }
            }
            Ok(())
        }

        unsafe fn set_data_rate_limits(&self, bitrate_bps: u32) {
            // 3.6x 1-second peak burst allowance (`45 / 100` bytes/sec, floor 192 KB/s) so IDR keyframes
            // and UI motion never starve trailing P-frames into high-QP macroblock blur.
            let bytes_per_sec = ((u64::from(bitrate_bps) * 45) / 100).max(192 * 1024) as i32;
            let period_secs: f64 = 1.0;
            let n_bytes = unsafe {
                CFNumberCreate(
                    ptr::null(),
                    K_CF_NUMBER_SINT32_TYPE,
                    (&bytes_per_sec as *const i32).cast(),
                )
            };
            let n_secs = unsafe {
                CFNumberCreate(
                    ptr::null(),
                    K_CF_NUMBER_FLOAT64_TYPE,
                    (&period_secs as *const f64).cast(),
                )
            };
            if !n_bytes.is_null() && !n_secs.is_null() {
                let vals = [n_bytes, n_secs];
                let arr = unsafe { CFArrayCreate(ptr::null(), vals.as_ptr(), 2, &kCFTypeArrayCallBacks) };
                if !arr.is_null() {
                    let _ = unsafe {
                        VTSessionSetProperty(
                            self.session as VTSessionRef,
                            kVTCompressionPropertyKey_DataRateLimits,
                            arr,
                        )
                    };
                    unsafe { CFRelease(arr) };
                }
            }
            if !n_bytes.is_null() {
                unsafe { CFRelease(n_bytes) };
            }
            if !n_secs.is_null() {
                unsafe { CFRelease(n_secs) };
            }
        }

        unsafe fn set_cf_int32(&self, key: CFStringRef, value: i32) {
            let num = unsafe {
                CFNumberCreate(
                    ptr::null(),
                    K_CF_NUMBER_SINT32_TYPE,
                    (&value as *const i32).cast(),
                )
            };
            if !num.is_null() {
                let _ = unsafe { VTSessionSetProperty(self.session as VTSessionRef, key, num) };
                unsafe { CFRelease(num) };
            }
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn bitrate_bps(&self) -> u32 {
            self.bitrate_bps
        }

        pub fn set_bitrate(&mut self, bitrate_bps: u32) {
            let clamped = bitrate_bps.clamp(100_000, 60_000_000);
            if clamped.abs_diff(self.bitrate_bps) < 35_000 {
                return;
            }
            self.bitrate_bps = clamped;
            unsafe {
                self.set_cf_int32(kVTCompressionPropertyKey_AverageBitRate, clamped as i32);
                self.set_data_rate_limits(clamped);
            }
        }

        pub fn set_fps(&mut self, fps: u32) {
            let clamped = fps.clamp(1, 144);
            if clamped == self.fps {
                return;
            }
            self.fps = clamped;
            unsafe {
                self.set_cf_int32(kVTCompressionPropertyKey_ExpectedFrameRate, clamped as i32);
            }
        }

        pub fn set_quality_bounds(&mut self, _qp_min: u8, _qp_max: u8) {}

        fn submit_image_buffer(
            &mut self,
            image_buf: CVImageBufferRef,
            force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            if let Ok(mut guard) = self.slot.output.lock() {
                *guard = None;
            }

            let now_enc = std::time::Instant::now();
            let nominal_us = (1_000_000i64 / i64::from(self.fps.max(1))).max(4_166);
            let dt_us = match self.last_encode_at {
                Some(prev) => (now_enc.saturating_duration_since(prev).as_micros())
                    .clamp(4_166, 125_000) as i64,
                None => nominal_us,
            };
            self.last_encode_at = Some(now_enc);
            let pts_us = self.next_pts_us;
            self.next_pts_us = self.next_pts_us.saturating_add(dt_us);
            let pts = CMTime {
                value: pts_us,
                timescale: 1_000_000,
                flags: 1, // kCMTimeFlags_Valid
                epoch: 0,
            };
            self.frame_index = self.frame_index.saturating_add(1);

            let frame_props = if force_keyframe || self.frame_index == 1 {
                unsafe {
                    let keys = [kVTEncodeFrameOptionKey_ForceKeyFrame];
                    let vals = [kCFBooleanTrue];
                    CFDictionaryCreate(
                        ptr::null(),
                        keys.as_ptr(),
                        vals.as_ptr(),
                        1,
                        &kCFTypeDictionaryKeyCallBacks,
                        &kCFTypeDictionaryValueCallBacks,
                    )
                }
            } else {
                ptr::null()
            };

            let mut info_flags: u32 = 0;
            let enc_st = unsafe {
                VTCompressionSessionEncodeFrame(
                    self.session,
                    image_buf,
                    pts,
                    kCMTimeInvalid,
                    frame_props,
                    ptr::null_mut(),
                    &mut info_flags,
                )
            };
            if !frame_props.is_null() {
                unsafe { CFRelease(frame_props as CFTypeRef) };
            }
            if enc_st != 0 {
                return Err(format!("VTCompressionSessionEncodeFrame failed: {enc_st}"));
            }

            let flush_st = unsafe { VTCompressionSessionCompleteFrames(self.session, kCMTimeInvalid) };
            if flush_st != 0 {
                return Err(format!(
                    "VTCompressionSessionCompleteFrames failed: {flush_st}"
                ));
            }

            let encoded = self
                .slot
                .output
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .ok_or_else(|| "VideoToolbox produced no output frame".to_owned())??;

            Ok((encoded.0, encoded.1, self.width, self.height))
        }

        /// True zero-copy GPU `IOSurface` (`BGRA8Unorm`) -> Apple Silicon `VideoToolbox` Media Engine
        /// hardware H.264/HEVC encode (`0` CPU pixel reads, hardware-scaled to `max_short_edge_px`).
        pub fn encode_iosurface(
            &mut self,
            surface_id: u32,
            force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            self.encode_iosurface_scaled(surface_id, 0, force_keyframe)
        }

        pub fn encode_iosurface_scaled(
            &mut self,
            surface_id: u32,
            max_short_edge_px: u32,
            force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (surface_id, max_short_edge_px, force_keyframe);
                Err("IOSurface zero-copy encode is macOS-only".into())
            }
            #[cfg(target_os = "macos")]
            {
                if surface_id == 0 {
                    return Err("IOSurface ID is 0".into());
                }
                let surf = unsafe { IOSurfaceLookup(surface_id) };
                if surf.is_null() {
                    return Err(format!("IOSurfaceLookup({surface_id}) returned null"));
                }
                let _surf_guard = CfRefGuard(surf as *const c_void);

                let sw = unsafe { IOSurfaceGetWidth(surf) } as u32;
                let sh = unsafe { IOSurfaceGetHeight(surf) } as u32;
                if sw < 16 || sh < 16 || (sw & 1) != 0 || (sh & 1) != 0 {
                    return Err(format!("IOSurface {sw}x{sh} requires even >=16 dimensions"));
                }
                let (dst_w, dst_h) = super::compute_scaled_even_dims(sw, sh, max_short_edge_px);
                if dst_w != self.width || dst_h != self.height {
                    *self = Self::new_with_codec(dst_w, dst_h, self.fps, self.bitrate_bps, self.is_hevc)?;
                }

                let mut io_pb: CVPixelBufferRef = ptr::null_mut();
                let pb_st = unsafe {
                    CVPixelBufferCreateWithIOSurface(ptr::null(), surf, ptr::null(), &mut io_pb)
                };
                if pb_st != 0 || io_pb.is_null() {
                    return Err(format!("CVPixelBufferCreateWithIOSurface failed: {pb_st}"));
                }
                let _pb_guard = CvPixelBufGuard(io_pb);

                self.submit_image_buffer(io_pb as CVImageBufferRef, force_keyframe)
            }
        }

        /// Drains any additional already-encoded access units queued from a multi-output hardware MFT tick.
        pub fn take_pending_output(&mut self) -> Option<(Vec<u8>, bool, u32, u32)> {
            None
        }

        /// Polls non-blocking pending hardware encoder outputs without submitting a new input frame.
        #[allow(clippy::type_complexity)]
        pub fn poll_pending_outputs(
            &mut self,
        ) -> Result<Option<(Vec<u8>, bool, u32, u32)>, String> {
            Ok(self.take_pending_output())
        }

        /// Hardware-encodes an RGBA8888 frame into Annex-B H.264/HEVC bytes (`(annex_b, is_keyframe)`).
        /// Automatically recreates the compression session if dimensions change.
        pub fn encode_rgba(
            &mut self,
            rgba: &[u8],
            src_w: u32,
            src_h: u32,
            force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            self.encode_rgba_scaled(rgba, src_w, src_h, 0, force_keyframe)
        }

        pub fn encode_rgba_scaled(
            &mut self,
            rgba: &[u8],
            src_w: u32,
            src_h: u32,
            max_short_edge_px: u32,
            force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            let sw = src_w as usize;
            let sh = src_h as usize;
            if sw < 2 || sh < 2 || sw > 32_768 || sh > 32_768 {
                return Err("RGBA source dimensions out of supported 2..=32768 range".into());
            }
            let src_stride = sw
                .checked_mul(4)
                .ok_or_else(|| "RGBA source stride overflow".to_owned())?;
            let needed = src_stride
                .checked_mul(sh)
                .ok_or_else(|| "RGBA source buffer size overflow".to_owned())?;
            if rgba.len() < needed {
                return Err("RGBA frame shorter than expected dimensions".into());
            }

            let (dst_w, dst_h) = super::compute_scaled_even_dims(src_w, src_h, max_short_edge_px);
            if dst_w != self.width || dst_h != self.height {
                *self = Self::new_with_codec(dst_w, dst_h, self.fps, self.bitrate_bps, self.is_hevc)?;
            }

            unsafe {
                let lock_st = CVPixelBufferLockBaseAddress(self.pixel_buf, 0);
                if lock_st != 0 {
                    return Err(format!("CVPixelBufferLockBaseAddress failed: {lock_st}"));
                }
                let dst_base = CVPixelBufferGetBaseAddress(self.pixel_buf);
                let dst_stride = CVPixelBufferGetBytesPerRow(self.pixel_buf);
                let copy_cols = dst_w as usize;
                if !dst_base.is_null() && dst_stride >= copy_cols * 4 {
                    if src_w >= dst_w
                        && src_h >= dst_h
                        && (src_w & !1) == dst_w
                        && (src_h & !1) == dst_h
                    {
                        for y in 0..(dst_h as usize) {
                            let src_row = &rgba[y * src_stride..y * src_stride + copy_cols * 4];
                            let dst_row = std::slice::from_raw_parts_mut(
                                dst_base.add(y * dst_stride),
                                copy_cols * 4,
                            );
                            for (&s, d) in src_row.as_chunks::<4>().0.iter().zip(dst_row.as_chunks_mut::<4>().0.iter_mut()) {
                                let px = u32::from_le_bytes(s);
                                let bgra = ((px & 0x0000_00FF) << 16)
                                    | (px & 0x0000_FF00)
                                    | ((px >> 16) & 0x0000_00FF)
                                    | 0xFF00_0000;
                                *d = bgra.to_le_bytes();
                            }
                        }
                    } else {
                        for dy in 0..(dst_h as usize) {
                            let sy = ((dy * sh) / (dst_h as usize)).min(sh - 1);
                            let src_row = &rgba[sy * src_stride..sy * src_stride + src_stride];
                            let dst_row = std::slice::from_raw_parts_mut(
                                dst_base.add(dy * dst_stride),
                                copy_cols * 4,
                            );
                            for dx in 0..copy_cols {
                                let sx = (((dx * sw) / copy_cols).min(sw - 1)) * 4;
                                let dp = dx * 4;
                                dst_row[dp] = src_row[sx + 2];
                                dst_row[dp + 1] = src_row[sx + 1];
                                dst_row[dp + 2] = src_row[sx];
                                dst_row[dp + 3] = 255;
                            }
                        }
                    }
                }
                let _ = CVPixelBufferUnlockBaseAddress(self.pixel_buf, 0);
            }

            self.submit_image_buffer(self.pixel_buf as CVImageBufferRef, force_keyframe)
        }
    }
}

#[cfg(target_os = "windows")]
mod win_mf {
    use std::mem::ManuallyDrop;
    use std::ptr;

    use windows::core::{GUID, Interface};
    use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
    use windows::Win32::Media::MediaFoundation::{
        CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonLowLatency,
        CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate,
        CODECAPI_AVEncCommonQuality, CODECAPI_AVEncCommonQualityVsSpeed,
        CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncCommonRealTime,
        CODECAPI_AVEncH264CABACEnable, CODECAPI_AVEncMPVDefaultBPictureCount,
        CODECAPI_AVEncMPVGOPOpen, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncMPVSceneDetection,
        CODECAPI_AVEncNumWorkerThreads, CODECAPI_AVEncVideoForceKeyFrame,
        CODECAPI_AVEncVideoMaxKeyframeDistance, CODECAPI_AVEncVideoMaxNumRefFrame,
        CODECAPI_AVEncVideoMaxQP, CODECAPI_AVEncVideoMinQP, CODECAPI_AVLowLatencyMode,
        CODECAPI_AVScenarioInfo, ICodecAPI, IMFActivate, IMFMediaType, IMFSample, IMFShutdown,
        IMFTransform, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video,
        MFNominalRange_16_235, MFSampleExtension_CleanPoint, MFStartup, MFTEnumEx,
        MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_COMMAND_FLUSH,
        MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
        MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES,
        MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MFVideoFormat_H264,
        MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
        MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, MF_E_TRANSFORM_NEED_MORE_INPUT,
        MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
        MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE,
        MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
        MF_MT_YUV_MATRIX, MF_VERSION, eAVEncCommonRateControlMode_CBR,
        eAVEncCommonRateControlMode_LowDelayVBR, eAVEncCommonRateControlMode_PeakConstrainedVBR,
        eAVEncH264VProfile_Base, eAVScenarioInfo_DisplayRemoting,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree,
    };
    use windows::Win32::System::Variant::{
        VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_UI4,
    };

    /// Built-in Windows 10/11 synchronous H.264 encoder MFT (`mfh264enc.dll`).
    const CLSID_CMS_H264_ENCODER_MFT: GUID =
        GUID::from_u128(0x6ca50344_051a_4ded_9779_a43305165e35);
    /// `eAVEncH264VProfile_Main` (`77`) and `eAVEncH264VProfile_High` (`100`).
    const H264_PROFILE_MAIN: u32 = 77;
    const H264_PROFILE_HIGH: u32 = 100;

    fn make_variant_bool(val: bool) -> VARIANT {
        VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_BOOL,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: VARIANT_0_0_0 {
                        boolVal: if val { VARIANT_TRUE } else { VARIANT_FALSE },
                    },
                }),
            },
        }
    }

    fn make_variant_u32(val: u32) -> VARIANT {
        VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_UI4,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: VARIANT_0_0_0 { ulVal: val },
                }),
            },
        }
    }

    static WIN_ASYNC_MFT_DISABLED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    struct SendEventGen(windows::Win32::Media::MediaFoundation::IMFMediaEventGenerator);
    // SAFETY: `IMFMediaEventGenerator::GetEvent` is thread-safe across MTA threads initialized
    // with `CoInitializeEx(None, COINIT_MULTITHREADED)`.
    unsafe impl Send for SendEventGen {}

    pub struct VideoToolboxH264Encoder {
        transform: IMFTransform,
        activate: Option<IMFActivate>,
        codec_api: Option<ICodecAPI>,
        dxgi_manager: Option<windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager>,
        _d3d11_device: Option<windows::Win32::Graphics::Direct3D11::ID3D11Device>,
        async_event_rx: Option<std::sync::mpsc::Receiver<u32>>,
        is_async_mft: bool,
        is_shut_down: bool,
        provides_output_samples: bool,
        input_ring: Vec<(IMFSample, windows::Win32::Media::MediaFoundation::IMFMediaBuffer)>,
        reusable_out_sample: Option<IMFSample>,
        cached_sps: Vec<u8>,
        cached_pps: Vec<u8>,
        pending_outputs: std::collections::VecDeque<(Vec<u8>, bool)>,
        need_input_credits: u32,
        async_empty_streak: u32,
        sync_empty_streak: u32,
        has_emitted_any_frame: bool,
        pending_force_idr: bool,
        awaiting_forced_kf_output: bool,
        forced_kf_latched: bool,
        applied_qp_bounds: (u32, u32),
        explicit_qp_bounds: Option<(u32, u32)>,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        frame_index: i64,
        next_pts_100ns: i64,
        last_encode_at: Option<std::time::Instant>,
    }

    // SAFETY: Exclusively owned and accessed behind `&mut self` on `spawn_blocking` worker threads
    // (MTA COM initialized on every entry).
    unsafe impl Send for VideoToolboxH264Encoder {}

    impl Drop for VideoToolboxH264Encoder {
        fn drop(&mut self) {
            unsafe {
                self.shutdown_mft_resources();
            }
        }
    }

    impl VideoToolboxH264Encoder {
        /// Deterministically flushes and shuts down the underlying hardware/sync MFT session
        /// (`IMFShutdown::Shutdown` + `IMFActivate::ShutdownObject`) BEFORE releasing or replacing
        /// `*self` so GPU VRAM surfaces and NVENC/AMF/QSV hardware encoder slots never leak across
        /// dynamic resolution switches or reconnects.
        unsafe fn shutdown_mft_resources(&mut self) {
            if self.is_shut_down {
                return;
            }
            self.is_shut_down = true;
            self.pending_outputs.clear();
            self.input_ring.clear();
            self.reusable_out_sample = None;
            self.async_event_rx = None;
            self.codec_api = None;
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
                let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
                if self.dxgi_manager.take().is_some() {
                    let _ = self.transform.ProcessMessage(
                        windows::Win32::Media::MediaFoundation::MFT_MESSAGE_SET_D3D_MANAGER,
                        0,
                    );
                }
                self._d3d11_device = None;
                if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                    let _ = shutdown.Shutdown();
                }
                if let Some(act) = self.activate.take() {
                    let _ = act.ShutdownObject();
                }
            }
        }

        unsafe fn cache_sequence_header_from_media_type(
            mt: &IMFMediaType,
            cached_sps: &mut Vec<u8>,
            cached_pps: &mut Vec<u8>,
        ) {
            let mut blob_ptr: *mut u8 = ptr::null_mut();
            let mut blob_len: u32 = 0;
            unsafe {
                if mt
                    .GetAllocatedBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob_ptr, &mut blob_len)
                    .is_ok()
                {
                    if !blob_ptr.is_null() && blob_len > 0 {
                        let slice = std::slice::from_raw_parts(blob_ptr, blob_len as usize);
                        super::extract_sps_pps_from_annex_b(slice, cached_sps, cached_pps);
                    }
                    if !blob_ptr.is_null() {
                        CoTaskMemFree(Some(blob_ptr.cast_const().cast()));
                    }
                }
            }
        }
        /// Microsoft's built-in CPU H.264 MFT (`CLSID_CMS_H264_ENCODER_MFT` / `mfh264enc.dll`)
        /// runs purely on CPU cores. Clamp CPU fallback dimensions to `1280x720` (proportional)
        /// so systems without hardware GPU encoders (VMs, older iGPUs) stay smooth without
        /// saturating CPU cores on software 1080p60 CABAC encoding!
        fn clamp_cpu_mft_dims(w: u32, h: u32) -> (u32, u32) {
            let mut dw = (w & !1).max(16);
            let mut dh = (h & !1).max(16);
            let (cap_w, cap_h) = if dw >= dh { (1280u32, 720u32) } else { (720u32, 1280u32) };
            if dw > cap_w || dh > cap_h {
                let scale_w = (cap_w as f64) / (dw as f64);
                let scale_h = (cap_h as f64) / (dh as f64);
                let scale = scale_w.min(scale_h);
                dw = (((dw as f64 * scale).round() as u32) & !1).clamp(16, cap_w);
                dh = (((dh as f64 * scale).round() as u32) & !1).clamp(16, cap_h);
            }
            (dw, dh)
        }

        unsafe fn tag_bt709_studio_color(mt: &IMFMediaType) {
            unsafe {
                let _ = mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
                let _ = mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                let _ = mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                let _ = mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
            }
        }

        unsafe fn apply_rate_and_qp_props(
            api: &ICodecAPI,
            w_px: u32,
            h_px: u32,
            bps_clamped: u32,
            explicit_qp: Option<(u32, u32)>,
            prev_qp: &mut (u32, u32),
        ) {
            unsafe {
                let v_bps = make_variant_u32(bps_clamped);
                let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &v_bps);
                // Tight 1.25x peak cap prevents multi-frame VBR bursts from queueing on WAN/Relay.
                let max_bps =
                    ((u64::from(bps_clamped) * 5) / 4).clamp(250_000, 75_000_000) as u32;
                let v_max = make_variant_u32(max_bps);
                let _ = api.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &v_max);
                // CRITICAL: H.264 `CODECAPI_AVEncCommonBufferSize` is in BYTES (not bits!).
                // `bps / 24` bytes == `(bps / 3)` bits (333ms HRD/CPB window; floor 64 KiB, cap 2.5 MB).
                let vbv_bytes = (bps_clamped / 24).clamp(64 * 1024, 2_500_000);
                let v_vbv = make_variant_u32(vbv_bytes);
                let _ = api.SetValue(&CODECAPI_AVEncCommonBufferSize, &v_vbv);

                let (auto_qmin, auto_qmax, quality_pct) =
                    super::calc_h264_q_values(w_px, h_px, bps_clamped);
                let (qp_min, qp_max) = explicit_qp.unwrap_or((auto_qmin, auto_qmax));
                let v_qual = make_variant_u32(quality_pct);
                let _ = api.SetValue(&CODECAPI_AVEncCommonQuality, &v_qual);
                if *prev_qp != (qp_min, qp_max) {
                    let v_qmin = make_variant_u32(qp_min);
                    let v_qmax = make_variant_u32(qp_max);
                    let _ = api.SetValue(&CODECAPI_AVEncVideoMinQP, &v_qmin);
                    let _ = api.SetValue(&CODECAPI_AVEncVideoMaxQP, &v_qmax);
                    *prev_qp = (qp_min, qp_max);
                }
            }
        }

        unsafe fn apply_low_latency_props(
            api: &ICodecAPI,
            dims: (u32, u32),
            bps_clamped: u32,
            is_async_hw: bool,
            chosen_prof: u32,
            explicit_qp: Option<(u32, u32)>,
            qp_state: &mut (u32, u32),
        ) {
            unsafe {
                let (w_px, h_px) = dims;
                let v_remoting = make_variant_u32(eAVScenarioInfo_DisplayRemoting.0 as u32);
                let _ = api.SetValue(&CODECAPI_AVScenarioInfo, &v_remoting);

                let v_true = make_variant_bool(true);
                let v_false = make_variant_bool(false);
                let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &v_true);
                let _ = api.SetValue(&CODECAPI_AVEncCommonLowLatency, &v_true);
                let _ = api.SetValue(&CODECAPI_AVEncCommonRealTime, &v_true);

                // Strictly 0 B-frames, closed GOP, 0 scene-cut IDR spikes, max 2 ref frames.
                let v_zero = make_variant_u32(0);
                let _ = api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &v_zero);
                let _ = api.SetValue(&CODECAPI_AVEncMPVGOPOpen, &v_false);
                let _ = api.SetValue(&CODECAPI_AVEncMPVSceneDetection, &v_zero);
                let v_refs = make_variant_u32(2);
                let _ = api.SetValue(&CODECAPI_AVEncVideoMaxNumRefFrame, &v_refs);
                if is_async_hw && chosen_prof >= H264_PROFILE_MAIN {
                    let _ = api.SetValue(&CODECAPI_AVEncH264CABACEnable, &v_true);
                } else if !is_async_hw {
                    let _ = api.SetValue(&CODECAPI_AVEncH264CABACEnable, &v_false);
                }

                // QualityVsSpeed=35 on GPU MFTs (AMF/NVENC/QSV) enables full CABAC/8x8 RDO & deblocking
                // in <2ms so ClearType text over complex desktop wallpapers stays razor-sharp;
                // QualityVsSpeed=0 + bounded worker threads on CPU fallback cuts software CPU load >55%.
                let v_speed = make_variant_u32(if is_async_hw { 35 } else { 0 });
                let _ = api.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &v_speed);
                let cpu_threads = if is_async_hw {
                    4u32
                } else {
                    std::thread::available_parallelism()
                        .map(|n| (n.get() / 2).clamp(2, 4) as u32)
                        .unwrap_or(2)
                };
                let v_threads = make_variant_u32(cpu_threads);
                let _ = api.SetValue(&CODECAPI_AVEncNumWorkerThreads, &v_threads);

                // Ultra-long GOP cascade (avoids `0xFFFFFFFF` -> `-1` signed-cast bug in C++ MFTs
                // while eliminating periodic 1–8s IDR spikes; IDRs fire on-demand on PLI/connect/res-change).
                for &gop in &[1_048_575u32, 65_535, 7_200] {
                    let v_gop = make_variant_u32(gop);
                    if api.SetValue(&CODECAPI_AVEncMPVGOPSize, &v_gop).is_ok() {
                        break;
                    }
                }
                let v_kdist = make_variant_u32(65_535);
                let _ = api.SetValue(&CODECAPI_AVEncVideoMaxKeyframeDistance, &v_kdist);

                let v_ldvbr =
                    make_variant_u32(eAVEncCommonRateControlMode_LowDelayVBR.0 as u32);
                if api
                    .SetValue(&CODECAPI_AVEncCommonRateControlMode, &v_ldvbr)
                    .is_err()
                {
                    let v_pvbr = make_variant_u32(
                        eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
                    );
                    if api
                        .SetValue(&CODECAPI_AVEncCommonRateControlMode, &v_pvbr)
                        .is_err()
                    {
                        let v_cbr =
                            make_variant_u32(eAVEncCommonRateControlMode_CBR.0 as u32);
                        let _ = api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &v_cbr);
                    }
                }

                *qp_state = (0, 0);
                Self::apply_rate_and_qp_props(
                    api,
                    w_px,
                    h_px,
                    bps_clamped,
                    explicit_qp,
                    qp_state,
                );
            }
        }

        pub fn new(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Result<Self, String> {
            Self::new_with_codec(width, height, fps, bitrate_bps, false)
        }

        pub fn new_with_codec(
            width: u32,
            height: u32,
            fps: u32,
            bitrate_bps: u32,
            _prefer_hevc: bool,
        ) -> Result<Self, String> {
            let prefer_hw = crate::net_profile::active_network_profile().win_prefer_hw_mft
                && !WIN_ASYNC_MFT_DISABLED.load(std::sync::atomic::Ordering::Relaxed);
            Self::new_internal(width, height, fps, bitrate_bps, prefer_hw, None)
        }

        fn new_internal(
            width: u32,
            height: u32,
            fps: u32,
            bitrate_bps: u32,
            prefer_hw_mft: bool,
            explicit_qp_bounds: Option<(u32, u32)>,
        ) -> Result<Self, String> {
            struct InitializedMftConfig {
                codec_api: Option<ICodecAPI>,
                provides_output_samples: bool,
                output_buf_size: u32,
                chosen_prof: u32,
                qp_state: (u32, u32),
            }

            struct SelectedMftInstance {
                transform: IMFTransform,
                activate: Option<IMFActivate>,
                dxgi_manager:
                    Option<windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager>,
                d3d11_device: Option<windows::Win32::Graphics::Direct3D11::ID3D11Device>,
                is_async_mft: bool,
                even_w: u32,
                even_h: u32,
                cfg: InitializedMftConfig,
            }

            let orig_even_w = (width & !1).max(16);
            let orig_even_h = (height & !1).max(16);
            let fps_clamped = fps.clamp(1, 144);
            let nominal_mft_fps = fps_clamped.max(15);
            let bps_clamped = bitrate_bps.clamp(100_000, 60_000_000);

            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                MFStartup(MF_VERSION, 0).map_err(|e| format!("MFStartup failed: {e}"))?;

                let init_mft = |mft: &IMFTransform,
                                is_async: bool,
                                w_px: u32,
                                h_px: u32|
                 -> Result<InitializedMftConfig, String> {
                    if let Ok(attrs) = mft.GetAttributes() {
                        if is_async {
                            let _ = attrs.SetUINT32(
                                &windows::Win32::Media::MediaFoundation::MF_TRANSFORM_ASYNC_UNLOCK,
                                1,
                            );
                        }
                        let _ = attrs.SetUINT32(
                            &windows::Win32::Media::MediaFoundation::MF_LOW_LATENCY,
                            1,
                        );
                    }
                    let codec_api: Option<ICodecAPI> = mft.cast().ok();
                    let mut qp_state = (0u32, 0u32);
                    if let Some(ref api) = codec_api {
                        Self::apply_low_latency_props(
                            api,
                            (w_px, h_px),
                            bps_clamped,
                            is_async,
                            H264_PROFILE_HIGH,
                            explicit_qp_bounds,
                            &mut qp_state,
                        );
                    }

                    let frame_size_packed = ((w_px as u64) << 32) | (h_px as u64);
                    let frame_rate_packed = ((nominal_mft_fps as u64) << 32) | 1u64;

                    let out_type: IMFMediaType =
                        MFCreateMediaType().map_err(|e| format!("MFCreateMediaType out: {e}"))?;
                    out_type
                        .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                        .map_err(|e| e.to_string())?;
                    out_type
                        .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                        .map_err(|e| e.to_string())?;
                    out_type
                        .SetUINT32(&MF_MT_AVG_BITRATE, bps_clamped)
                        .map_err(|e| e.to_string())?;
                    out_type
                        .SetUINT64(&MF_MT_FRAME_SIZE, frame_size_packed)
                        .map_err(|e| e.to_string())?;
                    out_type
                        .SetUINT64(&MF_MT_FRAME_RATE, frame_rate_packed)
                        .map_err(|e| e.to_string())?;
                    out_type
                        .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                        .map_err(|e| e.to_string())?;
                    let _ = out_type.SetUINT32(
                        &windows::Win32::Media::MediaFoundation::MF_LOW_LATENCY,
                        1,
                    );
                    Self::tag_bt709_studio_color(&out_type);
                    // Prefer High (`100`) -> Main (`77`) -> Baseline (`66`) on GPU Async MFTs for
                    // +40% ClearType text sharpness (`0` B-frames), while preferring Baseline (`CAVLC`)
                    // on CPU fallback (`!is_async`) to avoid costly multi-core CPU CABAC overhead!
                    let mut out_type_ok = false;
                    let base_prof = eAVEncH264VProfile_Base.0 as u32;
                    let mut chosen_prof = base_prof;
                    let prof_order: [u32; 3] = if is_async {
                        [H264_PROFILE_HIGH, H264_PROFILE_MAIN, base_prof]
                    } else {
                        [base_prof, H264_PROFILE_MAIN, H264_PROFILE_HIGH]
                    };
                    for &prof_idc in &prof_order {
                        let _ = out_type.SetUINT64(&MF_MT_FRAME_RATE, frame_rate_packed);
                        let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, prof_idc);
                        if mft.SetOutputType(0, &out_type, 0).is_ok() {
                            chosen_prof = prof_idc;
                            out_type_ok = true;
                            break;
                        }
                        let _ = out_type.SetUINT64(&MF_MT_FRAME_RATE, (60u64 << 32) | 1u64);
                        if mft.SetOutputType(0, &out_type, 0).is_ok() {
                            chosen_prof = prof_idc;
                            out_type_ok = true;
                            break;
                        }
                    }
                    if !out_type_ok {
                        return Err("MFT SetOutputType(H264 High/Main/Base) failed".into());
                    }

                    let in_type: IMFMediaType =
                        MFCreateMediaType().map_err(|e| format!("MFCreateMediaType in: {e}"))?;
                    in_type
                        .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                        .map_err(|e| e.to_string())?;
                    in_type
                        .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                        .map_err(|e| e.to_string())?;
                    in_type
                        .SetUINT64(&MF_MT_FRAME_SIZE, frame_size_packed)
                        .map_err(|e| e.to_string())?;
                    in_type
                        .SetUINT64(&MF_MT_FRAME_RATE, frame_rate_packed)
                        .map_err(|e| e.to_string())?;
                    in_type
                        .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                        .map_err(|e| e.to_string())?;
                    let _ = in_type.SetUINT32(
                        &windows::Win32::Media::MediaFoundation::MF_LOW_LATENCY,
                        1,
                    );
                    Self::tag_bt709_studio_color(&in_type);
                    if mft.SetInputType(0, &in_type, 0).is_err() {
                        let _ = in_type.SetUINT64(&MF_MT_FRAME_RATE, (60u64 << 32) | 1u64);
                        mft.SetInputType(0, &in_type, 0)
                            .map_err(|e| format!("MFT SetInputType(NV12) failed: {e}"))?;
                    }

                    // Re-apply low-latency / 0-B-frame properties AFTER SetOutputType/SetInputType
                    // because NVENC / AMD AMF / Intel QSV MFTs reset session config on SetOutputType!
                    if let Some(ref api) = codec_api {
                        Self::apply_low_latency_props(
                            api,
                            (w_px, h_px),
                            bps_clamped,
                            is_async,
                            chosen_prof,
                            explicit_qp_bounds,
                            &mut qp_state,
                        );
                    }

                    let out_info = mft
                        .GetOutputStreamInfo(0)
                        .map_err(|e| format!("GetOutputStreamInfo failed: {e}"))?;
                    let provides_flags = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32)
                        | (MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32);
                    let provides_output_samples = is_async || (out_info.dwFlags & provides_flags) != 0;
                    let output_buf_size = out_info.cbSize.max(512 * 1024);

                    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
                    let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
                    Ok(InitializedMftConfig {
                        codec_api,
                        provides_output_samples,
                        output_buf_size,
                        chosen_prof,
                        qp_state,
                    })
                };

                // Try ALL hardware/sync MFT candidates in order (supporting dual-GPU Optimus/Advantage laptops)
                // before falling back to 8-thread `CLSID_CMS_H264_ENCODER_MFT` (`<=1080p`).
                let mut selected: Option<SelectedMftInstance> = None;

                if prefer_hw_mft
                    && let Ok(candidates) = Self::enum_hw_or_sync_h264_mfts()
                {
                    for (act, mft, is_async) in candidates {
                        if selected.is_some() {
                            if let Ok(sh) = mft.cast::<IMFShutdown>() {
                                let _ = sh.Shutdown();
                            }
                            let _ = act.ShutdownObject();
                            continue;
                        }
                        let (cw, ch) = if is_async {
                            (orig_even_w, orig_even_h)
                        } else {
                            Self::clamp_cpu_mft_dims(orig_even_w, orig_even_h)
                        };
                        let mut bound_dxgi: Option<(
                            windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager,
                            windows::Win32::Graphics::Direct3D11::ID3D11Device,
                        )> = None;
                        let init_res = match init_mft(&mft, is_async, cw, ch) {
                            Ok(cfg) => Ok(cfg),
                            Err(first_err) if is_async => {
                                // Dual-GPU Optimus / AMD Advantage laptops often require an
                                // `IMFDXGIDeviceManager` bound to the MFT's target `IDXGIAdapter`
                                // (`MFT_ENUM_ADAPTER_LUID`) before `SetOutputType` succeeds.
                                if let Some((mgr, dev)) =
                                    Self::try_bind_mft_dxgi_manager(&act, &mft)
                                {
                                    bound_dxgi = Some((mgr, dev));
                                    init_mft(&mft, is_async, cw, ch)
                                } else {
                                    Err(first_err)
                                }
                            }
                            Err(e) => Err(e),
                        };
                        match init_res {
                            Ok(cfg) => {
                                let (dxgi_manager, d3d11_device) = match bound_dxgi {
                                    Some((m, d)) => (Some(m), Some(d)),
                                    None => (None, None),
                                };
                                selected = Some(SelectedMftInstance {
                                    transform: mft,
                                    activate: Some(act),
                                    dxgi_manager,
                                    d3d11_device,
                                    is_async_mft: is_async,
                                    even_w: cw,
                                    even_h: ch,
                                    cfg,
                                });
                            }
                            Err(_) => {
                                if bound_dxgi.take().is_some() {
                                    let _ = mft.ProcessMessage(
                                        windows::Win32::Media::MediaFoundation::MFT_MESSAGE_SET_D3D_MANAGER,
                                        0,
                                    );
                                }
                                if let Ok(sh) = mft.cast::<IMFShutdown>() {
                                    let _ = sh.Shutdown();
                                }
                                let _ = act.ShutdownObject();
                            }
                        }
                    }
                }

                let SelectedMftInstance {
                    transform,
                    activate,
                    dxgi_manager,
                    d3d11_device,
                    is_async_mft,
                    even_w,
                    even_h,
                    cfg:
                        InitializedMftConfig {
                            codec_api,
                            provides_output_samples,
                            output_buf_size,
                            chosen_prof,
                            qp_state: applied_qp_bounds,
                        },
                } = if let Some(ok_inst) = selected {
                    ok_inst
                } else {
                    let cpu_mft: IMFTransform = CoCreateInstance(
                        &CLSID_CMS_H264_ENCODER_MFT,
                        None,
                        CLSCTX_INPROC_SERVER,
                    )
                    .map_err(|e| format!("CoCreateInstance fallback H264 MFT failed: {e}"))?;
                    let (cw, ch) = Self::clamp_cpu_mft_dims(orig_even_w, orig_even_h);
                    let cfg = init_mft(&cpu_mft, false, cw, ch)?;
                    SelectedMftInstance {
                        transform: cpu_mft,
                        activate: None,
                        dxgi_manager: None,
                        d3d11_device: None,
                        is_async_mft: false,
                        even_w: cw,
                        even_h: ch,
                        cfg,
                    }
                };

                let async_event_rx = if is_async_mft {
                    transform
                        .cast::<windows::Win32::Media::MediaFoundation::IMFMediaEventGenerator>()
                        .ok()
                        .and_then(|eg| {
                            let (ev_tx, ev_rx) = std::sync::mpsc::channel::<u32>();
                            let send_eg = SendEventGen(eg);
                            std::thread::Builder::new()
                                .name("kuku-mft-ev".into())
                                .spawn(move || {
                                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                                    let eg_holder = send_eg;
                                    let block_flags = windows::Win32::Media::MediaFoundation::MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0);
                                    while let Ok(ev) = eg_holder.0.GetEvent(block_flags) {
                                        let et = ev.GetType().unwrap_or(0);
                                        if ev_tx.send(et).is_err() {
                                            break;
                                        }
                                    }
                                })
                                .ok()
                                .map(|_| ev_rx)
                        })
                } else {
                    None
                };

                let nv12_bytes = ((even_w as usize) * (even_h as usize) * 3 / 2) as u32;
                let make_in_pair = || -> Result<(IMFSample, windows::Win32::Media::MediaFoundation::IMFMediaBuffer), String> {
                    let b = MFCreateMemoryBuffer(nv12_bytes)
                        .map_err(|e| format!("MFCreateMemoryBuffer pool: {e}"))?;
                    let s = MFCreateSample().map_err(|e| format!("MFCreateSample pool: {e}"))?;
                    s.AddBuffer(&b).map_err(|e| e.to_string())?;
                    Ok((s, b))
                };
                let mut input_ring = Vec::with_capacity(8);
                for _ in 0..8 {
                    input_ring.push(make_in_pair()?);
                }
                let reusable_out_sample = if provides_output_samples {
                    None
                } else {
                    let s = MFCreateSample().map_err(|e| e.to_string())?;
                    let b = MFCreateMemoryBuffer(output_buf_size).map_err(|e| e.to_string())?;
                    s.AddBuffer(&b).map_err(|e| e.to_string())?;
                    Some(s)
                };

                static LOGGED_WIN_ENC: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !LOGGED_WIN_ENC.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    kuku_proto::record_diag(
                        kuku_proto::DiagLevel::Info,
                        "video.encoder",
                        &format!(
                            "windows MFT ready hw_async={is_async_mft} prof={chosen_prof} {even_w}x{even_h}@{nominal_mft_fps}fps bps={bps_clamped}"
                        ),
                    );
                }

                let mut cached_sps = Vec::new();
                let mut cached_pps = Vec::new();
                if let Ok(cur_out) = transform.GetOutputCurrentType(0) {
                    Self::cache_sequence_header_from_media_type(
                        &cur_out,
                        &mut cached_sps,
                        &mut cached_pps,
                    );
                }

                Ok(Self {
                    transform,
                    activate,
                    codec_api,
                    dxgi_manager,
                    _d3d11_device: d3d11_device,
                    async_event_rx,
                    is_async_mft,
                    is_shut_down: false,
                    provides_output_samples,
                    input_ring,
                    reusable_out_sample,
                    cached_sps,
                    cached_pps,
                    pending_outputs: std::collections::VecDeque::with_capacity(8),
                    need_input_credits: 0,
                    async_empty_streak: 0,
                    sync_empty_streak: 0,
                    has_emitted_any_frame: false,
                    pending_force_idr: true,
                    awaiting_forced_kf_output: true,
                    forced_kf_latched: false,
                    applied_qp_bounds,
                    explicit_qp_bounds,
                    width: even_w,
                    height: even_h,
                    fps: fps_clamped,
                    bitrate_bps: bps_clamped,
                    frame_index: 0,
                    next_pts_100ns: 0,
                    last_encode_at: None,
                })
            }
        }

        unsafe fn try_bind_mft_dxgi_manager(
            act: &IMFActivate,
            mft: &IMFTransform,
        ) -> Option<(
            windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager,
            windows::Win32::Graphics::Direct3D11::ID3D11Device,
        )> {
            use windows::Win32::Foundation::HMODULE;
            use windows::Win32::Graphics::Direct3D::{
                D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN,
            };
            use windows::Win32::Graphics::Direct3D11::{
                D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, ID3D11Device,
                ID3D11Multithread,
            };
            use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1};
            use windows::Win32::Media::MediaFoundation::{
                MFCreateDXGIDeviceManager, MFT_ENUM_ADAPTER_LUID, MFT_MESSAGE_SET_D3D_MANAGER,
            };

            unsafe {
                let target_luid = act.GetUINT64(&MFT_ENUM_ADAPTER_LUID).ok();
                let mut matched_adapter: Option<IDXGIAdapter> = None;
                if let (Some(luid_u64), Ok(factory)) = (target_luid, CreateDXGIFactory1::<IDXGIFactory1>()) {
                    let low = (luid_u64 & 0xFFFF_FFFF) as u32;
                    let high = (luid_u64 >> 32) as i32;
                    let mut idx = 0u32;
                    while let Ok(ad1) = factory.EnumAdapters1(idx) {
                        idx += 1;
                        if let Ok(desc) = ad1.GetDesc1()
                            && desc.AdapterLuid.LowPart == low
                            && desc.AdapterLuid.HighPart == high
                        {
                            matched_adapter = ad1.cast::<IDXGIAdapter>().ok();
                            break;
                        }
                    }
                }
                let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
                let mut dev_opt: Option<ID3D11Device> = None;
                let driver_type = if matched_adapter.is_some() {
                    D3D_DRIVER_TYPE_UNKNOWN
                } else {
                    D3D_DRIVER_TYPE_HARDWARE
                };
                if D3D11CreateDevice(
                    matched_adapter.as_ref(),
                    driver_type,
                    HMODULE::default(),
                    flags,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut dev_opt),
                    None,
                    None,
                )
                .is_err()
                {
                    return None;
                }
                let dev = dev_opt?;
                if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
                    let _ = mt.SetMultithreadProtected(true);
                }
                let mut reset_token: u32 = 0;
                let mut mgr_opt: Option<
                    windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager,
                > = None;
                MFCreateDXGIDeviceManager(&mut reset_token, &mut mgr_opt).ok()?;
                let mgr = mgr_opt?;
                mgr.ResetDevice(&dev, reset_token).ok()?;
                let mgr_unk: windows::core::IUnknown = mgr.cast().ok()?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr_unk.as_raw() as usize)
                    .ok()?;
                Some((mgr, dev))
            }
        }

        unsafe fn enum_hw_or_sync_h264_mfts(
        ) -> Result<Vec<(IMFActivate, IMFTransform, bool)>, String> {
            use windows::Win32::Media::MediaFoundation::{
                MFT_ENUM_FLAG, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE,
                MFT_ENUM_FLAG_SORTANDFILTER, MF_TRANSFORM_ASYNC,
            };
            let out_reg = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
            };
            let mut activates_ptr: *mut Option<IMFActivate> = ptr::null_mut();
            let mut count: u32 = 0;
            unsafe {
                let flags = MFT_ENUM_FLAG(
                    MFT_ENUM_FLAG_HARDWARE.0
                        | MFT_ENUM_FLAG_ASYNCMFT.0
                        | MFT_ENUM_FLAG_SYNCMFT.0
                        | MFT_ENUM_FLAG_SORTANDFILTER.0,
                );
                MFTEnumEx(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    flags,
                    None,
                    Some(&out_reg as *const MFT_REGISTER_TYPE_INFO),
                    &mut activates_ptr,
                    &mut count,
                )
                .map_err(|e| format!("MFTEnumEx H264 failed: {e}"))?;
                if activates_ptr.is_null() || count == 0 {
                    return Err("no hardware/sync Media Foundation H.264 encoder available".into());
                }
                let slice = std::slice::from_raw_parts_mut(activates_ptr, count as usize);
                let mut candidates: Vec<(IMFActivate, IMFTransform, bool)> = Vec::new();
                for item in slice.iter_mut() {
                    if let Some(act) = item.take() {
                        match act.ActivateObject::<IMFTransform>() {
                            Ok(mft) => {
                                let is_async = mft
                                    .GetAttributes()
                                    .ok()
                                    .and_then(|a| a.GetUINT32(&MF_TRANSFORM_ASYNC).ok())
                                    .unwrap_or(0)
                                    != 0;
                                candidates.push((act, mft, is_async));
                            }
                            Err(_) => {
                                let _ = act.ShutdownObject();
                            }
                        }
                    }
                }
                CoTaskMemFree(Some(activates_ptr.cast_const().cast()));
                if candidates.is_empty() {
                    Err("ActivateObject::<IMFTransform> failed for all enumerated MFTs".into())
                } else {
                    Ok(candidates)
                }
            }
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn bitrate_bps(&self) -> u32 {
            self.bitrate_bps
        }

        pub const fn supports_hevc() -> bool {
            false
        }

        pub fn is_hevc(&self) -> bool {
            false
        }

        pub fn set_bitrate(&mut self, bitrate_bps: u32) {
            let clamped = bitrate_bps.clamp(100_000, 60_000_000);
            if clamped.abs_diff(self.bitrate_bps) < 40_000 {
                return;
            }
            self.bitrate_bps = clamped;
            if let Some(ref api) = self.codec_api {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    Self::apply_rate_and_qp_props(
                        api,
                        self.width,
                        self.height,
                        clamped,
                        self.explicit_qp_bounds,
                        &mut self.applied_qp_bounds,
                    );
                }
            }
        }

        pub fn set_fps(&mut self, fps: u32) {
            self.fps = fps.clamp(1, 144);
        }

        pub fn set_quality_bounds(&mut self, qp_min: u8, qp_max: u8) {
            let qmin = u32::from(qp_min).clamp(10, 36);
            let qmax = u32::from(qp_max).clamp(qmin + 4, 48);
            self.explicit_qp_bounds = Some((qmin, qmax));
            if self.applied_qp_bounds == (qmin, qmax) {
                return;
            }
            if let Some(ref api) = self.codec_api {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    let v_qmin = make_variant_u32(qmin);
                    let v_qmax = make_variant_u32(qmax);
                    let _ = api.SetValue(&CODECAPI_AVEncVideoMinQP, &v_qmin);
                    let _ = api.SetValue(&CODECAPI_AVEncVideoMaxQP, &v_qmax);
                    self.applied_qp_bounds = (qmin, qmax);
                }
            }
        }

        pub fn encode_iosurface(
            &mut self,
            _surface_id: u32,
            _force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            Err("IOSurface zero-copy encode is macOS-only".into())
        }

        pub fn encode_iosurface_scaled(
            &mut self,
            _surface_id: u32,
            _max_short_edge_px: u32,
            _force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            Err("IOSurface zero-copy encode is macOS-only".into())
        }

        fn push_encoded_unit(&mut self, annex_b: Vec<u8>, is_kf: bool) {
            if is_kf {
                self.pending_outputs.clear();
                self.awaiting_forced_kf_output = false;
            }
            self.pending_outputs.push_back((annex_b, is_kf));
        }

        pub fn take_pending_output(&mut self) -> Option<(Vec<u8>, bool, u32, u32)> {
            self.pending_outputs
                .pop_front()
                .map(|(b, k)| (b, k, self.width, self.height))
        }

        /// Polls non-blocking pending Async/Sync MFT encoder outputs without submitting a new input frame.
        #[allow(clippy::type_complexity)]
        pub fn poll_pending_outputs(
            &mut self,
        ) -> Result<Option<(Vec<u8>, bool, u32, u32)>, String> {
            if self.is_async_mft && !self.is_shut_down {
                use windows::Win32::Media::MediaFoundation::{
                    METransformHaveOutput, METransformNeedInput,
                };
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    let mut have_output_count = 0u32;
                    if let Some(ref rx) = self.async_event_rx {
                        for _ in 0..32 {
                            let Ok(et) = rx.try_recv() else {
                                break;
                            };
                            if et == METransformNeedInput.0 as u32 {
                                self.need_input_credits = self.need_input_credits.saturating_add(1);
                            } else if et == METransformHaveOutput.0 as u32 {
                                have_output_count = have_output_count.saturating_add(1);
                            }
                        }
                    }
                    if have_output_count > 0 {
                        self.drain_async_outputs_once(&mut have_output_count)?;
                    }
                }
            }
            let out = self.take_pending_output();
            if out.is_some() {
                self.async_empty_streak = 0;
                self.sync_empty_streak = 0;
                self.has_emitted_any_frame = true;
            }
            Ok(out)
        }

        unsafe fn drain_async_outputs_once(
            &mut self,
            have_output_count: &mut u32,
        ) -> Result<(), String> {
            unsafe {
                while *have_output_count > 0 {
                    *have_output_count -= 1;
                    let mut out_data = [MFT_OUTPUT_DATA_BUFFER {
                        dwStreamID: 0,
                        pSample: ManuallyDrop::new(None),
                        dwStatus: 0,
                        pEvents: ManuallyDrop::new(None),
                    }];
                    let mut status: u32 = 0;
                    let res = self.transform.ProcessOutput(0, &mut out_data, &mut status);
                    let out_sample_opt = ManuallyDrop::take(&mut out_data[0].pSample);
                    let _ = ManuallyDrop::take(&mut out_data[0].pEvents);
                    match res {
                        Ok(()) => {
                            if let Some(out_sample) = out_sample_opt {
                                let clean_pt = out_sample
                                    .GetUINT32(&MFSampleExtension_CleanPoint)
                                    .unwrap_or(0)
                                    != 0;
                                let contig = out_sample
                                    .ConvertToContiguousBuffer()
                                    .map_err(|e| format!("Async MFT ConvertToContiguousBuffer failed: {e}"))?;
                                let mut out_ptr: *mut u8 = ptr::null_mut();
                                let mut cur_len: u32 = 0;
                                contig
                                    .Lock(&mut out_ptr, None, Some(&mut cur_len))
                                    .map_err(|e| format!("Async MFT buffer Lock failed: {e}"))?;
                                let raw_bytes = if !out_ptr.is_null() && cur_len > 0 {
                                    std::slice::from_raw_parts(out_ptr, cur_len as usize).to_vec()
                                } else {
                                    Vec::new()
                                };
                                let _ = contig.Unlock();
                                if let Some((annex_b, is_kf)) =
                                    super::normalize_mf_h264_annex_b_with_clean_point(
                                        &raw_bytes,
                                        &mut self.cached_sps,
                                        &mut self.cached_pps,
                                        clean_pt,
                                    )
                                {
                                    // Preserve EVERY emitted P-frame in exact DPB order!
                                    self.push_encoded_unit(annex_b, is_kf);
                                }
                            }
                        }
                        Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                            if let Ok(new_out) = self.transform.GetOutputAvailableType(0, 0) {
                                let _ = self.transform.SetOutputType(0, &new_out, 0);
                                Self::cache_sequence_header_from_media_type(
                                    &new_out,
                                    &mut self.cached_sps,
                                    &mut self.cached_pps,
                                );
                            }
                        }
                        Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                            *have_output_count = 0;
                            break;
                        }
                        Err(e) => {
                            return Err(format!("Async MFT ProcessOutput failed: {e}"));
                        }
                    }
                }
                Ok(())
            }
        }

        unsafe fn drain_sync_outputs(&mut self) -> Result<(), String> {
            const MFT_OUTPUT_STATUS_INCOMPLETE: u32 = 0x0000_0001;
            unsafe {
                for _ in 0..8 {
                    let alloc_sample: Option<IMFSample> = if self.provides_output_samples {
                        None
                    } else {
                        self.reusable_out_sample.clone()
                    };
                    let mut out_data = [MFT_OUTPUT_DATA_BUFFER {
                        dwStreamID: 0,
                        pSample: ManuallyDrop::new(alloc_sample),
                        dwStatus: 0,
                        pEvents: ManuallyDrop::new(None),
                    }];
                    let mut status: u32 = 0;
                    let res = self.transform.ProcessOutput(0, &mut out_data, &mut status);
                    let dw_status = out_data[0].dwStatus;
                    let out_sample_opt = ManuallyDrop::take(&mut out_data[0].pSample);
                    let _ = ManuallyDrop::take(&mut out_data[0].pEvents);

                    match res {
                        Ok(()) => {
                            if let Some(out_sample) = out_sample_opt {
                                let clean_pt = out_sample
                                    .GetUINT32(&MFSampleExtension_CleanPoint)
                                    .unwrap_or(0)
                                    != 0;
                                let contig = out_sample
                                    .ConvertToContiguousBuffer()
                                    .map_err(|e| e.to_string())?;
                                let mut out_ptr: *mut u8 = ptr::null_mut();
                                let mut cur_len: u32 = 0;
                                contig
                                    .Lock(&mut out_ptr, None, Some(&mut cur_len))
                                    .map_err(|e| e.to_string())?;
                                let raw_bytes = if !out_ptr.is_null() && cur_len > 0 {
                                    std::slice::from_raw_parts(out_ptr, cur_len as usize).to_vec()
                                } else {
                                    Vec::new()
                                };
                                let _ = contig.Unlock();
                                if let Some((annex_b, is_kf)) =
                                    super::normalize_mf_h264_annex_b_with_clean_point(
                                        &raw_bytes,
                                        &mut self.cached_sps,
                                        &mut self.cached_pps,
                                        clean_pt,
                                    )
                                {
                                    self.push_encoded_unit(annex_b, is_kf);
                                }
                            }
                            if (dw_status & MFT_OUTPUT_STATUS_INCOMPLETE) == 0
                                && !self.pending_outputs.is_empty()
                            {
                                // Continue one more iteration in case a queued sample remains,
                                // breaking cleanly on `MF_E_TRANSFORM_NEED_MORE_INPUT`.
                            }
                        }
                        Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                            if let Ok(new_out) = self.transform.GetOutputAvailableType(0, 0) {
                                let _ = self.transform.SetOutputType(0, &new_out, 0);
                                Self::cache_sequence_header_from_media_type(
                                    &new_out,
                                    &mut self.cached_sps,
                                    &mut self.cached_pps,
                                );
                            }
                        }
                        Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                            return Ok(());
                        }
                        Err(e) => {
                            return Err(format!("MFT ProcessOutput failed: {e}"));
                        }
                    }
                }
                Ok(())
            }
        }

        pub fn encode_rgba(
            &mut self,
            rgba: &[u8],
            src_w: u32,
            src_h: u32,
            force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            self.encode_rgba_scaled(rgba, src_w, src_h, 0, force_keyframe)
        }

        pub fn encode_rgba_scaled(
            &mut self,
            rgba: &[u8],
            src_w: u32,
            src_h: u32,
            max_short_edge_px: u32,
            force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            let prefer_hw_now = (self.is_async_mft || self.activate.is_some())
                && !WIN_ASYNC_MFT_DISABLED.load(std::sync::atomic::Ordering::Relaxed);
            let (mut even_w, mut even_h) =
                super::compute_scaled_even_dims(src_w, src_h, max_short_edge_px);
            if !self.is_async_mft {
                (even_w, even_h) = Self::clamp_cpu_mft_dims(even_w, even_h);
            }
            if even_w != self.width || even_h != self.height {
                let saved_fps = self.fps;
                let saved_bps = self.bitrate_bps;
                let saved_qp = self.explicit_qp_bounds;
                // Shut down the old hardware MFT (`IMFShutdown::Shutdown` + `ShutdownObject`)
                // BEFORE opening the new MFT so NVENC/AMF/QSV VRAM sessions never overlap or leak!
                unsafe {
                    self.shutdown_mft_resources();
                }
                *self = Self::new_internal(
                    even_w,
                    even_h,
                    saved_fps,
                    saved_bps,
                    prefer_hw_now,
                    saved_qp,
                )?;
            }

            if force_keyframe || self.frame_index == 0 {
                self.pending_force_idr = true;
                self.awaiting_forced_kf_output = true;
            }

            let nv12_len = (even_w as usize) * (even_h as usize) * 3 / 2;
            let ring_slot = (self.frame_index as usize) & 7;

            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                if let Some(ref api) = self.codec_api {
                    if self.pending_force_idr {
                        let v_kf = make_variant_u32(1);
                        if api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &v_kf).is_err() {
                            let v_kf_bool = make_variant_bool(true);
                            let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &v_kf_bool);
                        }
                        self.forced_kf_latched = true;
                    } else if !self.awaiting_forced_kf_output && self.forced_kf_latched {
                        let v_kf = make_variant_u32(0);
                        if api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &v_kf).is_err() {
                            let v_kf_bool = make_variant_bool(false);
                            let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &v_kf_bool);
                        }
                        self.forced_kf_latched = false;
                    }
                }

                // Zero-intermediate-buffer BT.709 NV12 conversion + downscale directly into `IMFMediaBuffer`!
                let (in_sample, in_buf) = self.input_ring[ring_slot].clone();
                let mut dst_ptr: *mut u8 = ptr::null_mut();
                in_buf
                    .Lock(&mut dst_ptr, None, None)
                    .map_err(|e| format!("IMFMediaBuffer::Lock in: {e}"))?;
                if dst_ptr.is_null() {
                    let _ = in_buf.Unlock();
                    return Err("IMFMediaBuffer::Lock returned null".into());
                }
                let dst_slice = std::slice::from_raw_parts_mut(dst_ptr, nv12_len);
                let conv_res = super::rgba_to_nv12_scaled_into_slice(
                    rgba, src_w, src_h, even_w, even_h, dst_slice,
                );
                let _ = in_buf.Unlock();
                conv_res?;
                in_buf
                    .SetCurrentLength(nv12_len as u32)
                    .map_err(|e| e.to_string())?;

                // Strictly monotonic wall-clock-bounded `SampleTime` (`4.16ms..125ms` delta):
                // prevents backward/forward PTS jumps when QoS/still-mode dynamically scales FPS!
                let now_enc = std::time::Instant::now();
                let nominal_100ns = (10_000_000i64 / i64::from(self.fps.max(1))).max(41_666);
                let dt_100ns = match self.last_encode_at {
                    Some(prev) => (now_enc.saturating_duration_since(prev).as_nanos() / 100)
                        .clamp(41_666, 1_250_000) as i64,
                    None => nominal_100ns,
                };
                self.last_encode_at = Some(now_enc);
                let pts_100ns = self.next_pts_100ns;
                self.next_pts_100ns = self.next_pts_100ns.saturating_add(dt_100ns);
                self.frame_index = self.frame_index.saturating_add(1);
                let _ = in_sample.SetSampleTime(pts_100ns);
                let _ = in_sample.SetSampleDuration(dt_100ns);

                if self.is_async_mft {
                    use windows::Win32::Media::MediaFoundation::{
                        METransformHaveOutput, METransformNeedInput,
                    };
                    if self.async_event_rx.is_some() {
                        let mut have_output_count = 0u32;
                        // 1. Harvest all ready non-blocking events from `"kuku-mft-ev"` without
                        //    ever discarding NeedInput credits, and drain ready outputs BEFORE
                        //    checking `need_input_credits` so surface slots recycle immediately.
                        if let Some(ref rx) = self.async_event_rx {
                            for _ in 0..32 {
                                let Ok(et) = rx.try_recv() else {
                                    break;
                                };
                                if et == METransformNeedInput.0 as u32 {
                                    self.need_input_credits =
                                        self.need_input_credits.saturating_add(1);
                                } else if et == METransformHaveOutput.0 as u32 {
                                    have_output_count = have_output_count.saturating_add(1);
                                }
                            }
                        }
                        if have_output_count > 0 {
                            self.drain_async_outputs_once(&mut have_output_count)?;
                            if let Some(ref rx) = self.async_event_rx {
                                while let Ok(et) = rx.try_recv() {
                                    if et == METransformNeedInput.0 as u32 {
                                        self.need_input_credits =
                                            self.need_input_credits.saturating_add(1);
                                    } else if et == METransformHaveOutput.0 as u32 {
                                        have_output_count = have_output_count.saturating_add(1);
                                    }
                                }
                            }
                            if have_output_count > 0 {
                                self.drain_async_outputs_once(&mut have_output_count)?;
                            }
                        }
                        // 2. Zero-spin kernel event wait (`<= 3ms`) when awaiting `METransformNeedInput`.
                        if self.need_input_credits == 0 {
                            let deadline_in =
                                std::time::Instant::now() + std::time::Duration::from_millis(3);
                            while self.need_input_credits == 0 {
                                let now_w = std::time::Instant::now();
                                if now_w >= deadline_in {
                                    break;
                                }
                                let rem = deadline_in.saturating_duration_since(now_w);
                                let got_ev = self
                                    .async_event_rx
                                    .as_ref()
                                    .and_then(|rx| rx.recv_timeout(rem).ok());
                                let Some(first_et) = got_ev else {
                                    break;
                                };
                                if first_et == METransformNeedInput.0 as u32 {
                                    self.need_input_credits =
                                        self.need_input_credits.saturating_add(1);
                                } else if first_et == METransformHaveOutput.0 as u32 {
                                    have_output_count = have_output_count.saturating_add(1);
                                }
                                if let Some(ref rx) = self.async_event_rx {
                                    while let Ok(et) = rx.try_recv() {
                                        if et == METransformNeedInput.0 as u32 {
                                            self.need_input_credits =
                                                self.need_input_credits.saturating_add(1);
                                        } else if et == METransformHaveOutput.0 as u32 {
                                            have_output_count = have_output_count.saturating_add(1);
                                        }
                                    }
                                }
                                if have_output_count > 0 {
                                    self.drain_async_outputs_once(&mut have_output_count)?;
                                }
                            }
                        }

                        let mut fed_input = false;
                        if self.need_input_credits > 0 {
                            if self.transform.ProcessInput(0, &in_sample, 0).is_ok() {
                                self.need_input_credits -= 1;
                                fed_input = true;
                                self.pending_force_idr = false;
                            } else {
                                self.async_empty_streak = self.async_empty_streak.saturating_add(2);
                            }
                        } else {
                            self.async_empty_streak = self.async_empty_streak.saturating_add(1);
                        }

                        // 3. Zero-spin kernel event wait (`0% CPU` while GPU NVENC/AMF/QSV encodes!),
                        // waking in <15µs on `METransformHaveOutput` with 45ms warmup on Frame 0,
                        // 18ms cold-primer step for 1-frame-pipelined QSV/AMF, and 28ms on forced IDR.
                        let max_wait_ms = if !self.has_emitted_any_frame {
                            45
                        } else if self.awaiting_forced_kf_output {
                            28
                        } else {
                            8
                        };
                        let t_out = std::time::Instant::now();
                        let max_wait_dur = std::time::Duration::from_millis(max_wait_ms);
                        let primer_dur = std::time::Duration::from_millis(18);
                        let mut fed_cold_primer = false;
                        loop {
                            if let Some(ref rx) = self.async_event_rx {
                                while let Ok(et) = rx.try_recv() {
                                    if et == METransformNeedInput.0 as u32 {
                                        self.need_input_credits =
                                            self.need_input_credits.saturating_add(1);
                                    } else if et == METransformHaveOutput.0 as u32 {
                                        have_output_count = have_output_count.saturating_add(1);
                                    }
                                }
                            }

                            if have_output_count > 0 {
                                self.drain_async_outputs_once(&mut have_output_count)?;
                            }

                            let has_satisfied_output = !self.pending_outputs.is_empty()
                                && (!force_keyframe || !self.awaiting_forced_kf_output);
                            if has_satisfied_output || !fed_input {
                                break;
                            }
                            let elapsed = t_out.elapsed();
                            if elapsed >= max_wait_dur {
                                break;
                            }
                            // If a 1-frame-pipelined QSV/AMF driver requests a second input before
                            // releasing Frame 0 IDR, feed a duplicate NV12 slot once at 18ms.
                            if !self.has_emitted_any_frame
                                && !fed_cold_primer
                                && elapsed >= primer_dur
                                && self.need_input_credits > 0
                            {
                                fed_cold_primer = true;
                                let next_slot = (self.frame_index as usize) & 7;
                                if next_slot != ring_slot {
                                    let (p_sample, p_buf) = self.input_ring[next_slot].clone();
                                    let mut src_p: *mut u8 = ptr::null_mut();
                                    let mut dst_p: *mut u8 = ptr::null_mut();
                                    if in_buf.Lock(&mut src_p, None, None).is_ok() {
                                        if p_buf.Lock(&mut dst_p, None, None).is_ok() {
                                            if !src_p.is_null() && !dst_p.is_null() {
                                                ptr::copy_nonoverlapping(src_p, dst_p, nv12_len);
                                            }
                                            let _ = p_buf.Unlock();
                                        }
                                        let _ = in_buf.Unlock();
                                    }
                                    let _ = p_buf.SetCurrentLength(nv12_len as u32);
                                    let p_pts = self.next_pts_100ns;
                                    self.next_pts_100ns =
                                        self.next_pts_100ns.saturating_add(dt_100ns);
                                    self.frame_index = self.frame_index.saturating_add(1);
                                    let _ = p_sample.SetSampleTime(p_pts);
                                    let _ = p_sample.SetSampleDuration(dt_100ns);
                                    if self.transform.ProcessInput(0, &p_sample, 0).is_ok() {
                                        self.need_input_credits -= 1;
                                    }
                                }
                            }

                            let rem_total = max_wait_dur.saturating_sub(t_out.elapsed());
                            if rem_total.is_zero() {
                                break;
                            }
                            let wait_step = if !self.has_emitted_any_frame
                                && !fed_cold_primer
                                && t_out.elapsed() < primer_dur
                            {
                                rem_total.min(primer_dur.saturating_sub(t_out.elapsed()))
                            } else {
                                rem_total
                            };
                            let got_ev = self
                                .async_event_rx
                                .as_ref()
                                .and_then(|rx| rx.recv_timeout(wait_step).ok());
                            if let Some(et) = got_ev {
                                if et == METransformNeedInput.0 as u32 {
                                    self.need_input_credits =
                                        self.need_input_credits.saturating_add(1);
                                } else if et == METransformHaveOutput.0 as u32 {
                                    have_output_count = have_output_count.saturating_add(1);
                                }
                            } else if wait_step >= rem_total {
                                break;
                            }
                        }

                        if let Some((annex_b, is_kf)) = self.pending_outputs.pop_front() {
                            self.async_empty_streak = 0;
                            self.has_emitted_any_frame = true;
                            return Ok((annex_b, is_kf, self.width, self.height));
                        }
                        self.async_empty_streak = self.async_empty_streak.saturating_add(1);
                        let stall_limit = if self.has_emitted_any_frame { 24 } else { 16 };
                        if self.async_empty_streak >= stall_limit {
                            // GPU driver Async MFT genuinely stalled -> permanently fall back to
                            // 8-thread <=1080p CPU MFT for this session so 2K/4K never crash-loops!
                            WIN_ASYNC_MFT_DISABLED
                                .store(true, std::sync::atomic::Ordering::Relaxed);
                            let (cw, ch) = Self::clamp_cpu_mft_dims(even_w, even_h);
                            let saved_fps = self.fps;
                            let saved_bps = self.bitrate_bps;
                            let saved_qp = self.explicit_qp_bounds;
                            self.shutdown_mft_resources();
                            *self = Self::new_internal(
                                cw,
                                ch,
                                saved_fps,
                                saved_bps,
                                false,
                                saved_qp,
                            )?;
                            return self.encode_rgba_scaled(
                                rgba,
                                src_w,
                                src_h,
                                max_short_edge_px,
                                true,
                            );
                        }
                        return Ok((Vec::new(), false, self.width, self.height));
                    }
                }

                const MF_E_NOTACCEPTING_CODE: i32 = 0xC00D_36B5_u32 as i32;
                if let Err(e) = self.transform.ProcessInput(0, &in_sample, 0) {
                    if e.code().0 == MF_E_NOTACCEPTING_CODE {
                        // Drain any uncollected output buffer before retrying `ProcessInput`
                        // instead of treating `MF_E_NOTACCEPTING` as a fatal MFT reset!
                        self.drain_sync_outputs()?;
                        self.transform
                            .ProcessInput(0, &in_sample, 0)
                            .map_err(|e2| format!("MFT ProcessInput retry failed: {e2}"))?;
                    } else {
                        return Err(format!("MFT ProcessInput failed: {e}"));
                    }
                }
                self.pending_force_idr = false;

                self.drain_sync_outputs()?;
                if let Some((annex_b, is_kf)) = self.pending_outputs.pop_front() {
                    self.sync_empty_streak = 0;
                    self.has_emitted_any_frame = true;
                    return Ok((annex_b, is_kf, self.width, self.height));
                }
                self.sync_empty_streak = self.sync_empty_streak.saturating_add(1);
                if self.sync_empty_streak >= 12 {
                    return Err("Sync MFT produced 12 consecutive empty outputs".into());
                }
                Ok((Vec::new(), false, self.width, self.height))
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
mod stub_vt {
    pub struct VideoToolboxH264Encoder;

    impl VideoToolboxH264Encoder {
        pub fn new(_width: u32, _height: u32, _fps: u32, _bitrate_bps: u32) -> Result<Self, String> {
            Err("Hardware H.264 encoder is only available on macOS/Windows hosts".into())
        }

        pub fn new_with_codec(
            _width: u32,
            _height: u32,
            _fps: u32,
            _bitrate_bps: u32,
            _prefer_hevc: bool,
        ) -> Result<Self, String> {
            Err("Hardware H.264/HEVC encoder is only available on macOS/Windows hosts".into())
        }

        pub const fn supports_hevc() -> bool {
            false
        }

        pub fn is_hevc(&self) -> bool {
            false
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (0, 0)
        }

        pub fn bitrate_bps(&self) -> u32 {
            0
        }

        pub fn set_bitrate(&mut self, _bitrate_bps: u32) {}

        pub fn set_fps(&mut self, _fps: u32) {}

        pub fn set_quality_bounds(&mut self, _qp_min: u8, _qp_max: u8) {}

        pub fn encode_iosurface(
            &mut self,
            _surface_id: u32,
            _force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            Err("Hardware H.264 encoder is only available on macOS/Windows hosts".into())
        }

        pub fn encode_iosurface_scaled(
            &mut self,
            _surface_id: u32,
            _max_short_edge_px: u32,
            _force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            Err("Hardware H.264 encoder is only available on macOS/Windows hosts".into())
        }

        pub fn take_pending_output(&mut self) -> Option<(Vec<u8>, bool, u32, u32)> {
            None
        }

        #[allow(clippy::type_complexity)]
        pub fn poll_pending_outputs(
            &mut self,
        ) -> Result<Option<(Vec<u8>, bool, u32, u32)>, String> {
            Ok(self.take_pending_output())
        }

        pub fn encode_rgba(
            &mut self,
            _rgba: &[u8],
            _src_w: u32,
            _src_h: u32,
            _force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            Err("Hardware H.264 encoder is only available on macOS/Windows hosts".into())
        }

        pub fn encode_rgba_scaled(
            &mut self,
            _rgba: &[u8],
            _src_w: u32,
            _src_h: u32,
            _max_short_edge_px: u32,
            _force_keyframe: bool,
        ) -> Result<(Vec<u8>, bool, u32, u32), String> {
            Err("Hardware H.264 encoder is only available on macOS/Windows hosts".into())
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use macos_vt::VideoToolboxH264Encoder;
#[cfg(target_os = "windows")]
pub use win_mf::VideoToolboxH264Encoder;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
pub use stub_vt::VideoToolboxH264Encoder;

#[cfg(test)]
mod cross_platform_h264_tests {
    use super::*;

    #[test]
    fn rgba_to_nv12_converts_luma_and_chroma_planes_cleanly() {
        let (w, h) = (4u32, 4u32);
        // Pure red RGBA pixels: [255, 0, 0, 255]
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            rgba.extend_from_slice(&[255, 0, 0, 255]);
        }
        let mut nv12 = Vec::new();
        rgba_to_nv12(&rgba, w, w, h, &mut nv12).unwrap();
        assert_eq!(nv12.len(), (w * h * 3 / 2) as usize);
        // BT.709 studio red: Y ~= 63, U ~= 102, V ~= 240
        assert!((nv12[0] as i32 - 63).abs() <= 2);
        assert!((nv12[16] as i32 - 102).abs() <= 2);
        assert!((nv12[17] as i32 - 240).abs() <= 2);

        // Single-pass scaled 8x8 -> 4x4 conversion with zero intermediate RGBA buffer
        let mut rgba_8 = Vec::with_capacity(8 * 8 * 4);
        for _ in 0..64 {
            rgba_8.extend_from_slice(&[255, 0, 0, 255]);
        }
        let mut scaled_nv12 = vec![0u8; 4 * 4 * 3 / 2];
        rgba_to_nv12_scaled_into_slice(&rgba_8, 8, 8, 4, 4, &mut scaled_nv12).unwrap();
        assert!((scaled_nv12[0] as i32 - 63).abs() <= 2);
        assert!((scaled_nv12[16] as i32 - 102).abs() <= 2);
        assert!((scaled_nv12[17] as i32 - 240).abs() <= 2);
    }

    #[test]
    fn compute_scaled_even_dims_bounds_ultrawide_within_level_42_box() {
        // 21.6:10 ultrawide virtual display (`2772x1280`) capped at 1080p box -> `1920x886`
        assert_eq!(compute_scaled_even_dims(2772, 1280, 1080), (1920, 886));
        // Native `0` preserves full even resolution for `Ultra` preset up to 4096-px silicon limit
        assert_eq!(compute_scaled_even_dims(2772, 1280, 0), (2772, 1280));
        assert_eq!(compute_scaled_even_dims(3840, 2160, 0), (3840, 2160));
        // 32:9 super-ultrawide (`5120x1440`) capped at 1080p -> `1920x540` (`4,080 <= 8,192` MBs)
        let (uw_w, uw_h) = compute_scaled_even_dims(5120, 1440, 1080);
        assert_eq!((uw_w, uw_h), (1920, 540));
        assert!(uw_w.div_ceil(16) * uw_h.div_ceil(16) <= 8_192);
        // 32:9 super-ultrawide (`5120x1440`) in `0` (`Ultra`) mode clamps cleanly to `4096x1152`
        assert_eq!(compute_scaled_even_dims(5120, 1440, 0), (4096, 1152));
        // `1088` short-edge ceiling still enforces Level 4.2 (`<= 8,192` macroblocks)
        let (l42_w, l42_h) = compute_scaled_even_dims(3840, 2160, 1088);
        assert!(l42_w.div_ceil(16) * l42_h.div_ceil(16) <= 8_192);
        // Standard 16:9 2K (`2560x1440`) capped at 1080p -> `1920x1080`
        assert_eq!(compute_scaled_even_dims(2560, 1440, 1080), (1920, 1080));
        // Portrait mobile (`1080x2400`) capped at 1080p -> `864x1920`
        assert_eq!(compute_scaled_even_dims(1080, 2400, 1080), (864, 1920));
        // Level 5.0/5.1/5.2 2K/2.5K/4K preservation (`short_cap > 1088`):
        // 16:10 2.5K WQXGA (`2560x1600`), 21:9 2K ultrawide (`3440x1440`), 20:9 2K (`3200x1440`), and 4K (`3840x2160`)
        assert_eq!(compute_scaled_even_dims(2560, 1600, 1440), (2560, 1600));
        assert_eq!(compute_scaled_even_dims(3440, 1440, 1440), (3440, 1440));
        assert_eq!(compute_scaled_even_dims(3200, 1440, 1440), (3200, 1440));
        assert_eq!(compute_scaled_even_dims(3840, 2160, 2160), (3840, 2160));
        // Tiny/zero/odd & u32::MAX inputs never panic or underflow 16x16
        assert_eq!(compute_scaled_even_dims(0, 0, 0), (16, 16));
        assert_eq!(compute_scaled_even_dims(1, 15, 1080), (16, 16));
        assert_eq!(compute_scaled_even_dims(17, 19, 0), (16, 18));
        let (max_w, max_h) = compute_scaled_even_dims(u32::MAX, u32::MAX, u32::MAX);
        assert_eq!((max_w, max_h), (4096, 4096));
    }

    #[test]
    fn rgba_bilinear_row_scaler_preserves_1px_white_lines_from_4k_to_1080p_and_2k() {
        const SRC_W: u32 = 3840;
        const SRC_H: u32 = 2160;
        let mut scaler = RgbaBilinearRowScaler::new();

        for &(dst_w, dst_h) in &[(1920u32, 1080u32), (2560u32, 1440u32)] {
            // Test all 3 modulo-3 phase alignments (`1919, 1920, 1921` and `1079, 1080, 1081`)
            for phase in 0..3usize {
                let line_x = 1919 + phase;
                let line_y = 1079 + phase;
                let mut row_loads = vec![0u32; SRC_H as usize];
                let mut dst = vec![0u8; (dst_w * dst_h * 4) as usize];

                scaler.scale_rows_into((SRC_W, SRC_H), (dst_w, dst_h), &mut dst, |sy, out_row| {
                    row_loads[sy] += 1;
                    if sy == line_y {
                        out_row.fill(255);
                    } else {
                        out_row.fill(0);
                        for px in out_row.as_chunks_mut::<4>().0 {
                            px[3] = 255;
                        }
                        let v_off = line_x * 4;
                        out_row[v_off] = 255;
                        out_row[v_off + 1] = 255;
                        out_row[v_off + 2] = 255;
                    }
                });

                assert!(
                    row_loads.iter().all(|&c| c <= 1),
                    "each 4K source row must be loaded at most once for {dst_w}x{dst_h} (phase={phase})"
                );

                // 1) Every output row `dy` MUST retain the 1px vertical white line (`max_r > 0`)
                for dy in 0..(dst_h as usize) {
                    let row = &dst[dy * (dst_w as usize) * 4..(dy + 1) * (dst_w as usize) * 4];
                    let max_v = row.as_chunks::<4>().0.iter().map(|px| px[0]).max().unwrap_or(0);
                    assert!(
                        max_v >= 64,
                        "1px vertical line at x={line_x} dropped out on row dy={dy} ({SRC_W}x{SRC_H} -> {dst_w}x{dst_h}): max_v={max_v}"
                    );
                }

                // 2) Every output column `dx` MUST retain the 1px horizontal white line (`max_r > 0`)
                let mut best_row_min = 0u8;
                for dy in 0..(dst_h as usize) {
                    let row = &dst[dy * (dst_w as usize) * 4..(dy + 1) * (dst_w as usize) * 4];
                    let row_min = row.as_chunks::<4>().0.iter().map(|px| px[0]).min().unwrap_or(0);
                    best_row_min = best_row_min.max(row_min);
                }
                assert!(
                    best_row_min >= 64,
                    "1px horizontal line at y={line_y} dropped out ({SRC_W}x{SRC_H} -> {dst_w}x{dst_h}): best_row_min={best_row_min}"
                );
            }
        }
    }

    #[test]
    fn nv12_converters_handle_tiny_odd_and_reject_malformed_slices_without_panicking() {
        // Reject `src_w < even_w` (previously risked reading past end of row on small stride)
        let buf_10x16 = vec![128u8; 16 * 16 * 4];
        let mut out = vec![0u8; 16 * 16 * 3 / 2];
        assert!(rgba_to_nv12_into_slice(&buf_10x16, 10, 16, 16, &mut out).is_err());

        let mut vec_out = Vec::new();
        assert!(rgba_to_nv12(&[], 4, u32::MAX, u32::MAX, &mut vec_out).is_err());
        assert!(rgba_to_nv12(&buf_10x16, 16, 15, 16, &mut vec_out).is_err());
        assert!(rgba_to_nv12(&buf_10x16[..64], 16, 16, 16, &mut vec_out).is_err());

        // Odd source dimensions (`17x19`) with even target (`16x18`) crop/stride-step cleanly
        let odd_rgba = vec![200u8; 17 * 19 * 4];
        let mut odd_nv12 = vec![0u8; 16 * 18 * 3 / 2];
        rgba_to_nv12_scaled_into_slice(&odd_rgba, 17, 19, 16, 16, &mut odd_nv12[..16 * 16 * 3 / 2])
            .unwrap();
        rgba_to_nv12_into_slice(&odd_rgba, 17, 16, 18, &mut odd_nv12).unwrap();

        // Tiny `2x2 -> 16x16` upscale succeeds with zero out-of-bounds reads
        let tiny_rgba = vec![90u8; 2 * 2 * 4];
        let mut up_nv12 = vec![0u8; 16 * 16 * 3 / 2];
        rgba_to_nv12_scaled_into_slice(&tiny_rgba, 2, 2, 16, 16, &mut up_nv12).unwrap();

        // `0x0` / `1x1` / odd `dst` / short `out_nv12` return clean `Err` without panicking
        assert!(rgba_to_nv12_scaled_into_slice(&tiny_rgba, 1, 2, 16, 16, &mut up_nv12).is_err());
        assert!(rgba_to_nv12_scaled_into_slice(&odd_rgba, 17, 19, 15, 16, &mut up_nv12).is_err());
        assert!(rgba_to_nv12_scaled_into_slice(&tiny_rgba, 2, 2, 16, 16, &mut up_nv12[..10]).is_err());

        // Multi-band odd-source HD downscale (`1921x1081 -> 1280x720`)
        let hd_odd_rgba = vec![140u8; 1921 * 1081 * 4];
        let mut hd_nv12 = vec![0u8; 1280 * 720 * 3 / 2];
        rgba_to_nv12_scaled_into_slice(&hd_odd_rgba, 1921, 1081, 1280, 720, &mut hd_nv12).unwrap();
    }

    #[test]
    fn normalize_mf_annex_b_caches_sps_pps_and_prepends_to_idr() {
        let mut sps = Vec::new();
        let mut pps = Vec::new();
        // First buffer has SPS(7) + PPS(8) + IDR(5) with 3-byte and 4-byte start codes
        let first = [
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, // SPS
            0, 0, 1, 0x68, 0xce, 0x3c, 0x80, // PPS
            0, 0, 0, 1, 0x65, 0x88, 0x84, // IDR
        ];
        let (out1, idr1) = normalize_mf_h264_annex_b(&first, &mut sps, &mut pps).unwrap();
        assert!(idr1);
        assert_eq!(sps, vec![0x67, 0x42, 0x00, 0x1f]);
        assert_eq!(pps, vec![0x68, 0xce, 0x3c, 0x80]);
        assert!(out1.starts_with(&[0, 0, 0, 1, 0x67]));

        // Subsequent P-frame (NAL 1) must NOT be marked IDR
        let p_raw = [0, 0, 0, 1, 0x41, 0x9a, 0x22];
        let (_, idr2) = normalize_mf_h264_annex_b(&p_raw, &mut sps, &mut pps).unwrap();
        assert!(!idr2);

        // Subsequent bare IDR without inline SPS/PPS gets cached SPS+PPS prepended automatically
        let bare_idr = [0, 0, 0, 1, 0x65, 0x11, 0x22];
        let (out3, idr3) = normalize_mf_h264_annex_b(&bare_idr, &mut sps, &mut pps).unwrap();
        assert!(idr3);
        assert!(out3.starts_with(&[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, 0, 0, 0, 1, 0x68]));
    }

    #[test]
    fn normalize_mf_annex_b_handles_hw_mft_midstream_aud_sei_idr_and_clean_point_without_headers() {
        let mut sps = Vec::new();
        let mut pps = Vec::new();
        // Out-of-band `MF_MT_MPEG_SEQUENCE_HEADER` blob with trailing 0x00 padding (QSV / NVENC)
        let seq_hdr_blob = [
            0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, 0x00, 0x00, // SPS + trailing 0s
            0, 0, 0, 1, 0x68, 0xee, 0x3c, 0xb0, 0x00, // PPS + trailing 0
        ];
        extract_sps_pps_from_annex_b(&seq_hdr_blob, &mut sps, &mut pps);
        assert_eq!(sps, vec![0x67, 0x64, 0x00, 0x28]);
        assert_eq!(pps, vec![0x68, 0xee, 0x3c, 0xb0]);

        // Mid-stream `CODECAPI_AVEncVideoForceKeyFrame` output with AUD(9) + SEI(6) + IDR(5) and NO inline SPS/PPS:
        // AUD(9) must remain strictly first per ITU-T H.264 §7.4.1.2.3, followed by SPS(7) -> PPS(8) -> SEI(6) -> IDR(5).
        let hw_forced_idr = [
            0, 0, 0, 1, 0x09, 0xf0, // AUD (NAL 9)
            0, 0, 0, 1, 0x06, 0x05, 0x01, 0xaa, // SEI (NAL 6)
            0, 0, 0, 1, 0x65, 0x88, 0x80, // IDR (NAL 5)
        ];
        let (out_aud_idr, is_kf1) =
            normalize_mf_h264_annex_b_with_clean_point(&hw_forced_idr, &mut sps, &mut pps, false)
                .unwrap();
        assert!(is_kf1);
        assert_eq!(
            out_aud_idr,
            vec![
                0, 0, 0, 1, 0x09, 0xf0, // AUD first
                0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, // Cached SPS
                0, 0, 0, 1, 0x68, 0xee, 0x3c, 0xb0, // Cached PPS
                0, 0, 0, 1, 0x06, 0x05, 0x01, 0xaa, // SEI
                0, 0, 0, 1, 0x65, 0x88, 0x80, // IDR
            ]
        );

        // Hardware MFT recovery Intra slice (`NAL 1`) flagged via `MFSampleExtension_CleanPoint = 1`
        let clean_point_i_slice = [0, 0, 0, 1, 0x41, 0x9a, 0x55];
        let (out_cp, is_kf2) = normalize_mf_h264_annex_b_with_clean_point(
            &clean_point_i_slice,
            &mut sps,
            &mut pps,
            true,
        )
        .unwrap();
        assert!(is_kf2);
        assert_eq!(
            out_cp,
            vec![
                0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, // Cached SPS
                0, 0, 0, 1, 0x68, 0xee, 0x3c, 0xb0, // Cached PPS
                0, 0, 0, 1, 0x41, 0x9a, 0x55, // Recovery Intra slice
            ]
        );
    }

    #[test]
    fn calc_h264_q_values_clamps_high_motion_blur_and_scales_with_bitrate() {
        let (qmin_low, qmax_low, qual_low) = calc_h264_q_values(1920, 1080, 600_000);
        let (qmin_mid, qmax_mid, qual_mid) = calc_h264_q_values(1920, 1080, 6_000_000);
        let (qmin_hi, qmax_hi, qual_hi) = calc_h264_q_values(1920, 1080, 16_000_000);
        assert!(qmin_hi < qmin_mid && qmin_mid <= qmin_low);
        assert!(qmax_hi < qmax_mid && qmax_mid <= qmax_low);
        assert!(qmax_low <= 44, "QP ceiling must stay <= 44 to prevent QP 51 macroblock soup");
        assert!(qual_hi > qual_mid && qual_mid > qual_low);
    }

    #[test]
    fn rgba_to_nv12_handles_odd_tail_widths_and_multi_band_frames() {
        for &(w, h) in &[(18u32, 6u32), (26, 8), (34, 10), (1280, 720)] {
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                px[0] = ((i * 73) & 0xff) as u8;
                px[1] = ((i * 151 + 19) & 0xff) as u8;
                px[2] = ((i * 211 + 83) & 0xff) as u8;
                px[3] = 255;
            }
            let mut nv12 = Vec::new();
            rgba_to_nv12(&rgba, w, w, h, &mut nv12).unwrap();
            assert_eq!(nv12.len(), (w * h * 3 / 2) as usize);

            // Verify against direct scalar reference across entire frame
            let ew = w as usize;
            let eh = h as usize;
            let mut ref_nv12 = vec![0u8; ew * eh * 3 / 2];
            let (ref_y, ref_uv) = ref_nv12.split_at_mut(ew * eh);
            for py in (0..eh).step_by(2) {
                let r0 = &rgba[py * ew * 4..(py + 1) * ew * 4];
                let r1 = &rgba[(py + 1) * ew * 4..(py + 2) * ew * 4];
                let (yr0, yr1) = ref_y[py * ew..(py + 2) * ew].split_at_mut(ew);
                let uvr = &mut ref_uv[(py / 2) * ew..(py / 2 + 1) * ew];
                convert_rgba_row_pair_to_nv12_scalar_tail(r0, r1, 0, ew, yr0, yr1, uvr);
            }
            assert_eq!(nv12, ref_nv12, "NV12 mismatch for {w}x{h}");

            #[cfg(target_arch = "x86_64")]
            {
                if std::arch::is_x86_feature_detected!("ssse3") {
                    let mut ssse3_nv12 = vec![0u8; ew * eh * 3 / 2];
                    let (sy, suv) = ssse3_nv12.split_at_mut(ew * eh);
                    unsafe {
                        convert_rgba_band_to_nv12_ssse3(&rgba, ew * 4, ew, 0, sy, suv);
                    }
                    assert_eq!(ssse3_nv12, ref_nv12, "SSSE3 NV12 mismatch for {w}x{h}");
                }
                if std::arch::is_x86_feature_detected!("avx2") {
                    let mut avx2_nv12 = vec![0u8; ew * eh * 3 / 2];
                    let (ay, auv) = avx2_nv12.split_at_mut(ew * eh);
                    unsafe {
                        convert_rgba_band_to_nv12_avx2(&rgba, ew * 4, ew, 0, ay, auv);
                    }
                    assert_eq!(avx2_nv12, ref_nv12, "AVX2 NV12 mismatch for {w}x{h}");
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn find_nal_types(annex_b: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 4 < annex_b.len() {
            if annex_b[i..i + 4] == [0, 0, 0, 1] {
                out.push(annex_b[i + 4] & 0x1f);
                i += 4;
            } else {
                i += 1;
            }
        }
        out
    }

    #[test]
    fn videotoolbox_encodes_annex_b_idr_and_p_frames_with_sps_pps() {
        let (w, h) = (640u32, 360u32);
        let mut enc = VideoToolboxH264Encoder::new(w, h, 60, 1_500_000)
            .expect("Apple Silicon macOS VideoToolbox session should initialize");

        let mut frame = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                frame[idx] = ((x * 255) / w) as u8;
                frame[idx + 1] = ((y * 255) / h) as u8;
                frame[idx + 2] = 64;
                frame[idx + 3] = 255;
            }
        }

        let (idr_bytes, is_key, ew, eh) = enc.encode_rgba(&frame, w, h, true).unwrap();
        assert_eq!((ew, eh), (w, h));
        assert!(is_key, "first frame must be an IDR keyframe");
        let idr_nals = find_nal_types(&idr_bytes);
        assert!(idr_nals.contains(&7), "IDR must include SPS (NAL 7), got {idr_nals:?}");
        assert!(idr_nals.contains(&8), "IDR must include PPS (NAL 8), got {idr_nals:?}");
        assert!(idr_nals.contains(&5), "IDR must include IDR slice (NAL 5), got {idr_nals:?}");

        // Small UI change should encode to a compact P-frame (NAL 1)
        for x in 100..160 {
            let idx = ((100 * w + x) * 4) as usize;
            frame[idx] = 255;
            frame[idx + 1] = 255;
            frame[idx + 2] = 0;
        }
        let (p_bytes, p_key, _, _) = enc.encode_rgba(&frame, w, h, false).unwrap();
        assert!(!p_key, "second frame should be a P-frame");
        let p_nals = find_nal_types(&p_bytes);
        assert!(p_nals.contains(&1), "P-frame must contain non-IDR slice (NAL 1), got {p_nals:?}");
        assert!(
            p_bytes.len() < (w * h * 4) as usize / 20,
            "H.264 P-frame ({} B) should be >20x smaller than raw RGBA",
            p_bytes.len()
        );

        // Dynamic bitrate adjustment + explicit keyframe request must succeed
        enc.set_bitrate(700_000);
        let (idr2, is_key2, _, _) = enc.encode_rgba(&frame, w, h, true).unwrap();
        assert!(is_key2);
        assert!(find_nal_types(&idr2).contains(&5));

        // Odd dimensions (`641x361`) and malformed tiny/short buffers never panic
        let odd_frame = vec![128u8; 641 * 361 * 4];
        let (_, _, ow, oh) = enc.encode_rgba(&odd_frame, 641, 361, true).unwrap();
        assert_eq!((ow, oh), (640, 360));
        assert!(enc.encode_rgba(&[0u8; 4], 1, 1, true).is_err());
        assert!(enc.encode_rgba(&[0u8; 64], 8, 8, true).is_err());
    }
}
