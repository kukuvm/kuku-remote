export const initDeviceCapabilities: (deviceType: string) => string;

export const configureHwDecoder: (
  width: number,
  height: number,
  maxFps: number,
  isHevc: boolean
) => number;

export const decodeAnnexBFrame: (
  annexB: Uint8Array,
  ptsUs: number,
  isKeyframe: boolean,
  isCodecConfig: boolean,
  isHevc: boolean
) => number;

export const stopHwDecoder: () => boolean;
export const getHwDecoderStats: () => string;

export const startScreenCapture: (
  width: number,
  height: number,
  fps: number,
  bitrateBps: number
) => number;

export const stopScreenCapture: () => boolean;
export const requestKeyFrame: () => number;
export const getScreenCaptureStats: () => string;

export const requestPcInputInjection: () => number;
export const queryPcInputInjectionStatus: () => number;
export const releasePcModifiers: () => boolean;
export const updatePcDisplayGeometry: (
  originX: number,
  originY: number,
  width: number,
  height: number,
  virtualLeft?: number,
  virtualTop?: number,
  virtualWidth?: number,
  virtualHeight?: number
) => boolean;
export const getPcInputStats: () => string;
