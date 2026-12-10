/**
 * HiDPI Retina + WebGL Contrast-Adaptive Sharpening framebuffer presenter for KuKu Remote.
 *
 * Uploads incoming RGBA8888 / hardware WebCodecs guest frames directly to a GPU texture
 * (`texSubImage2D`), switches dynamically between hardware nearest-neighbor (`gl.NEAREST`,
 * `uSharpen = 0.0`) at integer physical scales (`1:1`, `2x`, `3x`) and linear + subtle CAS
 * sharpening at fractional scales, and blits live ~14fps downsampled frames to `StageMinimap`
 * BEFORE closing `VideoFrame`.
 */
export class CrispFrameRenderer {
  private canvas: HTMLCanvasElement;
  private gl: WebGLRenderingContext | null = null;
  private ctx2d: CanvasRenderingContext2D | null = null;
  private offscreen2dCanvas: HTMLCanvasElement | null = null;
  private offscreen2dCtx: CanvasRenderingContext2D | null = null;
  private minimapCanvas: HTMLCanvasElement | null = null;
  private minimapCtx: CanvasRenderingContext2D | null = null;
  private minimapRgbaStagingCanvas: HTMLCanvasElement | null = null;
  private minimapRgbaStagingCtx: CanvasRenderingContext2D | null = null;
  private lastMinimapBlitAt = 0;
  private pixelated = false;
  private currentFilterNearest = false;
  private webglVideoFrameUnsupported = false;
  private isWindows: boolean;
  private isAndroid: boolean;
  private isIos: boolean;
  private preferDirect2dVideo: boolean;
  private reusableImageData: ImageData | null = null;
  private lastRgbaSnapshot: { data: Uint8Array; w: number; h: number } | null = null;
  private program: WebGLProgram | null = null;
  private texture: WebGLTexture | null = null;
  private vbo: WebGLBuffer | null = null;
  private uTexelSizeLoc: WebGLUniformLocation | null = null;
  private uSharpenLoc: WebGLUniformLocation | null = null;
  private texW = 0;
  private texH = 0;
  private cssW = 0;
  private cssH = 0;
  private resizeObserver: ResizeObserver | null = null;
  private resizeRaf = 0;
  private glFailed = false;
  private webglTainted = false;
  private onContextLostBound: ((e: Event) => void) | null = null;
  private onContextRestoredBound: () => void;

  constructor(canvas: HTMLCanvasElement, forceDirect2d = false) {
    this.canvas = canvas;
    this.pixelated = canvas.dataset.pixelated === "1";
    this.isWindows =
      typeof navigator !== "undefined" && /\bWindows\b/i.test(navigator.userAgent);
    this.isAndroid =
      typeof navigator !== "undefined" && /\bAndroid\b/i.test(navigator.userAgent);
    this.isIos =
      typeof navigator !== "undefined" &&
      (/\b(?:iPhone|iPad|iPod)\b/i.test(navigator.userAgent) ||
        (/Macintosh/i.test(navigator.platform || navigator.userAgent) &&
          (navigator.maxTouchPoints ?? 0) > 1));
    this.onContextRestoredBound = () => {
      this.gl = null;
      this.glFailed = false;
      this.currentFilterNearest = false;
      this.initWebGL();
    };
    // CRITICAL WINDOWS, ANDROID & iOS STABILITY + 60FPS RULE:
    // - On Windows WebView2 (ANGLE over D3D11), uploading hardware `D3D11VideoDecoder` `VideoFrame`s
    //   into WebGL or holding `VideoFrame` across frames exhausts D3D11 keyed-mutex slices in ~3s.
    // - On Android WebView (`ImageReaderGLOwner`), `AImageReader` only has `maxImages = 3` hardware
    //   output buffers, and WebGL1 `texSubImage2D` forces an extra YUV->RGBA FBO copy + high-DPR
    //   5-tap fragment shader pass.
    // - On iOS WKWebView, Retina `dpr = 3` scales WebGL backing buffers up to 2880px + runs a 5-tap
    //   sharpen shader + IOSurface-to-WebGL1 texture readback on every frame. Direct 2D Canvas
    //   (`alpha: false`) composites hardware `VideoFrame`s via CoreGraphics/Metal in <0.5ms!
    this.preferDirect2dVideo =
      forceDirect2d || this.isWindows || this.isAndroid || this.isIos;
    const initRect = canvas.getBoundingClientRect();
    this.cssW = initRect.width;
    this.cssH = initRect.height;
    if (typeof ResizeObserver !== "undefined") {
      this.resizeObserver = new ResizeObserver((entries) => {
        const entry = entries[0];
        if (entry) {
          this.cssW = entry.contentRect.width;
          this.cssH = entry.contentRect.height;
          if (this.texW > 0 && this.texH > 0 && !this.resizeRaf) {
            this.resizeRaf = window.requestAnimationFrame(() => {
              this.resizeRaf = 0;
              if (this.texW > 0 && this.texH > 0) {
                this.redrawResidentWebGLTexture(true);
              }
            });
          }
        }
      });
      this.resizeObserver.observe(canvas);
    }
    if (!this.preferDirect2dVideo) {
      this.onContextLostBound = (e: Event) => {
        e.preventDefault();
        this.program = null;
        this.texture = null;
        this.vbo = null;
        this.uTexelSizeLoc = null;
        this.uSharpenLoc = null;
        this.texW = 0;
        this.texH = 0;
        this.currentFilterNearest = false;
      };
      this.canvas.addEventListener("webglcontextlost", this.onContextLostBound, false);
      this.canvas.addEventListener("webglcontextrestored", this.onContextRestoredBound, false);
      this.initWebGL();
    }
  }

  public isBoundTo(target: HTMLCanvasElement): boolean {
    return this.canvas === target;
  }

  /**
   * Returns `true` when this canvas previously bound a WebGL context (permanently locking out
   * HTML5 `getContext("2d")` on the same DOM element) and that WebGL context is lost or failed.
   * Callers should remount a fresh `<canvas>` DOM element so WebGL (or 2D fallback) recovers cleanly.
   */
  public needsCanvasRemount(): boolean {
    if (this.preferDirect2dVideo || !this.webglTainted) return false;
    const webglBroken =
      this.glFailed ||
      !this.gl ||
      this.gl.isContextLost() ||
      !this.program ||
      !this.texture;
    return webglBroken && !this.ctx2d;
  }

  private resolveIsPixelated(): boolean {
    return this.pixelated || this.canvas.dataset.pixelated === "1";
  }

  public setPixelated(pixelated: boolean): void {
    const prev = this.pixelated;
    this.pixelated = pixelated;
    if (this.ctx2d) {
      this.ctx2d.imageSmoothingEnabled = !pixelated;
      if (!pixelated) {
        this.ctx2d.imageSmoothingQuality = "high";
      }
    }
    this.syncWebGLFilter(pixelated);
    if (prev !== pixelated && this.texW > 0 && this.texH > 0) {
      this.redrawResidentWebGLTexture(true);
    }
  }

  public setMinimapCanvas(canvas: HTMLCanvasElement | null): void {
    if (this.minimapCanvas === canvas) return;
    this.minimapCanvas = canvas;
    this.minimapCtx = null;
    this.lastMinimapBlitAt = 0;
    if (!canvas) return;

    if (this.lastRgbaSnapshot) {
      const snap = this.lastRgbaSnapshot;
      this.blitMinimapFromRgba(
        snap.data.buffer as ArrayBuffer,
        snap.data.byteOffset,
        snap.w,
        snap.h,
        true
      );
    } else if (this.offscreen2dCanvas && this.offscreen2dCanvas.width > 0) {
      this.blitMinimapFromSource(
        this.offscreen2dCanvas,
        this.offscreen2dCanvas.width,
        this.offscreen2dCanvas.height,
        true
      );
    } else if (this.ctx2d && this.canvas.width > 0 && this.canvas.height > 0) {
      this.blitMinimapFromSource(this.canvas, this.canvas.width, this.canvas.height, true);
    }
  }

  private syncWebGLFilter(wantNearest: boolean): void {
    if (!this.gl || this.gl.isContextLost() || !this.texture) return;
    if (this.currentFilterNearest === wantNearest) return;
    const gl = this.gl;
    const filter = wantNearest ? gl.NEAREST : gl.LINEAR;
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
    this.currentFilterNearest = wantNearest;
  }

  private redrawResidentWebGLTexture(sharpen: boolean): void {
    if (!this.gl || this.gl.isContextLost() || !this.program || !this.texture) return;
    const w = this.texW;
    const h = this.texH;
    if (w <= 0 || h <= 0) return;

    const gl = this.gl;
    const isPix = this.resolveIsPixelated();
    this.syncWebGLFilter(isPix);

    let targetW = w;
    let targetH = h;
    let vw = w;
    let vh = h;
    let vx = 0;
    let vy = 0;

    if (!isPix) {
      const dpr = Math.max(1, window.devicePixelRatio || 1);
      const rect = this.getCachedCssSize();
      const scaleCap = w >= 1920 ? 1.5 : 2.0;
      const maxCapPx = 2880;
      const maxBackingW = Math.min(maxCapPx, Math.round(w * scaleCap));
      const maxBackingH = Math.min(maxCapPx, Math.round(h * scaleCap));
      targetW =
        rect.width > 0
          ? Math.max(w, Math.min(maxBackingW, Math.round(rect.width * dpr)))
          : w;
      targetH =
        rect.height > 0
          ? Math.max(h, Math.min(maxBackingH, Math.round(rect.height * dpr)))
          : h;
      vw = targetW;
      vh = targetH;
      const fitFill = this.canvas.dataset.fitFill === "1";
      const canvasAspect = targetW / Math.max(1, targetH);
      const guestAspect = w / Math.max(1, h);
      if (!fitFill) {
        if (canvasAspect > guestAspect) {
          vw = Math.round(targetH * guestAspect);
          vx = Math.round((targetW - vw) / 2);
        } else {
          vh = Math.round(targetW / guestAspect);
          vy = Math.round((targetH - vh) / 2);
        }
      }
    }

    if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
      this.canvas.width = targetW;
      this.canvas.height = targetH;
    }

    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    if (vx > 0 || vy > 0) {
      gl.viewport(0, 0, targetW, targetH);
      gl.clearColor(0.02, 0.02, 0.025, 1.0);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    gl.viewport(vx, vy, Math.max(1, vw), Math.max(1, vh));
    gl.useProgram(this.program);
    gl.uniform2f(this.uTexelSizeLoc, 1 / w, 1 / h);
    const isNativeOneToOne = isPix || (Math.abs(vw - w) <= 4 && Math.abs(vh - h) <= 4);
    gl.uniform1f(this.uSharpenLoc, sharpen && !isNativeOneToOne ? 0.45 : 0.0);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  private blitMinimapFromSource(
    source: CanvasImageSource,
    srcW: number,
    srcH: number,
    force = false
  ): void {
    const mini = this.minimapCanvas;
    if (!mini || srcW <= 0 || srcH <= 0) return;
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    if (!force && now - this.lastMinimapBlitAt < 68) return;
    this.lastMinimapBlitAt = now;

    const dpr = typeof window !== "undefined" ? Math.min(2, Math.max(1, window.devicePixelRatio || 1)) : 1;
    const thumbW = Math.round(160 * dpr);
    const thumbH = Math.max(1, Math.round((thumbW * srcH) / srcW));
    if (mini.width !== thumbW || mini.height !== thumbH) {
      mini.width = thumbW;
      mini.height = thumbH;
      this.minimapCtx = null;
    }
    if (!this.minimapCtx) {
      this.minimapCtx =
        (mini.getContext("2d", {
          alpha: false,
        } as CanvasRenderingContext2DSettings) as CanvasRenderingContext2D | null) ??
        mini.getContext("2d");
      if (this.minimapCtx) {
        this.minimapCtx.imageSmoothingEnabled = true;
        this.minimapCtx.imageSmoothingQuality = "medium";
      }
    }
    if (!this.minimapCtx) return;
    try {
      this.minimapCtx.drawImage(source, 0, 0, thumbW, thumbH);
    } catch {
      // ignore transient draw error
    }
  }

  private blitMinimapFromRgba(
    buf: ArrayBuffer,
    byteOffset: number,
    w: number,
    h: number,
    force = false
  ): void {
    const mini = this.minimapCanvas;
    if (!mini || w <= 0 || h <= 0) return;
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    if (!force && now - this.lastMinimapBlitAt < 68) return;

    const byteLen = w * h * 4;
    if (byteOffset + byteLen > buf.byteLength) return;
    if (!this.minimapRgbaStagingCanvas) {
      this.minimapRgbaStagingCanvas = document.createElement("canvas");
      this.minimapRgbaStagingCtx = this.minimapRgbaStagingCanvas.getContext("2d", { alpha: false });
    }
    if (this.minimapRgbaStagingCanvas.width !== w || this.minimapRgbaStagingCanvas.height !== h) {
      this.minimapRgbaStagingCanvas.width = w;
      this.minimapRgbaStagingCanvas.height = h;
    }
    if (!this.minimapRgbaStagingCtx) return;
    const rgba = new Uint8ClampedArray(buf, byteOffset, byteLen);
    this.minimapRgbaStagingCtx.putImageData(new ImageData(rgba, w, h), 0, 0);
    this.blitMinimapFromSource(this.minimapRgbaStagingCanvas, w, h, true);
  }

  private drawFromCanvas(srcCanvas: HTMLCanvasElement): boolean {
    const w = srcCanvas.width;
    const h = srcCanvas.height;
    if (w <= 0 || h <= 0) return false;
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    const ctx =
      this.ctx2d ??
      ((this.canvas.getContext("2d", {
        alpha: false,
      } as CanvasRenderingContext2DSettings) as CanvasRenderingContext2D | null) ??
        this.canvas.getContext("2d"));
    if (!ctx) return false;
    this.ctx2d = ctx;
    const isPix = this.resolveIsPixelated();
    ctx.imageSmoothingEnabled = !isPix;
    if (!isPix) {
      ctx.imageSmoothingQuality = "high";
    }
    try {
      ctx.drawImage(srcCanvas, 0, 0, w, h);
      return true;
    } catch {
      return false;
    }
  }

  /**
   * Transfers the currently rendered frame to `nextRenderer` when React mounts a new `<canvas>`
   * (e.g. toggling between full remote stage and floating mini-PiP) so the new canvas paints
   * immediately in 0ms without a black flash even on a static desktop!
   */
  public transferStateTo(nextRenderer: CrispFrameRenderer, sharpen = true): boolean {
    nextRenderer.setPixelated(this.pixelated);
    if (this.lastRgbaSnapshot) {
      const snap = this.lastRgbaSnapshot;
      nextRenderer.render(snap.data.buffer as ArrayBuffer, snap.data.byteOffset, snap.w, snap.h, sharpen);
      return true;
    }
    if (this.canvas.width > 0 && this.canvas.height > 0) {
      return nextRenderer.drawFromCanvas(this.canvas);
    }
    return false;
  }

  private releaseHeldVideoFrame() {
    // No-op: hardware `VideoFrame`s are now closed immediately after render on every platform
    // so bounded decoder output pools (`Android AImageReader`, `Windows D3D11VA`, `VT`) never starve.
  }

  private getCachedCssSize(): { width: number; height: number } {
    if (this.cssW > 0 && this.cssH > 0) {
      return { width: this.cssW, height: this.cssH };
    }
    const rect = this.canvas.getBoundingClientRect();
    this.cssW = rect.width;
    this.cssH = rect.height;
    return { width: this.cssW, height: this.cssH };
  }

  private initWebGL() {
    if (
      (this.gl && !this.gl.isContextLost() && this.program && this.texture) ||
      this.glFailed
    ) {
      return;
    }
    this.webglTainted = true;
    // Note: Keep `desynchronized: false` on Windows so ANGLE's DXGI flip-model swapchain stays
    // synchronized with DWM (eliminating Multiplane Overlay MPO flashes and mid-scanout tearing!).
    const gl =
      this.gl && !this.gl.isContextLost()
        ? this.gl
        : this.canvas.getContext("webgl", {
            alpha: false,
            antialias: false,
            depth: false,
            stencil: false,
            preserveDrawingBuffer: false,
            desynchronized: !this.isWindows,
            powerPreference: "high-performance",
          } as WebGLContextAttributes);
    if (!gl) {
      this.glFailed = true;
      return;
    }
    this.gl = gl;
    if (gl.isContextLost()) {
      return;
    }

    // Precompute neighbor UVs in the vertex shader to eliminate dependent texture read stalls on mobile TBDR GPUs!
    const vsSrc = `
      attribute vec2 aPos;
      uniform vec2 uTexelSize;
      varying vec2 vUv;
      varying vec2 vUvN;
      varying vec2 vUvS;
      varying vec2 vUvW;
      varying vec2 vUvE;
      void main() {
        vec2 uv = vec2(aPos.x * 0.5 + 0.5, 0.5 - aPos.y * 0.5);
        vUv = uv;
        vUvN = uv + vec2(0.0, -uTexelSize.y);
        vUvS = uv + vec2(0.0,  uTexelSize.y);
        vUvW = uv + vec2(-uTexelSize.x, 0.0);
        vUvE = uv + vec2( uTexelSize.x, 0.0);
        gl_Position = vec4(aPos, 0.0, 1.0);
      }
    `;
    const fsSrc = `
      precision mediump float;
      uniform sampler2D uTex;
      uniform float uSharpen;
      varying vec2 vUv;
      varying vec2 vUvN;
      varying vec2 vUvS;
      varying vec2 vUvW;
      varying vec2 vUvE;
      void main() {
        vec3 c = texture2D(uTex, vUv).rgb;
        if (uSharpen <= 0.001) {
          gl_FragColor = vec4(c, 1.0);
          return;
        }
        vec3 n = texture2D(uTex, vUvN).rgb;
        vec3 s = texture2D(uTex, vUvS).rgb;
        vec3 w = texture2D(uTex, vUvW).rgb;
        vec3 e = texture2D(uTex, vUvE).rgb;

        vec3 blur = (n + s + w + e) * 0.25;
        vec3 high = c - blur;
        vec3 minN = min(c, min(min(n, s), min(w, e)));
        vec3 maxN = max(c, max(max(n, s), max(w, e)));
        vec3 sharpened = clamp(c + high * uSharpen, minN * 0.96, maxN * 1.04);
        gl_FragColor = vec4(clamp(sharpened, 0.0, 1.0), 1.0);
      }
    `;

    const compile = (type: number, src: string): WebGLShader | null => {
      const sh = gl.createShader(type);
      if (!sh) return null;
      gl.shaderSource(sh, src);
      gl.compileShader(sh);
      if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
        gl.deleteShader(sh);
        return null;
      }
      return sh;
    };

    const vs = compile(gl.VERTEX_SHADER, vsSrc);
    const fs = compile(gl.FRAGMENT_SHADER, fsSrc);
    if (!vs || !fs) {
      this.glFailed = true;
      return;
    }

    const prog = gl.createProgram();
    if (!prog) {
      this.glFailed = true;
      return;
    }
    gl.attachShader(prog, vs);
    gl.attachShader(prog, fs);
    gl.linkProgram(prog);
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
      gl.deleteProgram(prog);
      this.glFailed = true;
      return;
    }

    const vbo = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]),
      gl.STATIC_DRAW
    );
    const aPos = gl.getAttribLocation(prog, "aPos");
    gl.enableVertexAttribArray(aPos);
    gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, 0, 0);

    const isPix = this.resolveIsPixelated();
    const initFilter = isPix ? gl.NEAREST : gl.LINEAR;
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, initFilter);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, initFilter);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);

    this.gl = gl;
    this.program = prog;
    this.texture = tex;
    this.vbo = vbo;
    this.currentFilterNearest = isPix;
    this.uTexelSizeLoc = gl.getUniformLocation(prog, "uTexelSize");
    this.uSharpenLoc = gl.getUniformLocation(prog, "uSharpen");
  }

  public render(
    buf: ArrayBuffer,
    byteOffset: number,
    w: number,
    h: number,
    sharpen = true
  ) {
    this.releaseHeldVideoFrame();
    const byteLen = w * h * 4;
    if ((!this.preferDirect2dVideo || this.minimapCanvas) && byteLen > 0 && byteOffset + byteLen <= buf.byteLength) {
      const copy = new Uint8Array(byteLen);
      copy.set(new Uint8Array(buf, byteOffset, byteLen));
      this.lastRgbaSnapshot = { data: copy, w, h };
    }
    if (this.minimapCanvas) {
      this.blitMinimapFromRgba(buf, byteOffset, w, h);
    }

    const isPix = this.resolveIsPixelated();
    if (
      !this.preferDirect2dVideo &&
      this.gl &&
      !this.gl.isContextLost() &&
      (!this.program || !this.texture)
    ) {
      this.initWebGL();
    }
    if (this.gl && !this.gl.isContextLost() && this.program && this.texture) {
      const gl = this.gl;
      this.syncWebGLFilter(isPix);

      let targetW = w;
      let targetH = h;
      let vw = w;
      let vh = h;
      let vx = 0;
      let vy = 0;

      if (!isPix) {
        const dpr = Math.max(1, window.devicePixelRatio || 1);
        const rect = this.getCachedCssSize();
        const maxBackingW = Math.min(3840, Math.round(w * 2));
        const maxBackingH = Math.min(3840, Math.round(h * 2));
        targetW =
          rect.width > 0
            ? Math.max(w, Math.min(maxBackingW, Math.round(rect.width * dpr)))
            : w;
        targetH =
          rect.height > 0
            ? Math.max(h, Math.min(maxBackingH, Math.round(rect.height * dpr)))
            : h;
        vw = targetW;
        vh = targetH;

        const fitFill = this.canvas.dataset.fitFill === "1";
        const canvasAspect = targetW / Math.max(1, targetH);
        const guestAspect = w / Math.max(1, h);
        if (!fitFill) {
          if (canvasAspect > guestAspect) {
            vw = Math.round(targetH * guestAspect);
            vx = Math.round((targetW - vw) / 2);
          } else {
            vh = Math.round(targetW / guestAspect);
            vy = Math.round((targetH - vh) / 2);
          }
        }
      }

      if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
        this.canvas.width = targetW;
        this.canvas.height = targetH;
      }

      gl.bindTexture(gl.TEXTURE_2D, this.texture);
      const pixels = new Uint8Array(buf, byteOffset, w * h * 4);
      if (this.texW !== w || this.texH !== h) {
        gl.texImage2D(
          gl.TEXTURE_2D,
          0,
          gl.RGBA,
          w,
          h,
          0,
          gl.RGBA,
          gl.UNSIGNED_BYTE,
          pixels
        );
        this.texW = w;
        this.texH = h;
      } else {
        gl.texSubImage2D(
          gl.TEXTURE_2D,
          0,
          0,
          0,
          w,
          h,
          gl.RGBA,
          gl.UNSIGNED_BYTE,
          pixels
        );
      }

      if (vx > 0 || vy > 0) {
        gl.viewport(0, 0, targetW, targetH);
        gl.clearColor(0.02, 0.02, 0.025, 1.0);
        gl.clear(gl.COLOR_BUFFER_BIT);
      }

      gl.viewport(vx, vy, Math.max(1, vw), Math.max(1, vh));
      gl.useProgram(this.program);
      gl.uniform2f(this.uTexelSizeLoc, 1 / w, 1 / h);
      gl.uniform1f(this.uSharpenLoc, sharpen && !isPix ? 0.55 : 0.0);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      return;
    }

    // Clamp 2D backing canvas dimensions for Safari/WKWebView limits (4096 max edge, 16.7M px area).
    const maxEdge = 4096;
    const maxArea = 16_777_216;
    let targetW = w;
    let targetH = h;
    if (this.isIos && (w > maxEdge || h > maxEdge || w * h > maxArea)) {
      const scale = Math.min(maxEdge / w, maxEdge / h, Math.sqrt(maxArea / (w * h)));
      targetW = Math.max(1, Math.floor(w * scale));
      targetH = Math.max(1, Math.floor(h * scale));
    }

    if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
      this.canvas.width = targetW;
      this.canvas.height = targetH;
      this.reusableImageData = null;
    }
    const ctx =
      this.ctx2d ??
      ((this.canvas.getContext("2d", {
        alpha: false,
      } as CanvasRenderingContext2DSettings) as CanvasRenderingContext2D | null) ??
        this.canvas.getContext("2d"));
    if (ctx && byteLen > 0 && byteOffset + byteLen <= buf.byteLength) {
      this.ctx2d = ctx;
      ctx.imageSmoothingEnabled = !isPix;
      if (!isPix) {
        ctx.imageSmoothingQuality = "high";
      }
      if (
        !this.reusableImageData ||
        this.reusableImageData.width !== targetW ||
        this.reusableImageData.height !== targetH
      ) {
        this.reusableImageData = ctx.createImageData(targetW, targetH);
      }
      const src = new Uint8Array(buf, byteOffset, byteLen);
      const dst = this.reusableImageData.data;
      if (targetW === w && targetH === h) {
        dst.set(src);
      } else {
        const src32 = new Uint32Array(buf, byteOffset, Math.floor(byteLen / 4));
        const dst32 = new Uint32Array(dst.buffer, dst.byteOffset, targetW * targetH);
        for (let dy = 0; dy < targetH; dy++) {
          const sy = Math.min(h - 1, Math.floor((dy * h) / targetH));
          const rowOff = sy * w;
          const outOff = dy * targetW;
          for (let dx = 0; dx < targetW; dx++) {
            const sx = Math.min(w - 1, Math.floor((dx * w) / targetW));
            dst32[outOff + dx] = src32[rowOff + sx] ?? 0;
          }
        }
      }
      ctx.putImageData(this.reusableImageData, 0, 0);
    }
  }

  /**
   * Uploads and draws a hardware-decoded WebCodecs `VideoFrame` (and blits downsampled minimap
   * preview if active), then IMMEDIATELY closes `frame` so bounded hardware decoder output pools
   * (`Android AImageReader maxImages=3`, `Windows D3D11VA`, `VideoToolbox`) are never starved.
   */
  public presentAndRetainVideoFrame(frame: VideoFrame, sharpen = true) {
    try {
      this.renderVideoFrame(frame, sharpen);
    } finally {
      try {
        frame.close();
      } catch {
        // ignore
      }
    }
  }

  /**
   * Zero-copy GPU texture upload for a hardware-decoded WebCodecs `VideoFrame`.
   * Caller retains ownership unless invoked via `presentAndRetainVideoFrame`.
   */
  public renderVideoFrame(frame: VideoFrame, sharpen = true) {
    const w = frame.displayWidth || frame.codedWidth;
    const h = frame.displayHeight || frame.codedHeight;
    if (w <= 0 || h <= 0) return;

    // Blit ~14fps live minimap BEFORE `VideoFrame.close()` so it works even with `preserveDrawingBuffer: false`!
    this.blitMinimapFromSource(frame as unknown as CanvasImageSource, w, h);

    const isPix = this.resolveIsPixelated();
    if (
      !this.preferDirect2dVideo &&
      this.gl &&
      !this.gl.isContextLost() &&
      (!this.program || !this.texture)
    ) {
      this.initWebGL();
    }

    if (
      this.preferDirect2dVideo ||
      !this.gl ||
      this.gl.isContextLost() ||
      !this.program ||
      !this.texture
    ) {
      if (this.canvas.width !== w || this.canvas.height !== h) {
        this.canvas.width = w;
        this.canvas.height = h;
      }
      if (!this.ctx2d) {
        this.ctx2d =
          (this.canvas.getContext("2d", {
            alpha: false,
          } as CanvasRenderingContext2DSettings) as CanvasRenderingContext2D | null) ??
          this.canvas.getContext("2d");
      }
      if (this.ctx2d) {
        this.ctx2d.imageSmoothingEnabled = !isPix;
        if (!isPix) {
          this.ctx2d.imageSmoothingQuality = "high";
        }
        this.ctx2d.drawImage(frame as unknown as CanvasImageSource, 0, 0, w, h);
      }
      return;
    }

    const gl = this.gl;
    this.syncWebGLFilter(isPix);

    let targetW = w;
    let targetH = h;
    let vw = w;
    let vh = h;
    let vx = 0;
    let vy = 0;

    if (!isPix) {
      const dpr = Math.max(1, window.devicePixelRatio || 1);
      const rect = this.getCachedCssSize();
      const scaleCap = w >= 1920 ? 1.5 : 2.0;
      const maxCapPx = 2880;
      const maxBackingW = Math.min(maxCapPx, Math.round(w * scaleCap));
      const maxBackingH = Math.min(maxCapPx, Math.round(h * scaleCap));
      targetW =
        rect.width > 0
          ? Math.max(w, Math.min(maxBackingW, Math.round(rect.width * dpr)))
          : w;
      targetH =
        rect.height > 0
          ? Math.max(h, Math.min(maxBackingH, Math.round(rect.height * dpr)))
          : h;
      vw = targetW;
      vh = targetH;

      const fitFill = this.canvas.dataset.fitFill === "1";
      const canvasAspect = targetW / Math.max(1, targetH);
      const guestAspect = w / Math.max(1, h);
      if (!fitFill) {
        if (canvasAspect > guestAspect) {
          vw = Math.round(targetH * guestAspect);
          vx = Math.round((targetW - vw) / 2);
        } else {
          vh = Math.round(targetW / guestAspect);
          vy = Math.round((targetH - vh) / 2);
        }
      }
    }

    if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
      this.canvas.width = targetW;
      this.canvas.height = targetH;
    }

    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    let uploadSource: TexImageSource = frame as unknown as TexImageSource;
    if (this.webglVideoFrameUnsupported) {
      if (!this.offscreen2dCanvas) {
        this.offscreen2dCanvas = document.createElement("canvas");
        this.offscreen2dCtx = this.offscreen2dCanvas.getContext("2d", { alpha: false });
      }
      if (this.offscreen2dCanvas.width !== w || this.offscreen2dCanvas.height !== h) {
        this.offscreen2dCanvas.width = w;
        this.offscreen2dCanvas.height = h;
      }
      if (this.offscreen2dCtx) {
        this.offscreen2dCtx.drawImage(frame as unknown as CanvasImageSource, 0, 0, w, h);
        uploadSource = this.offscreen2dCanvas;
      }
    }
    try {
      if (this.texW === w && this.texH === h) {
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, gl.RGBA, gl.UNSIGNED_BYTE, uploadSource);
      } else {
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, uploadSource);
        this.texW = w;
        this.texH = h;
      }
    } catch {
      // WebKitGTK 2.42–2.46 WebGL1 may reject VideoFrame directly in texImage2D:
      // fall back permanently to an offscreen 2D staging canvas uploaded to WebGL!
      this.webglVideoFrameUnsupported = true;
      if (!this.offscreen2dCanvas) {
        this.offscreen2dCanvas = document.createElement("canvas");
        this.offscreen2dCtx = this.offscreen2dCanvas.getContext("2d", { alpha: false });
      }
      if (this.offscreen2dCanvas.width !== w || this.offscreen2dCanvas.height !== h) {
        this.offscreen2dCanvas.width = w;
        this.offscreen2dCanvas.height = h;
      }
      if (this.offscreen2dCtx) {
        this.offscreen2dCtx.drawImage(frame as unknown as CanvasImageSource, 0, 0, w, h);
        gl.texImage2D(
          gl.TEXTURE_2D,
          0,
          gl.RGBA,
          gl.RGBA,
          gl.UNSIGNED_BYTE,
          this.offscreen2dCanvas
        );
        this.texW = w;
        this.texH = h;
      }
    }

    if (vx > 0 || vy > 0) {
      gl.viewport(0, 0, targetW, targetH);
      gl.clearColor(0.02, 0.02, 0.025, 1.0);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }

    gl.viewport(vx, vy, Math.max(1, vw), Math.max(1, vh));
    gl.useProgram(this.program);
    gl.uniform2f(this.uTexelSizeLoc, 1 / w, 1 / h);
    const isNativeOneToOne = isPix || (Math.abs(vw - w) <= 4 && Math.abs(vh - h) <= 4);
    gl.uniform1f(this.uSharpenLoc, sharpen && !isNativeOneToOne ? 0.45 : 0.0);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  public dispose(preserveCanvasPixels = false) {
    if (
      preserveCanvasPixels &&
      this.gl &&
      !this.gl.isContextLost() &&
      this.program &&
      this.texture &&
      this.texW > 0 &&
      this.texH > 0
    ) {
      this.redrawResidentWebGLTexture(true);
    }
    this.releaseHeldVideoFrame();
    this.minimapCanvas = null;
    this.minimapCtx = null;
    if (this.resizeRaf) {
      window.cancelAnimationFrame(this.resizeRaf);
      this.resizeRaf = 0;
    }
    if (this.resizeObserver) {
      this.resizeObserver.disconnect();
      this.resizeObserver = null;
    }
    if (this.onContextLostBound) {
      this.canvas.removeEventListener("webglcontextlost", this.onContextLostBound, false);
      this.onContextLostBound = null;
    }
    this.canvas.removeEventListener("webglcontextrestored", this.onContextRestoredBound, false);
    if (this.gl) {
      if (this.texture) this.gl.deleteTexture(this.texture);
      if (this.vbo) this.gl.deleteBuffer(this.vbo);
      if (this.program) this.gl.deleteProgram(this.program);
    }
    this.gl = null;
    this.program = null;
    this.texture = null;
    this.vbo = null;
    if (!preserveCanvasPixels) {
      this.canvas.width = 0;
      this.canvas.height = 0;
    }
  }
}
