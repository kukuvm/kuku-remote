#ifndef KUKU_IOS_RING_H
#define KUKU_IOS_RING_H

#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Lock-free Shared App Group IPC Ring (`group.com.kukuvm.remote`) between the iOS ReplayKit
 * Broadcast Upload Extension (`RPBroadcastSampleHandler`) and the `KuKu Remote` host app.
 *
 * Architectural guarantees (`docs/08-KUKU-REMOTE-ARCHITECTURE.md` §2.2 & §4.3):
 * 1. Fixed `4.43 MiB` `MAP_SHARED` footprint: zero per-frame heap growth inside ReplayKit's
 *    strict `50 MB` Jetsam limit.
 * 2. Crash-safe even/odd seqlocks (`__ATOMIC_ACQUIRE` / `__ATOMIC_RELEASE`): if iOS Jetsam kills
 *    the extension mid-memcpy, the host app never deadlocks on a cross-process lock.
 * 3. Deterministic `3,000 ms` stale-heartbeat cutoff (`KUKU_RP_STALE_HEARTBEAT_MS`): detects
 *    Control Center stops or Jetsam kills immediately without getting stuck in "Sharing".
 * 4. Persistent `SPS/PPS(/VPS) + IDR` cache slot + atomic `idr_request_seq` flag so a reconnecting
 *    controller on a 100% static iPhone/iPad screen receives a decodable IDR in `< 1 ms` plus a
 *    fresh forced keyframe within `< 50 ms`.
 */

#define KUKU_RP_APP_GROUP_ID            "group.com.kukuvm.remote"
#define KUKU_RP_RING_REL_PATH           "Library/Caches/kuku_replaykit_ring_v1.bin"
#define KUKU_RP_DARWIN_NOTIFY_REQ_IDR   "com.kukuvm.remote.replaykit.request_idr"
#define KUKU_RP_DARWIN_NOTIFY_REQ_STOP  "com.kukuvm.remote.replaykit.request_stop"
#define KUKU_RP_DARWIN_NOTIFY_STATE     "com.kukuvm.remote.replaykit.state_changed"

#define KUKU_RP_RING_MAGIC              0x4B555250u /* "KURP" */
#define KUKU_RP_RING_VERSION            1u
#define KUKU_RP_STALE_HEARTBEAT_MS      3000ULL

#define KUKU_RP_RING_SLOTS              6u
#define KUKU_RP_SLOT_PAYLOAD_CAP        524288u     /* 512 KiB per encoded Annex-B frame */
#define KUKU_RP_CACHED_IDR_CAP          524288u     /* 512 KiB persistent SPS/PPS + IDR cache */

#define KUKU_RP_PREVIEW_MAX_W           540u
#define KUKU_RP_PREVIEW_MAX_H           1200u
#define KUKU_RP_PREVIEW_NV12_CAP        972000u     /* 540 * 1200 * 3 / 2 */

#define KUKU_RP_STATE_STOPPED           0u
#define KUKU_RP_STATE_ACTIVE            1u
#define KUKU_RP_STATE_PAUSED            2u

#define KUKU_RP_CODEC_H264              0u
#define KUKU_RP_CODEC_HEVC              1u

/*
 * Zero-entitlement localhost loopback fallback (`127.0.0.1:17589`) used automatically whenever a
 * Free Apple ID / sideloader strips App Group entitlements (`com.apple.security.application-groups`).
 */
#define KUKU_RP_LOOPBACK_PORT           17589u
#define KUKU_RP_LOOPBACK_MAGIC          0x4B52504Cu /* "KRPL" */
#define KUKU_RP_PKT_HEARTBEAT           1u
#define KUKU_RP_PKT_ANNEXB_FRAME        2u
#define KUKU_RP_PKT_PREVIEW_NV12        3u
#define KUKU_RP_PKT_CONTROL_HINTS       4u

typedef struct __attribute__((aligned(4))) {
    uint32_t magic;
    uint32_t pkt_type;
    uint32_t payload_len;
    uint32_t arg0;
    uint32_t arg1;
    uint32_t arg2;
    uint32_t arg3;
    uint32_t arg4;
} KukuRpLoopbackPktHeader;

typedef struct __attribute__((aligned(64))) {
    uint32_t magic;
    uint32_t version;
    uint32_t capturing_state;
    uint32_t stop_requested;
    uint64_t heartbeat_ms;
    uint32_t latest_video_seq;
    uint32_t idr_request_seq;
    uint32_t idr_served_seq;
    uint32_t stream_width;
    uint32_t stream_height;
    uint32_t stream_codec;
    uint32_t stream_rotation_deg;
    uint32_t target_bitrate_bps;
    uint32_t target_max_fps;
    uint32_t prefer_hevc;
    uint32_t latest_preview_seq;
    uint32_t ring_slot_count;
    uint32_t ring_slot_payload_cap;
    uint32_t cached_idr_cap;
    uint32_t preview_nv12_cap;
    uint8_t reserved[44];
} KukuRpSharedHeader;

typedef struct __attribute__((aligned(64))) {
    uint32_t seqlock_gen;
    uint32_t seq;
    uint32_t width;
    uint32_t height;
    uint32_t codec;
    uint32_t is_keyframe;
    uint32_t rotation_deg;
    uint32_t payload_len;
    uint64_t captured_ms;
    uint8_t reserved[24];
} KukuRpSlotMeta;

typedef struct __attribute__((aligned(64))) {
    KukuRpSlotMeta meta;
    uint8_t payload[KUKU_RP_SLOT_PAYLOAD_CAP];
} KukuRpFrameSlot;

typedef struct __attribute__((aligned(64))) {
    uint32_t seqlock_gen;
    uint32_t seq;
    uint32_t width;
    uint32_t height;
    uint32_t y_stride;
    uint32_t uv_stride;
    uint32_t full_range;
    uint32_t payload_len;
    uint64_t captured_ms;
    uint8_t reserved[24];
} KukuRpPreviewMeta;

typedef struct __attribute__((aligned(64))) {
    KukuRpPreviewMeta meta;
    uint8_t payload[KUKU_RP_PREVIEW_NV12_CAP];
} KukuRpPreviewSlot;

typedef struct __attribute__((aligned(64))) {
    KukuRpSharedHeader header;
    KukuRpFrameSlot cached_idr;
    KukuRpFrameSlot slots[KUKU_RP_RING_SLOTS];
    KukuRpPreviewSlot preview;
} KukuRpSharedRegion;

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(KukuRpSharedHeader) == 128, "KukuRpSharedHeader must be 128 bytes");
_Static_assert(sizeof(KukuRpSlotMeta) == 64, "KukuRpSlotMeta must be 64 bytes");
_Static_assert(sizeof(KukuRpPreviewMeta) == 64, "KukuRpPreviewMeta must be 64 bytes");
#endif

static inline uint8_t kuku_rp_clamp_u8(int32_t v) {
    return (uint8_t)(v < 0 ? 0 : (v > 255 ? 255 : v));
}

static inline uint64_t kuku_rp_monotonic_ms(void) {
#if defined(__APPLE__)
    uint64_t ns = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
    return (ns / 1000000ULL) + 1ULL;
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) == 0) {
        return ((uint64_t)ts.tv_sec * 1000ULL) + ((uint64_t)ts.tv_nsec / 1000000ULL) + 1ULL;
    }
    return 1ULL;
#endif
}

static inline size_t kuku_rp_region_size(void) {
    return sizeof(KukuRpSharedRegion);
}

static inline uint32_t kuku_rp_get_prefer_hevc(const void *raw) {
    if (!raw) return 0u;
    const KukuRpSharedRegion *reg = (const KukuRpSharedRegion *)raw;
    return __atomic_load_n(&reg->header.prefer_hevc, __ATOMIC_ACQUIRE);
}

static inline uint32_t kuku_rp_get_target_bitrate_bps(const void *raw) {
    if (!raw) return 0u;
    const KukuRpSharedRegion *reg = (const KukuRpSharedRegion *)raw;
    return __atomic_load_n(&reg->header.target_bitrate_bps, __ATOMIC_ACQUIRE);
}

static inline void kuku_rp_region_init_raw(void *raw) {
    if (!raw) return;
    KukuRpSharedRegion *reg = (KukuRpSharedRegion *)raw;
    uint32_t magic = __atomic_load_n(&reg->header.magic, __ATOMIC_ACQUIRE);
    uint32_t ver = __atomic_load_n(&reg->header.version, __ATOMIC_ACQUIRE);
    if (magic == KUKU_RP_RING_MAGIC && ver == KUKU_RP_RING_VERSION) {
        return;
    }
    reg->header.ring_slot_count = KUKU_RP_RING_SLOTS;
    reg->header.ring_slot_payload_cap = KUKU_RP_SLOT_PAYLOAD_CAP;
    reg->header.cached_idr_cap = KUKU_RP_CACHED_IDR_CAP;
    reg->header.preview_nv12_cap = KUKU_RP_PREVIEW_NV12_CAP;
    __atomic_store_n(&reg->header.version, KUKU_RP_RING_VERSION, __ATOMIC_RELEASE);
    __atomic_store_n(&reg->header.magic, KUKU_RP_RING_MAGIC, __ATOMIC_RELEASE);
}

static inline void kuku_rp_region_init(KukuRpSharedRegion *reg) {
    kuku_rp_region_init_raw((void *)reg);
}

static inline void kuku_rp_set_state_raw(void *raw, uint32_t state, uint64_t now_ms) {
    if (!raw) return;
    KukuRpSharedRegion *reg = (KukuRpSharedRegion *)raw;
    kuku_rp_region_init(reg);
    if (state != KUKU_RP_STATE_STOPPED) {
        __atomic_store_n(&reg->header.stop_requested, 0u, __ATOMIC_RELEASE);
        __atomic_store_n(&reg->header.heartbeat_ms, now_ms, __ATOMIC_RELEASE);
    }
    __atomic_store_n(&reg->header.capturing_state, state, __ATOMIC_RELEASE);
}

static inline void kuku_rp_set_state(KukuRpSharedRegion *reg, uint32_t state, uint64_t now_ms) {
    kuku_rp_set_state_raw((void *)reg, state, now_ms);
}

static inline void kuku_rp_touch_heartbeat_raw(void *raw, uint64_t now_ms) {
    if (!raw) return;
    KukuRpSharedRegion *reg = (KukuRpSharedRegion *)raw;
    __atomic_store_n(&reg->header.heartbeat_ms, now_ms, __ATOMIC_RELEASE);
}

static inline void kuku_rp_touch_heartbeat(KukuRpSharedRegion *reg, uint64_t now_ms) {
    kuku_rp_touch_heartbeat_raw((void *)reg, now_ms);
}

static inline int kuku_rp_is_extension_alive(KukuRpSharedRegion *reg, uint64_t now_ms) {
    if (!reg) return 0;
    if (__atomic_load_n(&reg->header.magic, __ATOMIC_ACQUIRE) != KUKU_RP_RING_MAGIC ||
        __atomic_load_n(&reg->header.version, __ATOMIC_ACQUIRE) != KUKU_RP_RING_VERSION) {
        return 0;
    }
    uint32_t state = __atomic_load_n(&reg->header.capturing_state, __ATOMIC_ACQUIRE);
    if (state == KUKU_RP_STATE_STOPPED) {
        return 0;
    }
    uint64_t hb = __atomic_load_n(&reg->header.heartbeat_ms, __ATOMIC_ACQUIRE);
    if (hb == 0ULL || (now_ms > hb && (now_ms - hb) > KUKU_RP_STALE_HEARTBEAT_MS)) {
        /*
         * Stale heartbeat (> 3,000 ms): Broadcast Upload Extension was terminated by iOS Jetsam
         * or stopped from Control Center without delivering `broadcastFinished`. Transition state
         * atomically to STOPPED so the host UI truthfully exits "Sharing" immediately.
         */
        uint32_t expected = state;
        (void)__atomic_compare_exchange_n(
            &reg->header.capturing_state,
            &expected,
            KUKU_RP_STATE_STOPPED,
            0,
            __ATOMIC_ACQ_REL,
            __ATOMIC_RELAXED
        );
        return 0;
    }
    return 1;
}

static inline uint32_t kuku_rp_request_idr(KukuRpSharedRegion *reg) {
    if (!reg) return 0u;
    kuku_rp_region_init(reg);
    uint32_t next = __atomic_add_fetch(&reg->header.idr_request_seq, 1u, __ATOMIC_ACQ_REL);
    if (next == 0u) {
        next = __atomic_add_fetch(&reg->header.idr_request_seq, 1u, __ATOMIC_ACQ_REL);
    }
    return next;
}

static inline int kuku_rp_consume_idr_request_raw(void *raw, uint32_t *out_req_seq) {
    if (!raw) return 0;
    KukuRpSharedRegion *reg = (KukuRpSharedRegion *)raw;
    uint32_t req = __atomic_load_n(&reg->header.idr_request_seq, __ATOMIC_ACQUIRE);
    uint32_t served = __atomic_load_n(&reg->header.idr_served_seq, __ATOMIC_ACQUIRE);
    if (req == served) {
        return 0;
    }
    __atomic_store_n(&reg->header.idr_served_seq, req, __ATOMIC_RELEASE);
    if (out_req_seq) {
        *out_req_seq = req;
    }
    return 1;
}

static inline int kuku_rp_consume_idr_request(KukuRpSharedRegion *reg, uint32_t *out_req_seq) {
    return kuku_rp_consume_idr_request_raw((void *)reg, out_req_seq);
}

static inline void kuku_rp_request_stop(KukuRpSharedRegion *reg) {
    if (!reg) return;
    __atomic_store_n(&reg->header.stop_requested, 1u, __ATOMIC_RELEASE);
}

static inline int kuku_rp_consume_stop_request_raw(void *raw) {
    if (!raw) return 0;
    KukuRpSharedRegion *reg = (KukuRpSharedRegion *)raw;
    uint32_t flag = __atomic_exchange_n(&reg->header.stop_requested, 0u, __ATOMIC_ACQ_REL);
    return flag != 0u ? 1 : 0;
}

static inline int kuku_rp_consume_stop_request(KukuRpSharedRegion *reg) {
    return kuku_rp_consume_stop_request_raw((void *)reg);
}

static inline uint32_t kuku_rp_latest_video_seq(const KukuRpSharedRegion *reg) {
    if (!reg) return 0u;
    return __atomic_load_n(&reg->header.latest_video_seq, __ATOMIC_ACQUIRE);
}

static inline uint32_t kuku_rp_latest_preview_seq(const KukuRpSharedRegion *reg) {
    if (!reg) return 0u;
    return __atomic_load_n(&reg->header.latest_preview_seq, __ATOMIC_ACQUIRE);
}

static inline void kuku_rp_write_frame_slot(
    KukuRpFrameSlot *slot,
    uint32_t seq,
    const uint8_t *data,
    uint32_t len,
    uint32_t width,
    uint32_t height,
    uint32_t codec,
    uint32_t is_keyframe,
    uint32_t rotation_deg,
    uint64_t now_ms
) {
    uint32_t g0 = __atomic_load_n(&slot->meta.seqlock_gen, __ATOMIC_RELAXED);
    uint32_t odd_gen = ((g0 & 1u) != 0u) ? (g0 + 2u) : (g0 + 1u);
    if (odd_gen == 0u) odd_gen = 1u;
    __atomic_store_n(&slot->meta.seqlock_gen, odd_gen, __ATOMIC_RELEASE);
    __atomic_thread_fence(__ATOMIC_ACQ_REL);

    slot->meta.seq = seq;
    slot->meta.width = width;
    slot->meta.height = height;
    slot->meta.codec = codec;
    slot->meta.is_keyframe = is_keyframe;
    slot->meta.rotation_deg = rotation_deg;
    slot->meta.payload_len = len;
    slot->meta.captured_ms = now_ms;
    memcpy(slot->payload, data, (size_t)len);

    __atomic_thread_fence(__ATOMIC_RELEASE);
    __atomic_store_n(&slot->meta.seqlock_gen, odd_gen + 1u, __ATOMIC_RELEASE);
}

static inline uint32_t kuku_rp_publish_annexb(
    KukuRpSharedRegion *reg,
    const uint8_t *data,
    uint32_t len,
    uint32_t width,
    uint32_t height,
    uint32_t codec,
    uint32_t is_keyframe,
    uint32_t rotation_deg,
    uint64_t now_ms
) {
    if (!reg || !data || len == 0u || len > KUKU_RP_SLOT_PAYLOAD_CAP || width == 0u || height == 0u) {
        return 0u;
    }
    kuku_rp_region_init(reg);

    uint32_t seq = __atomic_add_fetch(&reg->header.latest_video_seq, 1u, __ATOMIC_ACQ_REL);
    if (seq == 0u) {
        seq = __atomic_add_fetch(&reg->header.latest_video_seq, 1u, __ATOMIC_ACQ_REL);
    }

    KukuRpFrameSlot *ring_slot = &reg->slots[seq % KUKU_RP_RING_SLOTS];
    kuku_rp_write_frame_slot(
        ring_slot,
        seq,
        data,
        len,
        width,
        height,
        codec,
        is_keyframe,
        rotation_deg,
        now_ms
    );

    if (is_keyframe != 0u && len <= KUKU_RP_CACHED_IDR_CAP) {
        kuku_rp_write_frame_slot(
            &reg->cached_idr,
            seq,
            data,
            len,
            width,
            height,
            codec,
            1u,
            rotation_deg,
            now_ms
        );
        uint32_t cur_req = __atomic_load_n(&reg->header.idr_request_seq, __ATOMIC_ACQUIRE);
        __atomic_store_n(&reg->header.idr_served_seq, cur_req, __ATOMIC_RELEASE);
    }

    __atomic_store_n(&reg->header.stream_width, width, __ATOMIC_RELEASE);
    __atomic_store_n(&reg->header.stream_height, height, __ATOMIC_RELEASE);
    __atomic_store_n(&reg->header.stream_codec, codec, __ATOMIC_RELEASE);
    __atomic_store_n(&reg->header.stream_rotation_deg, rotation_deg, __ATOMIC_RELEASE);
    __atomic_store_n(&reg->header.heartbeat_ms, now_ms, __ATOMIC_RELEASE);
    __atomic_store_n(&reg->header.capturing_state, KUKU_RP_STATE_ACTIVE, __ATOMIC_RELEASE);
    return seq;
}

static inline int kuku_rp_read_frame_slot(
    const KukuRpFrameSlot *slot,
    KukuRpSlotMeta *out_meta,
    uint8_t **out_bytes
) {
    if (!slot || !out_meta || !out_bytes) return 0;
    *out_bytes = NULL;

    for (int attempt = 0; attempt < 4; attempt++) {
        uint32_t g1 = __atomic_load_n(&slot->meta.seqlock_gen, __ATOMIC_ACQUIRE);
        if (g1 == 0u || (g1 & 1u) != 0u) {
            return 0;
        }
        KukuRpSlotMeta meta = slot->meta;
        if (meta.seq == 0u || meta.payload_len == 0u || meta.payload_len > KUKU_RP_SLOT_PAYLOAD_CAP ||
            meta.width == 0u || meta.height == 0u) {
            return 0;
        }
        uint8_t *buf = (uint8_t *)malloc((size_t)meta.payload_len);
        if (!buf) {
            return 0;
        }
        memcpy(buf, slot->payload, (size_t)meta.payload_len);
        __atomic_thread_fence(__ATOMIC_ACQUIRE);
        uint32_t g2 = __atomic_load_n(&slot->meta.seqlock_gen, __ATOMIC_ACQUIRE);
        if (g1 == g2) {
            *out_meta = meta;
            *out_bytes = buf;
            return 1;
        }
        free(buf);
    }
    return 0;
}

static inline int kuku_rp_read_cached_idr(
    const KukuRpSharedRegion *reg,
    KukuRpSlotMeta *out_meta,
    uint8_t **out_bytes
) {
    if (!reg) return 0;
    return kuku_rp_read_frame_slot(&reg->cached_idr, out_meta, out_bytes);
}

static inline int kuku_rp_read_next_annexb(
    KukuRpSharedRegion *reg,
    uint32_t after_seq,
    KukuRpSlotMeta *out_meta,
    uint8_t **out_bytes,
    int *out_triggered_idr
) {
    if (out_triggered_idr) *out_triggered_idr = 0;
    if (!reg || !out_meta || !out_bytes) return 0;
    *out_bytes = NULL;

    uint32_t latest = __atomic_load_n(&reg->header.latest_video_seq, __ATOMIC_ACQUIRE);
    if (after_seq == 0u) {
        /*
         * Newly connected / reconnected controller:
         * 1. Request a fresh forced IDR from the Broadcast Extension (< 50 ms) in case P-frames
         *    advanced while the screen went static.
         * 2. Immediately serve the cached `SPS/PPS(/VPS) + IDR` unit (< 1 ms) pinned at
         *    `max(cached.seq, latest)` so intermediate stale P-frames are never decoded against
         *    an older reference frame.
         */
        (void)kuku_rp_request_idr(reg);
        if (out_triggered_idr) *out_triggered_idr = 1;

        KukuRpSlotMeta idr_meta;
        uint8_t *idr_buf = NULL;
        if (kuku_rp_read_frame_slot(&reg->cached_idr, &idr_meta, &idr_buf)) {
            if (latest > idr_meta.seq) {
                idr_meta.seq = latest;
            }
            *out_meta = idr_meta;
            *out_bytes = idr_buf;
            return 1;
        }
        return 0;
    }

    if (latest == 0u || latest <= after_seq) {
        return 0;
    }

    uint32_t next_seq = after_seq + 1u;
    if (latest - after_seq >= KUKU_RP_RING_SLOTS) {
        /*
         * Consumer fell behind the ring window: request an IDR immediately and only serve a
         * keyframe (never feed a gap P-frame to the decoder).
         */
        (void)kuku_rp_request_idr(reg);
        if (out_triggered_idr) *out_triggered_idr = 1;

        KukuRpSlotMeta idr_meta;
        uint8_t *idr_buf = NULL;
        if (kuku_rp_read_frame_slot(&reg->cached_idr, &idr_meta, &idr_buf)) {
            if (idr_meta.seq > after_seq) {
                if (latest > idr_meta.seq) {
                    idr_meta.seq = latest;
                }
                *out_meta = idr_meta;
                *out_bytes = idr_buf;
                return 1;
            }
            free(idr_buf);
        }
        return 0;
    }

    const KukuRpFrameSlot *cand = &reg->slots[next_seq % KUKU_RP_RING_SLOTS];
    KukuRpSlotMeta meta;
    uint8_t *buf = NULL;
    if (kuku_rp_read_frame_slot(cand, &meta, &buf)) {
        if (meta.seq == next_seq) {
            *out_meta = meta;
            *out_bytes = buf;
            return 1;
        }
        free(buf);
    }
    return 0;
}

static inline int kuku_rp_publish_preview_nv12(
    KukuRpSharedRegion *reg,
    const uint8_t *y_src,
    size_t y_src_stride,
    const uint8_t *uv_src,
    size_t uv_src_stride,
    uint32_t src_w,
    uint32_t src_h,
    uint32_t full_range,
    uint64_t now_ms
) {
    if (!reg || !y_src || !uv_src || src_w < 2u || src_h < 2u) {
        return 0;
    }
    kuku_rp_region_init(reg);

    uint32_t dst_w = src_w;
    uint32_t dst_h = src_h;
    if (dst_w > dst_h) {
        if (dst_w > KUKU_RP_PREVIEW_MAX_H) {
            dst_h = (uint32_t)(((uint64_t)dst_h * KUKU_RP_PREVIEW_MAX_H) / dst_w);
            dst_w = KUKU_RP_PREVIEW_MAX_H;
        }
        if (dst_h > KUKU_RP_PREVIEW_MAX_W) {
            dst_w = (uint32_t)(((uint64_t)dst_w * KUKU_RP_PREVIEW_MAX_W) / dst_h);
            dst_h = KUKU_RP_PREVIEW_MAX_W;
        }
    } else {
        if (dst_h > KUKU_RP_PREVIEW_MAX_H) {
            dst_w = (uint32_t)(((uint64_t)dst_w * KUKU_RP_PREVIEW_MAX_H) / dst_h);
            dst_h = KUKU_RP_PREVIEW_MAX_H;
        }
        if (dst_w > KUKU_RP_PREVIEW_MAX_W) {
            dst_h = (uint32_t)(((uint64_t)dst_h * KUKU_RP_PREVIEW_MAX_W) / dst_w);
            dst_w = KUKU_RP_PREVIEW_MAX_W;
        }
    }
    dst_w &= ~1u;
    dst_h &= ~1u;
    if (dst_w < 16u || dst_h < 16u) return 0;

    uint32_t y_bytes = dst_w * dst_h;
    uint32_t uv_bytes = dst_w * (dst_h / 2u);
    uint32_t total_len = y_bytes + uv_bytes;
    if (total_len > KUKU_RP_PREVIEW_NV12_CAP) {
        return 0;
    }

    uint32_t seq = __atomic_add_fetch(&reg->header.latest_preview_seq, 1u, __ATOMIC_ACQ_REL);
    if (seq == 0u) {
        seq = __atomic_add_fetch(&reg->header.latest_preview_seq, 1u, __ATOMIC_ACQ_REL);
    }

    KukuRpPreviewSlot *slot = &reg->preview;
    uint32_t g0 = __atomic_load_n(&slot->meta.seqlock_gen, __ATOMIC_RELAXED);
    uint32_t odd_gen = ((g0 & 1u) != 0u) ? (g0 + 2u) : (g0 + 1u);
    if (odd_gen == 0u) odd_gen = 1u;
    __atomic_store_n(&slot->meta.seqlock_gen, odd_gen, __ATOMIC_RELEASE);
    __atomic_thread_fence(__ATOMIC_ACQ_REL);

    slot->meta.seq = seq;
    slot->meta.width = dst_w;
    slot->meta.height = dst_h;
    slot->meta.y_stride = dst_w;
    slot->meta.uv_stride = dst_w;
    slot->meta.full_range = full_range ? 1u : 0u;
    slot->meta.payload_len = total_len;
    slot->meta.captured_ms = now_ms;

    uint8_t *y_dst = slot->payload;
    uint8_t *uv_dst = slot->payload + y_bytes;

    for (uint32_t y = 0; y < dst_h; y++) {
        uint32_t sy = (uint32_t)(((uint64_t)y * src_h) / dst_h);
        const uint8_t *srow = y_src + (size_t)sy * y_src_stride;
        uint8_t *drow = y_dst + (size_t)y * dst_w;
        for (uint32_t x = 0; x < dst_w; x++) {
            uint32_t sx = (uint32_t)(((uint64_t)x * src_w) / dst_w);
            drow[x] = srow[sx];
        }
    }

    uint32_t uv_h = dst_h / 2u;
    uint32_t src_uv_h = src_h / 2u;
    for (uint32_t y = 0; y < uv_h; y++) {
        uint32_t sy = (uint32_t)(((uint64_t)y * src_uv_h) / uv_h);
        const uint8_t *srow = uv_src + (size_t)sy * uv_src_stride;
        uint8_t *drow = uv_dst + (size_t)y * dst_w;
        for (uint32_t x = 0; x < dst_w; x += 2u) {
            uint32_t sx = (uint32_t)((((uint64_t)x * src_w) / dst_w) & ~(uint64_t)1ULL);
            drow[x] = srow[sx];
            drow[x + 1u] = srow[sx + 1u];
        }
    }

    __atomic_thread_fence(__ATOMIC_RELEASE);
    __atomic_store_n(&slot->meta.seqlock_gen, odd_gen + 1u, __ATOMIC_RELEASE);
    return 1;
}

static inline int kuku_rp_read_preview_rgba(
    const KukuRpSharedRegion *reg,
    uint32_t after_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t **out_rgba,
    size_t *out_len
) {
    if (!reg || !out_w || !out_h || !out_seq || !out_rgba || !out_len) return 0;
    *out_rgba = NULL;
    *out_len = 0;

    const KukuRpPreviewSlot *slot = &reg->preview;
    for (int attempt = 0; attempt < 3; attempt++) {
        uint32_t g1 = __atomic_load_n(&slot->meta.seqlock_gen, __ATOMIC_ACQUIRE);
        if (g1 == 0u || (g1 & 1u) != 0u) {
            return 0;
        }
        KukuRpPreviewMeta meta = slot->meta;
        if (meta.seq == 0u || (after_seq != 0u && meta.seq <= after_seq)) {
            return 0;
        }
        if (meta.width < 2u || meta.height < 2u || (meta.width & 1u) != 0u || (meta.height & 1u) != 0u) {
            return 0;
        }
        uint32_t y_bytes = meta.width * meta.height;
        uint32_t uv_bytes = meta.width * (meta.height / 2u);
        if (meta.payload_len != y_bytes + uv_bytes || meta.payload_len > KUKU_RP_PREVIEW_NV12_CAP) {
            return 0;
        }
        uint8_t *nv12_tmp = (uint8_t *)malloc((size_t)meta.payload_len);
        if (!nv12_tmp) return 0;
        memcpy(nv12_tmp, slot->payload, (size_t)meta.payload_len);

        __atomic_thread_fence(__ATOMIC_ACQUIRE);
        uint32_t g2 = __atomic_load_n(&slot->meta.seqlock_gen, __ATOMIC_ACQUIRE);
        if (g1 != g2) {
            free(nv12_tmp);
            continue;
        }

        size_t rgba_len = (size_t)meta.width * (size_t)meta.height * 4u;
        uint8_t *rgba = (uint8_t *)malloc(rgba_len);
        if (!rgba) {
            free(nv12_tmp);
            return 0;
        }

        const uint8_t *y_plane = nv12_tmp;
        const uint8_t *uv_plane = nv12_tmp + y_bytes;
        int full = meta.full_range != 0u ? 1 : 0;
        for (uint32_t y = 0; y < meta.height; y++) {
            const uint8_t *y_row = y_plane + (size_t)y * meta.width;
            const uint8_t *uv_row = uv_plane + (size_t)(y >> 1) * meta.width;
            uint8_t *dst_row = rgba + (size_t)y * meta.width * 4u;
            for (uint32_t x = 0; x < meta.width; x++) {
                int32_t yy = (int32_t)y_row[x];
                uint32_t uv_idx = x & ~1u;
                int32_t cb = (int32_t)uv_row[uv_idx] - 128;
                int32_t cr = (int32_t)uv_row[uv_idx + 1u] - 128;
                int32_t c = full ? (yy * 256) : ((yy - 16) * 298);
                int32_t r = (c + 409 * cr + 128) >> 8;
                int32_t g = (c - 100 * cb - 208 * cr + 128) >> 8;
                int32_t b = (c + 516 * cb + 128) >> 8;
                dst_row[x * 4u + 0u] = kuku_rp_clamp_u8(r);
                dst_row[x * 4u + 1u] = kuku_rp_clamp_u8(g);
                dst_row[x * 4u + 2u] = kuku_rp_clamp_u8(b);
                dst_row[x * 4u + 3u] = 255u;
            }
        }
        free(nv12_tmp);

        *out_w = meta.width;
        *out_h = meta.height;
        *out_seq = meta.seq;
        *out_rgba = rgba;
        *out_len = rgba_len;
        return 1;
    }
    return 0;
}

static inline uint32_t kuku_rp_publish_annexb_raw(
    void *raw,
    const uint8_t *data,
    uint32_t len,
    uint32_t width,
    uint32_t height,
    uint32_t codec,
    uint32_t is_keyframe,
    uint32_t rotation_deg,
    uint64_t now_ms
) {
    return kuku_rp_publish_annexb(
        (KukuRpSharedRegion *)raw,
        data,
        len,
        width,
        height,
        codec,
        is_keyframe,
        rotation_deg,
        now_ms
    );
}

static inline int kuku_rp_publish_preview_nv12_raw(
    void *raw,
    const uint8_t *y_src,
    size_t y_src_stride,
    const uint8_t *uv_src,
    size_t uv_src_stride,
    uint32_t src_w,
    uint32_t src_h,
    uint32_t full_range,
    uint64_t now_ms
) {
    return kuku_rp_publish_preview_nv12(
        (KukuRpSharedRegion *)raw,
        y_src,
        y_src_stride,
        uv_src,
        uv_src_stride,
        src_w,
        src_h,
        full_range,
        now_ms
    );
}

#ifdef __cplusplus
}
#endif

#endif /* KUKU_IOS_RING_H */
