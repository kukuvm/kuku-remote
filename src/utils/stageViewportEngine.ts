/**
 * KuKu Remote 3-Layer Desktop Stage Viewport Engine (`StageViewportEngine`).
 *
 * Separates:
 * 1. `displayFrameSize` (available CSS viewport container in pixels)
 * 2. `contentSize` (remote stream resolution `frameW x frameH` in pixels)
 * 3. `scaleMode` (`adaptive` | `actual_1_1` | `custom`) + `customPhysicalScale` + pixel `panOffset`
 *
 * Guarantees exact `1:1` physical Retina/HiDPI pixel mapping (`renderedCssWidth = frameW / dpr`),
 * automatic point (`pixelated` / `gl.NEAREST`) vs linear (`gl.LINEAR`) sampling detection,
 * focal-point zoom anchoring, minimap viewport geometry, and locked-mouse 8% edge auto-push pan
 * with reverse displacement compensation.
 */

export type StageScaleMode = "adaptive" | "actual_1_1" | "custom";

export interface StagePanOffset {
  x: number;
  y: number;
}

export interface StageViewportState {
  scaleMode: StageScaleMode;
  customPhysicalScale: number;
  panOffset: StagePanOffset;
}

export interface StageViewportMetrics {
  displayWidth: number;
  displayHeight: number;
  frameWidth: number;
  frameHeight: number;
  dpr: number;
  scaleMode: StageScaleMode;
  logicalScale: number;
  effectivePhysicalScale: number;
  renderedCssWidth: number;
  renderedCssHeight: number;
  renderedLeft: number;
  renderedTop: number;
  maxPanX: number;
  maxPanY: number;
  panOffset: StagePanOffset;
  isOverflowing: boolean;
  isPixelated: boolean;
}

export interface EdgePushGlowState {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

export const STAGE_CUSTOM_SCALE_PRESETS: readonly number[] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

export const DEFAULT_STAGE_VIEWPORT_STATE: StageViewportState = {
  scaleMode: "adaptive",
  customPhysicalScale: 1.0,
  panOffset: { x: 0, y: 0 },
};

export function clampPhysicalScale(scale: number): number {
  if (!Number.isFinite(scale)) return 1.0;
  return Math.min(4.0, Math.max(0.25, Math.round(scale * 1000) / 1000));
}

export function isIntegerPhysicalScale(effectivePhysicalScale: number): boolean {
  if (!Number.isFinite(effectivePhysicalScale) || effectivePhysicalScale <= 0) return false;
  const nearestInt = Math.round(effectivePhysicalScale);
  return nearestInt >= 1 && Math.abs(effectivePhysicalScale - nearestInt) < 0.02;
}

export function clampStagePanOffset(
  pan: StagePanOffset,
  renderedCssWidth: number,
  renderedCssHeight: number,
  displayWidth: number,
  displayHeight: number
): { panOffset: StagePanOffset; maxPanX: number; maxPanY: number; isOverflowing: boolean } {
  const overflowX = Math.max(0, renderedCssWidth - displayWidth);
  const overflowY = Math.max(0, renderedCssHeight - displayHeight);
  const maxPanX = overflowX / 2;
  const maxPanY = overflowY / 2;
  const isOverflowing =
    renderedCssWidth > displayWidth + 2 || renderedCssHeight > displayHeight + 2;

  return {
    panOffset: {
      x: maxPanX > 0.5 ? Math.min(maxPanX, Math.max(-maxPanX, pan.x)) : 0,
      y: maxPanY > 0.5 ? Math.min(maxPanY, Math.max(-maxPanY, pan.y)) : 0,
    },
    maxPanX,
    maxPanY,
    isOverflowing,
  };
}

export function computeStageViewportMetrics(params: {
  displayWidth: number;
  displayHeight: number;
  frameWidth: number;
  frameHeight: number;
  dpr: number;
  state: StageViewportState;
  fitWindowResolution?: boolean;
  cssRotated90?: boolean | 0 | 90 | -90;
}): StageViewportMetrics {
  const displayWidth = Math.max(1, params.displayWidth || 1);
  const displayHeight = Math.max(1, params.displayHeight || 1);
  const frameWidth = Math.max(1, params.frameWidth || 1920);
  const frameHeight = Math.max(1, params.frameHeight || 1080);
  const dpr = Math.max(0.5, params.dpr || 1);
  const { state } = params;

  let renderedCssWidth: number;
  let renderedCssHeight: number;
  let logicalScale: number;

  if (state.scaleMode === "actual_1_1") {
    logicalScale = 1 / dpr;
    renderedCssWidth = frameWidth / dpr;
    renderedCssHeight = frameHeight / dpr;
  } else if (state.scaleMode === "custom") {
    const phys = clampPhysicalScale(state.customPhysicalScale);
    logicalScale = phys / dpr;
    renderedCssWidth = (frameWidth * phys) / dpr;
    renderedCssHeight = (frameHeight * phys) / dpr;
  } else {
    logicalScale = Math.min(displayWidth / frameWidth, displayHeight / frameHeight);
    renderedCssWidth = frameWidth * logicalScale;
    renderedCssHeight = frameHeight * logicalScale;
  }

  const effectivePhysicalScale = (renderedCssWidth * dpr) / frameWidth;
  const isPixelated = isIntegerPhysicalScale(effectivePhysicalScale);

  const clamped = clampStagePanOffset(
    state.scaleMode === "adaptive" ? { x: 0, y: 0 } : state.panOffset,
    renderedCssWidth,
    renderedCssHeight,
    displayWidth,
    displayHeight
  );

  const renderedLeft = (displayWidth - renderedCssWidth) / 2 + clamped.panOffset.x;
  const renderedTop = (displayHeight - renderedCssHeight) / 2 + clamped.panOffset.y;

  return {
    displayWidth,
    displayHeight,
    frameWidth,
    frameHeight,
    dpr,
    scaleMode: state.scaleMode,
    logicalScale,
    effectivePhysicalScale,
    renderedCssWidth,
    renderedCssHeight,
    renderedLeft,
    renderedTop,
    maxPanX: clamped.maxPanX,
    maxPanY: clamped.maxPanY,
    panOffset: clamped.panOffset,
    isOverflowing: clamped.isOverflowing,
    isPixelated,
  };
}

/**
 * Zooms to `nextPhysicalScale` in `custom` mode while keeping the remote pixel currently under
 * `(anchorViewX, anchorViewY)` (in `displayFrameSize` coordinates) stationary on screen.
 */
export function zoomStageAtAnchor(params: {
  prevMetrics: StageViewportMetrics;
  nextPhysicalScale: number;
  anchorViewX: number;
  anchorViewY: number;
}): StageViewportState {
  const { prevMetrics, anchorViewX, anchorViewY } = params;
  const nextScale = clampPhysicalScale(params.nextPhysicalScale);
  const nextW = (prevMetrics.frameWidth * nextScale) / prevMetrics.dpr;
  const nextH = (prevMetrics.frameHeight * nextScale) / prevMetrics.dpr;

  const anchorNx = Math.min(
    1,
    Math.max(0, (anchorViewX - prevMetrics.renderedLeft) / Math.max(1, prevMetrics.renderedCssWidth))
  );
  const anchorNy = Math.min(
    1,
    Math.max(0, (anchorViewY - prevMetrics.renderedTop) / Math.max(1, prevMetrics.renderedCssHeight))
  );

  // Maintain: renderedLeft' + anchorNx * nextW === anchorViewX
  // Since renderedLeft' = (displayW - nextW) / 2 + nextPanX:
  const rawPanX = anchorViewX - anchorNx * nextW - (prevMetrics.displayWidth - nextW) / 2;
  const rawPanY = anchorViewY - anchorNy * nextH - (prevMetrics.displayHeight - nextH) / 2;

  const clamped = clampStagePanOffset(
    { x: rawPanX, y: rawPanY },
    nextW,
    nextH,
    prevMetrics.displayWidth,
    prevMetrics.displayHeight
  );

  return {
    scaleMode: "custom",
    customPhysicalScale: nextScale,
    panOffset: clamped.panOffset,
  };
}

export function stepCustomPhysicalScale(currentScale: number, direction: 1 | -1): number {
  const s = clampPhysicalScale(currentScale);
  const step = s < 1.0 ? 0.125 : 0.25;
  if (direction > 0) {
    for (const preset of STAGE_CUSTOM_SCALE_PRESETS) {
      if (preset > s + 0.02) return preset;
    }
    return clampPhysicalScale(Math.round((s + step) * 100) / 100);
  }
  for (let i = STAGE_CUSTOM_SCALE_PRESETS.length - 1; i >= 0; i--) {
    const preset = STAGE_CUSTOM_SCALE_PRESETS[i];
    if (preset < s - 0.02) return preset;
  }
  return clampPhysicalScale(Math.round((s - step) * 100) / 100);
}

/**
 * Exact linear coordinate projection from client pointer position `(clientX, clientY)` to
 * normalized `[0..1, 0..1]` remote coordinates across `adaptive`, `actual_1_1`, and `custom`
 * scale modes with any `panOffset`.
 */
export function projectClientToStageNorm(params: {
  clientX: number;
  clientY: number;
  viewportClientLeft: number;
  viewportClientTop: number;
  viewportClientWidth: number;
  viewportClientHeight: number;
  metrics: StageViewportMetrics;
  cssRotated90?: boolean | 0 | 90 | -90;
}): { rawNx: number; rawNy: number; nx: number; ny: number } {
  const {
    clientX,
    clientY,
    viewportClientLeft,
    viewportClientTop,
    viewportClientWidth,
    viewportClientHeight,
    metrics,
    cssRotated90 = false,
  } = params;

  const rotDeg =
    cssRotated90 === -90 ? -90 : cssRotated90 === 90 || cssRotated90 === true ? 90 : 0;
  let localViewX: number;
  let localViewY: number;
  if (rotDeg === 90) {
    localViewX = clientY - viewportClientTop;
    localViewY = viewportClientLeft + viewportClientWidth - clientX;
  } else if (rotDeg === -90) {
    localViewX = viewportClientTop + viewportClientHeight - clientY;
    localViewY = clientX - viewportClientLeft;
  } else {
    localViewX = clientX - viewportClientLeft;
    localViewY = clientY - viewportClientTop;
  }

  const rawNx = (localViewX - metrics.renderedLeft) / Math.max(1, metrics.renderedCssWidth);
  const rawNy = (localViewY - metrics.renderedTop) / Math.max(1, metrics.renderedCssHeight);

  return {
    rawNx,
    rawNy,
    nx: Math.min(1, Math.max(0, rawNx)),
    ny: Math.min(1, Math.max(0, rawNy)),
  };
}

/**
 * Computes normalized `[0..1]` minimap viewport indicator rectangle for the currently visible
 * slice of the overflowing remote stage.
 */
export function computeMinimapViewportRect(metrics: StageViewportMetrics): {
  leftPct: number;
  topPct: number;
  widthPct: number;
  heightPct: number;
} {
  const visLeft = Math.max(0, Math.min(1, -metrics.renderedLeft / Math.max(1, metrics.renderedCssWidth)));
  const visTop = Math.max(0, Math.min(1, -metrics.renderedTop / Math.max(1, metrics.renderedCssHeight)));
  const visW = Math.min(
    1 - visLeft,
    Math.max(0.04, metrics.displayWidth / Math.max(1, metrics.renderedCssWidth))
  );
  const visH = Math.min(
    1 - visTop,
    Math.max(0.04, metrics.displayHeight / Math.max(1, metrics.renderedCssHeight))
  );
  return {
    leftPct: visLeft * 100,
    topPct: visTop * 100,
    widthPct: visW * 100,
    heightPct: visH * 100,
  };
}

/**
 * Converts a normalized `[0..1, 0..1]` click/drag position on the minimap into a clamped
 * `panOffset` centering that point inside `displayFrameSize`.
 */
export function minimapNormToPanOffset(
  targetNx: number,
  targetNy: number,
  metrics: StageViewportMetrics
): StagePanOffset {
  const nx = Math.min(1, Math.max(0, targetNx));
  const ny = Math.min(1, Math.max(0, targetNy));
  const rawPanX = (0.5 - nx) * metrics.renderedCssWidth;
  const rawPanY = (0.5 - ny) * metrics.renderedCssHeight;
  return clampStagePanOffset(
    { x: rawPanX, y: rawPanY },
    metrics.renderedCssWidth,
    metrics.renderedCssHeight,
    metrics.displayWidth,
    metrics.displayHeight
  ).panOffset;
}

function easeInQuad(depth: number): number {
  const c = Math.min(1, Math.max(0, depth));
  return c * c;
}

/**
 * Locked-mouse 8% outer hot-zone auto-push pan + reverse displacement compensation.
 *
 * `maxSpeed = 1200 px/s * easeInQuad(depth)`.
 * Returns updated `panOffset`, directional edge glow `[0..1]`, and reverse remote pixel
 * compensation `(compRemoteDx, compRemoteDy)` so remote cursor & canvas pan stay 1:1 locked to
 * content without drift.
 */
export function stepLockedEdgeAutoPan(params: {
  remoteCursorNx: number;
  remoteCursorNy: number;
  metrics: StageViewportMetrics;
  dtSec: number;
  maxSpeedPxPerSec?: number;
}): {
  nextPanOffset: StagePanOffset;
  compRemoteDx: number;
  compRemoteDy: number;
  glow: EdgePushGlowState;
  didPan: boolean;
} {
  const { remoteCursorNx, remoteCursorNy, metrics } = params;
  const dt = Math.min(0.05, Math.max(0, params.dtSec));
  const maxSpeed = params.maxSpeedPxPerSec ?? 1200;

  if (!metrics.isOverflowing || dt <= 0) {
    return {
      nextPanOffset: metrics.panOffset,
      compRemoteDx: 0,
      compRemoteDy: 0,
      glow: { left: 0, right: 0, top: 0, bottom: 0 },
      didPan: false,
    };
  }

  const viewX = metrics.renderedLeft + remoteCursorNx * metrics.renderedCssWidth;
  const viewY = metrics.renderedTop + remoteCursorNy * metrics.renderedCssHeight;

  const zoneW = Math.max(24, metrics.displayWidth * 0.08);
  const zoneH = Math.max(24, metrics.displayHeight * 0.08);

  let velPanX = 0;
  let velPanY = 0;
  let glowLeft = 0;
  let glowRight = 0;
  let glowTop = 0;
  let glowBottom = 0;

  if (metrics.maxPanX > 0.5) {
    if (viewX < zoneW && metrics.panOffset.x < metrics.maxPanX - 0.25) {
      const depth = Math.min(1, Math.max(0, (zoneW - viewX) / zoneW));
      glowLeft = depth;
      velPanX = maxSpeed * easeInQuad(depth);
    } else if (
      viewX > metrics.displayWidth - zoneW &&
      metrics.panOffset.x > -metrics.maxPanX + 0.25
    ) {
      const depth = Math.min(1, Math.max(0, (viewX - (metrics.displayWidth - zoneW)) / zoneW));
      glowRight = depth;
      velPanX = -maxSpeed * easeInQuad(depth);
    }
  }

  if (metrics.maxPanY > 0.5) {
    if (viewY < zoneH && metrics.panOffset.y < metrics.maxPanY - 0.25) {
      const depth = Math.min(1, Math.max(0, (zoneH - viewY) / zoneH));
      glowTop = depth;
      velPanY = maxSpeed * easeInQuad(depth);
    } else if (
      viewY > metrics.displayHeight - zoneH &&
      metrics.panOffset.y > -metrics.maxPanY + 0.25
    ) {
      const depth = Math.min(1, Math.max(0, (viewY - (metrics.displayHeight - zoneH)) / zoneH));
      glowBottom = depth;
      velPanY = -maxSpeed * easeInQuad(depth);
    }
  }

  if (velPanX === 0 && velPanY === 0) {
    return {
      nextPanOffset: metrics.panOffset,
      compRemoteDx: 0,
      compRemoteDy: 0,
      glow: { left: glowLeft, right: glowRight, top: glowTop, bottom: glowBottom },
      didPan: false,
    };
  }

  const clamped = clampStagePanOffset(
    {
      x: metrics.panOffset.x + velPanX * dt,
      y: metrics.panOffset.y + velPanY * dt,
    },
    metrics.renderedCssWidth,
    metrics.renderedCssHeight,
    metrics.displayWidth,
    metrics.displayHeight
  );

  const actualDPanX = clamped.panOffset.x - metrics.panOffset.x;
  const actualDPanY = clamped.panOffset.y - metrics.panOffset.y;
  const didPan = Math.abs(actualDPanX) > 0.01 || Math.abs(actualDPanY) > 0.01;

  // Reverse displacement compensation: advance remote cursor by `-actualDPan * (frame / renderedCss)`
  // so `viewPos = renderedPos + remoteNorm * renderedCss` remains stationary in the window while
  // the remote cursor traverses the overflowing desktop 1:1 with the pan!
  const compRemoteDx = -actualDPanX * (metrics.frameWidth / Math.max(1, metrics.renderedCssWidth));
  const compRemoteDy = -actualDPanY * (metrics.frameHeight / Math.max(1, metrics.renderedCssHeight));

  return {
    nextPanOffset: clamped.panOffset,
    compRemoteDx,
    compRemoteDy,
    glow: {
      left: actualDPanX > 0.01 ? glowLeft : 0,
      right: actualDPanX < -0.01 ? glowRight : 0,
      top: actualDPanY > 0.01 ? glowTop : 0,
      bottom: actualDPanY < -0.01 ? glowBottom : 0,
    },
    didPan,
  };
}
