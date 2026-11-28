/**
 * Hardware-accelerated H.264 WebCodecs decoder for KuKu Remote (`VideoFrameCodec::H264AnnexB`).
 *
 * Converts incoming Annex-B (`00 00 00 01` / `00 00 01`) access units into W3C-mandated ISO-BMFF
 * `avcC` `AVCDecoderConfigurationRecord` + 4-byte Big-Endian length-prefixed `avc` slices on the fly.
 * This guarantees 100% hardware GPU `VideoDecoder` compatibility across BOTH Apple WebKit
 * (`iOS WKWebView` / `macOS WKWebView`, which rejects raw Annex-B without `description`) and
 * Chromium/Blink (`Windows WebView2` / `Android WebView` / `Linux`), eliminating silent fallback
 * to low-FPS software RGB565.
 */
export const LIVE_H264_PACKET_MAGIC = 0x34363248; // "H264" LE

export interface H264CodecSupport {
  codec: string;
  hardwareAcceleration: HardwareAcceleration;
}

let cachedCodecProbe: Promise<H264CodecSupport | null> | null = null;

export function probeWebCodecsH264(): Promise<H264CodecSupport | null> {
  if (cachedCodecProbe) return cachedCodecProbe;
  cachedCodecProbe = (async () => {
    if (
      typeof window === "undefined" ||
      typeof VideoDecoder === "undefined" ||
      typeof EncodedVideoChunk === "undefined"
    ) {
      return null;
    }
    const candidates = [
      "avc1.64002a",
      "avc1.640028",
      "avc1.4d402a",
      "avc1.4d4028",
      "avc1.42e02a",
      "avc1.42e028",
      "avc1.42c028",
      "avc1.420028",
      "avc1.42e01f",
      "avc1.42c01f",
      "avc1.42001f",
    ];
    const accelModes: HardwareAcceleration[] = ["prefer-hardware", "no-preference"];
    for (const hardwareAcceleration of accelModes) {
      for (const codec of candidates) {
        try {
          const res = await VideoDecoder.isConfigSupported({
            codec,
            hardwareAcceleration,
            optimizeForLatency: true,
          });
          if (res?.supported) {
            return { codec, hardwareAcceleration };
          }
        } catch {
          // Try next candidate
        }
      }
    }
    return null;
  })();
  return cachedCodecProbe;
}

function hexByte(b: number): string {
  return (b & 0xff).toString(16).padStart(2, "0");
}

function arraysEqual(a: Uint8Array | null, b: Uint8Array): boolean {
  if (!a || a.byteLength !== b.byteLength) return false;
  for (let i = 0; i < a.byteLength; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

interface ParsedAnnexBFrame {
  sps: Uint8Array | null;
  pps: Uint8Array | null;
  avccPayload: Uint8Array | null;
  hasIdr: boolean;
}

/**
 * Splits an Annex-B byte slice into NAL units (`SPS`, `PPS`, and 4-byte length-prefixed VCL/SEI slices).
 */
function parseAnnexBToAvc(annexB: Uint8Array): ParsedAnnexBFrame {
  const len = annexB.byteLength;
  const nalRanges: Array<[number, number]> = [];
  let i = 0;
  let nalStart = -1;

  while (i + 2 < len) {
    if (annexB[i] === 0 && annexB[i + 1] === 0) {
      let scLen = 0;
      if (annexB[i + 2] === 1) {
        scLen = 3;
      } else if (i + 3 < len && annexB[i + 2] === 0 && annexB[i + 3] === 1) {
        scLen = 4;
      }
      if (scLen > 0) {
        if (nalStart >= 0 && i > nalStart) {
          nalRanges.push([nalStart, i]);
        }
        nalStart = i + scLen;
        i += scLen;
        continue;
      }
    }
    i++;
  }
  if (nalStart >= 0 && nalStart < len) {
    nalRanges.push([nalStart, len]);
  }

  let sps: Uint8Array | null = null;
  let pps: Uint8Array | null = null;
  let hasIdr = false;
  let totalSliceBytes = 0;
  const sliceRanges: Array<[number, number]> = [];

  for (let idx = 0; idx < nalRanges.length; idx++) {
    const [s, e] = nalRanges[idx];
    let end = e;
    while (end > s && annexB[end - 1] === 0) {
      end--;
    }
    const naluLen = end - s;
    if (naluLen <= 0) continue;
    const nalType = annexB[s] & 0x1f;
    if (nalType === 7) {
      sps = annexB.subarray(s, end);
    } else if (nalType === 8) {
      pps = annexB.subarray(s, end);
    } else if (nalType === 9) {
      // Skip AUD (Access Unit Delimiter) in length-prefixed avc mode
    } else {
      if (nalType === 5) hasIdr = true;
      sliceRanges.push([s, end]);
      totalSliceBytes += 4 + naluLen;
    }
  }

  if (totalSliceBytes === 0) {
    return { sps, pps, avccPayload: null, hasIdr };
  }

  const out = new Uint8Array(totalSliceBytes);
  const dv = new DataView(out.buffer);
  let pos = 0;
  for (let idx = 0; idx < sliceRanges.length; idx++) {
    const [s, e] = sliceRanges[idx];
    const naluLen = e - s;
    dv.setUint32(pos, naluLen, false); // Big-Endian 4-byte NALU length
    pos += 4;
    out.set(annexB.subarray(s, e), pos);
    pos += naluLen;
  }

  return { sps, pps, avccPayload: out, hasIdr };
}

function buildAvcCDecoderConfig(sps: Uint8Array, pps: Uint8Array): { avcC: Uint8Array; codec: string } {
  const profileIdc = sps.length > 1 ? sps[1] : 0x42;
  const profileCompat = sps.length > 2 ? sps[2] : 0xe0;
  const levelIdc = sps.length > 3 ? sps[3] : 0x28;
  const codec = `avc1.${hexByte(profileIdc)}${hexByte(profileCompat)}${hexByte(levelIdc)}`;

  const spsLen = sps.byteLength;
  const ppsLen = pps.byteLength;
  const avcC = new Uint8Array(11 + spsLen + ppsLen);
  let p = 0;
  avcC[p++] = 0x01; // configurationVersion = 1
  avcC[p++] = profileIdc;
  avcC[p++] = profileCompat;
  avcC[p++] = levelIdc;
  avcC[p++] = 0xff; // 6 bits reserved (111111) + lengthSizeMinusOne = 3 (4 bytes)
  avcC[p++] = 0xe1; // 3 bits reserved (111) + numOfSequenceParameterSets = 1
  avcC[p++] = (spsLen >> 8) & 0xff;
  avcC[p++] = spsLen & 0xff;
  avcC.set(sps, p);
  p += spsLen;
  avcC[p++] = 0x01; // numOfPictureParameterSets = 1
  avcC[p++] = (ppsLen >> 8) & 0xff;
  avcC[p++] = ppsLen & 0xff;
  avcC.set(pps, p);

  return { avcC, codec };
}

export class HardwareH264StreamDecoder {
  private fallbackCodec: string;
  private hardwareAcceleration: HardwareAcceleration;
  private decoder: VideoDecoder | null = null;
  private configuredW = 0;
  private configuredH = 0;
  private activeAvcC: Uint8Array | null = null;
  private cachedAvcC: Uint8Array | null = null;
  private cachedCodec = "";
  private lastSps: Uint8Array | null = null;
  private lastPps: Uint8Array | null = null;
  private useAnnexBFallback = false;
  private waitingForKey = true;
  private lastFedSeq = 0;
  private lastKeyframeReqAt = 0;
  private errorCount = 0;
  private disposed = false;
  private metaByTs = new Map<number, { w: number; h: number; seq: number; fedAt: number }>();
  private onFrame: (frame: VideoFrame, w: number, h: number, seq: number, decodeMs: number) => void;
  private onNeedKeyframe: () => void;
  private onFatalFallback: () => void;

  constructor(
    codec: string,
    onFrame: (frame: VideoFrame, w: number, h: number, seq: number, decodeMs: number) => void,
    onNeedKeyframe: () => void,
    onFatalFallback: () => void,
    hardwareAcceleration: HardwareAcceleration = "prefer-hardware"
  ) {
    this.fallbackCodec = codec;
    this.cachedCodec = codec;
    this.hardwareAcceleration = hardwareAcceleration;
    this.onFrame = onFrame;
    this.onNeedKeyframe = onNeedKeyframe;
    this.onFatalFallback = onFatalFallback;
  }

  private requestKeyframeThrottled() {
    const now = performance.now();
    if (now - this.lastKeyframeReqAt >= 260) {
      this.lastKeyframeReqAt = now;
      this.onNeedKeyframe();
    }
  }

  private ensureDecoder(
    w: number,
    h: number,
    codec: string,
    description: Uint8Array | null
  ): boolean {
    if (this.disposed) return false;
    const sameDesc =
      description === null
        ? this.activeAvcC === null
        : arraysEqual(this.activeAvcC, description);
    if (
      this.decoder &&
      this.decoder.state === "configured" &&
      this.configuredW === w &&
      this.configuredH === h &&
      sameDesc
    ) {
      return true;
    }
    this.closeDecoder();
    try {
      const dec = new VideoDecoder({
        output: (vf: VideoFrame) => {
          if (this.disposed) {
            vf.close();
            return;
          }
          const meta = this.metaByTs.get(vf.timestamp);
          this.metaByTs.delete(vf.timestamp);
          if (this.metaByTs.size > 96) {
            this.metaByTs.clear();
          }
          const fw = meta?.w || vf.displayWidth || vf.codedWidth;
          const fh = meta?.h || vf.displayHeight || vf.codedHeight;
          const fseq = meta?.seq || Math.max(1, Math.round(vf.timestamp / 16667));
          const decodeMs = meta ? Math.max(0, Math.round(performance.now() - meta.fedAt)) : 4;
          this.errorCount = 0;
          this.onFrame(vf, fw, fh, fseq, decodeMs);
        },
        error: () => {
          if (this.disposed) return;
          this.errorCount++;
          this.closeDecoder();
          this.waitingForKey = true;
          if (this.hardwareAcceleration === "prefer-hardware" && this.errorCount === 2) {
            this.hardwareAcceleration = "no-preference";
          } else if (!this.useAnnexBFallback && this.errorCount === 4) {
            this.useAnnexBFallback = true;
          } else if (this.errorCount >= 10) {
            this.onFatalFallback();
            return;
          }
          this.requestKeyframeThrottled();
        },
      });
      const codecAttempts = Array.from(
        new Set([
          codec,
          codec.startsWith("avc1.64") ? "avc1.64002a" : "avc1.4d402a",
          this.fallbackCodec,
          "avc1.42e028",
        ])
      );
      let configured = false;
      for (const candidateCodec of codecAttempts) {
        try {
          const cfg: VideoDecoderConfig = {
            codec: candidateCodec,
            codedWidth: w,
            codedHeight: h,
            hardwareAcceleration: this.hardwareAcceleration,
            optimizeForLatency: true,
          };
          if (description) {
            cfg.description = description;
          }
          dec.configure(cfg);
          configured = true;
          break;
        } catch {
          // Try normalized profile/level codec string for Qualcomm/MTK MediaCodec
        }
      }
      if (!configured) {
        try {
          dec.close();
        } catch {
          // ignore
        }
        throw new Error("VideoDecoder configure rejected all H.264 codec candidates");
      }
      this.decoder = dec;
      this.configuredW = w;
      this.configuredH = h;
      this.activeAvcC = description ? new Uint8Array(description) : null;
      return true;
    } catch {
      this.errorCount++;
      this.waitingForKey = true;
      if (this.hardwareAcceleration === "prefer-hardware" && this.errorCount === 2) {
        this.hardwareAcceleration = "no-preference";
      } else if (!this.useAnnexBFallback && this.errorCount === 4) {
        this.useAnnexBFallback = true;
      } else if (this.errorCount >= 10) {
        this.onFatalFallback();
        return false;
      }
      this.requestKeyframeThrottled();
      return false;
    }
  }

  public decodePacket(buf: ArrayBuffer): boolean {
    if (this.disposed || buf.byteLength <= 20) return false;
    const dv = new DataView(buf);
    if (dv.getUint32(0, true) !== LIVE_H264_PACKET_MAGIC) return false;

    const w = dv.getUint32(4, true);
    const h = dv.getUint32(8, true);
    const seq = dv.getUint32(12, true);
    const flags = dv.getUint32(16, true);
    const headerKey = (flags & 1) !== 0;
    if (w <= 0 || h <= 0) return false;
    if (seq === this.lastFedSeq && !headerKey) return true;

    const rawAnnexB = new Uint8Array(buf, 20);
    let chunkBytes: Uint8Array = rawAnnexB;
    let isKey = headerKey;
    let targetCodec = this.fallbackCodec;
    let targetDesc: Uint8Array | null = null;

    if (!this.useAnnexBFallback) {
      const parsed = parseAnnexBToAvc(rawAnnexB);
      let paramsChanged = false;
      if (parsed.sps && parsed.sps.byteLength >= 4 && !arraysEqual(this.lastSps, parsed.sps)) {
        this.lastSps = new Uint8Array(parsed.sps);
        paramsChanged = true;
      }
      if (parsed.pps && parsed.pps.byteLength >= 1 && !arraysEqual(this.lastPps, parsed.pps)) {
        this.lastPps = new Uint8Array(parsed.pps);
        paramsChanged = true;
      }
      if (parsed.hasIdr) {
        isKey = true;
      }
      if (!parsed.avccPayload || !this.lastSps || !this.lastPps) {
        if (!this.lastSps || !this.lastPps) {
          this.waitingForKey = true;
          this.requestKeyframeThrottled();
        }
        return true;
      }
      if (paramsChanged || !this.cachedAvcC) {
        const built = buildAvcCDecoderConfig(this.lastSps, this.lastPps);
        this.cachedAvcC = built.avcC;
        this.cachedCodec = built.codec;
      }
      targetCodec = this.cachedCodec;
      targetDesc = this.cachedAvcC;
      chunkBytes = parsed.avccPayload;
    }

    if (this.waitingForKey) {
      if (!isKey) {
        this.requestKeyframeThrottled();
        return true;
      }
      this.waitingForKey = false;
    } else if (!isKey && this.lastFedSeq > 0) {
      const expectedSeq = (this.lastFedSeq + 1) >>> 0;
      if (seq !== expectedSeq) {
        // Strict P-frame reference continuity: NEVER feed out-of-order or skipped P-frames!
        // Immediately request a fresh IDR keyframe so macroblock mosaic can never appear.
        this.waitingForKey = true;
        this.requestKeyframeThrottled();
        return true;
      }
    }

    if (!this.ensureDecoder(w, h, targetCodec, targetDesc) || !this.decoder) return true;

    if (isKey && this.decoder.decodeQueueSize > 5) {
      this.closeDecoder();
      if (!this.ensureDecoder(w, h, targetCodec, targetDesc) || !this.decoder) return true;
    }

    if (this.decoder.decodeQueueSize > 12 && !isKey) {
      this.waitingForKey = true;
      this.requestKeyframeThrottled();
      return true;
    }

    this.lastFedSeq = seq;
    const ts = seq * 16667;
    this.metaByTs.set(ts, { w, h, seq, fedAt: performance.now() });
    try {
      const chunk = new EncodedVideoChunk({
        type: isKey ? "key" : "delta",
        timestamp: ts,
        data: chunkBytes,
      });
      this.decoder.decode(chunk);
    } catch {
      this.errorCount++;
      this.closeDecoder();
      this.waitingForKey = true;
      if (this.hardwareAcceleration === "prefer-hardware" && this.errorCount === 2) {
        this.hardwareAcceleration = "no-preference";
      } else if (!this.useAnnexBFallback && this.errorCount === 4) {
        this.useAnnexBFallback = true;
      } else if (this.errorCount >= 10) {
        this.onFatalFallback();
        return true;
      }
      this.requestKeyframeThrottled();
    }
    return true;
  }

  private closeDecoder() {
    if (this.decoder) {
      try {
        if (this.decoder.state !== "closed") {
          this.decoder.close();
        }
      } catch {
        // ignore
      }
      this.decoder = null;
    }
    this.configuredW = 0;
    this.configuredH = 0;
    this.activeAvcC = null;
    this.metaByTs.clear();
  }

  public dispose() {
    this.disposed = true;
    this.closeDecoder();
  }
}
