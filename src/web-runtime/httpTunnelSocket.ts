/**
 * Pure-HTTPS Wire Transport (`KRP-HTTP v1`) for `https://web-remote.kukuvm.com`.
 *
 * Provides a `WebSocket`-compatible binary socket abstraction backed solely by standard `fetch()`:
 *   1. Primary Downlink: HTTP/2 streaming `ReadableStream` (`GET /v1/relay-http/{sid}/down`),
 *      with a `1800ms` initial-flush probe and lossless `75s` stream rotation via `?ack=<seq>`.
 *   2. Automatic Anti-Buffering Fallback: Discrete burst long-polling (`GET /v1/relay-http/{sid}/poll`)
 *      when an inspecting corporate antivirus / DLP proxy buffers infinite HTTP responses.
 *   3. Uplink: Sequence-ordered micro-batched `POST /v1/relay-http/{sid}/up?seq=<n>&ack=<seq>`
 *      sent as bare binary CORS Simple Requests (`0` `OPTIONS` preflights).
 */

export type HttpWireMode = "auto_http" | "http_stream" | "http_poll";

export interface KrpWireSocket {
  readonly readyState: number;
  readonly bufferedAmount: number;
  readonly transportLabel: "wss" | "https-h2-stream" | "https-long-poll";
  binaryType: BinaryType;
  onopen: ((ev: Event) => void) | null;
  onmessage: ((ev: MessageEvent) => void) | null;
  onerror: ((ev: Event) => void) | null;
  onclose: ((ev: CloseEvent) => void) | null;
  send(data: Uint8Array | ArrayBuffer): void;
  close(): void;
}

export const WIRE_CONNECTING = 0;
export const WIRE_OPEN = 1;
export const WIRE_CLOSING = 2;
export const WIRE_CLOSED = 3;

const FRAME_HEADER_LEN = 13;
const KIND_KEEPALIVE = 0x00;
const KIND_BINARY = 0x01;
const KIND_TEXT = 0x02;
const KIND_EOF = 0xff;

const MAX_BATCH_BYTES = 512 * 1024;
const MAX_CONCURRENT_UPLOADS = 6;
const STREAM_INITIAL_FLUSH_PROBE_MS = 1800;

const textDecoder = new TextDecoder();

export interface ParsedHttpTunnelEndpoint {
  baseHttpUrl: string;
  role: string;
  token: string;
}

/**
 * Converts `wss://host/v1/relay/{sid}?role=controller&token=...` (including `__media` lanes)
 * into `https://host/v1/relay-http/{sid}` + `{ role, token }`.
 */
export function parseHttpTunnelEndpoint(wsOrHttpUrl: string): ParsedHttpTunnelEndpoint | null {
  try {
    const u = new URL(wsOrHttpUrl);
    if (u.protocol === "wss:") {
      u.protocol = "https:";
    } else if (u.protocol === "ws:") {
      u.protocol = "http:";
    } else if (u.protocol !== "https:" && u.protocol !== "http:") {
      return null;
    }
    const relayMarker = "/v1/relay/";
    const httpMarker = "/v1/relay-http/";
    let cleanPath = u.pathname;
    if (cleanPath.includes(relayMarker)) {
      cleanPath = cleanPath.replace(relayMarker, httpMarker);
    } else if (!cleanPath.includes(httpMarker)) {
      return null;
    }
    const role = u.searchParams.get("role") || "controller";
    const token = u.searchParams.get("token") || "";
    if (!token) return null;
    const baseOriginAndPath = `${u.origin}${cleanPath.replace(/\/+$/, "")}`;
    return {
      baseHttpUrl: baseOriginAndPath,
      role,
      token,
    };
  } catch {
    return null;
  }
}

function wrapUplinkFrame(raw: Uint8Array): Uint8Array {
  const out = new Uint8Array(FRAME_HEADER_LEN + raw.byteLength);
  const dv = new DataView(out.buffer);
  out[0] = KIND_BINARY;
  // bytes 1..9 seq = 0 on uplink (batch seq orders requests)
  dv.setUint32(9, raw.byteLength >>> 0, true);
  out.set(raw, FRAME_HEADER_LEN);
  return out;
}

function readU64Le(dv: DataView, byteOffset: number): number {
  const lo = dv.getUint32(byteOffset, true);
  const hi = dv.getUint32(byteOffset + 4, true);
  return hi * 4_294_967_296 + lo;
}

export class HttpTunnelWireSocket implements KrpWireSocket {
  public binaryType: BinaryType = "arraybuffer";
  public onopen: ((ev: Event) => void) | null = null;
  public onmessage: ((ev: MessageEvent) => void) | null = null;
  public onerror: ((ev: Event) => void) | null = null;
  public onclose: ((ev: CloseEvent) => void) | null = null;

  private readonly ep: ParsedHttpTunnelEndpoint;
  private state: number = WIRE_CONNECTING;
  private usePollMode: boolean;
  private readonly allowPollFallback: boolean;
  private activeLabel: "https-h2-stream" | "https-long-poll";

  private lastRxSeq = 0;
  private lastSentAckSeq = 0;
  private nextUpBatchSeq = 1;
  private txQueue: Uint8Array[] = [];
  private txBufferedBytes = 0;
  private inFlightUploads = 0;
  private flushScheduled = false;
  private flushTimer: ReturnType<typeof setTimeout> | null = null;
  private ackTimer: ReturnType<typeof setInterval> | null = null;

  private downAbort: AbortController | null = null;
  private pollAborts = new Set<AbortController>();
  private rxReorderMap = new Map<number, { kind: number; data: ArrayBuffer | string }>();
  private rxGapStartedAtMs = 0;
  private forcePollRewind = false;
  private peerClosed = false;

  public constructor(rawUrl: string, mode: HttpWireMode = "auto_http") {
    const parsed = parseHttpTunnelEndpoint(rawUrl);
    if (!parsed) {
      throw new Error("HTTPS tunnel requires a valid /v1/relay/ session URL");
    }
    this.ep = parsed;
    this.usePollMode = mode === "http_poll";
    this.allowPollFallback = mode !== "http_stream";
    this.activeLabel = this.usePollMode ? "https-long-poll" : "https-h2-stream";

    queueMicrotask(() => {
      if (this.state !== WIRE_CONNECTING) return;
      if (this.usePollMode) {
        void this.runPollLoop();
      } else {
        void this.runStreamLoop();
      }
    });
  }

  public get readyState(): number {
    return this.state;
  }

  public get bufferedAmount(): number {
    return this.txBufferedBytes;
  }

  public get transportLabel(): "https-h2-stream" | "https-long-poll" {
    return this.activeLabel;
  }

  public send(data: Uint8Array | ArrayBuffer): void {
    if (this.state >= WIRE_CLOSING) return;
    const raw = data instanceof Uint8Array ? data : new Uint8Array(data);
    const wrapped = wrapUplinkFrame(raw);
    this.txQueue.push(wrapped);
    this.txBufferedBytes += wrapped.byteLength;
    if (this.state === WIRE_OPEN) {
      this.scheduleUplinkFlush();
    }
  }

  public close(): void {
    if (this.state >= WIRE_CLOSING) return;
    this.state = WIRE_CLOSED;
    this.cleanupTimersAndAborts();
    this.txQueue.length = 0;
    this.txBufferedBytes = 0;
    this.rxReorderMap.clear();

    if (!this.peerClosed) {
      const closeUrl = `${this.ep.baseHttpUrl}/close?role=${encodeURIComponent(
        this.ep.role
      )}&token=${encodeURIComponent(this.ep.token)}`;
      void fetch(closeUrl, {
        method: "POST",
        keepalive: true,
        credentials: "omit",
      }).catch(() => {});
    }
  }

  private cleanupTimersAndAborts(): void {
    if (this.flushTimer !== null) {
      clearTimeout(this.flushTimer);
      this.flushTimer = null;
    }
    if (this.ackTimer !== null) {
      clearInterval(this.ackTimer);
      this.ackTimer = null;
    }
    if (this.downAbort) {
      try {
        this.downAbort.abort();
      } catch {
        // ignore
      }
      this.downAbort = null;
    }
    for (const ac of this.pollAborts) {
      try {
        ac.abort();
      } catch {
        // ignore
      }
    }
    this.pollAborts.clear();
  }

  private markOpenIfConnecting(): void {
    if (this.state !== WIRE_CONNECTING) return;
    this.state = WIRE_OPEN;
    if (this.ackTimer === null) {
      // Periodic 0-byte ack heartbeat keeps downlink-only `__media` sub-lanes trimmed & active
      this.ackTimer = setInterval(() => {
        if (
          this.state !== WIRE_OPEN ||
          this.lastRxSeq <= this.lastSentAckSeq ||
          this.inFlightUploads > 0 ||
          this.txQueue.length > 0
        ) {
          return;
        }
        const ackTarget = this.lastRxSeq;
        this.lastSentAckSeq = ackTarget;
        const url = `${this.ep.baseHttpUrl}/up?${this.buildQuery({
          seq: 0,
          ack: ackTarget,
        })}`;
        void fetch(url, {
          method: "POST",
          cache: "no-store",
          credentials: "omit",
        }).catch(() => {});
      }, 4_000);
    }
    try {
      this.onopen?.(new Event("open"));
    } catch {
      // ignore handler errors
    }
    if (this.txQueue.length > 0) {
      this.scheduleUplinkFlush();
    }
  }

  private failOrCloseFromNetwork(isError: boolean): void {
    if (this.state >= WIRE_CLOSING) return;
    this.state = WIRE_CLOSED;
    this.cleanupTimersAndAborts();
    this.txQueue.length = 0;
    this.txBufferedBytes = 0;
    this.rxReorderMap.clear();
    if (isError) {
      try {
        this.onerror?.(new Event("error"));
      } catch {
        // ignore
      }
    }
    try {
      this.onclose?.(new CloseEvent("close"));
    } catch {
      // ignore
    }
  }

  private buildQuery(extra: Record<string, string | number>): string {
    const parts = [
      `role=${encodeURIComponent(this.ep.role)}`,
      `token=${encodeURIComponent(this.ep.token)}`,
    ];
    for (const [k, v] of Object.entries(extra)) {
      parts.push(`${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`);
    }
    return parts.join("&");
  }

  private consumeDownlinkBuffer(
    accum: Uint8Array,
    accumLen: number
  ): { remaining: Uint8Array; remainingLen: number; sawFrame: boolean } {
    let pos = 0;
    let sawFrame = false;
    const dv = new DataView(accum.buffer, accum.byteOffset, accumLen);

    while (accumLen - pos >= FRAME_HEADER_LEN) {
      const kind = accum[pos];
      const seq = readU64Le(dv, pos + 1);
      const payloadLen = dv.getUint32(pos + 9, true);
      if (payloadLen > 16 * 1024 * 1024) {
        this.peerClosed = true;
        this.failOrCloseFromNetwork(true);
        return { remaining: accum, remainingLen: 0, sawFrame };
      }
      if (accumLen - pos < FRAME_HEADER_LEN + payloadLen) {
        break;
      }
      sawFrame = true;
      const bodyStart = pos + FRAME_HEADER_LEN;
      const bodyEnd = bodyStart + payloadLen;
      pos = bodyEnd;

      if (kind === KIND_KEEPALIVE) {
        this.markOpenIfConnecting();
        continue;
      }
      if (kind === KIND_EOF) {
        this.peerClosed = true;
        this.failOrCloseFromNetwork(false);
        return { remaining: accum, remainingLen: 0, sawFrame: true };
      }

      this.markOpenIfConnecting();
      let framePayload: ArrayBuffer | string | null = null;
      if (kind === KIND_BINARY) {
        framePayload = accum.buffer.slice(
          accum.byteOffset + bodyStart,
          accum.byteOffset + bodyEnd
        ) as ArrayBuffer;
      } else if (kind === KIND_TEXT) {
        framePayload = textDecoder.decode(accum.subarray(bodyStart, bodyEnd));
      }
      if (framePayload === null) {
        continue;
      }

      if (seq > 0) {
        if (seq <= this.lastRxSeq) {
          // Deduplicate replayed frame after stream rotation or poll rewind
          continue;
        }
        if (seq === this.lastRxSeq + 1) {
          this.lastRxSeq = seq;
          this.deliverFramePayload(framePayload);
          while (this.state < WIRE_CLOSING) {
            const nextQueued = this.rxReorderMap.get(this.lastRxSeq + 1);
            if (!nextQueued) break;
            this.rxReorderMap.delete(this.lastRxSeq + 1);
            this.lastRxSeq += 1;
            this.deliverFramePayload(nextQueued.data);
          }
          this.rxGapStartedAtMs = this.rxReorderMap.size > 0 ? performance.now() : 0;
        } else if (seq <= this.lastRxSeq + 512) {
          if (!this.rxReorderMap.has(seq)) {
            this.rxReorderMap.set(seq, { kind, data: framePayload });
          }
          if (this.rxGapStartedAtMs === 0) {
            this.rxGapStartedAtMs = performance.now();
          }
        } else {
          this.forcePollRewind = true;
        }
        continue;
      }

      this.deliverFramePayload(framePayload);
    }

    if (pos > 0) {
      const rem = accumLen - pos;
      if (rem > 0) {
        accum.copyWithin(0, pos, accumLen);
      }
      return { remaining: accum, remainingLen: rem, sawFrame };
    }
    return { remaining: accum, remainingLen: accumLen, sawFrame };
  }

  private deliverFramePayload(data: ArrayBuffer | string): void {
    try {
      this.onmessage?.(new MessageEvent("message", { data }));
    } catch {
      // ignore
    }
  }

  private async runStreamLoop(): Promise<void> {
    let consecutiveErrors = 0;

    while (this.state < WIRE_CLOSING && !this.usePollMode) {
      const ac = new AbortController();
      this.downAbort = ac;
      let probeFallbackTriggered = false;
      let probeTimer: ReturnType<typeof setTimeout> | null = null;

      if (this.state === WIRE_CONNECTING && this.allowPollFallback) {
        probeTimer = setTimeout(() => {
          probeTimer = null;
          if (this.state === WIRE_CONNECTING) {
            probeFallbackTriggered = true;
            this.usePollMode = true;
            this.activeLabel = "https-long-poll";
            try {
              ac.abort();
            } catch {
              // ignore
            }
          }
        }, STREAM_INITIAL_FLUSH_PROBE_MS);
      }

      try {
        const url = `${this.ep.baseHttpUrl}/down?${this.buildQuery({
          ack: this.lastRxSeq,
        })}`;
        const resp = await fetch(url, {
          method: "GET",
          signal: ac.signal,
          cache: "no-store",
          credentials: "omit",
        });

        if (!resp.ok || !resp.body) {
          if (probeTimer !== null) {
            clearTimeout(probeTimer);
            probeTimer = null;
          }
          if (resp.status === 401 || resp.status === 403 || resp.status === 410) {
            this.failOrCloseFromNetwork(true);
            return;
          }
          if (this.allowPollFallback) {
            this.usePollMode = true;
            this.activeLabel = "https-long-poll";
            break;
          }
          throw new Error(`HTTP stream failed (${resp.status})`);
        }

        const reader = resp.body.getReader();
        let accum: Uint8Array = new Uint8Array(64 * 1024);
        let accumLen = 0;

        while (this.state < WIRE_CLOSING && !this.usePollMode) {
          const { done, value } = await reader.read();
          if (probeTimer !== null) {
            clearTimeout(probeTimer);
            probeTimer = null;
          }
          if (done) {
            break;
          }
          if (!value || value.byteLength === 0) {
            continue;
          }
          consecutiveErrors = 0;
          if (accumLen + value.byteLength > accum.byteLength) {
            let nextCap = Math.max(accum.byteLength * 2, accumLen + value.byteLength);
            nextCap = Math.min(nextCap, 20 * 1024 * 1024);
            const grown = new Uint8Array(nextCap);
            if (accumLen > 0) {
              grown.set(accum.subarray(0, accumLen), 0);
            }
            accum = grown;
          }
          accum.set(value, accumLen);
          accumLen += value.byteLength;

          const parsed = this.consumeDownlinkBuffer(accum, accumLen);
          accum = parsed.remaining;
          accumLen = parsed.remainingLen;
        }
      } catch {
        if (probeTimer !== null) {
          clearTimeout(probeTimer);
          probeTimer = null;
        }
        if (this.state >= WIRE_CLOSING) {
          return;
        }
        if (probeFallbackTriggered) {
          break;
        }
        consecutiveErrors += 1;
        if (this.allowPollFallback && consecutiveErrors >= 2) {
          this.usePollMode = true;
          this.activeLabel = "https-long-poll";
          break;
        }
        if (consecutiveErrors > 4) {
          this.failOrCloseFromNetwork(true);
          return;
        }
        await new Promise((r) => setTimeout(r, 150 * consecutiveErrors));
      }
    }

    if (this.state < WIRE_CLOSING && this.usePollMode) {
      await this.runPollLoop();
    }
  }

  private async runPollLoop(): Promise<void> {
    this.activeLabel = "https-long-poll";

    // Phase 1: Single immediate 0ms bootstrap poll to claim/open the tunnel slot cleanly
    if (this.state === WIRE_CONNECTING) {
      let bootErrors = 0;
      while (this.state === WIRE_CONNECTING) {
        const ac = new AbortController();
        this.pollAborts.add(ac);
        try {
          const url = `${this.ep.baseHttpUrl}/poll?${this.buildQuery({
            ack: this.lastRxSeq,
            claim: 1,
            rewind: 1,
            wait_ms: 0,
          })}`;
          const resp = await fetch(url, {
            method: "GET",
            signal: ac.signal,
            cache: "no-store",
            credentials: "omit",
          });
          if (!resp.ok) {
            if (resp.status === 401 || resp.status === 403 || resp.status === 410) {
              this.failOrCloseFromNetwork(true);
              return;
            }
            throw new Error(`HTTP poll bootstrap failed (${resp.status})`);
          }
          const buf = new Uint8Array(await resp.arrayBuffer());
          if (buf.byteLength > 0) {
            this.consumeDownlinkBuffer(buf, buf.byteLength);
          } else {
            this.markOpenIfConnecting();
          }
        } catch {
          if (this.state >= WIRE_CLOSING) return;
          bootErrors += 1;
          if (bootErrors > 4) {
            this.failOrCloseFromNetwork(true);
            return;
          }
          await new Promise((r) => setTimeout(r, 150 * bootErrors));
        } finally {
          this.pollAborts.delete(ac);
        }
      }
    }

    if (this.state >= WIRE_CLOSING) return;

    // Phase 2: 4x staggered HTTP/2 pipelined burst-poll workers (`claim=1` + `rxReorderMap`)
    // Eliminates the `1000ms / RTT` sequential ceiling so high-RTT transcontinental links
    // keep continuous poll presence on the relay and sustain smooth 25-30+ FPS!
    const POLL_PARALLEL_WORKERS = 4;
    const workers: Promise<void>[] = [];
    for (let idx = 0; idx < POLL_PARALLEL_WORKERS; idx++) {
      workers.push(this.runSinglePollWorker(idx));
    }
    await Promise.all(workers);
  }

  private async runSinglePollWorker(workerIdx: number): Promise<void> {
    if (workerIdx > 0) {
      await new Promise((r) => setTimeout(r, workerIdx * 45));
    }
    let consecutiveErrors = 0;

    while (this.state < WIRE_CLOSING) {
      const ac = new AbortController();
      this.pollAborts.add(ac);
      let doRewind = false;
      if (
        this.forcePollRewind ||
        (this.rxReorderMap.size > 0 &&
          this.rxGapStartedAtMs > 0 &&
          performance.now() - this.rxGapStartedAtMs > 850)
      ) {
        this.forcePollRewind = false;
        this.rxGapStartedAtMs = performance.now();
        doRewind = true;
      }

      try {
        const queryParams: Record<string, string | number> = {
          ack: this.lastRxSeq,
          claim: 1,
          wait_ms: 10_000,
        };
        if (doRewind) {
          queryParams.rewind = 1;
        }
        const url = `${this.ep.baseHttpUrl}/poll?${this.buildQuery(queryParams)}`;
        const resp = await fetch(url, {
          method: "GET",
          signal: ac.signal,
          cache: "no-store",
          credentials: "omit",
        });
        if (!resp.ok) {
          if (resp.status === 401 || resp.status === 403 || resp.status === 410) {
            this.failOrCloseFromNetwork(true);
            return;
          }
          throw new Error(`HTTP poll failed (${resp.status})`);
        }
        const buf = new Uint8Array(await resp.arrayBuffer());
        consecutiveErrors = 0;
        if (buf.byteLength > 0) {
          this.consumeDownlinkBuffer(buf, buf.byteLength);
        }
      } catch {
        if (this.state >= WIRE_CLOSING) return;
        consecutiveErrors += 1;
        this.forcePollRewind = true;
        if (consecutiveErrors > 5) {
          this.failOrCloseFromNetwork(true);
          return;
        }
        await new Promise((r) => setTimeout(r, 180 * consecutiveErrors));
      } finally {
        this.pollAborts.delete(ac);
      }
    }
  }

  private scheduleUplinkFlush(): void {
    if (this.state !== WIRE_OPEN || this.txQueue.length === 0) return;
    if (this.inFlightUploads >= MAX_CONCURRENT_UPLOADS) return;

    // Fast path: 0 in-flight uploads -> dispatch immediately on microtask (0ms input/handshake lag!)
    if (this.inFlightUploads === 0 && !this.flushScheduled) {
      this.flushScheduled = true;
      queueMicrotask(() => {
        this.flushScheduled = false;
        void this.pumpUplinkBatch();
      });
      return;
    }

    // Coalesce concurrent mouse-move / VideoAck bursts over a 2ms window (or 14ms when >=2 HTTP/2
    // uploads are already in flight across a high-BDP WAN link so all 6 slots never drain at once)
    if (this.flushTimer === null) {
      const coalesceMs = this.inFlightUploads >= 2 ? 14 : 2;
      this.flushTimer = setTimeout(() => {
        this.flushTimer = null;
        void this.pumpUplinkBatch();
      }, coalesceMs);
    }
  }

  private async pumpUplinkBatch(): Promise<void> {
    if (
      this.state !== WIRE_OPEN ||
      this.txQueue.length === 0 ||
      this.inFlightUploads >= MAX_CONCURRENT_UPLOADS
    ) {
      return;
    }

    let batchBytes = 0;
    let takeCount = 0;
    while (takeCount < this.txQueue.length) {
      const nextLen = this.txQueue[takeCount].byteLength;
      if (takeCount > 0 && batchBytes + nextLen > MAX_BATCH_BYTES) {
        break;
      }
      batchBytes += nextLen;
      takeCount += 1;
    }
    if (takeCount === 0) return;

    const slices = this.txQueue.splice(0, takeCount);
    this.txBufferedBytes = Math.max(0, this.txBufferedBytes - batchBytes);
    const payload =
      slices.length === 1
        ? slices[0]
        : (() => {
            const merged = new Uint8Array(batchBytes);
            let off = 0;
            for (const s of slices) {
              merged.set(s, off);
              off += s.byteLength;
            }
            return merged;
          })();

    const batchSeq = this.nextUpBatchSeq++;
    this.inFlightUploads += 1;
    if (this.txQueue.length > 0 && this.inFlightUploads < MAX_CONCURRENT_UPLOADS) {
      this.scheduleUplinkFlush();
    }

    try {
      let sent = false;
      for (let attempt = 0; attempt < 3; attempt++) {
        if (this.state >= WIRE_CLOSING) return;
        try {
          const ackSnap = this.lastRxSeq;
          const url = `${this.ep.baseHttpUrl}/up?${this.buildQuery({
            seq: batchSeq,
            ack: ackSnap,
          })}`;
          const bodyBuf = payload.buffer.slice(
            payload.byteOffset,
            payload.byteOffset + payload.byteLength
          ) as ArrayBuffer;
          const resp = await fetch(url, {
            method: "POST",
            body: bodyBuf,
            cache: "no-store",
            credentials: "omit",
          });
          if (resp.ok) {
            this.lastSentAckSeq = Math.max(this.lastSentAckSeq, ackSnap);
            sent = true;
            break;
          }
          if (resp.status === 401 || resp.status === 403 || resp.status === 410) {
            this.failOrCloseFromNetwork(true);
            return;
          }
        } catch {
          // retry transient fetch blip
        }
        if (attempt < 2) {
          await new Promise((r) => setTimeout(r, 120 * (attempt + 1)));
        }
      }
      if (!sent) {
        this.failOrCloseFromNetwork(true);
      }
    } finally {
      this.inFlightUploads = Math.max(0, this.inFlightUploads - 1);
      if (this.state === WIRE_OPEN && this.txQueue.length > 0) {
        this.scheduleUplinkFlush();
      }
    }
  }
}

export function createNativeWsWireSocket(wsUrl: string): KrpWireSocket {
  const ws = new WebSocket(wsUrl);
  ws.binaryType = "arraybuffer";
  return {
    get readyState() {
      return ws.readyState;
    },
    get bufferedAmount() {
      return ws.bufferedAmount;
    },
    transportLabel: "wss",
    get binaryType() {
      return ws.binaryType;
    },
    set binaryType(v: BinaryType) {
      ws.binaryType = v;
    },
    get onopen() {
      return ws.onopen;
    },
    set onopen(fn) {
      ws.onopen = fn;
    },
    get onmessage() {
      return ws.onmessage;
    },
    set onmessage(fn) {
      ws.onmessage = fn;
    },
    get onerror() {
      return ws.onerror;
    },
    set onerror(fn) {
      ws.onerror = fn;
    },
    get onclose() {
      return ws.onclose;
    },
    set onclose(fn) {
      ws.onclose = fn;
    },
    send(data: Uint8Array | ArrayBuffer) {
      ws.send(data);
    },
    close() {
      ws.close();
    },
  };
}
