import type { RemoteNodeKind } from "../types/remote";

/**
 * Full USB HID Usage Page 0x07 key table for KuKu-Remote-grade desktop & VM keyboard feel
 * (including numpad, function keys, navigation cluster, and smart Mac↔Win shortcut adaptation).
 */
const CODE_TO_HID: Record<string, number> = {
  KeyA: 0x04,
  KeyB: 0x05,
  KeyC: 0x06,
  KeyD: 0x07,
  KeyE: 0x08,
  KeyF: 0x09,
  KeyG: 0x0a,
  KeyH: 0x0b,
  KeyI: 0x0c,
  KeyJ: 0x0d,
  KeyK: 0x0e,
  KeyL: 0x0f,
  KeyM: 0x10,
  KeyN: 0x11,
  KeyO: 0x12,
  KeyP: 0x13,
  KeyQ: 0x14,
  KeyR: 0x15,
  KeyS: 0x16,
  KeyT: 0x17,
  KeyU: 0x18,
  KeyV: 0x19,
  KeyW: 0x1a,
  KeyX: 0x1b,
  KeyY: 0x1c,
  KeyZ: 0x1d,
  Digit1: 0x1e,
  Digit2: 0x1f,
  Digit3: 0x20,
  Digit4: 0x21,
  Digit5: 0x22,
  Digit6: 0x23,
  Digit7: 0x24,
  Digit8: 0x25,
  Digit9: 0x26,
  Digit0: 0x27,
  Enter: 0x28,
  NumpadEnter: 0x58,
  Escape: 0x29,
  Backspace: 0x2a,
  Tab: 0x2b,
  Space: 0x2c,
  Minus: 0x2d,
  Equal: 0x2e,
  BracketLeft: 0x2f,
  BracketRight: 0x30,
  Backslash: 0x31,
  Semicolon: 0x33,
  Quote: 0x34,
  Backquote: 0x35,
  Comma: 0x36,
  Period: 0x37,
  Slash: 0x38,
  CapsLock: 0x39,
  F1: 0x3a,
  F2: 0x3b,
  F3: 0x3c,
  F4: 0x3d,
  F5: 0x3e,
  F6: 0x3f,
  F7: 0x40,
  F8: 0x41,
  F9: 0x42,
  F10: 0x43,
  F11: 0x44,
  F12: 0x45,
  PrintScreen: 0x46,
  ScrollLock: 0x47,
  Pause: 0x48,
  Insert: 0x49,
  Home: 0x4a,
  PageUp: 0x4b,
  Delete: 0x4c,
  End: 0x4d,
  PageDown: 0x4e,
  ArrowRight: 0x4f,
  ArrowLeft: 0x50,
  ArrowDown: 0x51,
  ArrowUp: 0x52,
  NumLock: 0x53,
  NumpadDivide: 0x54,
  NumpadMultiply: 0x55,
  NumpadSubtract: 0x56,
  NumpadAdd: 0x57,
  Numpad1: 0x59,
  Numpad2: 0x5a,
  Numpad3: 0x5b,
  Numpad4: 0x5c,
  Numpad5: 0x5d,
  Numpad6: 0x5e,
  Numpad7: 0x5f,
  Numpad8: 0x60,
  Numpad9: 0x61,
  Numpad0: 0x62,
  NumpadDecimal: 0x63,
  IntlBackslash: 0x64,
  ContextMenu: 0x65,
  NumpadEqual: 0x67,
  F13: 0x68,
  F14: 0x69,
  F15: 0x6a,
  F16: 0x6b,
  F17: 0x6c,
  F18: 0x6d,
  F19: 0x6e,
  F20: 0x6f,
  F21: 0x70,
  F22: 0x71,
  F23: 0x72,
  F24: 0x73,
  AudioVolumeMute: 0x7f,
  VolumeMute: 0x7f,
  AudioVolumeUp: 0x80,
  VolumeUp: 0x80,
  AudioVolumeDown: 0x81,
  VolumeDown: 0x81,
  ControlLeft: 0xe0,
  ShiftLeft: 0xe1,
  AltLeft: 0xe2,
  MetaLeft: 0xe3,
  OSLeft: 0xe3,
  ControlRight: 0xe4,
  ShiftRight: 0xe5,
  AltRight: 0xe6,
  MetaRight: 0xe7,
  OSRight: 0xe7,
  MediaPlayPause: 0xe8,
  MediaTrackNext: 0xe9,
  MediaTrackPrevious: 0xea,
  BrightnessDown: 0xeb,
  BrightnessUp: 0xec,
  Eject: 0xed,
  Fn: 0xee,
  Globe: 0xee,
};

const KEY_OR_KEYCODE_FALLBACK: Record<string, [string, number]> = {
  Escape: ["Escape", 0x29],
  Esc: ["Escape", 0x29],
  Enter: ["Enter", 0x28],
  Tab: ["Tab", 0x2b],
  Backspace: ["Backspace", 0x2a],
  Delete: ["Delete", 0x4c],
  Insert: ["Insert", 0x49],
  Home: ["Home", 0x4a],
  End: ["End", 0x4d],
  PageUp: ["PageUp", 0x4b],
  PageDown: ["PageDown", 0x4e],
  ArrowRight: ["ArrowRight", 0x4f],
  ArrowLeft: ["ArrowLeft", 0x50],
  ArrowDown: ["ArrowDown", 0x51],
  ArrowUp: ["ArrowUp", 0x52],
  CapsLock: ["CapsLock", 0x39],
  NumLock: ["NumLock", 0x53],
  Clear: ["NumLock", 0x53],
  ScrollLock: ["ScrollLock", 0x47],
  ContextMenu: ["ContextMenu", 0x65],
  AudioVolumeMute: ["AudioVolumeMute", 0x7f],
  AudioVolumeUp: ["AudioVolumeUp", 0x80],
  AudioVolumeDown: ["AudioVolumeDown", 0x81],
  MediaPlayPause: ["MediaPlayPause", 0xe8],
  MediaTrackNext: ["MediaTrackNext", 0xe9],
  MediaTrackPrevious: ["MediaTrackPrevious", 0xea],
  BrightnessDown: ["BrightnessDown", 0xeb],
  BrightnessUp: ["BrightnessUp", 0xec],
  Eject: ["Eject", 0xed],
  Fn: ["Fn", 0xee],
  " ": ["Space", 0x2c],
  "-": ["Minus", 0x2d],
  "_": ["Minus", 0x2d],
  "=": ["Equal", 0x2e],
  "+": ["Equal", 0x2e],
  "[": ["BracketLeft", 0x2f],
  "{": ["BracketLeft", 0x2f],
  "]": ["BracketRight", 0x30],
  "}": ["BracketRight", 0x30],
  "\\": ["Backslash", 0x31],
  "|": ["Backslash", 0x31],
  ";": ["Semicolon", 0x33],
  ":": ["Semicolon", 0x33],
  "'": ["Quote", 0x34],
  '"': ["Quote", 0x34],
  "`": ["Backquote", 0x35],
  "~": ["Backquote", 0x35],
  ",": ["Comma", 0x36],
  "<": ["Comma", 0x36],
  ".": ["Period", 0x37],
  ">": ["Period", 0x37],
  "/": ["Slash", 0x38],
  "?": ["Slash", 0x38],
};

export function codeToHidUsage(code: string): number | undefined {
  return CODE_TO_HID[code];
}

/**
 * Resolves a DOM or native-bridged `KeyboardEvent` to `(canonicalCode, usbHidUsage)`, falling back
 * to `e.key` + `e.keyCode` + `e.location` whenever Android WebView IME blanked `e.code` (`""`).
 */
export function resolveKeyboardEventHid(e: {
  code?: string;
  key?: string;
  keyCode?: number;
  location?: number;
}): { code: string; usage: number } | undefined {
  const rawCode = e.code || "";
  if (rawCode) {
    const direct = CODE_TO_HID[rawCode];
    if (direct !== undefined) {
      return { code: rawCode, usage: direct };
    }
  }
  const key = e.key || "";
  const isRight = e.location === 2;
  if (key === "Meta" || key === "OS" || key === "Super" || key === "Win") {
    return isRight ? { code: "MetaRight", usage: 0xe7 } : { code: "MetaLeft", usage: 0xe3 };
  }
  if (key === "Control") {
    return isRight ? { code: "ControlRight", usage: 0xe4 } : { code: "ControlLeft", usage: 0xe0 };
  }
  if (key === "Alt") {
    return isRight ? { code: "AltRight", usage: 0xe6 } : { code: "AltLeft", usage: 0xe2 };
  }
  if (key === "Shift") {
    return isRight ? { code: "ShiftRight", usage: 0xe5 } : { code: "ShiftLeft", usage: 0xe1 };
  }
  if (key.length === 1) {
    const upper = key.toUpperCase();
    const cc = upper.charCodeAt(0);
    if (cc >= 65 && cc <= 90) {
      const c = `Key${upper}`;
      return { code: c, usage: CODE_TO_HID[c] };
    }
    if (cc >= 48 && cc <= 57) {
      const c = `Digit${upper}`;
      return { code: c, usage: CODE_TO_HID[c] };
    }
  }
  if (key.startsWith("F") && key.length <= 3) {
    const fn = Number(key.slice(1));
    if (Number.isInteger(fn) && fn >= 1 && fn <= 24) {
      const c = `F${fn}`;
      return { code: c, usage: CODE_TO_HID[c] };
    }
  }
  const fb = KEY_OR_KEYCODE_FALLBACK[key];
  if (fb) {
    return { code: fb[0], usage: fb[1] };
  }
  const kc = e.keyCode ?? 0;
  if (kc >= 65 && kc <= 90) {
    const c = `Key${String.fromCharCode(kc)}`;
    return { code: c, usage: CODE_TO_HID[c] };
  }
  if (kc >= 48 && kc <= 57) {
    const c = `Digit${String.fromCharCode(kc)}`;
    return { code: c, usage: CODE_TO_HID[c] };
  }
  if (kc === 91 || kc === 93 || kc === 224) {
    return isRight ? { code: "MetaRight", usage: 0xe7 } : { code: "MetaLeft", usage: 0xe3 };
  }
  if (kc === 18) return isRight ? { code: "AltRight", usage: 0xe6 } : { code: "AltLeft", usage: 0xe2 };
  if (kc === 17) return isRight ? { code: "ControlRight", usage: 0xe4 } : { code: "ControlLeft", usage: 0xe0 };
  if (kc === 16) return isRight ? { code: "ShiftRight", usage: 0xe5 } : { code: "ShiftLeft", usage: 0xe1 };
  if (kc === 9) return { code: "Tab", usage: 0x2b };
  if (kc === 27) return { code: "Escape", usage: 0x29 };
  if (kc === 13) return { code: "Enter", usage: 0x28 };
  if (kc === 8) return { code: "Backspace", usage: 0x2a };
  if (kc === 32) return { code: "Space", usage: 0x2c };
  return undefined;
}

export const HID_LOCK_CAPS_SYNC = 0x01;
export const HID_LOCK_CAPS_ON = 0x02;
export const HID_LOCK_NUM_SYNC = 0x04;
export const HID_LOCK_NUM_ON = 0x08;

export function keyboardEventModifiersMask(e: KeyboardEvent): number {
  let mask = 0;
  if (e.ctrlKey) mask |= 0x01;
  if (e.shiftKey) mask |= 0x02;
  if (e.altKey) mask |= 0x04;
  if (e.metaKey) mask |= 0x08;
  return mask;
}

export function isLocalMacClient(): boolean {
  if (typeof navigator === "undefined") return false;
  return /mac|iphone|ipad/i.test(navigator.platform || navigator.userAgent);
}

/**
 * Extracts authoritative keyboard lock state (`CapsLock` + desktop `NumLock`) for atomic
 * single-batch host reconciliation (`OP_INPUT_HID_KEY` optional 6th byte).
 * Note: macOS WebViews always report `getModifierState("NumLock") === false` even on full-size
 * numeric keypads, so `HID_LOCK_NUM_SYNC` is emitted strictly on non-Apple desktop clients.
 */
export function keyboardEventLockFlags(e: KeyboardEvent): number {
  let flags = HID_LOCK_CAPS_SYNC;
  if (typeof e.getModifierState === "function" && e.getModifierState("CapsLock")) {
    flags |= HID_LOCK_CAPS_ON;
  }
  if (!isLocalMacClient() && typeof e.getModifierState === "function") {
    flags |= HID_LOCK_NUM_SYNC;
    if (e.getModifierState("NumLock")) {
      flags |= HID_LOCK_NUM_ON;
    }
  }
  return flags;
}

/**
 * KuKu-Remote-style smart cross-OS shortcut adapter:
 * - Mac controlling Windows: maps Command (Meta) ↔ Ctrl so Cmd+C/V/X/A/Z/S/F/W/T work natively on Windows.
 * - Windows/Linux controlling macOS: maps Ctrl ↔ Command so Ctrl+C/V/X/A/Z/S/F/W/T work natively on macOS.
 */
export function adaptHidForTargetDesktop(
  usage: number,
  modifiers: number,
  targetKind: RemoteNodeKind,
  smartMacWinMap: boolean
): { usage: number; modifiers: number } {
  if (!smartMacWinMap) return { usage, modifiers };
  const localMac = isLocalMacClient();
  const shouldSwapCtrlMeta =
    (localMac && (targetKind === "windows_desktop" || targetKind === "linux_desktop")) ||
    (!localMac && targetKind === "mac_os_desktop");
  if (!shouldSwapCtrlMeta) return { usage, modifiers };

  let mappedUsage = usage;
  if (usage === 0xe3) mappedUsage = 0xe0;
  else if (usage === 0xe7) mappedUsage = 0xe4;
  else if (usage === 0xe0) mappedUsage = 0xe3;
  else if (usage === 0xe4) mappedUsage = 0xe7;

  const hasCtrl = (modifiers & 0x01) !== 0;
  const hasMeta = (modifiers & 0x08) !== 0;
  let mappedMods = modifiers & ~0x09;
  if (hasCtrl) mappedMods |= 0x08;
  if (hasMeta) mappedMods |= 0x01;

  return { usage: mappedUsage, modifiers: mappedMods };
}
