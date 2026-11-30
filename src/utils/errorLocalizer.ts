export type TranslateFn = (
  key: string,
  params?: Record<string, string | number>
) => string;

export function localizeRemoteError(err: unknown, t: TranslateFn): string {
  const raw = String(err ?? "").trim();
  if (!raw) return t("terminal.openFailed");
  if (raw.includes("PERM_TERMINAL_DISABLED")) {
    return t("terminal.errTerminalDisabled");
  }
  if (raw.includes("HOST_USER_NOT_LOGGED_IN")) {
    return t("terminal.errHostUserNotLoggedIn");
  }
  if (raw.includes("HOST_SCREEN_LOCKED")) {
    return t("terminal.errHostScreenLocked");
  }
  if (raw.includes("TERM_VERIFY_RATE_LIMITED")) {
    return t("terminal.errVerifyRateLimited");
  }
  if (raw.includes("TERM_VERIFY_FAILED")) {
    return t("terminal.errVerifyFailed");
  }
  if (raw.includes("PLATFORM_CAP_UNSUPPORTED")) {
    return t("terminal.errPlatformUnsupported");
  }
  if (raw.includes("SESSION_TERMINAL_LIMIT")) {
    return t("terminal.errSessionLimit");
  }
  if (raw.includes("VIRTUAL_DISPLAY_LIMIT_REACHED")) {
    return t("stage.errVirtualDisplayLimit");
  }
  if (raw.includes("VIRTUAL_DISPLAY_IDD_MISSING")) {
    return t("stage.errVirtualDisplayIddMissing");
  }
  if (
    raw.includes("VIRTUAL_DISPLAY_UNSUPPORTED") ||
    raw.includes("VIRTUAL_DISPLAY_DESKTOP_ONLY") ||
    raw.includes("VIRTUAL_DISPLAY_OS_UNSUPPORTED") ||
    raw.includes("VIRTUAL_DISPLAY_NO_FREE_OUTPUT") ||
    raw.includes("VIRTUAL_DISPLAY_XRANDR_MISSING") ||
    raw.includes("VIRTUAL_DISPLAY_X11_UNAVAILABLE")
  ) {
    return t("stage.errVirtualDisplayUnsupported");
  }
  if (raw.includes("VIRTUAL_DISPLAY_PHYSICAL_PROTECTED")) {
    return t("stage.errVirtualDisplayPhysicalProtected");
  }
  if (raw.includes("VIRTUAL_DISPLAY_NOT_FOUND")) {
    return t("stage.errVirtualDisplayNotFound");
  }
  if (
    raw.includes("VIRTUAL_DISPLAY_CREATE_FAILED") ||
    raw.includes("VIRTUAL_DISPLAY_REMOVE_FAILED") ||
    raw.includes("VIRTUAL_DISPLAY_ENABLE_FAILED")
  ) {
    return t("stage.errVirtualDisplayFailed");
  }
  return raw;
}
