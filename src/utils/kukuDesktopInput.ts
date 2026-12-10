/**
 * KuKu-Remote Desktop Ergonomics Engine:
 * - Trackpad mode (mobile default): full-screen relative virtual cursor with natural acceleration curve,
 *   1-finger tap (left click), double-tap (double click), double-tap-and-drag or Left-Button hold+drag,
 *   1-finger long-press or 2-finger tap (right click), 2-finger slide (smooth wheel scroll),
 *   focal-point 2-finger pinch (1.0x–5.0x full-bleed viewport zoom), and container-aware edge auto-pan.
 * - Direct Touch mode: tap/drag directly at finger position (zoom/pan aware), long-press right-click,
 *   2-finger pinch-to-zoom & pan.
 * - Desktop Native Mouse mode: zero-lag rAF-coalesced hover, instant click/drag, side buttons,
 *   and Pointer Lock relative mouse for 3D/FPS games.
 */

export type DesktopTouchMode = "trackpad" | "touch";

export interface ViewportTransform {
  zoom: number; // 1.0 .. 5.0
  panX: number; // -maxPan .. +maxPan in normalized stageBox width units
  panY: number; // -maxPan .. +maxPan in normalized stageBox height units
}

export const DEFAULT_VIEWPORT: ViewportTransform = {
  zoom: 1,
  panX: 0,
  panY: 0,
};

export interface LayoutBoxZoomStyle {
  position: "relative" | "absolute";
  width: string;
  height: string;
  left: string;
  top: string;
  transform?: string;
}

/**
 * Computes layout-box CSS resizing + pure `translate3d` pan (zero CSS `scale()`) so mobile WebKit
 * (`WKWebView` on iOS) composites zoomed `<canvas>` elements at full zoomed physical resolution
 * instead of rasterizing at the small unzoomed `fitW x fitH` layout box.
 */
export function computeLayoutBoxZoomStyle(vp: ViewportTransform): LayoutBoxZoomStyle {
  const hasZoom = vp.zoom > 1.005;
  const hasPan = Math.abs(vp.panX) > 0.005 || Math.abs(vp.panY) > 0.005;
  if (!hasZoom && !hasPan) {
    return {
      position: "relative",
      width: "100%",
      height: "100%",
      left: "0",
      top: "0",
      transform: undefined,
    };
  }
  const zoom = Math.max(1, vp.zoom);
  return {
    position: "absolute",
    width: `${zoom * 100}%`,
    height: `${zoom * 100}%`,
    left: `${-(zoom - 1) * 50}%`,
    top: `${-(zoom - 1) * 50}%`,
    transform: hasPan ? `translate3d(${vp.panX * 100}%, ${vp.panY * 100}%, 0)` : undefined,
  };
}

/**
 * Imperatively applies {@link computeLayoutBoxZoomStyle} to a stage transform wrapper element
 * during high-frequency mobile pinch/pan gestures without triggering React re-renders.
 */
export function applyLayoutBoxZoomToElement(
  el: HTMLElement | null | undefined,
  vp: ViewportTransform
): void {
  if (!el) return;
  const css = computeLayoutBoxZoomStyle(vp);
  el.style.position = css.position;
  el.style.width = css.width;
  el.style.height = css.height;
  el.style.left = css.left;
  el.style.top = css.top;
  el.style.transform = css.transform ?? "";
}

/**
 * Determines whether mobile desktop-stage rendering should switch to nearest-neighbor (`pixelated`)
 * sampling based on effective physical device pixels per remote pixel and pinch zoom level.
 */
export function isMobileCrispPixelated(mobilePhysScale: number, zoom: number): boolean {
  if (!Number.isFinite(mobilePhysScale) || mobilePhysScale <= 0) return false;
  if (mobilePhysScale >= 1.95) return true;
  if (zoom >= 1.25) {
    const nearestInt = Math.round(mobilePhysScale);
    return nearestInt >= 1 && Math.abs(mobilePhysScale - nearestInt) <= 0.04;
  }
  return false;
}

export function clampViewport(
  v: ViewportTransform,
  boxWidth = 0,
  boxHeight = 0,
  wrapWidth = 0,
  wrapHeight = 0
): ViewportTransform {
  const zoom = Math.min(5, Math.max(1, v.zoom));
  // Reserve extra edge clearance (~44px X, ~68px Y) whenever zoomed > 1.01x so the top menu bar (ny=0)
  // and bottom taskbar/dock (ny=1) can always pan clear of floating HUD pills and bottom controls.
  const hudAllowanceX =
    zoom > 1.01
      ? boxWidth > 0
        ? Math.min(0.16, 44 / (boxWidth * zoom))
        : 0.06
      : 0;
  const hudAllowanceY =
    zoom > 1.01
      ? boxHeight > 0
        ? Math.min(0.22, 68 / (boxHeight * zoom))
        : 0.1
      : 0;
  const zoomBoundX = (zoom - 1) / (2 * zoom) + hudAllowanceX;
  const zoomBoundY = (zoom - 1) / (2 * zoom) + hudAllowanceY;
  const containerBoundX =
    boxWidth > 0 && wrapWidth > boxWidth
      ? Math.max(0, (wrapWidth - boxWidth * 0.35) / (2 * boxWidth * zoom))
      : 0;
  const containerBoundY =
    boxHeight > 0 && wrapHeight > boxHeight
      ? Math.max(0, (wrapHeight - boxHeight * 0.35) / (2 * boxHeight * zoom))
      : 0;
  const maxPanX = Math.min(0.88, Math.max(zoomBoundX, containerBoundX));
  const maxPanY = Math.min(0.88, Math.max(zoomBoundY, containerBoundY));
  if (zoom <= 1.005 && Math.abs(v.panX) < 0.008 && Math.abs(v.panY) < 0.008) {
    return { zoom: 1, panX: 0, panY: 0 };
  }
  return {
    zoom: zoom <= 1.005 ? 1 : zoom,
    panX: Math.min(maxPanX, Math.max(-maxPanX, v.panX)),
    panY: Math.min(maxPanY, Math.max(-maxPanY, v.panY)),
  };
}

/**
 * Zooms smoothly around a normalized `[0..1, 0..1]` anchor point on the remote desktop
 * while simultaneously applying free 2D canvas pan `(midDxPx, midDyPx)` across the viewport.
 */
export function pinchZoomAround(
  prev: ViewportTransform,
  nextRawZoom: number,
  anchorNx: number,
  anchorNy: number,
  midDxPx: number,
  midDyPx: number,
  boxWidth: number,
  boxHeight: number,
  wrapWidth = 0,
  wrapHeight = 0
): ViewportTransform {
  const z0 = Math.max(1, prev.zoom);
  const z1 = Math.min(5, Math.max(1, nextRawZoom));
  const ax = Math.min(1, Math.max(0, anchorNx)) - 0.5;
  const ay = Math.min(1, Math.max(0, anchorNy)) - 0.5;
  const dSx = midDxPx / Math.max(1, boxWidth);
  const dSy = midDyPx / Math.max(1, boxHeight);
  const panX1 = (z0 / z1) * (ax + prev.panX) + dSx / z1 - ax;
  const panY1 = (z0 / z1) * (ay + prev.panY) + dSy / z1 - ay;
  return clampViewport({ zoom: z1, panX: panX1, panY: panY1 }, boxWidth, boxHeight, wrapWidth, wrapHeight);
}

/**
 * Converts client screen coordinates over the un-transformed 16:9 stageBox into normalized
 * `[0..1, 0..1]` coordinates on the remote desktop, accurately inverting current zoom & pan.
 */
export function clientToRemoteNorm(
  clientX: number,
  clientY: number,
  stageRect: DOMRect,
  vp: ViewportTransform,
  rotated90 = false
): { nx: number; ny: number } {
  let sx: number;
  let sy: number;
  if (rotated90) {
    // Under CSS `rotate(90deg)`, visual +X maps along screen +Y and visual +Y maps along screen -X (right-to-left)
    sx = (clientY - stageRect.top) / Math.max(1, stageRect.height);
    sy = (stageRect.right - clientX) / Math.max(1, stageRect.width);
  } else {
    sx = (clientX - stageRect.left) / Math.max(1, stageRect.width);
    sy = (clientY - stageRect.top) / Math.max(1, stageRect.height);
  }
  const nx = 0.5 + (sx - 0.5) / vp.zoom - vp.panX;
  const ny = 0.5 + (sy - 0.5) / vp.zoom - vp.panY;
  return {
    nx: Math.min(1, Math.max(0, nx)),
    ny: Math.min(1, Math.max(0, ny)),
  };
}

/**
 * Computes isotropic (1:1 equal physical speed in X and Y) KuKu-Remote trackpad acceleration:
 * - Moving 1mm horizontally and 1mm vertically moves the exact same distance in remote pixels
 *   and on-screen visual distance, eliminating vertical drag/sluggishness on portrait phones.
 * - Micro finger movements stay 1:1 for razor-sharp clicks; brisk flicks accelerate smoothly.
 */
export function computeTrackpadDelta(
  dxPx: number,
  dyPx: number,
  stageWidth: number,
  stageHeight: number,
  zoom: number,
  sensitivity = 1.28,
  rotated90 = false,
  remoteAspect = 16 / 9
): { dnx: number; dny: number } {
  const lx = rotated90 ? dyPx : dxPx;
  const ly = rotated90 ? -dxPx : dyPx;
  const speed = Math.hypot(lx, ly);
  const accel = 0.96 + Math.min(2.55, speed * 0.092);
  const effScale = (sensitivity * accel) / Math.max(1, zoom * 0.85);
  const viewW = Math.max(240, rotated90 ? stageHeight : stageWidth);
  const viewH = Math.max(240, rotated90 ? stageWidth : stageHeight);
  const baseSpan = Math.min(viewW, viewH);
  const aspect = Math.min(3.5, Math.max(0.4, remoteAspect || 16 / 9));
  const sqrtAspect = Math.sqrt(aspect);
  return {
    dnx: (lx * effScale) / (baseSpan * sqrtAspect),
    dny: (ly * effScale * sqrtAspect) / baseSpan,
  };
}

/**
 * Auto-pans a zoomed viewport smoothly whenever the virtual trackpad cursor nears the visible
 * edges of the full-screen viewport container — accounting for full-bleed portrait expansion
 * where `wrapHeight` may already reveal more of `boxHeight * zoom`.
 */
export function autoPanForCursor(
  cursorNx: number,
  cursorNy: number,
  vp: ViewportTransform,
  boxWidth = 0,
  boxHeight = 0,
  wrapWidth = 0,
  wrapHeight = 0
): ViewportTransform {
  if (vp.zoom <= 1.005 && Math.abs(vp.panX) < 0.008 && Math.abs(vp.panY) < 0.008) {
    return vp;
  }
  // Unclamped visible half-span of `wrap` in normalized [0..1] remote desktop coordinates.
  // Never clamp to 0.5 before checking bounds: in portrait mode (`wrapHeight > boxHeight * zoom`),
  // clamping to 0.5 previously disabled ALL vertical follow even when `panY` or keyboard/HUD offsets
  // placed top/bottom edges of the canvas outside the visible viewport!
  const rawHalfVisX =
    boxWidth > 0 && wrapWidth > 0
      ? wrapWidth / (2 * boxWidth * vp.zoom)
      : 0.5 / vp.zoom;
  const rawHalfVisY =
    boxHeight > 0 && wrapHeight > 0
      ? wrapHeight / (2 * boxHeight * vp.zoom)
      : 0.5 / vp.zoom;

  const safeHalfX = Math.max(0.035, rawHalfVisX * 0.84);
  const safeHalfY = Math.max(0.035, rawHalfVisY * 0.80);

  const viewCenterX = 0.5 - vp.panX;
  const viewCenterY = 0.5 - vp.panY;
  let nextCenterX = viewCenterX;
  let nextCenterY = viewCenterY;

  if (safeHalfX < 0.5 || Math.abs(vp.panX) > 0.005) {
    const minX = viewCenterX - safeHalfX;
    const maxX = viewCenterX + safeHalfX;
    if (cursorNx < minX) nextCenterX -= minX - cursorNx;
    else if (cursorNx > maxX) nextCenterX += cursorNx - maxX;
  }

  if (safeHalfY < 0.5 || Math.abs(vp.panY) > 0.005) {
    const minY = viewCenterY - safeHalfY;
    const maxY = viewCenterY + safeHalfY;
    if (cursorNy < minY) nextCenterY -= minY - cursorNy;
    else if (cursorNy > maxY) nextCenterY += cursorNy - maxY;
  }

  if (nextCenterX === viewCenterX && nextCenterY === viewCenterY) return vp;
  return clampViewport(
    {
      zoom: vp.zoom,
      panX: 0.5 - nextCenterX,
      panY: 0.5 - nextCenterY,
    },
    boxWidth,
    boxHeight,
    wrapWidth,
    wrapHeight
  );
}

/**
 * Normalizes browser `WheelEvent` deltas across macOS trackpads (`deltaMode=0`),
 * Windows discrete mouse wheels (`deltaMode=0` 100/120px ticks or `deltaMode=1` lines),
 * and high-DPI scroll wheels so scrolling feels natural without sluggishness or overshooting.
 */
export function normalizeDesktopWheel(e: {
  deltaMode: number;
  deltaX: number;
  deltaY: number;
}): { lineUnits: boolean; dx: number; dy: number } {
  if (e.deltaMode === 1) {
    return {
      lineUnits: true,
      dx: -e.deltaX * 2.5,
      dy: -e.deltaY * 2.5,
    };
  }
  if (e.deltaMode === 2) {
    return {
      lineUnits: true,
      dx: -e.deltaX * 10,
      dy: -e.deltaY * 10,
    };
  }
  const scale = 1.15;
  return {
    lineUnits: false,
    dx: Math.max(-420, Math.min(420, -e.deltaX * scale)),
    dy: Math.max(-420, Math.min(420, -e.deltaY * scale)),
  };
}
