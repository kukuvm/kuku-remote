/**
 * Hardware-accelerated H.264 Annex-B WebCodecs decoder for KuKu Remote (`VideoFrameCodec::H264AnnexB`).
 *
 * Receives zero-copy `[magic("H264"), w, h, seq, flags, annex_b...]` packets from localhost
 * `frame_ws` and decodes straight into GPU `VideoFrame`s for `CrispFrameRenderer.renderVideoFrame`.
 * Automatically falls back to RGB565/RGBA streaming if WebCodecs is unavailable or errors twice.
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
      "avc1.42c028",
      "avc1.42c01f",
      "avc1.42E028",
      "avc1.420028",
      "avc1.42001f",
      "avc1.4d4028",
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

export class HardwareH264StreamDecoder {
  private codec: string;
  private hardwareAcceleration: HardwareAcceleration;
  private decoder: VideoDecoder | null = null;
  private configuredW = 0;
  private configuredH = 0;
  private waitingForKey = true;
  private lastFedSeq = 0;
  private lastKeyframeReqAt = 0;
  private errorCount = 0;
  private disposed = false;
  private metaByTs = new Map<number, { w: number; h: number; seq: number }>();
  private onFrame: (frame: VideoFrame, w: number, h: number, seq: number) => void;
  private onNeedKeyframe: () => void;
  private onFatalFallback: () => void;

  constructor(
    codec: string,
    onFrame: (frame: VideoFrame, w: number, h: number, seq: number) => void,
    onNeedKeyframe: () => void,
    onFatalFallback: () => void,
    hardwareAcceleration: HardwareAcceleration = "prefer-hardware"
  ) {
    this.codec = codec;
    this.hardwareAcceleration = hardwareAcceleration;
    this.onFrame = onFrame;
    this.onNeedKeyframe = onNeedKeyframe;
    this.onFatalFallback = onFatalFallback;
  }

  private requestKeyframeThrottled() {
    const now = performance.now();
    if (now - this.lastKeyframeReqAt >= 500) {
      this.lastKeyframeReqAt = now;
      this.onNeedKeyframe();
    }
  }

  private ensureDecoder(w: number, h: number): boolean {
    if (this.disposed) return false;
    if (
      this.decoder &&
      this.decoder.state === "configured" &&
      this.configuredW === w &&
      this.configuredH === h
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
          if (this.metaByTs.size > 64) {
            this.metaByTs.clear();
          }
          const fw = meta?.w || vf.displayWidth || vf.codedWidth;
          const fh = meta?.h || vf.displayHeight || vf.codedHeight;
          const fseq = meta?.seq || Math.max(1, Math.round(vf.timestamp / 16667));
          this.errorCount = 0;
          this.onFrame(vf, fw, fh, fseq);
        },
        error: () => {
          if (this.disposed) return;
          this.errorCount++;
          this.closeDecoder();
          this.waitingForKey = true;
          if (this.hardwareAcceleration === "prefer-hardware" && this.errorCount === 1) {
            this.hardwareAcceleration = "no-preference";
            this.requestKeyframeThrottled();
          } else if (this.errorCount >= 3) {
            this.onFatalFallback();
          } else {
            this.requestKeyframeThrottled();
          }
        },
      });
      dec.configure({
        codec: this.codec,
        codedWidth: w,
        codedHeight: h,
        hardwareAcceleration: this.hardwareAcceleration,
        optimizeForLatency: true,
      });
      this.decoder = dec;
      this.configuredW = w;
      this.configuredH = h;
      return true;
    } catch {
      this.errorCount++;
      if (this.hardwareAcceleration === "prefer-hardware" && this.errorCount === 1) {
        this.hardwareAcceleration = "no-preference";
        this.requestKeyframeThrottled();
      } else if (this.errorCount >= 3) {
        this.onFatalFallback();
      }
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
    const isKey = (flags & 1) !== 0;
    if (w <= 0 || h <= 0) return false;
    if (seq === this.lastFedSeq && !isKey) return true;

    if (this.waitingForKey) {
      if (!isKey) {
        this.requestKeyframeThrottled();
        return true;
      }
      this.waitingForKey = false;
    }

    if (!this.ensureDecoder(w, h) || !this.decoder) return true;

    // If WebView stalled behind an old GOP and a fresh IDR arrives, flush queued stale frames immediately.
    if (isKey && this.decoder.decodeQueueSize > 6) {
      this.closeDecoder();
      if (!this.ensureDecoder(w, h) || !this.decoder) return true;
    }

    // Allow bursty 4G TCP delivery without panicking; only reset on sustained deep decoder stall.
    if (this.decoder.decodeQueueSize > 16 && !isKey) {
      this.waitingForKey = true;
      this.requestKeyframeThrottled();
      return true;
    }

    this.lastFedSeq = seq;
    const ts = seq * 16667;
    this.metaByTs.set(ts, { w, h, seq });
    try {
      const chunk = new EncodedVideoChunk({
        type: isKey ? "key" : "delta",
        timestamp: ts,
        data: new Uint8Array(buf, 20),
      });
      this.decoder.decode(chunk);
    } catch {
      this.errorCount++;
      this.closeDecoder();
      this.waitingForKey = true;
      if (this.hardwareAcceleration === "prefer-hardware" && this.errorCount === 1) {
        this.hardwareAcceleration = "no-preference";
        this.requestKeyframeThrottled();
      } else if (this.errorCount >= 3) {
        this.onFatalFallback();
      } else {
        this.requestKeyframeThrottled();
      }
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
    this.metaByTs.clear();
  }

  public dispose() {
    this.disposed = true;
    this.closeDecoder();
  }
}
