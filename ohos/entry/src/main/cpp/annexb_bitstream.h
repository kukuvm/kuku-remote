#ifndef KUKU_OHOS_ANNEXB_BITSTREAM_H
#define KUKU_OHOS_ANNEXB_BITSTREAM_H

// Zero-exception, bounds-checked Annex-B NAL scanner & H.264/HEVC SPS dimension parser
// shared across H2 (`vdec_xcomponent.cpp`) and H3 (`screencapture_venc.cpp`).

#include <cstddef>
#include <cstdint>
#include <vector>

namespace kuku_ohos {

struct AnnexBNalSpan {
    const uint8_t* data = nullptr;
    size_t size = 0;
};

struct AnnexBInspection {
    bool has_vps = false;
    bool has_sps = false;
    bool has_pps = false;
    bool has_vcl_slice = false;
    bool has_sync_slice = false;
    uint32_t sps_width = 0;
    uint32_t sps_height = 0;

    bool HasCompleteParameterSets(bool is_hevc) const noexcept {
        return (is_hevc ? has_vps : true) && has_sps && has_pps;
    }
};

class RbspBitReader {
public:
    RbspBitReader(const uint8_t* raw, size_t raw_len, size_t header_skip_bytes) noexcept {
        if (raw == nullptr || raw_len <= header_skip_bytes) {
            return;
        }
        // Cap RBSP unescaping to first 256 bytes (more than sufficient for any SPS header)
        const size_t limit = raw_len < 256 ? raw_len : 256;
        rbsp_.reserve(limit - header_skip_bytes);
        int zero_run = 0;
        for (size_t i = header_skip_bytes; i < limit; ++i) {
            const uint8_t b = raw[i];
            if (zero_run >= 2 && b == 0x03) {
                zero_run = 0;
                continue;
            }
            rbsp_.push_back(b);
            if (b == 0x00) {
                ++zero_run;
            } else {
                zero_run = 0;
            }
        }
    }

    bool ReadBits(uint32_t count, uint32_t* out) noexcept {
        if (count > 32 || out == nullptr) {
            ok_ = false;
            return false;
        }
        uint32_t val = 0;
        for (uint32_t i = 0; i < count; ++i) {
            const size_t byte_idx = bit_pos_ >> 3;
            if (byte_idx >= rbsp_.size()) {
                ok_ = false;
                return false;
            }
            const uint32_t bit = (rbsp_[byte_idx] >> (7u - (bit_pos_ & 7u))) & 1u;
            val = (val << 1u) | bit;
            ++bit_pos_;
        }
        *out = val;
        return true;
    }

    bool SkipBits(size_t count) noexcept {
        if ((bit_pos_ + count) > (rbsp_.size() * 8u)) {
            ok_ = false;
            return false;
        }
        bit_pos_ += count;
        return true;
    }

    bool ReadUe(uint32_t* out) noexcept {
        if (out == nullptr) {
            ok_ = false;
            return false;
        }
        uint32_t leading_zeros = 0;
        uint32_t bit = 0;
        while (true) {
            if (!ReadBits(1, &bit)) {
                return false;
            }
            if (bit == 1u) {
                break;
            }
            ++leading_zeros;
            if (leading_zeros > 30u) {
                ok_ = false;
                return false;
            }
        }
        if (leading_zeros == 0u) {
            *out = 0u;
            return true;
        }
        uint32_t suffix = 0;
        if (!ReadBits(leading_zeros, &suffix)) {
            return false;
        }
        *out = ((1u << leading_zeros) - 1u) + suffix;
        return true;
    }

    bool ReadSe(int32_t* out) noexcept {
        uint32_t code = 0;
        if (!ReadUe(&code) || out == nullptr) {
            return false;
        }
        const int32_t mag = static_cast<int32_t>((code + 1u) >> 1u);
        *out = (code & 1u) != 0u ? mag : -mag;
        return true;
    }

    bool ok() const noexcept { return ok_; }

private:
    std::vector<uint8_t> rbsp_;
    size_t bit_pos_ = 0;
    bool ok_ = true;
};

inline bool ParseAvcSpsDimensions(
    const uint8_t* nal,
    size_t nal_len,
    uint32_t* out_w,
    uint32_t* out_h) noexcept {
    if (nal == nullptr || nal_len < 4 || out_w == nullptr || out_h == nullptr) {
        return false;
    }
    RbspBitReader br(nal, nal_len, 1);
    uint32_t profile_idc = 0;
    uint32_t constraints = 0;
    uint32_t level_idc = 0;
    uint32_t sps_id = 0;
    if (!br.ReadBits(8, &profile_idc) || !br.ReadBits(8, &constraints) ||
        !br.ReadBits(8, &level_idc) || !br.ReadUe(&sps_id)) {
        return false;
    }
    (void)constraints;
    (void)level_idc;
    (void)sps_id;

    uint32_t chroma_format_idc = 1;
    uint32_t separate_colour_plane_flag = 0;
    if (profile_idc == 100 || profile_idc == 110 || profile_idc == 122 || profile_idc == 244 ||
        profile_idc == 44 || profile_idc == 83 || profile_idc == 86 || profile_idc == 118 ||
        profile_idc == 128 || profile_idc == 138 || profile_idc == 139 || profile_idc == 134 ||
        profile_idc == 135) {
        if (!br.ReadUe(&chroma_format_idc)) {
            return false;
        }
        if (chroma_format_idc == 3 && !br.ReadBits(1, &separate_colour_plane_flag)) {
            return false;
        }
        uint32_t bd_luma = 0;
        uint32_t bd_chroma = 0;
        uint32_t qpprime = 0;
        uint32_t scaling_present = 0;
        if (!br.ReadUe(&bd_luma) || !br.ReadUe(&bd_chroma) || !br.ReadBits(1, &qpprime) ||
            !br.ReadBits(1, &scaling_present)) {
            return false;
        }
        if (scaling_present != 0) {
            const uint32_t list_count = (chroma_format_idc != 3) ? 8u : 12u;
            for (uint32_t i = 0; i < list_count; ++i) {
                uint32_t list_present = 0;
                if (!br.ReadBits(1, &list_present)) {
                    return false;
                }
                if (list_present != 0) {
                    const uint32_t sz = (i < 6u) ? 16u : 64u;
                    int32_t last_scale = 8;
                    int32_t next_scale = 8;
                    for (uint32_t j = 0; j < sz; ++j) {
                        if (next_scale != 0) {
                            int32_t delta = 0;
                            if (!br.ReadSe(&delta)) {
                                return false;
                            }
                            next_scale = (last_scale + delta + 256) % 256;
                        }
                        last_scale = (next_scale == 0) ? last_scale : next_scale;
                    }
                }
            }
        }
    }

    uint32_t log2_max_fn = 0;
    uint32_t poc_type = 0;
    if (!br.ReadUe(&log2_max_fn) || !br.ReadUe(&poc_type)) {
        return false;
    }
    if (poc_type == 0) {
        uint32_t log2_poc_lsb = 0;
        if (!br.ReadUe(&log2_poc_lsb)) {
            return false;
        }
    } else if (poc_type == 1) {
        uint32_t delta_always_zero = 0;
        int32_t off_non_ref = 0;
        int32_t off_top_bot = 0;
        uint32_t num_ref_in_cycle = 0;
        if (!br.ReadBits(1, &delta_always_zero) || !br.ReadSe(&off_non_ref) ||
            !br.ReadSe(&off_top_bot) || !br.ReadUe(&num_ref_in_cycle) ||
            num_ref_in_cycle > 255u) {
            return false;
        }
        for (uint32_t i = 0; i < num_ref_in_cycle; ++i) {
            int32_t off = 0;
            if (!br.ReadSe(&off)) {
                return false;
            }
        }
    }

    uint32_t max_num_ref = 0;
    uint32_t gaps_allowed = 0;
    uint32_t width_mbs_minus1 = 0;
    uint32_t height_map_units_minus1 = 0;
    uint32_t frame_mbs_only = 0;
    if (!br.ReadUe(&max_num_ref) || !br.ReadBits(1, &gaps_allowed) ||
        !br.ReadUe(&width_mbs_minus1) || !br.ReadUe(&height_map_units_minus1) ||
        !br.ReadBits(1, &frame_mbs_only)) {
        return false;
    }
    if (frame_mbs_only == 0) {
        uint32_t mb_aff = 0;
        if (!br.ReadBits(1, &mb_aff)) {
            return false;
        }
    }
    uint32_t direct_8x8 = 0;
    uint32_t frame_cropping = 0;
    if (!br.ReadBits(1, &direct_8x8) || !br.ReadBits(1, &frame_cropping)) {
        return false;
    }

    uint32_t crop_left = 0;
    uint32_t crop_right = 0;
    uint32_t crop_top = 0;
    uint32_t crop_bottom = 0;
    if (frame_cropping != 0) {
        if (!br.ReadUe(&crop_left) || !br.ReadUe(&crop_right) || !br.ReadUe(&crop_top) ||
            !br.ReadUe(&crop_bottom)) {
            return false;
        }
    }

    const uint64_t raw_w = (static_cast<uint64_t>(width_mbs_minus1) + 1u) * 16u;
    const uint64_t raw_h =
        static_cast<uint64_t>(2u - frame_mbs_only) *
        (static_cast<uint64_t>(height_map_units_minus1) + 1u) * 16u;

    const uint32_t chroma_array = (separate_colour_plane_flag != 0) ? 0u : chroma_format_idc;
    const uint64_t crop_unit_x = (chroma_array == 1u || chroma_array == 2u) ? 2u : 1u;
    const uint64_t crop_unit_y =
        ((chroma_array == 1u) ? 2u : 1u) * static_cast<uint64_t>(2u - frame_mbs_only);
    const uint64_t sub_x = crop_unit_x * (static_cast<uint64_t>(crop_left) + crop_right);
    const uint64_t sub_y = crop_unit_y * (static_cast<uint64_t>(crop_top) + crop_bottom);
    if (raw_w <= sub_x || raw_h <= sub_y || raw_w > 16384u || raw_h > 16384u) {
        return false;
    }
    *out_w = static_cast<uint32_t>(raw_w - sub_x);
    *out_h = static_cast<uint32_t>(raw_h - sub_y);
    return *out_w >= 16u && *out_h >= 16u;
}

inline bool ParseHevcSpsDimensions(
    const uint8_t* nal,
    size_t nal_len,
    uint32_t* out_w,
    uint32_t* out_h) noexcept {
    if (nal == nullptr || nal_len < 16 || out_w == nullptr || out_h == nullptr) {
        return false;
    }
    RbspBitReader br(nal, nal_len, 2);
    uint32_t vps_id = 0;
    uint32_t max_sub_layers_minus1 = 0;
    uint32_t nesting_flag = 0;
    if (!br.ReadBits(4, &vps_id) || !br.ReadBits(3, &max_sub_layers_minus1) ||
        !br.ReadBits(1, &nesting_flag) || max_sub_layers_minus1 > 6u) {
        return false;
    }
    // `profile_tier_level(1, max_sub_layers_minus1)` general header = 96 bits
    if (!br.SkipBits(96)) {
        return false;
    }
    uint32_t sub_prof_present[7] = {};
    uint32_t sub_lvl_present[7] = {};
    for (uint32_t i = 0; i < max_sub_layers_minus1; ++i) {
        if (!br.ReadBits(1, &sub_prof_present[i]) || !br.ReadBits(1, &sub_lvl_present[i])) {
            return false;
        }
    }
    if (max_sub_layers_minus1 > 0 && !br.SkipBits((8u - max_sub_layers_minus1) * 2u)) {
        return false;
    }
    for (uint32_t i = 0; i < max_sub_layers_minus1; ++i) {
        if (sub_prof_present[i] != 0 && !br.SkipBits(88)) {
            return false;
        }
        if (sub_lvl_present[i] != 0 && !br.SkipBits(8)) {
            return false;
        }
    }

    uint32_t sps_id = 0;
    uint32_t chroma_format_idc = 0;
    if (!br.ReadUe(&sps_id) || !br.ReadUe(&chroma_format_idc)) {
        return false;
    }
    if (chroma_format_idc == 3) {
        uint32_t sep_plane = 0;
        if (!br.ReadBits(1, &sep_plane)) {
            return false;
        }
    }
    uint32_t pic_w = 0;
    uint32_t pic_h = 0;
    uint32_t conf_win = 0;
    if (!br.ReadUe(&pic_w) || !br.ReadUe(&pic_h) || !br.ReadBits(1, &conf_win)) {
        return false;
    }
    uint64_t final_w = pic_w;
    uint64_t final_h = pic_h;
    if (conf_win != 0) {
        uint32_t left = 0;
        uint32_t right = 0;
        uint32_t top = 0;
        uint32_t bottom = 0;
        if (!br.ReadUe(&left) || !br.ReadUe(&right) || !br.ReadUe(&top) || !br.ReadUe(&bottom)) {
            return false;
        }
        const uint64_t sub_w = (chroma_format_idc == 1u || chroma_format_idc == 2u) ? 2u : 1u;
        const uint64_t sub_h = (chroma_format_idc == 1u) ? 2u : 1u;
        const uint64_t dx = sub_w * (static_cast<uint64_t>(left) + right);
        const uint64_t dy = sub_h * (static_cast<uint64_t>(top) + bottom);
        if (final_w <= dx || final_h <= dy) {
            return false;
        }
        final_w -= dx;
        final_h -= dy;
    }
    if (final_w < 16u || final_h < 16u || final_w > 16384u || final_h > 16384u) {
        return false;
    }
    *out_w = static_cast<uint32_t>(final_w);
    *out_h = static_cast<uint32_t>(final_h);
    return true;
}

inline bool FindNextStartCode(
    const uint8_t* data,
    size_t len,
    size_t from,
    size_t* sc_pos,
    size_t* sc_len) noexcept {
    if (data == nullptr || sc_pos == nullptr || sc_len == nullptr) {
        return false;
    }
    size_t i = from;
    while (i + 3 <= len) {
        if (data[i] == 0u && data[i + 1] == 0u) {
            if (data[i + 2] == 1u) {
                *sc_pos = i;
                *sc_len = 3;
                return true;
            }
            if (i + 4 <= len && data[i + 2] == 0u && data[i + 3] == 1u) {
                *sc_pos = i;
                *sc_len = 4;
                return true;
            }
        }
        ++i;
    }
    return false;
}

/// Scans an Annex-B buffer, extracting normalized 4-byte-prefixed parameter sets (`SPS/PPS` for
/// H.264, `VPS/SPS/PPS` for HEVC) into `extracted_params` (if non-null) and populating VCL/IDR
/// flags plus parsed SPS dimensions.
inline AnnexBInspection InspectAndExtractAnnexB(
    const uint8_t* data,
    size_t len,
    bool is_hevc,
    std::vector<uint8_t>* extracted_params) noexcept {
    AnnexBInspection info{};
    if (extracted_params != nullptr) {
        extracted_params->clear();
    }
    if (data == nullptr || len < 4) {
        return info;
    }

    size_t cursor = 0;
    size_t sc_pos = 0;
    size_t sc_len = 0;
    while (FindNextStartCode(data, len, cursor, &sc_pos, &sc_len)) {
        const size_t nal_start = sc_pos + sc_len;
        if (nal_start >= len) {
            break;
        }
        size_t next_pos = len;
        size_t next_sc_len = 0;
        if (FindNextStartCode(data, len, nal_start, &next_pos, &next_sc_len)) {
            // Trim trailing zero padding before next start code if 3-byte scan matched inside 4-byte
            (void)next_sc_len;
        } else {
            next_pos = len;
        }
        const uint8_t* nal = data + nal_start;
        const size_t nal_len = next_pos - nal_start;
        if (nal_len > 0) {
            bool is_param_nal = false;
            if (is_hevc) {
                const uint8_t nal_type = static_cast<uint8_t>((nal[0] >> 1u) & 0x3Fu);
                if (nal_type == 32u) {
                    info.has_vps = true;
                    is_param_nal = true;
                } else if (nal_type == 33u) {
                    info.has_sps = true;
                    is_param_nal = true;
                    uint32_t w = 0;
                    uint32_t h = 0;
                    if (ParseHevcSpsDimensions(nal, nal_len, &w, &h)) {
                        info.sps_width = w;
                        info.sps_height = h;
                    }
                } else if (nal_type == 34u) {
                    info.has_pps = true;
                    is_param_nal = true;
                } else if (nal_type <= 31u) {
                    info.has_vcl_slice = true;
                    if (nal_type >= 16u && nal_type <= 21u) {
                        info.has_sync_slice = true;
                    }
                }
            } else {
                const uint8_t nal_type = static_cast<uint8_t>(nal[0] & 0x1Fu);
                if (nal_type == 7u) {
                    info.has_sps = true;
                    is_param_nal = true;
                    uint32_t w = 0;
                    uint32_t h = 0;
                    if (ParseAvcSpsDimensions(nal, nal_len, &w, &h)) {
                        info.sps_width = w;
                        info.sps_height = h;
                    }
                } else if (nal_type == 8u) {
                    info.has_pps = true;
                    is_param_nal = true;
                } else if (nal_type >= 1u && nal_type <= 5u) {
                    info.has_vcl_slice = true;
                    if (nal_type == 5u) {
                        info.has_sync_slice = true;
                    }
                }
            }

            if (is_param_nal && extracted_params != nullptr) {
                static constexpr uint8_t kStartCode4[4] = {0x00, 0x00, 0x00, 0x01};
                extracted_params->insert(extracted_params->end(), kStartCode4, kStartCode4 + 4);
                extracted_params->insert(extracted_params->end(), nal, nal + nal_len);
            }
        }
        cursor = next_pos;
    }
    return info;
}

}  // namespace kuku_ohos

#endif  // KUKU_OHOS_ANNEXB_BITSTREAM_H
