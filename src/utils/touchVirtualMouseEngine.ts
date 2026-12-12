import { clientToRemoteNorm, type ViewportTransform } from "./kukuDesktopInput.ts";

/**
 * Pure, zero-dependency geometry, physics & persistence engine for KuKu Remote's
 * Mobile Direct-Touch Virtual Mouse (Silent FAB -> Ergonomic Split-Wing Mouse -> 4-Way Wheel Cross).
 */

export const SILENT_FAB_SIZE_PX = 42;
export const MOUSE_BODY_WIDTH_PX = 104;
export const MOUSE_BODY_HEIGHT_PX = 120;
/** Pointer hotspot tip sits 26px to the left of `bodyLeft`. */
export const CURSOR_TIP_OFFSET_X_PX = -26;
/** Pointer hotspot tip sits 2px above `bodyTop`. */
export const CURSOR_TIP_OFFSET_Y_PX = -2;
export const CROSS_PAD_SIZE_PX = 132;
export const CROSS_PUCK_MAX_RADIUS_PX = 36;
export const CROSS_DEADZONE_PX = 5;
export const CROSS_AXIS_SNAP_DEG = 22;

export const TOUCH_VMOUSE_ENABLED_KEY = "kuku.remote.touchVirtualMouseEnabled.v1";
export const TOUCH_VMOUSE_LAYOUT_KEY = "kuku.remote.touchVirtualMouseLayout.v1";

export type VirtualMouseRect = Pick<
  DOMRect,
  "left" | "top" | "right" | "bottom" | "width" | "height"
>;

export interface VirtualMouseRatioPoint {
  xRatio: number;
  yRatio: number;
}

export interface VirtualMouseOrientationLayout {
  silent: VirtualMouseRatioPoint;
  expanded: VirtualMouseRatioPoint;
}

export interface TouchVirtualMouseSavedLayout {
  portrait: VirtualMouseOrientationLayout;
  landscape: VirtualMouseOrientationLayout;
}

export const DEFAULT_TOUCH_VMOUSE_LAYOUT: TouchVirtualMouseSavedLayout = {
  portrait: {
    silent: { xRatio: 0.88, yRatio: 0.48 },
    expanded: { xRatio: 0.72, yRatio: 0.44 },
  },
  landscape: {
    silent: { xRatio: 0.88, yRatio: 0.48 },
    expanded: { xRatio: 0.72, yRatio: 0.44 },
  },
};

export interface VirtualMouseContainerBounds {
  wrapWidth: number;
  wrapHeight: number;
  safeLeft: number;
  safeTop: number;
  safeRight: number;
  safeBottom: number;
  rightRailWidth: number;
  bottomBarHeight: number;
  stageOffsetLeft?: number;
  stageOffsetTop?: number;
}

export type WheelCrossDirection = "up" | "down" | "left" | "right" | "diagonal" | null;

export interface WheelCrossVector {
  puckX: number;
  puckY: number;
  wheelDx: number;
  wheelDy: number;
  activeDir: WheelCrossDirection;
}

export interface VirtualMouseEdgePanParams {
  bodyLeftPx: number;
  bodyTopPx: number;
  overflowDxPx?: number;
  overflowDyPx?: number;
  viewport: ViewportTransform;
  bounds: VirtualMouseContainerBounds;
  wrapRect?: VirtualMouseRect;
  stageRect?: VirtualMouseRect;
  cssRotated90?: boolean | 0 | 90 | -90;
}

function clamp01(v: number, fallback: number): number {
  if (!Number.isFinite(v)) return fallback;
  return Math.min(1, Math.max(0, v));
}

function normalizeZero(v: number): number {
  return Object.is(v, -0) ? 0 : v;
}

function getStorageSafe(): Storage | null {
  if (typeof window !== "undefined") {
    try {
      return window.localStorage ?? null;
    } catch {
      return null;
    }
  }
  if (typeof globalThis !== "undefined") {
    const desc = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
    if (desc && "value" in desc && desc.value) {
      return desc.value as Storage;
    }
  }
  return null;
}

export function loadTouchVirtualMouseEnabled(): boolean {
  try {
    const storage = getStorageSafe();
    if (!storage) return true;
    const raw = storage.getItem(TOUCH_VMOUSE_ENABLED_KEY);
    if (raw === null) return true;
    const trimmed = raw.trim().toLowerCase();
    if (trimmed === "false" || trimmed === "0") return false;
    if (trimmed === "true" || trimmed === "1") return true;
    return true;
  } catch {
    return true;
  }
}

export function saveTouchVirtualMouseEnabled(enabled: boolean): void {
  try {
    const storage = getStorageSafe();
    if (!storage) return;
    storage.setItem(TOUCH_VMOUSE_ENABLED_KEY, enabled ? "true" : "false");
  } catch {
    // Ignore storage quota or private-mode security errors.
  }
}

function sanitizeRatioPoint(
  candidate: Partial<VirtualMouseRatioPoint> | undefined,
  fallback: VirtualMouseRatioPoint
): VirtualMouseRatioPoint {
  return {
    xRatio:
      typeof candidate?.xRatio === "number"
        ? clamp01(candidate.xRatio, fallback.xRatio)
        : fallback.xRatio,
    yRatio:
      typeof candidate?.yRatio === "number"
        ? clamp01(candidate.yRatio, fallback.yRatio)
        : fallback.yRatio,
  };
}

function sanitizeOrientationLayout(
  candidate: Partial<VirtualMouseOrientationLayout> | undefined,
  fallback: VirtualMouseOrientationLayout
): VirtualMouseOrientationLayout {
  return {
    silent: sanitizeRatioPoint(candidate?.silent, fallback.silent),
    expanded: sanitizeRatioPoint(candidate?.expanded, fallback.expanded),
  };
}

export function loadTouchVirtualMouseLayout(): TouchVirtualMouseSavedLayout {
  try {
    const storage = getStorageSafe();
    if (!storage) {
      return structuredCloneLayout(DEFAULT_TOUCH_VMOUSE_LAYOUT);
    }
    const raw = storage.getItem(TOUCH_VMOUSE_LAYOUT_KEY);
    if (!raw) {
      return structuredCloneLayout(DEFAULT_TOUCH_VMOUSE_LAYOUT);
    }
    const parsed = JSON.parse(raw) as Partial<TouchVirtualMouseSavedLayout>;
    return {
      portrait: sanitizeOrientationLayout(
        parsed?.portrait,
        DEFAULT_TOUCH_VMOUSE_LAYOUT.portrait
      ),
      landscape: sanitizeOrientationLayout(
        parsed?.landscape,
        DEFAULT_TOUCH_VMOUSE_LAYOUT.landscape
      ),
    };
  } catch {
    return structuredCloneLayout(DEFAULT_TOUCH_VMOUSE_LAYOUT);
  }
}

export function saveTouchVirtualMouseLayout(layout: TouchVirtualMouseSavedLayout): void {
  try {
    const storage = getStorageSafe();
    if (!storage) return;
    const sanitized: TouchVirtualMouseSavedLayout = {
      portrait: sanitizeOrientationLayout(
        layout.portrait,
        DEFAULT_TOUCH_VMOUSE_LAYOUT.portrait
      ),
      landscape: sanitizeOrientationLayout(
        layout.landscape,
        DEFAULT_TOUCH_VMOUSE_LAYOUT.landscape
      ),
    };
    storage.setItem(TOUCH_VMOUSE_LAYOUT_KEY, JSON.stringify(sanitized));
  } catch {
    // Ignore storage quota or private-mode security errors.
  }
}

function structuredCloneLayout(
  src: TouchVirtualMouseSavedLayout
): TouchVirtualMouseSavedLayout {
  return {
    portrait: {
      silent: { ...src.portrait.silent },
      expanded: { ...src.portrait.expanded },
    },
    landscape: {
      silent: { ...src.landscape.silent },
      expanded: { ...src.landscape.expanded },
    },
  };
}

export function computeSilentClampRange(bounds: VirtualMouseContainerBounds): {
  minLeft: number;
  maxLeft: number;
  minTop: number;
  maxTop: number;
} {
  const pad = 6;
  const safeL = Math.max(0, bounds.safeLeft || 0);
  const safeT = Math.max(0, bounds.safeTop || 0);
  const safeR = Math.max(0, bounds.safeRight || 0);
  const safeB = Math.max(0, bounds.safeBottom || 0);
  const railW = Math.max(0, bounds.rightRailWidth || 0);
  const barH = Math.max(0, bounds.bottomBarHeight || 0);
  const wrapW = Math.max(SILENT_FAB_SIZE_PX, bounds.wrapWidth || 0);
  const wrapH = Math.max(SILENT_FAB_SIZE_PX, bounds.wrapHeight || 0);

  const minLeft = safeL + pad;
  const maxLeft = Math.max(minLeft, wrapW - safeR - railW - SILENT_FAB_SIZE_PX - pad);
  const minTop = safeT + pad;
  const maxTop = Math.max(minTop, wrapH - safeB - barH - SILENT_FAB_SIZE_PX - pad);
  return { minLeft, maxLeft, minTop, maxTop };
}

export function clampSilentButtonPos(
  leftPx: number,
  topPx: number,
  bounds: VirtualMouseContainerBounds
): { leftPx: number; topPx: number } {
  const { minLeft, maxLeft, minTop, maxTop } = computeSilentClampRange(bounds);
  return {
    leftPx: Math.min(maxLeft, Math.max(minLeft, Number.isFinite(leftPx) ? leftPx : maxLeft)),
    topPx: Math.min(maxTop, Math.max(minTop, Number.isFinite(topPx) ? topPx : minTop)),
  };
}

export function computeExpandedClampRange(bounds: VirtualMouseContainerBounds): {
  minLeft: number;
  maxLeft: number;
  minTop: number;
  maxTop: number;
} {
  const pad = 6;
  const safeL = Math.max(0, bounds.safeLeft || 0);
  const safeT = Math.max(0, bounds.safeTop || 0);
  const safeR = Math.max(0, bounds.safeRight || 0);
  const safeB = Math.max(0, bounds.safeBottom || 0);
  const railW = Math.max(0, bounds.rightRailWidth || 0);
  const barH = Math.max(0, bounds.bottomBarHeight || 0);
  const wrapW = Math.max(MOUSE_BODY_WIDTH_PX, bounds.wrapWidth || 0);
  const wrapH = Math.max(MOUSE_BODY_HEIGHT_PX, bounds.wrapHeight || 0);

  const stageOffL = Math.max(0, bounds.stageOffsetLeft ?? 0);
  const stageOffT = Math.max(0, bounds.stageOffsetTop ?? 0);

  // Keep both the 104x120 mouse body and its (-26, -2) top-left cursor tip inside safe glass,
  // while letting `(bodyLeftPx - 26, bodyTopPx - 2)` reach `(0, 0)` (or `(stageOffL, stageOffT)`)
  // whenever safeLeft/safeTop are 0.
  const minLeft = Math.max(safeL, stageOffL) + Math.abs(CURSOR_TIP_OFFSET_X_PX);
  const maxLeft = Math.max(minLeft, wrapW - safeR - railW - MOUSE_BODY_WIDTH_PX - pad);
  const minTop = Math.max(safeT, stageOffT) + Math.abs(CURSOR_TIP_OFFSET_Y_PX);
  const maxTop = Math.max(minTop, wrapH - safeB - barH - MOUSE_BODY_HEIGHT_PX - pad);
  return { minLeft, maxLeft, minTop, maxTop };
}

export function clampExpandedMousePos(
  bodyLeftPx: number,
  bodyTopPx: number,
  bounds: VirtualMouseContainerBounds
): { leftPx: number; topPx: number } {
  const { minLeft, maxLeft, minTop, maxTop } = computeExpandedClampRange(bounds);
  return {
    leftPx: Math.min(
      maxLeft,
      Math.max(minLeft, Number.isFinite(bodyLeftPx) ? bodyLeftPx : maxLeft)
    ),
    topPx: Math.min(
      maxTop,
      Math.max(minTop, Number.isFinite(bodyTopPx) ? bodyTopPx : minTop)
    ),
  };
}

export function ratioToSilentButtonPos(
  point: VirtualMouseRatioPoint,
  bounds: VirtualMouseContainerBounds
): { leftPx: number; topPx: number } {
  const { minLeft, maxLeft, minTop, maxTop } = computeSilentClampRange(bounds);
  const rx = clamp01(point.xRatio, DEFAULT_TOUCH_VMOUSE_LAYOUT.portrait.silent.xRatio);
  const ry = clamp01(point.yRatio, DEFAULT_TOUCH_VMOUSE_LAYOUT.portrait.silent.yRatio);
  return {
    leftPx: minLeft + rx * (maxLeft - minLeft),
    topPx: minTop + ry * (maxTop - minTop),
  };
}

export function silentButtonPosToRatio(
  leftPx: number,
  topPx: number,
  bounds: VirtualMouseContainerBounds
): VirtualMouseRatioPoint {
  const { minLeft, maxLeft, minTop, maxTop } = computeSilentClampRange(bounds);
  const clamped = clampSilentButtonPos(leftPx, topPx, bounds);
  const spanX = maxLeft - minLeft;
  const spanY = maxTop - minTop;
  return {
    xRatio: spanX > 0.5 ? clamp01((clamped.leftPx - minLeft) / spanX, 0.88) : 0.88,
    yRatio: spanY > 0.5 ? clamp01((clamped.topPx - minTop) / spanY, 0.48) : 0.48,
  };
}

export function ratioToExpandedMousePos(
  point: VirtualMouseRatioPoint,
  bounds: VirtualMouseContainerBounds
): { leftPx: number; topPx: number } {
  const { minLeft, maxLeft, minTop, maxTop } = computeExpandedClampRange(bounds);
  const rx = clamp01(point.xRatio, DEFAULT_TOUCH_VMOUSE_LAYOUT.portrait.expanded.xRatio);
  const ry = clamp01(point.yRatio, DEFAULT_TOUCH_VMOUSE_LAYOUT.portrait.expanded.yRatio);
  return {
    leftPx: minLeft + rx * (maxLeft - minLeft),
    topPx: minTop + ry * (maxTop - minTop),
  };
}

export function expandedMousePosToRatio(
  leftPx: number,
  topPx: number,
  bounds: VirtualMouseContainerBounds
): VirtualMouseRatioPoint {
  const { minLeft, maxLeft, minTop, maxTop } = computeExpandedClampRange(bounds);
  const clamped = clampExpandedMousePos(leftPx, topPx, bounds);
  const spanX = maxLeft - minLeft;
  const spanY = maxTop - minTop;
  return {
    xRatio: spanX > 0.5 ? clamp01((clamped.leftPx - minLeft) / spanX, 0.72) : 0.72,
    yRatio: spanY > 0.5 ? clamp01((clamped.topPx - minTop) / spanY, 0.44) : 0.44,
  };
}

function toRotDeg(rot: boolean | 0 | 90 | -90 | undefined): 0 | 90 | -90 {
  if (rot === -90) return -90;
  if (rot === 90 || rot === true) return 90;
  return 0;
}

/**
 * 1:1 exact linear translation for the center `=` toggle/move handle (Fig. 4),
 * compensating for CSS ±90-degree software landscape rotation.
 */
export function computeToggleMoveDelta(
  rawDxPx: number,
  rawDyPx: number,
  cssRotated90: boolean | 0 | 90 | -90
): { dx: number; dy: number } {
  const rotDeg = toRotDeg(cssRotated90);
  const dx = rotDeg === 90 ? rawDyPx : rotDeg === -90 ? -rawDyPx : rawDxPx;
  const dy = rotDeg === 90 ? -rawDxPx : rotDeg === -90 ? rawDxPx : rawDyPx;
  return {
    dx: normalizeZero(dx),
    dy: normalizeZero(dy),
  };
}

/**
 * Isotropic micro-accurate + brisk-accelerated palm touchpad translation (Fig. 5):
 * - Stays strictly `1:1 * pointerSpeed` when `speed <= 1.5px` for sub-pixel click targeting;
 * - Smoothly ramps up to `1.85x * clamp(pointerSpeed, 0.4, 3.0)` on brisk swipes.
 */
export function computePalmQuickDragDelta(
  rawDxPx: number,
  rawDyPx: number,
  pointerSpeed: number,
  cssRotated90: boolean | 0 | 90 | -90
): { dx: number; dy: number } {
  const rotDeg = toRotDeg(cssRotated90);
  const lx = rotDeg === 90 ? rawDyPx : rotDeg === -90 ? -rawDyPx : rawDxPx;
  const ly = rotDeg === 90 ? -rawDxPx : rotDeg === -90 ? rawDxPx : rawDyPx;
  const speed = Math.hypot(lx, ly);
  const baseSpeed = Math.min(
    3.0,
    Math.max(0.4, Number.isFinite(pointerSpeed) ? pointerSpeed : 1.0)
  );
  const rampInput = speed <= 1.5 ? 0 : Math.min(1, (speed - 1.5) / 18.0);
  const gain = baseSpeed * (1.0 + 0.85 * Math.pow(rampInput, 1.15));
  return {
    dx: normalizeZero(lx * gain),
    dy: normalizeZero(ly * gain),
  };
}

/**
 * Projects `(bodyLeftPx, bodyTopPx)` in `stageWrap` local coordinates to physical viewport
 * `(clientX, clientY)` at the cursor arrow's top-left tip (`CURSOR_TIP_OFFSET_X_PX`, `CURSOR_TIP_OFFSET_Y_PX`).
 */
export function resolveCursorTipClientPoint(
  bodyLeftPx: number,
  bodyTopPx: number,
  wrapRect: VirtualMouseRect,
  cssRotated90: boolean | 0 | 90 | -90
): { clientX: number; clientY: number } {
  const rotDeg = toRotDeg(cssRotated90);
  const tipLocalX = bodyLeftPx + CURSOR_TIP_OFFSET_X_PX;
  const tipLocalY = bodyTopPx + CURSOR_TIP_OFFSET_Y_PX;
  if (rotDeg === 90) {
    return {
      clientX: normalizeZero(wrapRect.right - tipLocalY),
      clientY: normalizeZero(wrapRect.top + tipLocalX),
    };
  }
  if (rotDeg === -90) {
    return {
      clientX: normalizeZero(wrapRect.left + tipLocalY),
      clientY: normalizeZero(wrapRect.bottom - tipLocalX),
    };
  }
  return {
    clientX: normalizeZero(wrapRect.left + tipLocalX),
    clientY: normalizeZero(wrapRect.top + tipLocalY),
  };
}

/**
 * Resolves the remote desktop normalized coordinate `(nx, ny)` in `[0..1]^2` directly under
 * the virtual mouse's top-left cursor tip, inverting zoom, pan, and CSS ±90° rotation.
 */
export function resolveCursorTipRemoteNorm(
  bodyLeftPx: number,
  bodyTopPx: number,
  wrapRect: VirtualMouseRect,
  stageRect: VirtualMouseRect,
  viewport: ViewportTransform,
  cssRotated90: boolean | 0 | 90 | -90
): { nx: number; ny: number } {
  const { clientX, clientY } = resolveCursorTipClientPoint(
    bodyLeftPx,
    bodyTopPx,
    wrapRect,
    cssRotated90
  );
  return clientToRemoteNorm(
    clientX,
    clientY,
    stageRect as DOMRect,
    viewport,
    cssRotated90
  );
}

function resolveLocalStageBox(
  bounds: VirtualMouseContainerBounds,
  wrapRect?: VirtualMouseRect,
  stageRect?: VirtualMouseRect,
  cssRotated90: boolean | 0 | 90 | -90 = false
): {
  stageLeft: number;
  stageTop: number;
  stageWidth: number;
  stageHeight: number;
} {
  const rotDeg = toRotDeg(cssRotated90);
  if (wrapRect && stageRect) {
    if (rotDeg === 90) {
      return {
        stageLeft: stageRect.top - wrapRect.top,
        stageTop: wrapRect.right - stageRect.right,
        stageWidth: Math.max(1, stageRect.height),
        stageHeight: Math.max(1, stageRect.width),
      };
    }
    if (rotDeg === -90) {
      return {
        stageLeft: wrapRect.bottom - stageRect.bottom,
        stageTop: stageRect.left - wrapRect.left,
        stageWidth: Math.max(1, stageRect.height),
        stageHeight: Math.max(1, stageRect.width),
      };
    }
    return {
      stageLeft: stageRect.left - wrapRect.left,
      stageTop: stageRect.top - wrapRect.top,
      stageWidth: Math.max(1, stageRect.width),
      stageHeight: Math.max(1, stageRect.height),
    };
  }
  return {
    stageLeft: Math.max(0, bounds.stageOffsetLeft ?? 0),
    stageTop: Math.max(0, bounds.stageOffsetTop ?? 0),
    stageWidth: Math.max(1, bounds.wrapWidth),
    stageHeight: Math.max(1, bounds.wrapHeight),
  };
}

/**
 * Elastic Edge Over-Pan:
 * Dynamically grants right/bottom (and safe-area left/top) viewport pan allowance so the remote
 * desktop's full `[0..1] x [0..1]` corners pan smoothly underneath the virtual mouse's top-left
 * cursor tip without the `104x120` mouse body ever leaving the physical touchable glass.
 */
export function computeVirtualMouseEdgePan(
  params: VirtualMouseEdgePanParams
): ViewportTransform {
  const {
    bodyLeftPx,
    bodyTopPx,
    overflowDxPx = 0,
    overflowDyPx = 0,
    viewport,
    bounds,
    wrapRect,
    stageRect,
    cssRotated90 = false,
  } = params;

  const zoom = Math.min(5, Math.max(1, viewport.zoom));
  const { stageLeft, stageTop, stageWidth, stageHeight } = resolveLocalStageBox(
    bounds,
    wrapRect,
    stageRect,
    cssRotated90
  );
  const stageRight = stageLeft + stageWidth;
  const stageBottom = stageTop + stageHeight;

  const { minLeft, maxLeft, minTop, maxTop } = computeExpandedClampRange(bounds);
  const minTipX = minLeft + CURSOR_TIP_OFFSET_X_PX;
  const maxTipX = maxLeft + CURSOR_TIP_OFFSET_X_PX;
  const minTipY = minTop + CURSOR_TIP_OFFSET_Y_PX;
  const maxTipY = maxTop + CURSOR_TIP_OFFSET_Y_PX;

  const railW = Math.max(0, bounds.rightRailWidth || 0);
  const barH = Math.max(0, bounds.bottomBarHeight || 0);

  // Only grant extra edge over-pan on axes where the clamped cursor tip cannot already
  // directly reach the stage edge (e.g. skip vertical over-pan at 1x when a 16:9 stage
  // is vertically letterboxed inside a tall portrait viewport).
  const rightGapPx = stageRight - maxTipX;
  const rightAllowanceX =
    rightGapPx > 0
      ? Math.max(
          (MOUSE_BODY_WIDTH_PX + railW + 32) / Math.max(1, stageWidth * zoom),
          (rightGapPx + 6) / Math.max(1, stageWidth * zoom)
        )
      : 0;

  const leftGapPx = minTipX - stageLeft;
  const leftAllowanceX =
    leftGapPx > 0 ? (leftGapPx + 4) / Math.max(1, stageWidth * zoom) : 0;

  const bottomGapPx = stageBottom - maxTipY;
  const bottomAllowanceY =
    bottomGapPx > 0
      ? Math.max(
          (MOUSE_BODY_HEIGHT_PX + barH + 28) / Math.max(1, stageHeight * zoom),
          (bottomGapPx + 6) / Math.max(1, stageHeight * zoom)
        )
      : 0;

  const topGapPx = minTipY - stageTop;
  const topAllowanceY =
    topGapPx > 0 ? (topGapPx + 4) / Math.max(1, stageHeight * zoom) : 0;

  const zoomBoundX = (zoom - 1) / (2 * zoom);
  const zoomBoundY = (zoom - 1) / (2 * zoom);

  const minPanX = -Math.min(0.92, zoomBoundX + rightAllowanceX);
  const maxPanX = Math.min(0.92, zoomBoundX + leftAllowanceX);
  const minPanY = -Math.min(0.92, zoomBoundY + bottomAllowanceY);
  const maxPanY = Math.min(0.92, zoomBoundY + topAllowanceY);

  let nextPanX = viewport.panX - overflowDxPx / Math.max(1, stageWidth * zoom);
  let nextPanY = viewport.panY - overflowDyPx / Math.max(1, stageHeight * zoom);

  // When already zoomed (> 1.005x), also gently follow the cursor tip if it crosses near the
  // visible container edges before the mouse body hits the physical clamp boundary.
  const clampedBody = clampExpandedMousePos(bodyLeftPx, bodyTopPx, bounds);
  if (zoom > 1.005) {
    const tipX = clampedBody.leftPx + CURSOR_TIP_OFFSET_X_PX;
    const tipY = clampedBody.topPx + CURSOR_TIP_OFFSET_Y_PX;
    const sx = (tipX - stageLeft) / Math.max(1, stageWidth);
    const sy = (tipY - stageTop) / Math.max(1, stageHeight);
    const nxUnclamped = 0.5 + (sx - 0.5) / zoom - nextPanX;
    const nyUnclamped = 0.5 + (sy - 0.5) / zoom - nextPanY;
    if (nxUnclamped > 1) {
      nextPanX -= nxUnclamped - 1;
    } else if (nxUnclamped < 0) {
      nextPanX += 0 - nxUnclamped;
    }
    if (nyUnclamped > 1) {
      nextPanY -= nyUnclamped - 1;
    } else if (nyUnclamped < 0) {
      nextPanY += 0 - nyUnclamped;
    }
  }

  nextPanX = Math.min(maxPanX, Math.max(minPanX, nextPanX));
  nextPanY = Math.min(maxPanY, Math.max(minPanY, nextPanY));

  const normZoom = zoom <= 1.005 ? 1 : zoom;
  if (
    normZoom === 1 &&
    Math.abs(nextPanX) < 0.002 &&
    Math.abs(nextPanY) < 0.002
  ) {
    return { zoom: 1, panX: 0, panY: 0 };
  }

  return {
    zoom: normZoom,
    panX: normalizeZero(nextPanX),
    panY: normalizeZero(nextPanY),
  };
}

/**
 * Resets temporary 1.0x edge over-pan back to `{ zoom: 1, panX: 0, panY: 0 }` upon collapsing
 * the virtual mouse to Silent State, while leaving user pinch-zoom (`zoom > 1.005`) intact.
 */
export function resetZoom1EdgePan(vp: ViewportTransform): ViewportTransform {
  if (vp.zoom <= 1.005) {
    return { zoom: 1, panX: 0, panY: 0 };
  }
  return vp;
}

/**
 * 4-Way Scroll Cross D-Pad joystick physics (Fig. 6):
 * - Compensates for `cssRotated90` software landscape rotation;
 * - Clamps puck deflection within `CROSS_PUCK_MAX_RADIUS_PX` (36px);
 * - Enforces `CROSS_DEADZONE_PX` (5px);
 * - Locks into pure vertical or horizontal scrolling within a +/-22deg corridor around the
 *   4 cardinal axes so vertical scrolling never wobbles horizontally;
 * - Outputs quadratic smooth scroll rates matching `sendRemoteWheel` sign conventions:
 *   Up (`puckY < 0`) -> `wheelDy > 0`, Down (`puckY > 0`) -> `wheelDy < 0`,
 *   Left (`puckX < 0`) -> `wheelDx > 0`, Right (`puckX > 0`) -> `wheelDx < 0`.
 */
export function computeWheelCrossVector(
  rawOffsetXPx: number,
  rawOffsetYPx: number,
  cssRotated90: boolean | 0 | 90 | -90
): WheelCrossVector {
  const rotDeg = toRotDeg(cssRotated90);
  const lx = normalizeZero(
    rotDeg === 90 ? rawOffsetYPx : rotDeg === -90 ? -rawOffsetYPx : rawOffsetXPx
  );
  const ly = normalizeZero(
    rotDeg === 90 ? -rawOffsetXPx : rotDeg === -90 ? rawOffsetXPx : rawOffsetYPx
  );
  const rawDist = Math.hypot(lx, ly);

  if (!Number.isFinite(rawDist) || rawDist <= 0) {
    return {
      puckX: 0,
      puckY: 0,
      wheelDx: 0,
      wheelDy: 0,
      activeDir: null,
    };
  }

  const clampedDist = Math.min(CROSS_PUCK_MAX_RADIUS_PX, rawDist);
  const scale = clampedDist / rawDist;
  let puckX = normalizeZero(lx * scale);
  let puckY = normalizeZero(ly * scale);

  if (clampedDist <= CROSS_DEADZONE_PX) {
    return {
      puckX,
      puckY,
      wheelDx: 0,
      wheelDy: 0,
      activeDir: null,
    };
  }

  const angleFromHorizontalDeg =
    Math.atan2(Math.abs(puckY), Math.abs(puckX)) * (180 / Math.PI);

  let ux: number;
  let uy: number;
  let activeDir: WheelCrossDirection;

  if (angleFromHorizontalDeg <= CROSS_AXIS_SNAP_DEG) {
    const signX = puckX < 0 ? -1 : 1;
    puckX = normalizeZero(signX * clampedDist);
    puckY = 0;
    ux = signX;
    uy = 0;
    activeDir = signX < 0 ? "left" : "right";
  } else if (angleFromHorizontalDeg >= 90 - CROSS_AXIS_SNAP_DEG) {
    const signY = puckY < 0 ? -1 : 1;
    puckX = 0;
    puckY = normalizeZero(signY * clampedDist);
    ux = 0;
    uy = signY;
    activeDir = signY < 0 ? "up" : "down";
  } else {
    ux = puckX / clampedDist;
    uy = puckY / clampedDist;
    activeDir = "diagonal";
  }

  const r = Math.min(
    1,
    Math.max(
      0,
      (clampedDist - CROSS_DEADZONE_PX) /
        Math.max(1, CROSS_PUCK_MAX_RADIUS_PX - CROSS_DEADZONE_PX)
    )
  );
  const rate = 1.8 * r + 6.8 * r * r;

  return {
    puckX,
    puckY,
    wheelDx: normalizeZero(-ux * rate),
    wheelDy: normalizeZero(-uy * rate),
    activeDir,
  };
}
