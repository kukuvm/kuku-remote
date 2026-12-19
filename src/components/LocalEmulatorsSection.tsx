import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  LoaderCircle,
  Play,
  RefreshCw,
  RotateCw,
  Smartphone,
  Square,
} from "lucide-react";

import { remoteApi } from "../api/remote";
import { useI18n } from "../i18n";
import {
  emulatorBrandOf,
  emulatorCaptureModeOf,
  isEmulatorTarget,
  type ConnectedHostView,
  type MeshNodeSummary,
  type RemoteTargetSummary,
} from "../types/remote";
import { Button } from "./ui/button";

export interface HostedEmulatorEntry {
  key: string;
  hostId: string;
  hostName: string;
  connectedHost: ConnectedHostView | null;
  cloudNode: MeshNodeSummary | null;
  target: RemoteTargetSummary;
}

function statusSortRank(status: string): number {
  if (status === "online" || status === "running") return 0;
  if (status === "starting" || status === "stopping") return 1;
  return 2;
}

function naturalInstanceSuffix(targetId: string): [number, string] {
  const seg = targetId.split(":").pop() ?? targetId;
  const num = Number(seg);
  if (Number.isFinite(num) && /^\d+$/.test(seg)) {
    return [num, seg];
  }
  return [Number.MAX_SAFE_INTEGER, seg];
}

/** Sorts hosted emulators with running instances first, then transitional, then stopped (natural index order). */
export function sortHostedEmulators(
  entries: HostedEmulatorEntry[]
): HostedEmulatorEntry[] {
  return [...entries].sort((a, b) => {
    const rankDiff = statusSortRank(a.target.status) - statusSortRank(b.target.status);
    if (rankDiff !== 0) return rankDiff;
    const [an, as] = naturalInstanceSuffix(a.target.id);
    const [bn, bs] = naturalInstanceSuffix(b.target.id);
    if (an !== bn) return an - bn;
    return as.localeCompare(bs);
  });
}

export function collectHostedEmulators(
  liveHosts: ConnectedHostView[],
  cloudNodes: MeshNodeSummary[],
  resolveDisplayName: (id: string, fallback: string) => string
): HostedEmulatorEntry[] {
  const seen = new Set<string>();
  const out: HostedEmulatorEntry[] = [];

  for (const host of liveHosts) {
    const hostLabel = resolveDisplayName(host.host_id, host.host_name);
    for (const tg of host.targets) {
      if (!isEmulatorTarget(tg)) continue;
      const key = `${host.host_id}:${tg.id}`;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push({
        key,
        hostId: host.host_id,
        hostName: hostLabel,
        connectedHost: host,
        cloudNode: null,
        target: tg,
      });
    }
  }

  for (const node of cloudNodes) {
    if (!node.online) continue;
    const hostLabel = resolveDisplayName(node.device_id, node.display_name);
    for (const tg of node.targets ?? []) {
      if (!isEmulatorTarget(tg)) continue;
      const key = `${node.device_id}:${tg.id}`;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push({
        key,
        hostId: node.device_id,
        hostName: hostLabel,
        connectedHost: null,
        cloudNode: node,
        target: tg,
      });
    }
  }

  return sortHostedEmulators(out);
}

interface PcEmulatorDrawerProps {
  entries: HostedEmulatorEntry[];
  expanded: boolean;
  onToggleExpanded: () => void;
  connecting: boolean;
  compact?: boolean;
  /** Render as a compact nested drawer tucked directly under a PC card. */
  nestedUnderCard?: boolean;
  onEnterConnectedEmulator: (hostId: string, target: RemoteTargetSummary) => void;
  onEnterCloudEmulator: (node: MeshNodeSummary, targetId: string) => void;
  onControlTarget: (
    hostId: string,
    targetId: string,
    action: "start" | "stop" | "blackout_on" | "blackout_off"
  ) => void;
  onEnsureCloudConnected?: (node: MeshNodeSummary) => Promise<ConnectedHostView | null>;
  onRefreshHosts?: () => void;
  onShowToast?: (msg: string) => void;
}

const CONFIRM_WINDOW_MS = 3000;

export function PcEmulatorDrawer({
  entries,
  expanded,
  onToggleExpanded,
  connecting,
  compact = false,
  nestedUnderCard = false,
  onEnterConnectedEmulator,
  onEnterCloudEmulator,
  onControlTarget,
  onEnsureCloudConnected,
  onRefreshHosts,
  onShowToast,
}: PcEmulatorDrawerProps) {
  const { t } = useI18n();
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [filterMode, setFilterMode] = useState<"all" | "running">("all");
  const [armedConfirm, setArmedConfirm] = useState<string | null>(null);
  const confirmTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (confirmTimerRef.current !== null) {
        window.clearTimeout(confirmTimerRef.current);
      }
    };
  }, []);

  const sortedEntries = useMemo(() => sortHostedEmulators(entries), [entries]);
  const runningCount = useMemo(
    () =>
      sortedEntries.filter(
        (e) =>
          e.target.status === "online" ||
          e.target.status === "running" ||
          e.target.status === "starting"
      ).length,
    [sortedEntries]
  );

  const visibleEntries = useMemo(() => {
    if (filterMode !== "running" || sortedEntries.length <= 3) {
      return sortedEntries;
    }
    return sortedEntries.filter(
      (e) =>
        e.target.status === "online" ||
        e.target.status === "running" ||
        e.target.status === "starting"
    );
  }, [filterMode, sortedEntries]);

  if (sortedEntries.length === 0) {
    return null;
  }

  const armOrExecuteConfirm = (
    confirmId: string,
    onConfirmed: () => void
  ) => {
    if (armedConfirm === confirmId) {
      if (confirmTimerRef.current !== null) {
        window.clearTimeout(confirmTimerRef.current);
        confirmTimerRef.current = null;
      }
      setArmedConfirm(null);
      onConfirmed();
      return;
    }
    if (confirmTimerRef.current !== null) {
      window.clearTimeout(confirmTimerRef.current);
    }
    setArmedConfirm(confirmId);
    confirmTimerRef.current = window.setTimeout(() => {
      setArmedConfirm(null);
      confirmTimerRef.current = null;
    }, CONFIRM_WINDOW_MS);
  };

  const executeLifecycle = async (
    item: HostedEmulatorEntry,
    action: "start" | "stop" | "restart"
  ) => {
    const actionKey = `${item.key}:${action}`;
    setBusyKey(actionKey);
    try {
      let hostId = item.connectedHost?.host_id ?? null;
      if (!hostId && item.cloudNode) {
        if (onEnsureCloudConnected) {
          onShowToast?.(t("emulator.autoConnectingHostToast"));
          const conn = await onEnsureCloudConnected(item.cloudNode);
          hostId = conn?.host_id ?? null;
        } else {
          // Fallback: enter cloud emulator flow when silent auto-connect callback isn't wired
          onEnterCloudEmulator(item.cloudNode, item.target.id);
          return;
        }
      }
      if (!hostId) {
        return;
      }
      if (action === "restart") {
        await remoteApi.hostPowerControl(hostId, item.target.id, "reboot");
        onShowToast?.(t("emulator.restartingToast", { name: item.target.name }));
        onRefreshHosts?.();
      } else if (action === "start") {
        if (item.connectedHost) {
          onControlTarget(hostId, item.target.id, "start");
        } else {
          await remoteApi.controlRemoteTarget(hostId, item.target.id, "start");
          onRefreshHosts?.();
        }
        onShowToast?.(t("emulator.startingToast", { name: item.target.name }));
      } else {
        if (item.connectedHost) {
          onControlTarget(hostId, item.target.id, "stop");
        } else {
          await remoteApi.controlRemoteTarget(hostId, item.target.id, "stop");
          onRefreshHosts?.();
        }
        onShowToast?.(t("emulator.stoppingToast", { name: item.target.name }));
      }
    } catch (err) {
      onShowToast?.(String(err));
    } finally {
      window.setTimeout(() => setBusyKey(null), 500);
    }
  };

  const badgeLabel =
    runningCount > 0
      ? t("emulator.pcBadgeSummary", {
          running: runningCount,
          total: sortedEntries.length,
        })
      : t("emulator.pcBadgeAllStopped", { total: sortedEntries.length });

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 6,
        marginTop: nestedUnderCard ? 4 : 0,
        marginBottom: nestedUnderCard ? 2 : compact ? 0 : 8,
      }}
      onClick={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        aria-expanded={expanded}
        onClick={(e) => {
          e.stopPropagation();
          onToggleExpanded();
        }}
        className="flex w-full items-center justify-between gap-2 rounded-lg border bg-muted/35 px-3 py-2 text-left text-xs font-medium text-foreground transition-colors hover:bg-muted/65"
        style={{ cursor: "pointer" }}
      >
        <div className="flex min-w-0 items-center gap-2">
          <Smartphone className="size-3.5 shrink-0 text-primary" aria-hidden="true" />
          <span className="truncate font-semibold">{badgeLabel}</span>
          {runningCount > 0 && (
            <span
              className="inline-block size-2 shrink-0 rounded-full bg-emerald-500"
              aria-hidden="true"
            />
          )}
        </div>
        <ChevronDown
          className={`size-4 shrink-0 text-muted-foreground transition-transform duration-150 ${
            expanded ? "rotate-180" : ""
          }`}
          aria-hidden="true"
        />
      </button>

      {expanded && (
        <div
          className="rounded-lg border bg-background/70 p-2"
          style={{ display: "flex", flexDirection: "column", gap: 6 }}
        >
          {sortedEntries.length > 3 && (
            <div className="flex items-center justify-between gap-2 px-0.5">
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => setFilterMode("all")}
                  className={`rounded-full px-2.5 py-0.5 text-[11px] font-medium transition-colors ${
                    filterMode === "all"
                      ? "bg-primary text-primary-foreground"
                      : "bg-muted/60 text-muted-foreground hover:text-foreground"
                  }`}
                >
                  {t("emulator.filterAll", { count: sortedEntries.length })}
                </button>
                <button
                  type="button"
                  onClick={() => setFilterMode("running")}
                  className={`rounded-full px-2.5 py-0.5 text-[11px] font-medium transition-colors ${
                    filterMode === "running"
                      ? "bg-emerald-600 text-white"
                      : "bg-muted/60 text-muted-foreground hover:text-foreground"
                  }`}
                >
                  {t("emulator.filterRunning", { count: runningCount })}
                </button>
              </div>
              {onRefreshHosts && (
                <button
                  type="button"
                  onClick={() => onRefreshHosts()}
                  className="inline-flex size-6 items-center justify-center rounded-md text-muted-foreground hover:bg-muted hover:text-foreground"
                  aria-label={t("desk.refresh")}
                >
                  <RefreshCw className="size-3.5" aria-hidden="true" />
                </button>
              )}
            </div>
          )}

          {visibleEntries.length === 0 ? (
            <div className="py-3 text-center text-xs text-muted-foreground">
              {t("emulator.noRunningFiltered")}
            </div>
          ) : (
            <div
              style={{
                display: "grid",
                gridTemplateColumns:
                  compact || nestedUnderCard
                    ? "1fr"
                    : "repeat(auto-fill, minmax(270px, 1fr))",
                gap: 6,
              }}
            >
              {visibleEntries.map((item) => {
                const { target } = item;
                const status = target.status;
                const isLive = status === "online" || status === "running";
                const isStarting = status === "starting" || status === "stopping";
                const brand = emulatorBrandOf(target);
                const capMode = emulatorCaptureModeOf(target);
                const supportsLifecycle = Boolean(
                  target.capabilities.android?.supports_vm_lifecycle
                );
                const rowBusy = busyKey !== null && busyKey.startsWith(item.key);
                const stopConfirmId = `${item.key}:stop`;
                const restartConfirmId = `${item.key}:restart`;
                const stopArmed = armedConfirm === stopConfirmId;
                const restartArmed = armedConfirm === restartConfirmId;

                const handleEnter = () => {
                  if (item.connectedHost) {
                    onEnterConnectedEmulator(item.connectedHost.host_id, target);
                  } else if (item.cloudNode) {
                    onEnterCloudEmulator(item.cloudNode, target.id);
                  }
                };

                return (
                  <div
                    key={item.key}
                    className="kr-vm-card"
                    role="button"
                    tabIndex={0}
                    onClick={handleEnter}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        handleEnter();
                      }
                    }}
                    style={{
                      display: "flex",
                      flexDirection: "column",
                      gap: 7,
                      padding: "8px 10px",
                      cursor: "pointer",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                      }}
                    >
                      <div style={{ minWidth: 0, flex: 1 }}>
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 5,
                            fontSize: 13,
                            fontWeight: 600,
                          }}
                        >
                          <span className="truncate">{target.name}</span>
                          <span
                            style={{
                              fontSize: 10,
                              padding: "1px 5px",
                              borderRadius: 999,
                              background:
                                "var(--surface-muted, rgba(127,127,127,0.12))",
                              color: "var(--text-secondary)",
                              flexShrink: 0,
                            }}
                          >
                            {brand}
                          </span>
                        </div>
                        <div
                          style={{
                            fontSize: 11,
                            color: "var(--text-muted)",
                            marginTop: 1,
                          }}
                          className="truncate"
                        >
                          {target.resolution[0]}×{target.resolution[1]}
                          {capMode === "wgc_fallback"
                            ? ` · ${t("emulator.modeWindowFallback")}`
                            : ""}
                        </div>
                      </div>
                      <span
                        className={`kr-status-pill ${
                          isLive || isStarting ? "online" : "offline"
                        }`}
                        style={{ flexShrink: 0, fontSize: 10.5 }}
                      >
                        {isLive
                          ? t("emulator.statusOnline")
                          : isStarting
                            ? t("emulator.statusStarting")
                            : t("emulator.statusStopped")}
                      </span>
                    </div>

                    {/* Visible on BOTH mobile and desktop, and for BOTH connected & cloud PCs */}
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 6,
                        flexWrap: "wrap",
                      }}
                      onClick={(e) => e.stopPropagation()}
                    >
                      <Button
                        type="button"
                        variant="default"
                        size="sm"
                        className="kr-btn primary"
                        style={{ flex: 1, height: 28, fontSize: 11.5 }}
                        disabled={connecting || rowBusy}
                        onClick={handleEnter}
                      >
                        {isLive
                          ? t("emulator.controlBtn")
                          : isStarting
                            ? t("emulator.statusStarting")
                            : t("emulator.coldStartControlBtn")}
                      </Button>

                      {supportsLifecycle && (item.connectedHost || item.cloudNode) && (
                        <Button
                          type="button"
                          variant={stopArmed ? "destructive" : "outline"}
                          size="sm"
                          className={`kr-btn ${stopArmed ? "danger" : ""}`}
                          style={{
                            height: 28,
                            fontSize: 11.5,
                            gap: 4,
                            padding: "0 9px",
                          }}
                          disabled={connecting || rowBusy || isStarting}
                          onClick={() => {
                            if (isLive) {
                              armOrExecuteConfirm(stopConfirmId, () => {
                                void executeLifecycle(item, "stop");
                              });
                            } else {
                              void executeLifecycle(item, "start");
                            }
                          }}
                        >
                          {rowBusy || isStarting ? (
                            <LoaderCircle
                              className="size-3 animate-spin"
                              aria-hidden="true"
                            />
                          ) : isLive ? (
                            <Square className="size-2.5" aria-hidden="true" />
                          ) : (
                            <Play className="size-2.5" aria-hidden="true" />
                          )}
                          <span>
                            {isLive
                              ? stopArmed
                                ? t("emulator.confirmStopTapAgain")
                                : t("hosts.stopTarget")
                              : t("hosts.startTarget")}
                          </span>
                        </Button>
                      )}

                      {supportsLifecycle &&
                        (item.connectedHost || item.cloudNode) &&
                        isLive && (
                          <Button
                            type="button"
                            variant={restartArmed ? "destructive" : "outline"}
                            size="sm"
                            className={`kr-btn ${restartArmed ? "danger" : ""}`}
                            style={{
                              height: 28,
                              fontSize: 11.5,
                              gap: 4,
                              padding: "0 8px",
                            }}
                            disabled={connecting || rowBusy || isStarting}
                            aria-label={t("emulator.restartBtn")}
                            title={t("emulator.restartBtn")}
                            onClick={() =>
                              armOrExecuteConfirm(restartConfirmId, () => {
                                void executeLifecycle(item, "restart");
                              })
                            }
                          >
                            <RotateCw className="size-3" aria-hidden="true" />
                            {restartArmed && (
                              <span>{t("emulator.confirmRestartTapAgain")}</span>
                            )}
                          </Button>
                        )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

interface LocalEmulatorsSectionProps {
  entries: HostedEmulatorEntry[];
  connecting: boolean;
  compact?: boolean;
  defaultOpen?: boolean;
  expanded?: boolean;
  onToggleExpanded?: () => void;
  onEnterConnectedEmulator: (hostId: string, target: RemoteTargetSummary) => void;
  onEnterCloudEmulator: (node: MeshNodeSummary, targetId: string) => void;
  onControlTarget: (
    hostId: string,
    targetId: string,
    action: "start" | "stop" | "blackout_on" | "blackout_off"
  ) => void;
  onEnsureCloudConnected?: (node: MeshNodeSummary) => Promise<ConnectedHostView | null>;
  onRefreshHosts?: () => void;
  onShowToast?: (msg: string) => void;
}

export function LocalEmulatorsSection({
  defaultOpen = false,
  expanded: controlledExpanded,
  onToggleExpanded,
  ...rest
}: LocalEmulatorsSectionProps) {
  const [localOpen, setLocalOpen] = useState(defaultOpen);
  const isExpanded = controlledExpanded ?? localOpen;
  const toggle = onToggleExpanded ?? (() => setLocalOpen((prev) => !prev));
  return (
    <PcEmulatorDrawer
      {...rest}
      expanded={isExpanded}
      onToggleExpanded={toggle}
    />
  );
}
