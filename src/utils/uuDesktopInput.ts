/**
 * UU-Remote-inspired Desktop Ergonomics Engine:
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

export function clampViewport(v: ViewportTransform): ViewportTransform {
  const zoom = Math.min(5, Math.max(1, v.zoom));
  if (zoom <= 1.005) {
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
 * Zooms smoothly around a normalized `[0..1, 0..1]` anchor point on the remote desktop
 * (plus optional screen-pixel pan delta `(midDxPx, midDyPx)`), matching UU Remote pinch feel.
 */
export function pinchZoomAround(
  prev: ViewportTransform,
  nextRawZoom: number,
  anchorNx: number,
  anchorNy: number,
  midDxPx: number,
  midDyPx: number,
  boxWidth: number,
  boxHeight: number
): ViewportTransform {
  const z0 = Math.max(1, prev.zoom);
  const z1 = Math.min(5, Math.max(1, nextRawZoom));
  if (z1 <= 1.005) {
    return { zoom: 1, panX: 0, panY: 0 };
  }
  const ax = Math.min(1, Math.max(0, anchorNx)) - 0.5;
  const ay = Math.min(1, Math.max(0, anchorNy)) - 0.5;
  const dSx = midDxPx / Math.max(1, boxWidth);
  const dSy = midDyPx / Math.max(1, boxHeight);
  const panX1 = (z0 / z1) * (ax + prev.panX) + dSx / z1 - ax;
  const panY1 = (z0 / z1) * (ay + prev.panY) + dSy / z1 - ay;
  return clampViewport({ zoom: z1, panX: panX1, panY: panY1 });
}

/**
 * Converts client screen coordinates over the un-transformed 16:9 stageBox into normalized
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
  sensitivity = 1.28
): { dnx: number; dny: number } {
  const speed = Math.hypot(dxPx, dyPx);
  const accel = 0.92 + Math.min(2.45, speed * 0.088);
  const effScale = (sensitivity * accel) / Math.max(1, zoom * 0.85);
  const refW = Math.max(260, stageWidth);
  const refH = Math.max(180, stageHeight);
  return {
    dnx: (dxPx * effScale) / refW,
    dny: (dyPx * effScale) / refH,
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
  if (vp.zoom <= 1.01) return vp;
  const halfVisX =
    boxWidth > 0 && wrapWidth > 0
      ? Math.min(0.5, wrapWidth / (2 * boxWidth * vp.zoom))
      : 0.5 / vp.zoom;
  const halfVisY =
    boxHeight > 0 && wrapHeight > 0
      ? Math.min(0.5, wrapHeight / (2 * boxHeight * vp.zoom))
      : 0.5 / vp.zoom;

  const viewCenterX = 0.5 - vp.panX;
  const viewCenterY = 0.5 - vp.panY;
  let nextCenterX = viewCenterX;
  let nextCenterY = viewCenterY;

  if (halfVisX < 0.495) {
    const marginX = halfVisX * 0.18;
    const minX = viewCenterX - halfVisX + marginX;
    const maxX = viewCenterX + halfVisX - marginX;
    if (cursorNx < minX) nextCenterX -= minX - cursorNx;
    else if (cursorNx > maxX) nextCenterX += cursorNx - maxX;
  }

  if (halfVisY < 0.495) {
    const marginY = halfVisY * 0.18;
    const minY = viewCenterY - halfVisY + marginY;
    const maxY = viewCenterY + halfVisY - marginY;
    if (cursorNy < minY) nextCenterY -= minY - cursorNy;
    else if (cursorNy > maxY) nextCenterY += cursorNy - maxY;
  }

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
  const scale = 1.15;
  return {
    lineUnits: false,
    dx: Math.max(-420, Math.min(420, -e.deltaX * scale)),
    dy: Math.max(-420, Math.min(420, -e.deltaY * scale)),
  };
}
