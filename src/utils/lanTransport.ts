import type { ConnectedHostView, TransportPathKind } from "../types/remote";

export type TranslateFn = (key: string, params?: Record<string, string | number>) => string;

/**
 * Returns true when `rawAddr` is a direct local LAN endpoint (RFC1918 private IPv4, loopback,
 * link-local, `.local` mDNS, or non-overlay LAN ULA `fd00::/8`, including `udp://192.168.x.x:port`
 * and direct `ws://192.168.x.x:port`). Relay URLs (`/v1/relay`, `/v1/self-relay`) and CGNAT/SD-WAN
 * overlays (`100.64.0.0/10`, `fd7a:115c::/32`) return false.
 */
export function isLanEndpointAddr(rawAddr: string | undefined | null): boolean {
  if (!rawAddr) return false;
  const trimmed = rawAddr.trim().toLowerCase();
  if (!trimmed) return false;
  if (
    trimmed.includes("/v1/relay") ||
    trimmed.includes("/v1/self-relay") ||
    trimmed.includes("kukuvm.com")
  ) {
    return false;
  }
  const withoutScheme = trimmed
    .replace(/^udp:\/\//, "")
    .replace(/^wss?:\/\//, "")
    .replace(/^https?:\/\//, "");
  const authority = (withoutScheme.split(/[/?]/)[0] ?? "").trim();
  if (!authority) return false;

  let host = authority;
  if (host.startsWith("[")) {
    const end = host.indexOf("]");
    if (end > 1) {
      host = host.slice(1, end);
    }
  } else {
    const lastColon = host.lastIndexOf(":");
    if (lastColon > 0 && host.indexOf(":") === lastColon) {
      host = host.slice(0, lastColon);
    }
  }

  if (
    host === "localhost" ||
    host === "::1" ||
    host.endsWith(".local") ||
    host.startsWith("127.") ||
    host.startsWith("10.") ||
    host.startsWith("192.168.") ||
    host.startsWith("169.254.") ||
    host.startsWith("fe80:")
  ) {
    return true;
  }
  if (host.startsWith("fd7a:115c:")) {
    return false;
  }
  if (host.startsWith("fc") || host.startsWith("fd")) {
    return true;
  }
  const m172 = /^172\.(\d{1,3})\./.exec(host);
  if (m172) {
    const second = Number(m172[1]);
    if (second >= 16 && second <= 31) return true;
  }
  return false;
}

/**
 * Checks whether a connected host session is running directly on the local LAN (honoring both
 * native Rust physical-NIC / same-`/64` Global IPv6 `host.is_lan` detection and RFC1918/UDP address parsing).
 */
export function isHostOnLan(
  host:
    | Pick<ConnectedHostView, "addr" | "transport_kind" | "is_lan">
    | { addr?: string | null; transport_kind?: TransportPathKind | null; is_lan?: boolean | null }
    | null
    | undefined
): boolean {
  if (!host || host.transport_kind !== "direct_p2p") {
    return false;
  }
  if (host.is_lan === true) {
    return true;
  }
  return isLanEndpointAddr(host.addr);
}

/**
 * Normalizes a direct peer address for human-readable display (`"udp://192.168.1.6:17582"` -> `"192.168.1.6:17582"`).
 */
export function formatCleanPeerAddr(rawAddr: string | undefined | null): string {
  if (!rawAddr) return "";
  const trimmed = rawAddr.trim();
  if (!trimmed) return "";
  const withoutScheme = trimmed
    .replace(/^udp:\/\//i, "")
    .replace(/^wss?:\/\//i, "")
    .replace(/^https?:\/\//i, "");
  return (withoutScheme.split(/[/?]/)[0] ?? "").trim();
}

export function resolveStageTransportBadge(
  t: TranslateFn,
  host: Pick<ConnectedHostView, "addr" | "host_name" | "transport_kind" | "is_lan">,
  udpFastActive: boolean
): { label: string; tooltip: string; tone: "lan" | "p2p" | "udp" | "relay" } {
  const cleanAddr = formatCleanPeerAddr(host.addr) || host.addr || host.host_name;
  const isLan = isHostOnLan(host);

  if (host.transport_kind === "direct_p2p") {
    if (isLan) {
      return {
        label: udpFastActive ? t("stage.badgeLanUdp") : t("stage.badgeLanDirect"),
        tooltip: udpFastActive
          ? t("stage.transportTooltipLanUdp", { addr: cleanAddr })
          : t("stage.transportTooltipLan", { addr: cleanAddr }),
        tone: "lan",
      };
    }
    if (udpFastActive) {
      return {
        label: t("stage.badgeP2pUdp"),
        tooltip: t("stage.transportTooltipUdp", { addr: cleanAddr }),
        tone: "udp",
      };
    }
    return {
      label: t("stage.badgeP2pDirect"),
      tooltip: t("stage.transportTooltipP2p", { addr: cleanAddr }),
      tone: "p2p",
    };
  }

  if (udpFastActive) {
    return {
      label: t("stage.badgeRelayUdp"),
      tooltip: t("stage.transportTooltipRelayUdp"),
      tone: "relay",
    };
  }
  return {
    label: t("stage.badgeRelay"),
    tooltip:
      host.transport_kind === "self_hosted_relay"
        ? t("stage.transportTooltipSelfRelay")
        : t("stage.transportTooltipOfficialRelay"),
    tone: "relay",
  };
}

export function formatStageConnectionMode(
  t: TranslateFn,
  host: Pick<ConnectedHostView, "addr" | "transport_kind" | "is_lan">,
  udpFastActive: boolean
): string {
  const isLan = isHostOnLan(host);
  if (host.transport_kind === "direct_p2p") {
    if (isLan) {
      return udpFastActive ? t("kuku.signalDualChannelLanUdp") : t("stage.transportLanDirect");
    }
    return udpFastActive ? t("kuku.signalDualChannelP2pUdp") : t("stage.transportDirect");
  }
  if (udpFastActive) {
    return t("kuku.signalDualChannelRelayUdp");
  }
  if (host.transport_kind === "self_hosted_relay") {
    return t("hosts.pathSelfHosted");
  }
  return t("kuku.signalDualChannelRelay");
}
