import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { remoteApi } from "./api/remote";
import { useI18n } from "./i18n";
import type {
  AccountSessionView,
  AgentHostStatusView,
  BuildFlavorInfo,
  BuiltinKeymapSummary,
  ConnectedHostView,
  DiscoveredPeer,
  InputDomainEvent,
  KeymapProfile,
  LocalPackagePreview,
  MeshNodeSummary,
  OfficialRelayNodeCert,
  RemoteAppEntry,
  RemoteAppLaunchUri,
  RemoteTargetSummary,
  SavedHostBookmark,
  SelfHostedRelayNode,
  TransportPathKind,
} from "./types/remote";

function parseQueryLaunchUri(): RemoteAppLaunchUri | null {
  if (typeof window === "undefined") return null;
  const params = new URLSearchParams(window.location.search);
  if (params.get("view") !== "standalone") return null;
  const rawUri = params.get("uri");
  if (!rawUri) return null;
  try {
    const url = new URL(rawUri.replace("kukuremote://", "https://remote.kukuvm.com/"));
    const host = url.searchParams.get("host");
    const target = url.searchParams.get("target");
    const pkg = url.searchParams.get("pkg");
    if (!host || !target || !pkg) return null;
    return {
      host,
      target,
      package_name: pkg,
      orientation: url.searchParams.get("orientation"),
      standalone: url.searchParams.get("standalone") !== "0",
      title: url.searchParams.get("title"),
      addr: url.searchParams.get("addr"),
    };
  } catch {
    return null;
  }
}

export default function App() {
  const { t, language, setLanguage, locales } = useI18n();
  const [theme, setTheme] = useState<"dark" | "light">("dark");
  const [flavorInfo, setFlavorInfo] = useState<BuildFlavorInfo | null>(null);
  const [account, setAccount] = useState<AccountSessionView | null>(null);
  const [accountModalOpen, setAccountModalOpen] = useState(false);
  const [emailInput, setEmailInput] = useState("");
  const [cloudUrlInput, setCloudUrlInput] = useState("https://cloud.kukuvm.com");
  const [cloudNodes, setCloudNodes] = useState<MeshNodeSummary[]>([]);
  const [officialNodes, setOfficialNodes] = useState<OfficialRelayNodeCert[]>([]);
  const [selectedOfficialNodeId, setSelectedOfficialNodeId] = useState<string>("");
  const [selfHostedNodes, setSelfHostedNodes] = useState<SelfHostedRelayNode[]>([]);
  const [selectedSelfHostedId, setSelectedSelfHostedId] = useState<string>("");
  const [shNameInput, setShNameInput] = useState("");
  const [shUrlInput, setShUrlInput] = useState("");
  const [shKeyInput, setShKeyInput] = useState("");
  const [shPubkeyInput, setShPubkeyInput] = useState("");
  const [shRoomInput, setShRoomInput] = useState("");
  const [selfAccountAck, setSelfAccountAck] = useState(false);
  const [quickTextInput, setQuickTextInput] = useState("");
  const [agentHostStatus, setAgentHostStatus] = useState<AgentHostStatusView | null>(null);

  const [discovered, setDiscovered] = useState<DiscoveredPeer[]>([]);
  const [bookmarks, setBookmarks] = useState<SavedHostBookmark[]>([]);
  const [hosts, setHosts] = useState<ConnectedHostView[]>([]);
  const [scanning, setScanning] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [manualAddr, setManualAddr] = useState("127.0.0.1:17582");
  const [pinInput, setPinInput] = useState("");

  const [selectedHostId, setSelectedHostId] = useState<string | null>(null);
  const [selectedTargetId, setSelectedTargetId] = useState<string | null>(null);
  const [drawerTab, setDrawerTab] = useState<"apps" | "apk" | "presets">("apps");

  const [apps, setApps] = useState<RemoteAppEntry[]>([]);
  const [loadingApps, setLoadingApps] = useState(false);
  const [apkPathInput, setApkPathInput] = useState("");
  const [apkPreview, setApkPreview] = useState<LocalPackagePreview | null>(null);
  const [installingApk, setInstallingApk] = useState(false);
  const [presets, setPresets] = useState<BuiltinKeymapSummary[]>([]);
  const [activeKeymap, setActiveKeymap] = useState<KeymapProfile | null>(null);
  const heldKeysRef = useRef<Set<string>>(new Set());
  const [toast, setToast] = useState<string | null>(null);

  const [standaloneReq, setStandaloneReq] = useState<RemoteAppLaunchUri | null>(() =>
    parseQueryLaunchUri()
  );
  const [standaloneBooting, setStandaloneBooting] = useState(false);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const lastSeqRef = useRef<number>(0);
  const pointerDownRef = useRef<boolean>(false);
  const [streamStats, setStreamStats] = useState<{ fps: number; w: number; h: number }>({
    fps: 0,
    w: 0,
    h: 0,
  });

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    window.setTimeout(() => {
      setToast((cur) => (cur === msg ? null : cur));
    }, 4000);
  }, []);

  const refreshHosts = useCallback(async () => {
    try {
      const list = await remoteApi.listConnectedHosts();
      setHosts(list);
      if (list.length > 0 && !selectedHostId) {
        setSelectedHostId(list[0].host_id);
        if (list[0].targets.length > 0) {
          setSelectedTargetId(list[0].targets[0].id);
        }
      }
    } catch {
      // ignore in pure web preview
    }
  }, [selectedHostId]);

  const handleScanLan = useCallback(async () => {
    setScanning(true);
    try {
      const peers = await remoteApi.scanLanHosts(600);
      setDiscovered(peers);
    } catch (err) {
      showToast(String(err));
    } finally {
      setScanning(false);
    }
  }, [showToast]);

  const handleConnect = useCallback(
    async (addr: string, pin?: string | null) => {
      if (!addr.trim()) return;
      setConnecting(true);
      try {
        const view = await remoteApi.connectRemoteHost(addr.trim(), pin ?? null, true);
        await refreshHosts();
        setSelectedHostId(view.host_id);
        if (view.targets.length > 0) {
          setSelectedTargetId(view.targets[0].id);
          const firstRunning = view.targets.find(
            (tg) => tg.status === "running" || tg.status === "online"
          );
          if (firstRunning) {
            setSelectedTargetId(firstRunning.id);
            await remoteApi.subscribeRemoteStream(view.host_id, firstRunning.id, 90);
          }
        }
        const bms = await remoteApi.listSavedBookmarks();
        setBookmarks(bms);
      } catch (err) {
        showToast(String(err));
      } finally {
        setConnecting(false);
      }
    },
    [refreshHosts, showToast]
  );

  // Initial bootstrap: flavor info, account session, agent shield status, bookmarks, presets, LAN scan, pending deep links.
  useEffect(() => {
    void remoteApi.getBuildFlavorInfo().then(setFlavorInfo).catch(() => {});
    void remoteApi.getAgentHostStatus().then(setAgentHostStatus).catch(() => {});
    const agentPoll = window.setInterval(() => {
      void remoteApi.getAgentHostStatus().then(setAgentHostStatus).catch(() => {});
    }, 3000);
    void remoteApi
      .getAccountSession()
      .then((acc) => {
        setAccount(acc);
        if (acc.signed_in && acc.cloud_url) {
          setCloudUrlInput(acc.cloud_url);
          void remoteApi.listCloudMeshNodes().then(setCloudNodes).catch(() => {});
          void remoteApi.listOfficialRelayNodes().then(setOfficialNodes).catch(() => {});
        }
      })
      .catch(() => {});
    void remoteApi.listSelfHostedRelays().then(setSelfHostedNodes).catch(() => {});
    void remoteApi.listSavedBookmarks().then(setBookmarks).catch(() => {});
    void remoteApi.listBuiltinKeymapPresets().then(setPresets).catch(() => {});
    void handleScanLan();

    void remoteApi
      .takePendingPackagePaths()
      .then((paths) => {
        if (paths.length > 0) {
          setApkPathInput(paths[0]);
          setDrawerTab("apk");
          void remoteApi.inspectLocalPackage(paths[0]).then(setApkPreview).catch(() => {});
        }
      })
      .catch(() => {});

    void remoteApi
      .takePendingLaunchUri()
      .then((req) => {
        if (req) setStandaloneReq(req);
      })
      .catch(() => {});

    let unlistenUri: (() => void) | undefined;
    let unlistenPkg: (() => void) | undefined;
    void listen<RemoteAppLaunchUri>("remote-launch-uri", (ev) => {
      if (ev.payload) setStandaloneReq(ev.payload);
    }).then((fn) => {
      unlistenUri = fn;
    });
    void listen<string>("remote-package-opened", (ev) => {
      if (ev.payload) {
        setApkPathInput(ev.payload);
        setDrawerTab("apk");
        void remoteApi.inspectLocalPackage(ev.payload).then(setApkPreview).catch(() => {});
      }
    }).then((fn) => {
      unlistenPkg = fn;
    });

    return () => {
      window.clearInterval(agentPoll);
      unlistenUri?.();
      unlistenPkg?.();
    };
  }, [handleScanLan]);

  // Execute standalone cold-boot pipeline when launched from a desktop shortcut icon.
  useEffect(() => {
    if (!standaloneReq) return;
    let cancelled = false;
    setStandaloneBooting(true);
    void remoteApi
      .ensureRemoteAppReady(standaloneReq)
      .then(async (hostView) => {
        if (cancelled) return;
        await refreshHosts();
        setSelectedHostId(hostView.host_id);
        setSelectedTargetId(standaloneReq.target);
        setStandaloneBooting(false);
      })
      .catch((err) => {
        if (!cancelled) {
          setStandaloneBooting(false);
          showToast(String(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [standaloneReq, refreshHosts, showToast]);

  const activeHost = useMemo(
    () => hosts.find((h) => h.host_id === selectedHostId) ?? null,
    [hosts, selectedHostId]
  );

  const activeTarget: RemoteTargetSummary | null = useMemo(
    () => activeHost?.targets.find((tg) => tg.id === selectedTargetId) ?? null,
    [activeHost, selectedTargetId]
  );

  // L3 keyboard-to-multitouch real-time dispatcher when a KeymapProfile HUD is activated.
  useEffect(() => {
    if (!activeKeymap || !activeHost || !activeTarget) return;
    const held = heldKeysRef.current;

    const dispatchJoystickVector = () => {
      const joy = activeKeymap.bindings.find((b) => b.action.kind === "joystick")?.action;
      if (!joy || joy.kind !== "joystick") return;
      const dx = (held.has("KeyD") ? 1 : 0) - (held.has("KeyA") ? 1 : 0);
      const dy = (held.has("KeyS") ? 1 : 0) - (held.has("KeyW") ? 1 : 0);
      void remoteApi.sendRemoteDomainEvent(activeHost.host_id, activeTarget.id, {
        ...joy,
        dx,
        dy,
      });
    };

    const isWasd = (code: string) =>
      code === "KeyW" || code === "KeyA" || code === "KeyS" || code === "KeyD";

    const handleKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName?.toLowerCase();
      if (tag === "input" || tag === "textarea" || e.repeat) return;
      held.add(e.code);
      if (isWasd(e.code)) {
        e.preventDefault();
        dispatchJoystickVector();
        return;
      }
      for (const b of activeKeymap.bindings) {
        if (b.trigger === e.code) {
          e.preventDefault();
          const act: InputDomainEvent =
            b.action.kind === "tap"
              ? { ...b.action, pressed: true }
              : b.action.kind === "aimed_skill"
              ? { ...b.action, active: true }
              : b.action;
          void remoteApi.sendRemoteDomainEvent(activeHost.host_id, activeTarget.id, act);
        }
      }
    };

    const handleKeyUp = (e: KeyboardEvent) => {
      if (!held.has(e.code)) return;
      held.delete(e.code);
      if (isWasd(e.code)) {
        dispatchJoystickVector();
        return;
      }
      for (const b of activeKeymap.bindings) {
        if (b.trigger === e.code) {
          if (b.action.kind === "tap") {
            void remoteApi.sendRemoteDomainEvent(activeHost.host_id, activeTarget.id, {
              ...b.action,
              pressed: false,
            });
          } else if (b.action.kind === "aimed_skill") {
            void remoteApi.sendRemoteDomainEvent(activeHost.host_id, activeTarget.id, {
              ...b.action,
              active: false,
            });
          }
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    window.addEventListener("keyup", handleKeyUp);
    return () => {
      held.clear();
      window.removeEventListener("keydown", handleKeyDown);
      window.removeEventListener("keyup", handleKeyUp);
    };
  }, [activeKeymap, activeHost, activeTarget]);

  // General HID keyboard dispatch when viewing a remote screen without an active game keymap HUD.
  useEffect(() => {
    if (activeKeymap || !activeHost || !activeTarget) return;
    const HID_MAP: Record<string, number> = {
      Enter: 0x28,
      Escape: 0x29,
      Backspace: 0x2a,
      Tab: 0x2b,
      Space: 0x2c,
      ArrowRight: 0x4f,
      ArrowLeft: 0x50,
      ArrowDown: 0x51,
      ArrowUp: 0x52,
    };
    const onKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName?.toLowerCase();
      if (tag === "input" || tag === "textarea" || tag === "select") return;
      const usage = HID_MAP[e.code];
      if (usage !== undefined) {
        e.preventDefault();
        void remoteApi.sendRemoteHidKey(activeHost.host_id, usage, true);
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName?.toLowerCase();
      if (tag === "input" || tag === "textarea" || tag === "select") return;
      const usage = HID_MAP[e.code];
      if (usage !== undefined) {
        void remoteApi.sendRemoteHidKey(activeHost.host_id, usage, false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [activeKeymap, activeHost, activeTarget]);

  // Live RGBA frame pump driving `<canvas>`.
  useEffect(() => {
    if (!activeHost || !activeTarget) return;
    const activeState = activeTarget.status === "running" || activeTarget.status === "online";
    if (!activeState) return;

    let cancelled = false;
    let rafId = 0;
    let delivered = 0;
    let windowStart = performance.now();

    const pump = async () => {
      if (cancelled) return;
      try {
        const buf = await remoteApi.pollRemoteFrame(activeHost.host_id, lastSeqRef.current);
        if (!cancelled && buf && buf.byteLength >= 12) {
          const dv = new DataView(buf);
          const w = dv.getUint32(0, true);
          const h = dv.getUint32(4, true);
          const seq = dv.getUint32(8, true);
          if (w > 0 && h > 0 && buf.byteLength >= 12 + w * h * 4) {
            lastSeqRef.current = seq;
            const canvas = canvasRef.current;
            if (canvas) {
              if (canvas.width !== w || canvas.height !== h) {
                canvas.width = w;
                canvas.height = h;
              }
              const ctx = canvas.getContext("2d");
              if (ctx) {
                const pixels = new Uint8ClampedArray(buf, 12, w * h * 4);
                ctx.putImageData(new ImageData(pixels, w, h), 0, 0);
              }
            }
            delivered++;
            const now = performance.now();
            if (now - windowStart >= 1000) {
              setStreamStats({
                fps: Math.round((delivered * 1000) / (now - windowStart)),
                w,
                h,
              });
              delivered = 0;
              windowStart = now;
            }
          }
        }
      } catch {
        // ignore transient poll errors
      }
      if (!cancelled) {
        rafId = requestAnimationFrame(() => void pump());
      }
    };

    rafId = requestAnimationFrame(() => void pump());
    return () => {
      cancelled = true;
      cancelAnimationFrame(rafId);
    };
  }, [activeHost, activeTarget]);

  const dispatchCanvasPointer = useCallback(
    (clientX: number, clientY: number, pressed: boolean, trackingId: number) => {
      const canvas = canvasRef.current;
      if (!canvas || !activeHost || !activeTarget) return;
      const rect = canvas.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const nx = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
      const ny = Math.min(1, Math.max(0, (clientY - rect.top) / rect.height));
      const [tw, th] = activeTarget.resolution;
      const x = Math.round(nx * Math.max(1, tw - 1));
      const y = Math.round(ny * Math.max(1, th - 1));
      void remoteApi.sendRemoteMultitouch(
        activeHost.host_id,
        [
          {
            slot: 0,
            tracking_id: trackingId,
            x,
            y,
            pressure: pressed ? 1000 : 0,
          },
        ],
        false
      );
    },
    [activeHost, activeTarget]
  );

  const handleLoadApps = useCallback(async () => {
    if (!activeHost || !activeTarget) return;
    setLoadingApps(true);
    try {
      const list = await remoteApi.listRemoteApps(activeHost.host_id, activeTarget.id);
      setApps(list);
    } catch (err) {
      showToast(String(err));
    } finally {
      setLoadingApps(false);
    }
  }, [activeHost, activeTarget, showToast]);

  const handlePinShortcut = useCallback(
    async (app: RemoteAppEntry) => {
      if (!activeHost || !activeTarget) return;
      try {
        const [artifact] = await remoteApi.registerDesktopAppShortcut({
          app_name: app.label,
          host_label: activeHost.host_name,
          launch_uri: {
            host: activeHost.host_id,
            target: activeTarget.id,
            package_name: app.package_name,
            orientation: app.recommended_orientation,
            standalone: true,
            title: app.label,
            addr: activeHost.addr,
          },
          icon_data_url: app.icon_data_url ?? null,
          destination: "desktop",
        });
        showToast(t("drawer.pinSuccess", { path: artifact.path }));
      } catch (err) {
        showToast(String(err));
      }
    },
    [activeHost, activeTarget, showToast, t]
  );

  const handleDownloadIosWebClip = useCallback(
    async (app: RemoteAppEntry) => {
      if (!activeHost || !activeTarget) return;
      try {
        const [, webclipHtml] = await remoteApi.registerDesktopAppShortcut({
          app_name: app.label,
          host_label: activeHost.host_name,
          launch_uri: {
            host: activeHost.host_id,
            target: activeTarget.id,
            package_name: app.package_name,
            orientation: app.recommended_orientation,
            standalone: true,
            title: app.label,
            addr: activeHost.addr,
          },
          icon_data_url: app.icon_data_url ?? null,
          destination: "desktop",
        });
        const blob = new Blob([webclipHtml], { type: "text/html;charset=utf-8" });
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        a.download = `${app.package_name}-webclip.html`;
        a.click();
        URL.revokeObjectURL(url);
      } catch (err) {
        showToast(String(err));
      }
    },
    [activeHost, activeTarget, showToast]
  );

  const handleInspectApk = useCallback(async () => {
    if (!apkPathInput.trim()) return;
    try {
      const preview = await remoteApi.inspectLocalPackage(apkPathInput.trim());
      setApkPreview(preview);
    } catch (err) {
      showToast(String(err));
    }
  }, [apkPathInput, showToast]);

  const handleInstallApk = useCallback(async () => {
    if (!activeHost || !activeTarget || !apkPathInput.trim()) return;
    setInstallingApk(true);
    try {
      const outcome = await remoteApi.installLocalPackageToRemote(
        activeHost.host_id,
        activeTarget.id,
        apkPathInput.trim(),
        true
      );
      showToast(
        outcome.instant_dedup_hit
          ? t("drawer.installDedupHit", { pkg: outcome.package_name ?? "APK" })
          : t("drawer.installSuccess", {
              pkg: outcome.package_name ?? "APK",
              detail: outcome.detail,
            })
      );
    } catch (err) {
      showToast(String(err));
    } finally {
      setInstallingApk(false);
    }
  }, [activeHost, activeTarget, apkPathInput, showToast, t]);

  const policy = activeHost?.policy ?? account?.policy ?? flavorInfo?.policy;
  const isPhysicalPhone = activeTarget?.capabilities.node_kind === "android_device";

  // Standalone single-app chrome-free layout (`docs/08` §7.3)
  if (standaloneReq) {
    return (
      <div style={{ width: "100%", height: "100%", display: "flex", flexDirection: "column", background: "#000" }}>
        <div
          style={{
            height: 36,
            padding: "0 10px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            background: "var(--bg-chrome)",
            borderBottom: "1px solid var(--border-subtle)",
          }}
        >
          <div style={{ fontSize: 12.5, fontWeight: 600 }}>
            {standaloneReq.title ?? standaloneReq.package_name}
          </div>
          <div style={{ display: "flex", gap: 6 }}>
            {activeHost && (
              <>
                <button
                  className="kr-btn"
                  onClick={() => void remoteApi.sendRemoteNav(activeHost.host_id, "back")}
                >
                  {t("stage.navBack")}
                </button>
                <button
                  className="kr-btn"
                  onClick={() => void remoteApi.sendRemoteNav(activeHost.host_id, "home")}
                >
                  {t("stage.navHome")}
                </button>
              </>
            )}
            <button className="kr-btn" onClick={() => setStandaloneReq(null)}>
              {t("stage.openManagerBtn")}
            </button>
          </div>
        </div>
        <div
          style={{
            flex: 1,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            position: "relative",
            overflow: "hidden",
          }}
        >
          {standaloneBooting ? (
            <div style={{ color: "var(--text-secondary)", fontSize: 13 }}>
              {t("stage.standaloneBooting", { pkg: standaloneReq.package_name })}
            </div>
          ) : (
            <canvas
              ref={canvasRef}
              onPointerDown={(e) => {
                pointerDownRef.current = true;
                dispatchCanvasPointer(e.clientX, e.clientY, true, 1);
              }}
              onPointerMove={(e) => {
                if (pointerDownRef.current) {
                  dispatchCanvasPointer(e.clientX, e.clientY, true, 1);
                }
              }}
              onPointerUp={(e) => {
                if (pointerDownRef.current) {
                  pointerDownRef.current = false;
                  dispatchCanvasPointer(e.clientX, e.clientY, false, -1);
                }
              }}
              style={{ maxWidth: "100%", maxHeight: "100%", objectFit: "contain", touchAction: "none" }}
            />
          )}
        </div>
        {toast && (
          <div
            style={{
              position: "fixed",
              bottom: 14,
              right: 14,
              padding: "8px 12px",
              borderRadius: 8,
              background: "var(--bg-elevated)",
              border: "1px solid var(--border-strong)",
              fontSize: 12,
            }}
          >
            {toast}
          </div>
        )}
      </div>
    );
  }

  return (
    <div style={{ width: "100%", height: "100%", display: "flex", flexDirection: "column" }}>
      {/* Header */}
      <header
        style={{
          height: 48,
          padding: "0 14px",
          background: "var(--bg-chrome)",
          borderBottom: "1px solid var(--border-subtle)",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          flexShrink: 0,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <div
            style={{
              width: 26,
              height: 26,
              borderRadius: 7,
              background: "var(--accent-btn-grad)",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              color: "#fff",
              fontWeight: 800,
              fontSize: 13,
            }}
          >
            K
          </div>
          <div>
            <div style={{ fontSize: 13.5, fontWeight: 700, lineHeight: 1.1 }}>{t("app.brand")}</div>
            <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>{t("app.subtitle")}</div>
          </div>
          {policy && (
            <span
              style={{
                padding: "3px 8px",
                borderRadius: 999,
                fontSize: 11,
                fontWeight: 600,
                background: "var(--accent-soft)",
                border: "1px solid var(--accent-border)",
                color: "var(--accent-text)",
              }}
            >
              {t("app.pioneerBadge", {
                plan: policy.badge_label,
                lanFps: policy.max_lan_fps,
                wanFps: policy.max_wan_fps,
              })}
            </span>
          )}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <select
            className="kr-btn"
            value={language}
            onChange={(e) => setLanguage(e.target.value)}
            style={{ padding: "0 8px" }}
          >
            {locales.map((loc) => (
              <option key={loc.code} value={loc.code}>
                {loc.nativeName}
              </option>
            ))}
          </select>

          <button
            className="kr-btn"
            onClick={() => setTheme((prev) => (prev === "dark" ? "light" : "dark"))}
          >
            {theme === "dark" ? t("app.themeLight") : t("app.themeDark")}
          </button>

          {account?.signed_in ? (
            <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                {t("app.signedInAs", { name: account.display_name ?? account.email ?? "" })}
              </span>
              {account.cloud_url && (
                <button
                  className="kr-btn"
                  onClick={() => {
                    void remoteApi
                      .refreshCloudPolicy()
                      .then((sess) => {
                        setAccount(sess);
                        void remoteApi.listCloudMeshNodes().then(setCloudNodes).catch(() => {});
                        void remoteApi.listOfficialRelayNodes().then(setOfficialNodes).catch(() => {});
                      })
                      .catch((e) => showToast(String(e)));
                  }}
                >
                  {t("app.refreshPolicyBtn")}
                </button>
              )}
              <button
                className="kr-btn"
                onClick={() =>
                  void remoteApi.signOutAccount().then((s) => {
                    setAccount(s);
                    setCloudNodes([]);
                    setOfficialNodes([]);
                  })
                }
              >
                {t("app.signOutBtn")}
              </button>
            </div>
          ) : (
            <button className="kr-btn primary" onClick={() => setAccountModalOpen(true)}>
              {t("app.signInBtn")}
            </button>
          )}
        </div>
      </header>

      {/* Main 3-Pane Workspace */}
      <div className="kr-workspace" style={{ flex: 1, display: "flex", minHeight: 0 }}>
        {/* Left Sidebar: Device Mesh */}
        <aside
          className="kr-sidebar kr-scroll"
          style={{
            width: 280,
            flexShrink: 0,
            background: "var(--bg-chrome)",
            borderRight: "1px solid var(--border-subtle)",
            padding: 12,
            display: "flex",
            flexDirection: "column",
            gap: 10,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <span style={{ fontSize: 12, fontWeight: 700, color: "var(--text-secondary)" }}>
              {t("hosts.sectionTitle")}
            </span>
            <button className="kr-btn" disabled={scanning} onClick={() => void handleScanLan()}>
              {scanning ? t("hosts.scanningBtn") : t("hosts.scanBtn")}
            </button>
          </div>

          {agentHostStatus?.supported && (
            <div
              className="kr-card"
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 6,
                borderColor: agentHostStatus.listening
                  ? "rgba(239, 68, 68, 0.45)"
                  : "var(--border-subtle)",
                background: agentHostStatus.listening
                  ? "rgba(239, 68, 68, 0.08)"
                  : "var(--bg-subtle)",
              }}
            >
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                <span style={{ fontSize: 11.5, fontWeight: 700 }}>
                  {agentHostStatus.listening
                    ? t("agentShield.listeningBadge", { port: agentHostStatus.krp_port })
                    : t("agentShield.pausedBadge")}
                </span>
                {agentHostStatus.blackout_enabled && (
                  <span style={{ fontSize: 10.5, fontWeight: 700, color: "var(--accent-text)" }}>
                    {t("agentShield.blackoutActive")}
                  </span>
                )}
              </div>
              <div style={{ fontSize: 10.5, color: "var(--text-muted)", lineHeight: 1.4 }}>
                {agentHostStatus.bound_account_user_id
                  ? t("agentShield.boundAccountLine", { id: agentHostStatus.bound_account_user_id })
                  : t("agentShield.unboundWarning")}
              </div>
              <div style={{ display: "flex", gap: 6 }}>
                {agentHostStatus.listening ? (
                  <button
                    className="kr-btn"
                    style={{
                      flex: 1,
                      background: "rgba(239, 68, 68, 0.16)",
                      borderColor: "rgba(239, 68, 68, 0.45)",
                      color: "#fca5a5",
                      fontWeight: 700,
                    }}
                    onClick={() =>
                      void remoteApi
                        .stopAllAgentSessions("user_panic_stop")
                        .then((st) => {
                          setAgentHostStatus(st);
                          showToast(t("agentShield.stoppedToast"));
                        })
                        .catch((e) => showToast(String(e)))
                    }
                  >
                    {t("agentShield.emergencyStopBtn")}
                  </button>
                ) : (
                  <button
                    className="kr-btn primary"
                    style={{ flex: 1 }}
                    onClick={() =>
                      void remoteApi
                        .resumeAgentHosting()
                        .then((st) => {
                          setAgentHostStatus(st);
                          showToast(t("agentShield.resumedToast", { port: st.krp_port }));
                        })
                        .catch((e) => showToast(String(e)))
                    }
                  >
                    {t("agentShield.resumeHostBtn")}
                  </button>
                )}
              </div>
            </div>
          )}

          <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 7 }}>
            <input
              className="kr-input"
              value={manualAddr}
              onChange={(e) => setManualAddr(e.target.value)}
              placeholder={t("hosts.manualAddrPlaceholder")}
            />
            <input
              className="kr-input"
              type="password"
              value={pinInput}
              onChange={(e) => setPinInput(e.target.value)}
              placeholder={t("hosts.pinPlaceholder")}
            />
            <button
              className="kr-btn primary"
              disabled={connecting}
              onClick={() => void handleConnect(manualAddr, pinInput)}
            >
              {connecting ? t("hosts.connectingBtn") : t("hosts.connectBtn")}
            </button>
          </div>

          {cloudNodes.filter((n) => n.krp_port > 0).length > 0 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div style={{ fontSize: 11, color: "var(--text-muted)", fontWeight: 600 }}>
                {t("hosts.cloudMeshLabel")}
              </div>
              {cloudNodes
                .filter((n) => n.krp_port > 0)
                .map((n) => (
                  <div
                    key={n.device_id}
                    className="kr-card"
                    style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12, fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis" }}>
                        {n.display_name}
                      </div>
                      <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                        {n.os_platform} · {n.online ? `${n.targets.length} targets` : t("hosts.nodeOffline")}
                      </div>
                    </div>
                    <button
                      className="kr-btn primary"
                      disabled={!n.online || connecting}
                      onClick={() => {
                        setConnecting(true);
                        void remoteApi
                          .smartConnectMeshNode(
                            n,
                            pinInput,
                            selectedSelfHostedId || null,
                            selectedOfficialNodeId || null
                          )
                          .then(async (view) => {
                            await refreshHosts();
                            setSelectedHostId(view.host_id);
                            if (view.targets.length > 0) {
                              setSelectedTargetId(view.targets[0].id);
                            }
                          })
                          .catch((e) => showToast(String(e)))
                          .finally(() => setConnecting(false));
                      }}
                    >
                      {t("hosts.relayConnectBtn")}
                    </button>
                  </div>
                ))}
            </div>
          )}

          <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <div style={{ fontSize: 11, fontWeight: 700, color: "var(--text-secondary)" }}>
              {t("hosts.relaySectionTitle")}
            </div>
            {officialNodes.length > 0 && (
              <select
                className="kr-input"
                value={selectedOfficialNodeId}
                onChange={(e) => setSelectedOfficialNodeId(e.target.value)}
              >
                <option value="">{t("hosts.officialNodeAuto")}</option>
                {officialNodes.map((on) => (
                  <option key={on.node_id} value={on.node_id}>
                    {on.display_name} ({on.region}) ✓
                  </option>
                ))}
              </select>
            )}
            <select
              className="kr-input"
              value={selectedSelfHostedId}
              onChange={(e) => setSelectedSelfHostedId(e.target.value)}
            >
              <option value="">{t("hosts.selfHostedDisabledOpt")}</option>
              {selfHostedNodes.map((sh) => (
                <option key={sh.id} value={sh.id}>
                  {sh.name} ({sh.ws_url})
                </option>
              ))}
            </select>
            {selfHostedNodes.map((sh) => (
              <div
                key={sh.id}
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 6,
                  fontSize: 10.5,
                  color: "var(--text-muted)",
                }}
              >
                <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                  {sh.name} · {sh.ws_url}
                </span>
                <button
                  className="kr-btn danger"
                  style={{ padding: "1px 6px", fontSize: 10 }}
                  onClick={() => {
                    void remoteApi
                      .removeSelfHostedRelay(sh.id)
                      .then((next) => {
                        setSelfHostedNodes(next);
                        if (selectedSelfHostedId === sh.id) {
                          setSelectedSelfHostedId("");
                        }
                      })
                      .catch((e) => showToast(String(e)));
                  }}
                >
                  ×
                </button>
              </div>
            ))}
            <input
              className="kr-input"
              value={shNameInput}
              onChange={(e) => setShNameInput(e.target.value)}
              placeholder={t("hosts.selfHostedNamePlaceholder")}
            />
            <input
              className="kr-input"
              value={shUrlInput}
              onChange={(e) => setShUrlInput(e.target.value)}
              placeholder={t("hosts.selfHostedUrlPlaceholder")}
            />
            <input
              className="kr-input"
              value={shPubkeyInput}
              onChange={(e) => setShPubkeyInput(e.target.value)}
              placeholder={t("hosts.selfHostedPubkeyPlaceholder")}
            />
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="kr-input"
                type="password"
                value={shKeyInput}
                onChange={(e) => setShKeyInput(e.target.value)}
                placeholder={t("hosts.selfHostedKeyPlaceholder")}
              />
              <button
                className="kr-btn"
                onClick={() => {
                  if (!shUrlInput.trim()) return;
                  void remoteApi
                    .addSelfHostedRelay(shNameInput, shUrlInput, shKeyInput, shPubkeyInput)
                    .then((next) => {
                      setSelfHostedNodes(next);
                      if (next.length > 0) {
                        setSelectedSelfHostedId(next[next.length - 1].id);
                      }
                      setShNameInput("");
                      setShUrlInput("");
                      setShKeyInput("");
                      setShPubkeyInput("");
                    })
                    .catch((e) => showToast(String(e)));
                }}
              >
                {t("hosts.addSelfHostedBtn")}
              </button>
            </div>
            <div style={{ fontSize: 10, color: "var(--text-muted)", lineHeight: 1.35 }}>
              {t("hosts.selfHostedPrivacyHint")}
            </div>
            {(selectedSelfHostedId || shUrlInput.trim()) && (
              <div style={{ display: "flex", gap: 6 }}>
                <input
                  className="kr-input"
                  value={shRoomInput}
                  onChange={(e) => setShRoomInput(e.target.value)}
                  placeholder={t("hosts.selfHostedRoomPlaceholder")}
                />
                <button
                  className="kr-btn primary"
                  disabled={connecting || !shRoomInput.trim()}
                  onClick={() => {
                    const picked = selfHostedNodes.find((s) => s.id === selectedSelfHostedId);
                    const wsUrl = picked?.ws_url ?? shUrlInput.trim();
                    const tok = picked?.access_token ?? shKeyInput;
                    if (!wsUrl) return;
                    setConnecting(true);
                    void remoteApi
                      .connectSelfHostedRoom(wsUrl, shRoomInput.trim(), tok, pinInput)
                      .then(async (view) => {
                        await refreshHosts();
                        setSelectedHostId(view.host_id);
                        if (view.targets.length > 0) {
                          setSelectedTargetId(view.targets[0].id);
                        }
                      })
                      .catch((e) => showToast(String(e)))
                      .finally(() => setConnecting(false));
                  }}
                >
                  {t("hosts.connectRoomBtn")}
                </button>
              </div>
            )}
          </div>

          {discovered.length > 0 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div style={{ fontSize: 11, color: "var(--text-muted)", fontWeight: 600 }}>
                {t("hosts.discoveredLabel")}
              </div>
              {discovered.map((p) => (
                <div
                  key={p.beacon.host_id}
                  className="kr-card"
                  style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}
                >
                  <div style={{ minWidth: 0 }}>
                    <div style={{ fontSize: 12, fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis" }}>
                      {p.beacon.host_name}
                    </div>
                    <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                      {p.addr} · {p.beacon.running_count}/{p.beacon.target_count}
                    </div>
                  </div>
                  <button
                    className="kr-btn primary"
                    onClick={() => void handleConnect(p.addr, pinInput)}
                  >
                    {t("hosts.connectBtn")}
                  </button>
                </div>
              ))}
            </div>
          )}

          {hosts.length === 0 && bookmarks.length > 0 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div style={{ fontSize: 11, color: "var(--text-muted)", fontWeight: 600 }}>
                {t("hosts.bookmarksLabel")}
              </div>
              {bookmarks.map((bm) => (
                <div
                  key={bm.host_id}
                  className="kr-card"
                  style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}
                >
                  <div>
                    <div style={{ fontSize: 12, fontWeight: 600 }}>{bm.host_name}</div>
                    <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>{bm.addr}</div>
                  </div>
                  <button
                    className="kr-btn"
                    onClick={() => void handleConnect(bm.addr, bm.security_pin ?? null)}
                  >
                    {t("hosts.connectBtn")}
                  </button>
                </div>
              ))}
            </div>
          )}

          <div style={{ fontSize: 11, color: "var(--text-muted)", fontWeight: 600 }}>
            {t("hosts.connectedLabel")}
          </div>

          {hosts.length === 0 ? (
            <div style={{ fontSize: 11.5, color: "var(--text-muted)", lineHeight: 1.5 }}>
              {t("hosts.emptyHint")}
            </div>
          ) : (
            hosts.map((host) => (
              <div key={host.host_id} className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                  <div style={{ minWidth: 0 }}>
                    <div style={{ fontSize: 12.5, fontWeight: 700, display: "flex", alignItems: "center", gap: 6 }}>
                      <span>{host.host_name}</span>
                      <span
                        style={{
                          fontSize: 9.5,
                          padding: "1px 5px",
                          borderRadius: 4,
                          background: "var(--bg-elevated)",
                          color: "var(--text-secondary)",
                        }}
                      >
                        {((): string => {
                          const k: TransportPathKind = host.transport_kind;
                          const label =
                            k === "self_hosted_relay"
                              ? t("hosts.pathSelfHosted")
                              : k === "official_relay"
                              ? t("hosts.pathOfficialRelay")
                              : t("hosts.pathDirectP2p");
                          return `${label} · ${host.rtt_ms}ms`;
                        })()}
                      </span>
                    </div>
                    <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                      {host.host_platform} · {host.addr}
                    </div>
                  </div>
                  <button
                    className="kr-btn danger"
                    onClick={() => {
                      void remoteApi.disconnectRemoteHost(host.host_id).then(refreshHosts);
                    }}
                  >
                    {t("hosts.disconnectBtn")}
                  </button>
                </div>

                {host.targets.map((tg) => {
                  const isActive =
                    activeHost?.host_id === host.host_id && activeTarget?.id === tg.id;
                  const canLifecycle = tg.capabilities.android?.supports_vm_lifecycle ?? false;
                  const canBlackout =
                    tg.capabilities.android?.supports_amoled_blackout_keepawake ?? false;
                  const isLive = tg.status === "running" || tg.status === "online";

                  return (
                    <div
                      key={tg.id}
                      style={{
                        padding: 8,
                        borderRadius: 8,
                        border: isActive
                          ? "1px solid var(--accent-border)"
                          : "1px solid var(--border-subtle)",
                        background: isActive ? "var(--accent-soft)" : "var(--bg-subbox)",
                        display: "flex",
                        flexDirection: "column",
                        gap: 6,
                      }}
                    >
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                        <span style={{ fontSize: 12, fontWeight: 600 }}>{tg.name}</span>
                        <span style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                          {tg.capabilities.node_kind === "android_device"
                            ? t("hosts.phoneKind")
                            : t("hosts.vmKind")}
                          {tg.battery_percent != null
                            ? ` · ${t("hosts.batteryBadge", { pct: tg.battery_percent })}`
                            : ""}
                        </span>
                      </div>
                      <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                        {tg.status} · {tg.resolution[0]}x{tg.resolution[1]} @ {tg.refresh_rate}Hz
                      </div>
                      <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                        <button
                          className={`kr-btn ${isActive ? "active" : "primary"}`}
                          onClick={() => {
                            setSelectedHostId(host.host_id);
                            setSelectedTargetId(tg.id);
                            if (isLive) {
                              void remoteApi.subscribeRemoteStream(
                                host.host_id,
                                tg.id,
                                tg.refresh_rate
                              );
                            }
                          }}
                        >
                          {isActive ? t("hosts.watching") : t("hosts.watchStream")}
                        </button>
                        {canLifecycle && (
                          <button
                            className="kr-btn"
                            onClick={() => {
                              void remoteApi
                                .controlRemoteTarget(
                                  host.host_id,
                                  tg.id,
                                  isLive ? "stop" : "start"
                                )
                                .then(refreshHosts)
                                .catch((e) => showToast(String(e)));
                            }}
                          >
                            {isLive ? t("hosts.stopTarget") : t("hosts.startTarget")}
                          </button>
                        )}
                        {canBlackout && (
                          <button
                            className="kr-btn"
                            onClick={() =>
                              void remoteApi
                                .controlRemoteTarget(host.host_id, tg.id, "blackout_on")
                                .catch((e) => showToast(String(e)))
                            }
                          >
                            {t("hosts.blackoutOn")}
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            ))
          )}
        </aside>

        {/* Center Viewport */}
        <main
          style={{
            flex: 1,
            minWidth: 0,
            background: "var(--bg-stage-grad)",
            display: "flex",
            flexDirection: "column",
          }}
        >
          {activeHost && activeTarget ? (
            <>
              <div
                style={{
                  height: 36,
                  padding: "0 12px",
                  borderBottom: "1px solid var(--border-subtle)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  fontSize: 11.5,
                  color: "var(--text-secondary)",
                }}
              >
                <div>
                  <strong>{activeTarget.name}</strong>
                  {isPhysicalPhone && (
                    <span style={{ marginLeft: 10, color: "var(--accent-text)" }}>
                      {t("stage.phoneNote")}
                    </span>
                  )}
                </div>
                <div>
                  {t("stage.fpsBadge", {
                    fps: streamStats.fps,
                    w: streamStats.w || activeTarget.resolution[0],
                    h: streamStats.h || activeTarget.resolution[1],
                  })}
                </div>
              </div>

              <div
                style={{
                  flex: 1,
                  minHeight: 0,
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  padding: 12,
                  position: "relative",
                }}
              >
                <div style={{ position: "relative", maxWidth: "100%", maxHeight: "100%", display: "flex" }}>
                  <canvas
                    ref={canvasRef}
                    onPointerDown={(e) => {
                      pointerDownRef.current = true;
                      dispatchCanvasPointer(e.clientX, e.clientY, true, 1);
                    }}
                    onPointerMove={(e) => {
                      if (pointerDownRef.current) {
                        dispatchCanvasPointer(e.clientX, e.clientY, true, 1);
                      }
                    }}
                    onPointerUp={(e) => {
                      if (pointerDownRef.current) {
                        pointerDownRef.current = false;
                        dispatchCanvasPointer(e.clientX, e.clientY, false, -1);
                      }
                    }}
                    style={{
                      maxWidth: "100%",
                      maxHeight: "100%",
                      borderRadius: 12,
                      border: "1px solid var(--border-strong)",
                      background: "#000",
                      touchAction: "none",
                    }}
                  />
                  {activeKeymap && (
                    <div style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
                      {activeKeymap.bindings.map((b, idx) => {
                        const pos =
                          b.action.kind === "joystick"
                            ? { x: b.action.center_x_norm, y: b.action.center_y_norm, lbl: "WASD" }
                            : b.action.kind === "tap" || b.action.kind === "rapid_tap" || b.action.kind === "auto_click"
                            ? { x: b.action.x_norm, y: b.action.y_norm, lbl: b.trigger.replace("Key", "") }
                            : b.action.kind === "aimed_skill"
                            ? { x: b.action.origin_x_norm, y: b.action.origin_y_norm, lbl: b.trigger.replace("Key", "") }
                            : null;
                        if (!pos) return null;
                        return (
                          <div
                            key={`${b.trigger}-${idx}`}
                            style={{
                              position: "absolute",
                              left: `${pos.x * 100}%`,
                              top: `${pos.y * 100}%`,
                              transform: "translate(-50%, -50%)",
                              padding: "3px 7px",
                              borderRadius: 999,
                              background: "rgba(16, 185, 129, 0.25)",
                              border: "1px solid rgba(52, 211, 153, 0.7)",
                              color: "#ecfdf5",
                              fontSize: 10.5,
                              fontWeight: 700,
                            }}
                          >
                            {pos.lbl}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              </div>

              <div
                style={{
                  height: 44,
                  padding: "0 12px",
                  borderTop: "1px solid var(--border-subtle)",
                  background: "var(--bg-chrome)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 8,
                }}
              >
                <button
                  className="kr-btn"
                  onClick={() => void remoteApi.sendRemoteNav(activeHost.host_id, "back")}
                >
                  {t("stage.navBack")}
                </button>
                <button
                  className="kr-btn"
                  onClick={() => void remoteApi.sendRemoteNav(activeHost.host_id, "home")}
                >
                  {t("stage.navHome")}
                </button>
                <button
                  className="kr-btn"
                  onClick={() => void remoteApi.sendRemoteNav(activeHost.host_id, "recents")}
                >
                  {t("stage.navRecents")}
                </button>
                <button
                  className="kr-btn"
                  onClick={() => void remoteApi.sendRemoteNav(activeHost.host_id, "vol_up")}
                >
                  {t("stage.navVolUp")}
                </button>
                <button
                  className="kr-btn"
                  onClick={() => void remoteApi.sendRemoteNav(activeHost.host_id, "vol_down")}
                >
                  {t("stage.navVolDown")}
                </button>
                <button
                  className="kr-btn"
                  onClick={() => void remoteApi.sendRemoteNav(activeHost.host_id, "rotate")}
                >
                  {t("stage.navRotate")}
                </button>
                <div style={{ display: "flex", alignItems: "center", gap: 4, marginLeft: 8 }}>
                  <input
                    className="kr-input"
                    style={{ width: 170 }}
                    value={quickTextInput}
                    onChange={(e) => setQuickTextInput(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && quickTextInput) {
                        void remoteApi
                          .sendRemoteText(activeHost.host_id, quickTextInput)
                          .then(() => setQuickTextInput(""))
                          .catch((err) => showToast(String(err)));
                      }
                    }}
                    placeholder={t("stage.textInputPlaceholder")}
                  />
                  <button
                    className="kr-btn primary"
                    disabled={!quickTextInput}
                    onClick={() => {
                      if (!quickTextInput) return;
                      void remoteApi
                        .sendRemoteText(activeHost.host_id, quickTextInput)
                        .then(() => setQuickTextInput(""))
                        .catch((err) => showToast(String(err)));
                    }}
                  >
                    {t("stage.sendTextBtn")}
                  </button>
                  <button
                    className="kr-btn"
                    onClick={() => {
                      const tid = selectedTargetId ?? activeHost.targets[0]?.id ?? "primary";
                      const sendText = async () => {
                        let text = quickTextInput;
                        if (!text && navigator.clipboard?.readText) {
                          text = await navigator.clipboard.readText().catch(() => "");
                        }
                        if (!text) {
                          showToast(t("stage.clipEmpty"));
                          return;
                        }
                        await remoteApi.setRemoteClipboard(activeHost.host_id, tid, text);
                        showToast(t("stage.clipPushed"));
                      };
                      void sendText().catch((err) => showToast(String(err)));
                    }}
                  >
                    {t("stage.pushClipBtn")}
                  </button>
                  <button
                    className="kr-btn"
                    onClick={() => {
                      const tid = selectedTargetId ?? activeHost.targets[0]?.id ?? "primary";
                      void remoteApi
                        .getRemoteClipboard(activeHost.host_id, tid)
                        .then((txt) => {
                          if (!txt) {
                            showToast(t("stage.clipEmpty"));
                            return;
                          }
                          setQuickTextInput(txt);
                          void navigator.clipboard?.writeText(txt).catch(() => {});
                          showToast(t("stage.clipPulled", { count: txt.length }));
                        })
                        .catch((err) => showToast(String(err)));
                    }}
                  >
                    {t("stage.pullClipBtn")}
                  </button>
                </div>
              </div>
            </>
          ) : (
            <div
              style={{
                flex: 1,
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                justifyContent: "center",
                textAlign: "center",
                padding: 28,
              }}
            >
              <div style={{ fontSize: 17, fontWeight: 700, marginBottom: 8 }}>
                {t("stage.emptyTitle")}
              </div>
              <div style={{ fontSize: 12.5, color: "var(--text-secondary)", maxWidth: 460, lineHeight: 1.6 }}>
                {t("stage.emptyDesc")}
              </div>
            </div>
          )}
        </main>

        {/* Right Drawer: Apps / Desktop Shortcuts / APK Installer / Flavors */}
        <aside
          className="kr-drawer kr-scroll"
          style={{
            width: 310,
            flexShrink: 0,
            background: "var(--bg-chrome)",
            borderLeft: "1px solid var(--border-subtle)",
            padding: 12,
            display: "flex",
            flexDirection: "column",
            gap: 10,
          }}
        >
          <div style={{ display: "flex", gap: 6 }}>
            <button
              className={`kr-btn ${drawerTab === "apps" ? "active" : ""}`}
              style={{ flex: 1 }}
              onClick={() => setDrawerTab("apps")}
            >
              {t("drawer.tabApps")}
            </button>
            <button
              className={`kr-btn ${drawerTab === "apk" ? "active" : ""}`}
              style={{ flex: 1 }}
              onClick={() => setDrawerTab("apk")}
            >
              {t("drawer.tabApk")}
            </button>
            <button
              className={`kr-btn ${drawerTab === "presets" ? "active" : ""}`}
              style={{ flex: 1 }}
              onClick={() => setDrawerTab("presets")}
            >
              {t("drawer.tabPresets")}
            </button>
          </div>

          {drawerTab === "apps" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <button
                className="kr-btn primary"
                disabled={!activeHost || !activeTarget || loadingApps}
                onClick={() => void handleLoadApps()}
              >
                {loadingApps ? t("drawer.loadingApps") : t("drawer.loadAppsBtn")}
              </button>

              {apps.map((app) => (
                <div
                  key={app.package_name}
                  className="kr-card"
                  style={{ display: "flex", flexDirection: "column", gap: 6 }}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                    {app.icon_data_url ? (
                      <img
                        src={app.icon_data_url}
                        alt={app.label}
                        style={{ width: 28, height: 28, borderRadius: 6 }}
                      />
                    ) : (
                      <div
                        style={{
                          width: 28,
                          height: 28,
                          borderRadius: 6,
                          background: "var(--bg-elevated)",
                        }}
                      />
                    )}
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div style={{ fontSize: 12, fontWeight: 600 }}>{app.label}</div>
                      <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                        {app.package_name}
                      </div>
                    </div>
                  </div>
                  <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                    <button
                      className="kr-btn primary"
                      onClick={() => {
                        if (!activeHost || !activeTarget) return;
                        void remoteApi.launchRemoteApp(
                          activeHost.host_id,
                          activeTarget.id,
                          app.package_name,
                          true,
                          app.recommended_orientation
                        );
                      }}
                    >
                      {t("drawer.launchAppBtn")}
                    </button>
                    <button className="kr-btn" onClick={() => void handlePinShortcut(app)}>
                      {t("drawer.pinDesktopBtn")}
                    </button>
                    <button className="kr-btn" onClick={() => void handleDownloadIosWebClip(app)}>
                      {t("drawer.downloadWebClip")}
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}

          {drawerTab === "apk" && (
            <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.5 }}>
                {t("drawer.dropHint")}
              </div>
              <input
                className="kr-input"
                value={apkPathInput}
                onChange={(e) => setApkPathInput(e.target.value)}
                placeholder={t("drawer.apkPathPlaceholder")}
              />
              <div style={{ display: "flex", gap: 6 }}>
                <button className="kr-btn" style={{ flex: 1 }} onClick={() => void handleInspectApk()}>
                  {t("drawer.inspectApkBtn")}
                </button>
                <button
                  className="kr-btn primary"
                  style={{ flex: 1 }}
                  disabled={!activeHost || !activeTarget || !apkPathInput.trim() || installingApk}
                  onClick={() => void handleInstallApk()}
                >
                  {installingApk ? t("drawer.installingApk") : t("drawer.installApkBtn")}
                </button>
              </div>
              {apkPreview && (
                <div
                  style={{
                    padding: 8,
                    borderRadius: 8,
                    background: "var(--bg-subbox)",
                    border: "1px solid var(--border-subtle)",
                    fontSize: 11.5,
                    display: "flex",
                    flexDirection: "column",
                    gap: 4,
                  }}
                >
                  <div style={{ fontWeight: 600 }}>
                    {t("drawer.pkgSummary", {
                      label: apkPreview.app_label,
                      pkg: apkPreview.package_name,
                      ver: apkPreview.version_name,
                      sizeMb: (apkPreview.size_bytes / (1024 * 1024)).toFixed(1),
                      splits: apkPreview.split_count,
                    })}
                  </div>
                  <div
                    style={{
                      color: apkPreview.arm64_compatible
                        ? "var(--accent-text)"
                        : "var(--danger-text)",
                    }}
                  >
                    {apkPreview.arm64_compatible
                      ? t("drawer.abiCompatible")
                      : t("drawer.abiIncompatible", { abis: apkPreview.native_abis.join(", ") })}
                  </div>
                </div>
              )}
            </div>
          )}

          {drawerTab === "presets" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {flavorInfo && (
                <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <div style={{ fontSize: 12, fontWeight: 700 }}>{t("drawer.flavorCardTitle")}</div>
                  <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                    {t("drawer.flavorLine", {
                      flavor: flavorInfo.flavor,
                      appId: flavorInfo.application_id,
                      os: flavorInfo.os_platform,
                    })}
                  </div>
                  <div style={{ fontSize: 11, color: "var(--text-muted)", lineHeight: 1.5 }}>
                    {t("drawer.desktopReserveNote")}
                  </div>
                </div>
              )}

              <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                  <div style={{ fontSize: 12, fontWeight: 700 }}>{t("drawer.presetsTitle")}</div>
                  {activeKeymap && (
                    <button className="kr-btn" onClick={() => setActiveKeymap(null)}>
                      {t("drawer.disableKeymapBtn")}
                    </button>
                  )}
                </div>
                {presets.map((p) => {
                  const isOn = activeKeymap?.package_name === `com.kukuvm.preset.${p.id}`;
                  return (
                    <div
                      key={p.id}
                      style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}
                    >
                      <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                        {t("drawer.presetRow", { name: p.name, count: p.binding_count })}
                      </span>
                      <button
                        className={`kr-btn ${isOn ? "active" : ""}`}
                        onClick={() => {
                          if (isOn) {
                            setActiveKeymap(null);
                            return;
                          }
                          void remoteApi
                            .getBuiltinKeymapProfile(p.id, `com.kukuvm.preset.${p.id}`)
                            .then((prof) => {
                              setActiveKeymap(prof);
                              showToast(t("drawer.keymapActivated", { name: p.name }));
                            })
                            .catch((e) => showToast(String(e)));
                        }}
                      >
                        {isOn ? t("drawer.activeKeymapBtn") : t("drawer.activateKeymapBtn")}
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>
          )}
        </aside>
      </div>

      {/* Pioneer Free Account Modal */}
      {accountModalOpen && (
        <div
          style={{
            position: "fixed",
            inset: 0,
            background: "var(--bg-modal-backdrop)",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            zIndex: 50,
          }}
        >
          <div className="kr-card" style={{ width: 380, padding: 18, display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ fontSize: 15, fontWeight: 700 }}>{t("app.accountModalTitle")}</div>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.55 }}>
              {t("app.accountModalDesc")}
            </div>
            <input
              className="kr-input"
              value={emailInput}
              onChange={(e) => setEmailInput(e.target.value)}
              placeholder={t("app.emailPlaceholder")}
            />
            <input
              className="kr-input"
              value={cloudUrlInput}
              onChange={(e) => setCloudUrlInput(e.target.value)}
              placeholder={t("app.cloudUrlPlaceholder")}
            />
            <div
              style={{
                padding: "9px 10px",
                borderRadius: 8,
                background: "rgba(239, 68, 68, 0.14)",
                border: "1px solid rgba(239, 68, 68, 0.45)",
                color: "var(--danger-text)",
                fontSize: 11.5,
                lineHeight: 1.5,
              }}
            >
              {t("app.securityWarnAgent")}
            </div>
            <label
              style={{
                display: "flex",
                alignItems: "flex-start",
                gap: 7,
                fontSize: 11.5,
                color: "var(--text-primary)",
                cursor: "pointer",
              }}
            >
              <input
                type="checkbox"
                checked={selfAccountAck}
                onChange={(e) => setSelfAccountAck(e.target.checked)}
              />
              <span>{t("app.securityWarnAck")}</span>
            </label>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <button
                className="kr-btn"
                onClick={() => {
                  setAccountModalOpen(false);
                  setSelfAccountAck(false);
                }}
              >
                {t("app.cancel")}
              </button>
              <button
                className="kr-btn primary"
                disabled={!selfAccountAck}
                onClick={() => {
                  void remoteApi
                    .signInPioneerAccount(emailInput, cloudUrlInput)
                    .then((sess) => {
                      setAccount(sess);
                      setAccountModalOpen(false);
                      setSelfAccountAck(false);
                      if (sess.cloud_url) {
                        void remoteApi.listCloudMeshNodes().then(setCloudNodes).catch(() => {});
                        void remoteApi.listOfficialRelayNodes().then(setOfficialNodes).catch(() => {});
                      }
                    })
                    .catch((e) => showToast(String(e)));
                }}
              >
                {t("app.confirmSignIn")}
              </button>
            </div>
          </div>
        </div>
      )}

      {toast && (
        <div
          style={{
            position: "fixed",
            bottom: 14,
            right: 14,
            padding: "8px 12px",
            borderRadius: 8,
            background: "var(--bg-elevated)",
            border: "1px solid var(--border-strong)",
            fontSize: 12,
            zIndex: 60,
          }}
        >
          {toast}
        </div>
      )}
    </div>
  );
}
