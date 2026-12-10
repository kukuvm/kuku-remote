/**
 * Zero-import TypeScript bridge to `kuku_web_wasm.wasm` (`docs/19-KUKU-WEB-REMOTE-CONTROLLER-ARCHITECTURE.md` §2).
 *
 * Usable on both the main browser thread (for offline `.apk`/`.apks` inspection, Ed25519 controller
 * identity key derivation, and streaming SHA-256) and inside `krpTransport.worker.ts` (for 144Hz
 * `X25519 + HKDF-SHA256 + ChaCha20-Poly1305` E2EE and `ZlibRgb565Delta` software fallback).
 */
import wasmUrl from "./assets/kuku_web_wasm.wasm?url";
import type { LocalPackagePreview } from "../types/remote";

interface KukuWebWasmExports {
  memory: WebAssembly.Memory;
  wasm_alloc(len: number): number;
  wasm_free(ptr: number, cap: number): void;
  wasm_result_ptr(): number;
  wasm_result_len(): number;
  krp_session_create(seed32Ptr: number): number;
  krp_session_finish_handshake(sid: number, acceptPtr: number, acceptLen: number): number;
  krp_session_seal(sid: number, innerOp: number, plainPtr: number, plainLen: number): number;
  krp_session_open(sid: number, framePtr: number, frameLen: number): number;
  krp_session_init_media_lane(sid: number, laneIdx: number): number;
  krp_session_open_media(sid: number, laneIdx: number, framePtr: number, frameLen: number): number;
  krp_session_decode_rgb_video(sid: number, pktPtr: number, pktLen: number): number;
  krp_session_destroy(sid: number): void;
  krp_compute_pin_binding(tid32Ptr: number, secretPtr: number, secretLen: number): number;
  krp_ctrl_pubkey_from_seed(seed32Ptr: number): number;
  krp_ctrl_sign_transcript(
    seed32Ptr: number,
    tid32Ptr: number,
    cidPtr: number,
    cidLen: number
  ): number;
  krp_verify_host_transcript(
    pkPtr: number,
    pkLen: number,
    tid32Ptr: number,
    sigPtr: number,
    sigLen: number
  ): number;
  krp_ed25519_fingerprint(pkPtr: number, pkLen: number): number;
  krp_sha256_create(): number;
  krp_sha256_update(hid: number, ptr: number, len: number): number;
  krp_sha256_finalize(hid: number): number;
  krp_inspect_apk(
    apkPtr: number,
    apkLen: number,
    namePtr: number,
    nameLen: number,
    pathPtr: number,
    pathLen: number
  ): number;
}

export const E2EE_INNER_TEXT = 0x01;
export const E2EE_INNER_BINARY = 0x02;

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

let wasmPromise: Promise<KukuWebWasmKernel> | null = null;

export class KukuWebWasmKernel {
  private readonly exp: KukuWebWasmExports;

  public constructor(exportsObj: WebAssembly.Exports) {
    this.exp = exportsObj as unknown as KukuWebWasmExports;
  }

  private memU8(): Uint8Array {
    return new Uint8Array(this.exp.memory.buffer);
  }

  private readOutBytes(): Uint8Array {
    const ptr = this.exp.wasm_result_ptr() >>> 0;
    const len = this.exp.wasm_result_len() >>> 0;
    if (len === 0) return new Uint8Array(0);
    return this.memU8().slice(ptr, ptr + len);
  }

  private readOutString(): string {
    const ptr = this.exp.wasm_result_ptr() >>> 0;
    const len = this.exp.wasm_result_len() >>> 0;
    if (len === 0) return "";
    return textDecoder.decode(this.memU8().subarray(ptr, ptr + len));
  }

  private withBytes<T>(data: Uint8Array, fn: (ptr: number, len: number) => T): T {
    const len = data.byteLength;
    const ptr = this.exp.wasm_alloc(len) >>> 0;
    try {
      if (len > 0) {
        this.memU8().set(data, ptr);
      }
      return fn(ptr, len);
    } finally {
      this.exp.wasm_free(ptr, len);
    }
  }

  public createE2eeSession(seed32?: Uint8Array): { sid: number; clientInitFrame: Uint8Array } {
    const seed = seed32 && seed32.byteLength === 32 ? seed32 : crypto.getRandomValues(new Uint8Array(32));
    const sid = this.withBytes(seed, (ptr) => this.exp.krp_session_create(ptr) >>> 0);
    if (!sid) {
      throw new Error(this.readOutString() || "failed to create WASM E2EE session");
    }
    return { sid, clientInitFrame: this.readOutBytes() };
  }

  public finishHandshake(sid: number, hostAcceptFrame: Uint8Array): Uint8Array {
    const code = this.withBytes(hostAcceptFrame, (ptr, len) =>
      this.exp.krp_session_finish_handshake(sid, ptr, len)
    );
    if (code !== 0) {
      throw new Error(this.readOutString() || "E2EE handshake failed");
    }
    return this.readOutBytes();
  }

  public seal(sid: number, innerOp: number, plaintext: Uint8Array): Uint8Array {
    const code = this.withBytes(plaintext, (ptr, len) =>
      this.exp.krp_session_seal(sid, innerOp & 0xff, ptr, len)
    );
    if (code !== 0) {
      throw new Error(this.readOutString() || "E2EE seal failed");
    }
    return this.readOutBytes();
  }

  public open(sid: number, sealedFrame: Uint8Array): { innerOp: number; plaintext: Uint8Array } {
    const op = this.withBytes(sealedFrame, (ptr, len) =>
      this.exp.krp_session_open(sid, ptr, len)
    );
    if (op < 0) {
      throw new Error(this.readOutString() || "E2EE open failed");
    }
    return { innerOp: op, plaintext: this.readOutBytes() };
  }

  public initMediaLane(
    sid: number,
    laneIdx: number
  ): { clientBind: Uint8Array; expectedHostBind: Uint8Array } {
    const code = this.exp.krp_session_init_media_lane(sid, laneIdx & 0xff);
    if (code !== 0) {
      throw new Error(this.readOutString() || "E2EE media lane derivation failed");
    }
    const pair = this.readOutBytes();
    return {
      clientBind: pair.slice(0, 34),
      expectedHostBind: pair.slice(34, 68),
    };
  }

  public openMedia(
    sid: number,
    laneIdx: number,
    sealedFrame: Uint8Array
  ): { innerOp: number; plaintext: Uint8Array } {
    const op = this.withBytes(sealedFrame, (ptr, len) =>
      this.exp.krp_session_open_media(sid, laneIdx & 0xff, ptr, len)
    );
    if (op < 0) {
      throw new Error(this.readOutString() || "E2EE media open failed");
    }
    return { innerOp: op, plaintext: this.readOutBytes() };
  }

  public decodeRgbVideo(sid: number, videoPacket: Uint8Array): Uint8Array {
    const code = this.withBytes(videoPacket, (ptr, len) =>
      this.exp.krp_session_decode_rgb_video(sid, ptr, len)
    );
    if (code !== 0) {
      throw new Error(this.readOutString() || "software RGB decode failed");
    }
    return this.readOutBytes();
  }

  public destroySession(sid: number): void {
    if (sid > 0) {
      this.exp.krp_session_destroy(sid);
    }
  }

  public computePinBinding(transcriptId32: Uint8Array, rawSecret: string): string {
    if (transcriptId32.byteLength !== 32) {
      throw new Error("transcriptId32 must be 32 bytes");
    }
    const secretBytes = textEncoder.encode(rawSecret);
    return this.withBytes(transcriptId32, (tidPtr) =>
      this.withBytes(secretBytes, (secPtr, secLen) => {
        const code = this.exp.krp_compute_pin_binding(tidPtr, secPtr, secLen);
        if (code !== 0) {
          throw new Error(this.readOutString() || "computePinBinding failed");
        }
        return this.readOutString();
      })
    );
  }

  public ctrlPubkeyFromSeed(seed32: Uint8Array): string {
    return this.withBytes(seed32, (ptr) => {
      const code = this.exp.krp_ctrl_pubkey_from_seed(ptr);
      if (code !== 0) throw new Error(this.readOutString() || "invalid controller seed");
      return this.readOutString();
    });
  }

  public ctrlSignTranscript(
    seed32: Uint8Array,
    transcriptId32: Uint8Array,
    clientId: string
  ): string {
    const cidBytes = textEncoder.encode(clientId);
    return this.withBytes(seed32, (seedPtr) =>
      this.withBytes(transcriptId32, (tidPtr) =>
        this.withBytes(cidBytes, (cidPtr, cidLen) => {
          const code = this.exp.krp_ctrl_sign_transcript(seedPtr, tidPtr, cidPtr, cidLen);
          if (code !== 0) throw new Error(this.readOutString() || "transcript signing failed");
          return this.readOutString();
        })
      )
    );
  }

  public verifyHostTranscript(
    hostPubkeyHex: string,
    transcriptId32: Uint8Array,
    sigHex: string
  ): boolean {
    const pkBytes = textEncoder.encode(hostPubkeyHex.trim());
    const sigBytes = textEncoder.encode(sigHex.trim());
    return this.withBytes(pkBytes, (pkPtr, pkLen) =>
      this.withBytes(transcriptId32, (tidPtr) =>
        this.withBytes(sigBytes, (sigPtr, sigLen) =>
          this.exp.krp_verify_host_transcript(pkPtr, pkLen, tidPtr, sigPtr, sigLen) === 1
        )
      )
    );
  }

  public ed25519Fingerprint(pubkeyHex: string): string {
    const pkBytes = textEncoder.encode(pubkeyHex.trim());
    return this.withBytes(pkBytes, (ptr, len) => {
      this.exp.krp_ed25519_fingerprint(ptr, len);
      return this.readOutString();
    });
  }

  public createStreamingSha256(): {
    update(chunk: Uint8Array): void;
    finalizeHex(): string;
  } {
    const hid = this.exp.krp_sha256_create() >>> 0;
    return {
      update: (chunk: Uint8Array) => {
        if (chunk.byteLength === 0) return;
        this.withBytes(chunk, (ptr, len) => {
          const rc = this.exp.krp_sha256_update(hid, ptr, len);
          if (rc !== 0) throw new Error("sha256 update failed");
        });
      },
      finalizeHex: () => {
        const rc = this.exp.krp_sha256_finalize(hid);
        if (rc !== 0) throw new Error(this.readOutString() || "sha256 finalize failed");
        return this.readOutString();
      },
    };
  }

  public inspectApkBytes(
    apkBytes: Uint8Array,
    fileName: string,
    virtualPath: string
  ): LocalPackagePreview {
    const nameBytes = textEncoder.encode(fileName);
    const pathBytes = textEncoder.encode(virtualPath);
    const json = this.withBytes(apkBytes, (apkPtr, apkLen) =>
      this.withBytes(nameBytes, (namePtr, nameLen) =>
        this.withBytes(pathBytes, (pathPtr, pathLen) => {
          const rc = this.exp.krp_inspect_apk(
            apkPtr,
            apkLen,
            namePtr,
            nameLen,
            pathPtr,
            pathLen
          );
          if (rc !== 0) {
            throw new Error(this.readOutString() || "invalid APK/APKS package");
          }
          return this.readOutString();
        })
      )
    );
    return JSON.parse(json) as LocalPackagePreview;
  }
}

export function loadKukuWebWasm(): Promise<KukuWebWasmKernel> {
  if (wasmPromise) return wasmPromise;
  wasmPromise = (async () => {
    let instance: WebAssembly.Instance;
    if (typeof WebAssembly.instantiateStreaming === "function") {
      try {
        const res = await WebAssembly.instantiateStreaming(fetch(wasmUrl), {});
        instance = res.instance;
      } catch {
        const resp = await fetch(wasmUrl);
        const buf = await resp.arrayBuffer();
        const res = await WebAssembly.instantiate(buf, {});
        instance = res.instance;
      }
    } else {
      const resp = await fetch(wasmUrl);
      const buf = await resp.arrayBuffer();
      const res = await WebAssembly.instantiate(buf, {});
      instance = res.instance;
    }
    return new KukuWebWasmKernel(instance.exports);
  })();
  return wasmPromise;
}
