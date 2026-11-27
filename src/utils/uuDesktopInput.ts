/**
 * UU-Remote-inspired Desktop Ergonomics Engine:
 * - Trackpad mode (mobile default): relative virtual cursor with natural acceleration curve,
 *   1-finger tap (left click), double-tap (double click), double-tap-and-drag (drag windows/select text),
 *   1-finger long-press or 2-finger tap (right click), 2-finger slide (smooth wheel scroll),
 *   2-finger pinch (1.0x–4.0x smooth viewport zoom), and edge auto-pan when zoomed.
 * - Direct Touch mode: tap/drag directly at finger position (zoom/pan aware), long-press right-click,
 *   2-finger pinch-to-zoom & pan.
 * - Desktop Native Mouse mode: zero-lag rAF-coalesced hover, instant click/drag, side buttons,
 *   and Pointer Lock relative mouse for 3D/FPS games.
 */

export type DesktopTouchMode = "trackpad" | "touch";

export interface ViewportTransform {
  zoom: number; // 1.0 .. 4.0
  panX: number; // -0.5*(zoom-1) .. +0.5*(zoom-1) in normalized stage width units
  panY: number; // -0.5*(zoom-1) .. +0.5*(zoom-1) in normalized stage height units
}

export const DEFAULT_VIEWPORT: ViewportTransform = {
  zoom: 1,
  panX: 0,
  panY: 0,
};

export function clampViewport(v: ViewportTransform): ViewportTransform {
  const zoom = Math.min(4, Math.max(1, v.zoom));
  if (zoom <= 1.001) {
    return { zoom: 1, panX: 0, panY: 0 };
  }
  const maxPan = (zoom - 1) / (2 * zoom);
  return {
    zoom,
    panX: Math.min(maxPan, Math.max(-maxPan, v.panX)),
    panY: Math.min(maxPan, Math.max(-maxPan, v.panY)),
  };
}

/**
 * Converts client screen coordinates over the un-transformed stage wrapper into normalized
 * `[0..1, 0..1]` coordinates on the remote desktop, accurately inverting current zoom & pan.
 */
export function clientToRemoteNorm(
  clientX: number,
  clientY: number,
  stageRect: DOMRect,
  vp: ViewportTransform
): { nx: number; ny: number } {
  const sx = (clientX - stageRect.left) / Math.max(1, stageRect.width);
  const sy = (clientY - stageRect.top) / Math.max(1, stageRect.height);
  const nx = 0.5 + (sx - 0.5) / vp.zoom - vp.panX;
  const ny = 0.5 + (sy - 0.5) / vp.zoom - vp.panY;
  return {
    nx: Math.min(1, Math.max(0, nx)),
    ny: Math.min(1, Math.max(0, ny)),
  };
}

/**
 * Computes UU-Remote-style trackpad acceleration:
 * - Micro finger movements stay 1:1 for razor-sharp clicks on tiny Windows/macOS UI elements.
 * - Brisk flicks accelerate smoothly so a single thumb sweep crosses a 2K/4K screen effortlessly.
 */
export function computeTrackpadDelta(
  dxPx: number,
  dyPx: number,
  stageWidth: number,
  stageHeight: number,
  zoom: number,
  sensitivity = 1.25
): { dnx: number; dny: number } {
  const speed = Math.hypot(dxPx, dyPx);
  const accel = 0.92 + Math.min(2.4, speed * 0.085);
  const effScale = (sensitivity * accel) / Math.max(1, zoom);
  return {
    dnx: (dxPx * effScale) / Math.max(240, stageWidth),
    dny: (dyPx * effScale) / Math.max(180, stageHeight),
  };
}

/**
 * Auto-pans a zoomed viewport smoothly whenever the virtual trackpad cursor enters the outer 12%
 * border of the currently visible window — identical to UU Remote's zoomed-in desktop navigation.
 */
export function autoPanForCursor(
  cursorNx: number,
  cursorNy: number,
  vp: ViewportTransform
): ViewportTransform {
  if (vp.zoom <= 1.01) return vp;
  const halfVisible = 0.5 / vp.zoom;
  const margin = halfVisible * 0.22;
  const viewCenterX = 0.5 - vp.panX;
  const viewCenterY = 0.5 - vp.panY;
  let nextCenterX = viewCenterX;
  let nextCenterY = viewCenterY;

  const minX = viewCenterX - halfVisible + margin;
  const maxX = viewCenterX + halfVisible - margin;
  if (cursorNx < minX) nextCenterX -= minX - cursorNx;
  else if (cursorNx > maxX) nextCenterX += cursorNx - maxX;

  const minY = viewCenterY - halfVisible + margin;
  const maxY = viewCenterY + halfVisible - margin;
  if (cursorNy < minY) nextCenterY -= minY - cursorNy;
  else if (cursorNy > maxY) nextCenterY += cursorNy - maxY;

  if (nextCenterX === viewCenterX && nextCenterY === viewCenterY) return vp;
  return clampViewport({
    zoom: vp.zoom,
    panX: 0.5 - nextCenterX,
    panY: 0.5 - nextCenterY,
  });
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
  // Pixel scrolling (macOS trackpad & Chromium smooth wheel)
  const scale = 1.15;
  return {
    lineUnits: false,
    dx: Math.max(-420, Math.min(420, -e.deltaX * scale)),
    dy: Math.max(-420, Math.min(420, -e.deltaY * scale)),
  };
}
