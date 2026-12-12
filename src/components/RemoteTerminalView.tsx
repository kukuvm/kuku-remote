import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent as ReactClipboardEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { copyTextSafe, pasteTextSafe, remoteApi } from "../api/remote";
import type {
  ConnectedHostView,
  RemoteSystemTelemetry,
  RemoteTargetSummary,
  RemoteTerminalSummary,
  TerminalEnvironmentView,
} from "../types/remote";
import { localizeRemoteError } from "../utils/errorLocalizer";
import { resolveHostTransportSummary } from "../utils/lanTransport";
import { encodeTerminalKeyEvent, VtClientEngine } from "../utils/vtClientEngine";

export interface RemoteTerminalViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  isMobile: boolean;
  host: ConnectedHostView;
  target: RemoteTargetSummary;
  onBack: () => void;
  onSwitchToDesktopStage?: () => void;
  onOpenFileTransfer?: () => void;
  onShowToast: (msg: string) => void;
}

type TerminalLifecycleStage =
  | "system"
  | "unlock"
  | "connection"
  | "ready"
  | "resume"
  | "hint";

interface AttachedPaneRuntime {
  termId: string;
  termNum: number;
  engine: VtClientEngine;
  knownOffset: number | null;
  scrollOffset: number;
  exitedCode: number | null;
  exitedReason: string | null;
  detectedAuthUrl: string | null;
  detectedOauthPort: number | null;
}

function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const gib = bytes / (1024 * 1024 * 1024);
  if (gib >= 1) return `${gib.toFixed(1)} GB`;
  const mib = bytes / (1024 * 1024);
  return `${mib.toFixed(0)} MB`;
}

function shellEscapePath(p: string, isWindowsHost = false): string {
  if (isWindowsHost) {
    if (/^[A-Za-z0-9_.\\%:-]+$/.test(p)) return p;
    return `"${p.replace(/"/g, '\\"')}"`;
  }
  if (/^[A-Za-z0-9_./:~-]+$/.test(p)) return p;
  return `'${p.replace(/'/g, "'\\''")}'`;
}

const TERM_FONT_STACK =
  "'JetBrains Mono', 'Cascadia Mono', 'SF Mono', Consolas, Menlo, Monaco, 'DejaVu Sans Mono', 'Noto Sans Mono CJK SC', 'Liberation Mono', monospace";

function measureMonoCharWidth(fontSizePx: number): number {
  try {
    const c = document.createElement("canvas");
    const ctx = c.getContext("2d");
    if (ctx) {
      ctx.font = `${fontSizePx}px ${TERM_FONT_STACK}`;
      const m = ctx.measureText("MMMMMMMMMM");
      if (m.width > 0) {
        return Math.max(5.5, m.width / 10);
      }
    }
  } catch {
    // Fallback to heuristic glyph width
  }
  return fontSizePx * 0.61;
}

export function RemoteTerminalView(props: RemoteTerminalViewProps) {
  const {
    t,
    isMobile,
    host,
    target,
    onBack,
    onSwitchToDesktopStage,
    onOpenFileTransfer,
    onShowToast,
  } = props;

  const [lifecycleStage, setLifecycleStage] = useState<TerminalLifecycleStage>("system");
  const [envInfo, setEnvInfo] = useState<TerminalEnvironmentView | null>(null);
  const [connectAttempt, setConnectAttempt] = useState<{ cur: number; max: number }>({
    cur: 1,
    max: 3,
  });
  const [hintErrorMsg, setHintErrorMsg] = useState<string>("");
  const [unlockPassword, setUnlockPassword] = useState<string>("");
  const [unlockBusy, setUnlockBusy] = useState(false);
  const unlockAutoTrying = false;
  const [unlockAttempts, setUnlockAttempts] = useState<{ used: number; max: number }>({
    used: 0,
    max: 5,
  });
  const [unlockErrorMsg, setUnlockErrorMsg] = useState<string>("");
  const [closePromptSession, setClosePromptSession] =
    useState<RemoteTerminalSummary | null>(null);
  const [coViewBusy, setCoViewBusy] = useState(false);

  const [sessions, setSessions] = useState<RemoteTerminalSummary[]>([]);
  const [activeTermId, setActiveTermId] = useState<string | null>(null);
  const [splitTermId, setSplitTermId] = useState<string | null>(null);
  const [focusedPane, setFocusedPane] = useState<"primary" | "split">("primary");
  const [telemetry, setTelemetry] = useState<RemoteSystemTelemetry | null>(null);
  const [busyOpening, setBusyOpening] = useState(false);
  const [selectedShell, setSelectedShell] = useState<string>("");
  const [renamingTermId, setRenamingTermId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState<string>("");
  const [oauthBridgeOpen, setOauthBridgeOpen] = useState(false);
  const [oauthCallbackInput, setOauthCallbackInput] = useState("");
  const [oauthBridgeBusy, setOauthBridgeBusy] = useState(false);
  const [ctrlArmed, setCtrlArmed] = useState(false);
  const [altArmed, setAltArmed] = useState(false);
  const [pendingMultilinePaste, setPendingMultilinePaste] = useState<{
    pane: "primary" | "split";
    text: string;
  } | null>(null);
  const [skipMultilinePastePrompt, setSkipMultilinePastePrompt] = useState(false);
  const [bootNonce, setBootNonce] = useState(0);
  const [, setRenderTick] = useState(0);

  const runtimesRef = useRef<Map<string, AttachedPaneRuntime>>(new Map());
  const primaryBoxRef = useRef<HTMLDivElement | null>(null);
  const primaryInputRef = useRef<HTMLTextAreaElement | null>(null);
  const splitInputRef = useRef<HTMLTextAreaElement | null>(null);
  const bootInitializedRef = useRef<string>("");
  const prevHostConnectedRef = useRef<boolean>(host.connected);
  const reattachingRef = useRef<boolean>(false);
  const lastPasteAtRef = useRef<number>(0);

  const availableShells = useMemo(() => {
    if (envInfo && envInfo.available_shells.length > 0) {
      return envInfo.available_shells;
    }
    const list = target.capabilities.terminal?.available_shells ?? [];
    return list.length > 0 ? list : ["zsh", "bash", "sh"];
  }, [envInfo, target.capabilities.terminal]);

  const supportsScreenStage = useMemo(
    () =>
      target.capabilities.node_kind !== "linux_server" &&
      target.resolution[0] > 0 &&
      target.resolution[1] > 0 &&
      Boolean(onSwitchToDesktopStage),
    [target.capabilities.node_kind, target.resolution, onSwitchToDesktopStage]
  );

  const computeGridDimensions = useCallback(
    (splitActive: boolean): { cols: number; rows: number } => {
      const box = primaryBoxRef.current;
      if (!box) {
        return isMobile ? { cols: 56, rows: 22 } : { cols: 110, rows: 32 };
      }
      const rect = box.getBoundingClientRect();
      const fontSizePx = isMobile ? 12.5 : 13.5;
      const charW = measureMonoCharWidth(fontSizePx);
      const lineH = isMobile ? 17 : 19;
      const usableW = Math.max(220, (splitActive ? rect.width / 2 - 12 : rect.width) - 24);
      const usableH = Math.max(140, rect.height - 20);
      const cols = Math.max(28, Math.min(300, Math.floor(usableW / charW)));
      const rows = Math.max(8, Math.min(140, Math.floor(usableH / lineH)));
      return { cols, rows };
    },
    [isMobile]
  );

  const hydrateAttachedSession = useCallback(
    (
      attached: {
        summary: RemoteTerminalSummary;
        term_num: number;
        hydrate_mode: string;
        payload_base64: string;
      },
      cols: number,
      rows: number
    ) => {
      let rt = runtimesRef.current.get(attached.summary.term_id);
      if (!rt) {
        rt = {
          termId: attached.summary.term_id,
          termNum: attached.term_num,
          engine: new VtClientEngine(cols, rows),
          knownOffset: attached.summary.current_offset,
          scrollOffset: 0,
          exitedCode: attached.summary.exit_code ?? null,
          exitedReason: attached.summary.state === "exited" ? "exited" : null,
          detectedAuthUrl: null,
          detectedOauthPort: null,
        };
        runtimesRef.current.set(attached.summary.term_id, rt);
      } else {
        rt.termNum = attached.term_num;
        rt.engine.resize(cols, rows);
        if (attached.hydrate_mode === "vt_snapshot") {
          rt.engine.resetAll();
          rt.engine.resize(cols, rows);
        }
      }
      if (attached.payload_base64) {
        const ev = rt.engine.feedBase64(attached.payload_base64);
        if (ev.oscClipboard && document.hasFocus() && navigator.clipboard?.writeText) {
          void navigator.clipboard.writeText(ev.oscClipboard).catch(() => {});
        }
        if (ev.detectedAuthUrl) rt.detectedAuthUrl = ev.detectedAuthUrl;
        if (ev.detectedLocalhostPort) rt.detectedOauthPort = ev.detectedLocalhostPort;
      }
      rt.knownOffset = attached.summary.current_offset;
      rt.exitedCode = attached.summary.exit_code ?? rt.exitedCode;
      setSessions((prev) => {
        const idx = prev.findIndex((s) => s.term_id === attached.summary.term_id);
        if (idx < 0) return [...prev, attached.summary];
        const copy = [...prev];
        copy[idx] = attached.summary;
        return copy;
      });
      setRenderTick((n) => (n + 1) & 0xfffffff);
    },
    []
  );

  const handleOpenNewSession = useCallback(
    async (shellOverride?: string, intoSplit = false, silentError = false): Promise<boolean> => {
      if (busyOpening) return false;
      setBusyOpening(true);
      try {
        const { cols, rows } = computeGridDimensions(intoSplit || Boolean(splitTermId));
        const res = await remoteApi.openRemoteTerminal({
          hostId: host.host_id,
          targetId: target.id,
          shell: (shellOverride ?? selectedShell) || null,
          cols,
          rows,
          persistent: true,
        });
        hydrateAttachedSession(res, cols, rows);
        if (intoSplit) {
          setSplitTermId(res.summary.term_id);
          setFocusedPane("split");
        } else {
          setActiveTermId(res.summary.term_id);
          setFocusedPane("primary");
        }
        return true;
      } catch (err) {
        const localized = localizeRemoteError(err, t);
        if (String(err).includes("HOST_SCREEN_LOCKED")) {
          setLifecycleStage("unlock");
        } else if (!silentError) {
          onShowToast(`${t("terminal.openFailed")}: ${localized}`);
        }
        return false;
      } finally {
        setBusyOpening(false);
      }
    },
    [
      busyOpening,
      computeGridDimensions,
      host.host_id,
      hydrateAttachedSession,
      onShowToast,
      selectedShell,
      splitTermId,
      t,
      target.id,
    ]
  );

  const handleAttachExisting = useCallback(
    async (termId: string, intoSplit = false, silentError = false): Promise<boolean> => {
      try {
        const { cols, rows } = computeGridDimensions(intoSplit || Boolean(splitTermId));
        const existingRt = runtimesRef.current.get(termId);
        const res = await remoteApi.attachRemoteTerminal({
          hostId: host.host_id,
          targetId: target.id,
          termId,
          cols,
          rows,
          knownOffset: existingRt?.knownOffset ?? null,
        });
        hydrateAttachedSession(res, cols, rows);
        if (intoSplit) {
          setSplitTermId(termId);
          setFocusedPane("split");
        } else {
          setActiveTermId(termId);
          setFocusedPane("primary");
        }
        return true;
      } catch (err) {
        const localized = localizeRemoteError(err, t);
        if (String(err).includes("HOST_SCREEN_LOCKED")) {
          setLifecycleStage("unlock");
        } else if (!silentError) {
          onShowToast(`${t("terminal.attachFailed")}: ${localized}`);
        }
        return false;
      }
    },
    [
      computeGridDimensions,
      host.host_id,
      hydrateAttachedSession,
      onShowToast,
      splitTermId,
      t,
      target.id,
    ]
  );

  const connectOrAttachSessions = useCallback(async () => {
    const MAX_TRIES = 3;
    setLifecycleStage("connection");
    let lastErr: unknown = null;
    for (let attempt = 1; attempt <= MAX_TRIES; attempt++) {
      setConnectAttempt({ cur: attempt, max: MAX_TRIES });
      try {
        const existing = await remoteApi.listRemoteTerminals(host.host_id, target.id);
        setSessions(existing);
        const prefer = existing.find((s) => s.state !== "exited") ?? existing[0] ?? null;
        const ok = prefer
          ? await handleAttachExisting(prefer.term_id, false, true)
          : await handleOpenNewSession(undefined, false, true);
        if (ok) {
          setHintErrorMsg("");
          setLifecycleStage("ready");
          return;
        }
      } catch (err) {
        lastErr = err;
        if (String(err).includes("HOST_SCREEN_LOCKED")) {
          setLifecycleStage("unlock");
          return;
        }
        if (attempt < MAX_TRIES) {
          await new Promise((r) => window.setTimeout(r, 320 * attempt));
        }
      }
    }
    setHintErrorMsg(
      lastErr ? localizeRemoteError(lastErr, t) : t("terminal.openFailed")
    );
    setLifecycleStage("hint");
  }, [handleAttachExisting, handleOpenNewSession, host.host_id, t, target.id]);

  // 5-Stage Lifecycle Orchestration: Stage 1 (system) -> Stage 2 (unlock) -> Stage 3 (connection) -> ready / hint
  useEffect(() => {
    const bootKey = `${host.host_id}::${target.id}::${bootNonce}`;
    if (bootInitializedRef.current === bootKey) return;
    bootInitializedRef.current = bootKey;

    let cancelled = false;
    void (async () => {
      setLifecycleStage("system");
      setHintErrorMsg("");
      setUnlockErrorMsg("");
      try {
        let env: TerminalEnvironmentView | null = null;
        try {
          env = await remoteApi.checkRemoteTerminalEnvironment(host.host_id, target.id);
        } catch (probeErr) {
          // Older hosts pre-0.1.8.0018 may not implement CheckTerminalEnvironment: proceed directly to Stage 3
          const rawMsg = String(probeErr);
          if (
            rawMsg.includes("PERM_TERMINAL_DISABLED") ||
            rawMsg.includes("PLATFORM_CAP_UNSUPPORTED")
          ) {
            throw probeErr;
          }
        }
        if (cancelled) return;
        if (env) {
          setEnvInfo(env);
          if (!env.user_logged_in) {
            setHintErrorMsg(t("terminal.errHostUserNotLoggedIn"));
            setLifecycleStage("hint");
            return;
          }
          if (!env.ready) {
            setHintErrorMsg(
              env.hint ? localizeRemoteError(env.hint, t) : t("terminal.errTerminalDisabled")
            );
            setLifecycleStage("hint");
            return;
          }
          if (env.screen_locked && !env.access_verified) {
            setLifecycleStage("unlock");
            return;
          }
        }
        await connectOrAttachSessions();
      } catch (err) {
        if (!cancelled) {
          setHintErrorMsg(localizeRemoteError(err, t));
          setLifecycleStage("hint");
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [bootNonce, connectOrAttachSessions, host.host_id, t, target.id]);

  // Stage 4 (`resume`): Automatic silent session re-hydration across network reconnects
  useEffect(() => {
    const wasConnected = prevHostConnectedRef.current;
    prevHostConnectedRef.current = host.connected;

    if (!host.connected && lifecycleStage === "ready") {
      setLifecycleStage("resume");
      return;
    }
    if (host.connected && (!wasConnected || lifecycleStage === "resume") && !reattachingRef.current) {
      reattachingRef.current = true;
      void (async () => {
        try {
          if (activeTermId) {
            const ok = await handleAttachExisting(activeTermId, false, true);
            if (ok) {
              if (splitTermId) {
                await handleAttachExisting(splitTermId, true, true);
              }
              setLifecycleStage("ready");
              return;
            }
          }
          setBootNonce((n) => n + 1);
        } finally {
          reattachingRef.current = false;
        }
      })();
    }
  }, [activeTermId, handleAttachExisting, host.connected, lifecycleStage, splitTermId]);

  const handleSubmitUnlockVerify = useCallback(async () => {
    const cred = unlockPassword.trim();
    if (!cred || unlockBusy) return;
    setUnlockBusy(true);
    setUnlockErrorMsg("");
    try {
      const res = await remoteApi.verifyRemoteTerminalAccess(
        host.host_id,
        target.id,
        cred,
        false
      );
      setUnlockAttempts({ used: res.attempts_used, max: res.max_attempts });
      if (res.verified) {
        setUnlockPassword("");
        setEnvInfo((prev) => (prev ? { ...prev, access_verified: true } : prev));
        await connectOrAttachSessions();
      } else {
        setUnlockErrorMsg(localizeRemoteError(res.message, t));
      }
    } catch (err) {
      setUnlockErrorMsg(localizeRemoteError(err, t));
    } finally {
      setUnlockBusy(false);
    }
  }, [connectOrAttachSessions, host.host_id, t, target.id, unlockBusy, unlockPassword]);

  const handleOpenLocalCoView = useCallback(async () => {
    if (!activeTermId || coViewBusy) return;
    setCoViewBusy(true);
    try {
      const appName = await remoteApi.openRemoteLocalTerminalCoView(
        host.host_id,
        target.id,
        activeTermId
      );
      onShowToast(t("terminal.localCoViewOpenedToast", { app: appName }));
    } catch (err) {
      onShowToast(localizeRemoteError(err, t));
    } finally {
      setCoViewBusy(false);
    }
  }, [activeTermId, coViewBusy, host.host_id, onShowToast, t, target.id]);

  // Periodic metadata & system telemetry sync (every 2.5s; 0 video frames!)
  useEffect(() => {
    if (lifecycleStage !== "ready") return;
    let cancelled = false;
    const syncMeta = async () => {
      try {
        const [list, sys] = await Promise.all([
          remoteApi.listRemoteTerminals(host.host_id, target.id),
          remoteApi.getRemoteSystemTelemetry(host.host_id, target.id).catch(() => null),
        ]);
        if (cancelled) return;
        setSessions(list);
        if (sys) setTelemetry(sys);
      } catch {
        // Reconnect loop in App handles transient disconnects while PTY stays alive on host
      }
    };
    void syncMeta();
    const timer = window.setInterval(() => void syncMeta(), 2500);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [host.host_id, lifecycleStage, target.id]);

  // Fast output drain loop for visible panes (`primary` + optional `split`)
  useEffect(() => {
    if (lifecycleStage !== "ready") return;
    let cancelled = false;
    let timer = 0;

    const pump = async () => {
      if (cancelled) return;
      const visibleIds = [activeTermId, splitTermId].filter(
        (id, idx, arr): id is string => Boolean(id) && arr.indexOf(id) === idx
      );
      let anyData = false;
      for (const tid of visibleIds) {
        const rt = runtimesRef.current.get(tid);
        if (!rt) continue;
        try {
          const poll = await remoteApi.pollRemoteTerminalOutput(host.host_id, rt.termNum);
          if (poll.data_base64) {
            anyData = true;
            const ev = rt.engine.feedBase64(poll.data_base64);
            if (ev.oscClipboard && document.hasFocus() && navigator.clipboard?.writeText) {
              void navigator.clipboard.writeText(ev.oscClipboard).catch(() => {});
            }
            if (ev.detectedAuthUrl) {
              rt.detectedAuthUrl = ev.detectedAuthUrl;
            }
            if (ev.detectedLocalhostPort) {
              rt.detectedOauthPort = ev.detectedLocalhostPort;
            }
          }
          if (typeof poll.latest_offset === "number") {
            rt.knownOffset = poll.latest_offset;
          }
          if (poll.exit_reason || typeof poll.exit_code === "number") {
            anyData = true;
            rt.exitedCode = poll.exit_code ?? rt.exitedCode;
            rt.exitedReason = poll.exit_reason ?? "exited";
          }
        } catch (pollErr) {
          // If silent Relay -> Direct P2P upgrade swapped the underlying KRP socket, re-attach seamlessly at knownOffset
          if (
            !cancelled &&
            host.connected &&
            !reattachingRef.current &&
            String(pollErr).toLowerCase().includes("no attached terminal")
          ) {
            reattachingRef.current = true;
            void handleAttachExisting(tid, tid === splitTermId, true).finally(() => {
              reattachingRef.current = false;
            });
          }
        }
      }
      if (anyData && !cancelled) {
        setRenderTick((n) => (n + 1) & 0xfffffff);
      }
      if (!cancelled) {
        timer = window.setTimeout(() => void pump(), anyData ? 12 : 28);
      }
    };

    timer = window.setTimeout(() => void pump(), 12);
    return () => {
      cancelled = true;
      if (timer) window.clearTimeout(timer);
    };
  }, [host.connected, host.host_id, activeTermId, splitTermId, lifecycleStage, handleAttachExisting]);

  // Responsive PTY resize observer (`OP_TERM_RESIZE`), bound whenever `lifecycleStage === "ready"` mounts `primaryBoxRef`
  useEffect(() => {
    if (lifecycleStage !== "ready") return;
    const el = primaryBoxRef.current;
    if (!el) return;
    let debounce = 0;
    const syncPtySize = () => {
      const curEl = primaryBoxRef.current;
      if (!curEl) return;
      const rect = curEl.getBoundingClientRect();
      const pxW = Math.max(0, Math.round(splitTermId ? rect.width / 2 - 12 : rect.width));
      const pxH = Math.max(0, Math.round(rect.height));
      const { cols, rows } = computeGridDimensions(Boolean(splitTermId));
      for (const tid of [activeTermId, splitTermId]) {
        if (!tid) continue;
        const rt = runtimesRef.current.get(tid);
        if (rt && rt.engine.resize(cols, rows)) {
          void remoteApi
            .resizeRemoteTerminal(host.host_id, rt.termNum, cols, rows, pxW, pxH)
            .catch(() => {});
          setRenderTick((n) => (n + 1) & 0xfffffff);
        }
      }
    };
    syncPtySize();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => {
      if (debounce) window.clearTimeout(debounce);
      debounce = window.setTimeout(syncPtySize, 80);
    });
    ro.observe(el);
    return () => {
      if (debounce) window.clearTimeout(debounce);
      ro.disconnect();
    };
  }, [lifecycleStage, activeTermId, splitTermId, computeGridDimensions, host.host_id]);

  const sendTextToPane = useCallback(
    (pane: "primary" | "split", rawText: string) => {
      const tid = pane === "split" ? splitTermId : activeTermId;
      if (!tid || !rawText) return;
      const rt = runtimesRef.current.get(tid);
      if (!rt) return;
      rt.scrollOffset = 0;
      void remoteApi
        .writeRemoteTerminal(host.host_id, rt.termNum, { text: rawText })
        .catch((err) => onShowToast(localizeRemoteError(err, t)));
    },
    [activeTermId, splitTermId, host.host_id, onShowToast, t]
  );

  const paneImeRef = useRef<{
    primary: { composing: boolean; drainQueued: boolean; justEndedAt: number };
    split: { composing: boolean; drainQueued: boolean; justEndedAt: number };
  }>({
    primary: { composing: false, drainQueued: false, justEndedAt: 0 },
    split: { composing: false, drainQueued: false, justEndedAt: 0 },
  });

  const drainPaneInput = useCallback(
    (pane: "primary" | "split") => {
      const st = paneImeRef.current[pane];
      if (st.drainQueued) return;
      st.drainQueued = true;
      queueMicrotask(() => {
        st.drainQueued = false;
        if (st.composing) return;
        const el = pane === "split" ? splitInputRef.current : primaryInputRef.current;
        if (!el) return;
        const val = el.value;
        if (val) {
          el.value = "";
          sendTextToPane(pane, val);
        }
      });
    },
    [sendTextToPane]
  );

  const deliverPasteText = useCallback(
    (pane: "primary" | "split", rawText: string) => {
      if (!rawText) return;
      const tid = pane === "split" ? splitTermId : activeTermId;
      const rt = tid ? runtimesRef.current.get(tid) : undefined;
      if (!rt) return;
      if (!skipMultilinePastePrompt && (rawText.includes("\n") || rawText.includes("\r"))) {
        setPendingMultilinePaste({ pane, text: rawText });
        return;
      }
      sendTextToPane(pane, rt.engine.encodePastePayload(rawText));
    },
    [activeTermId, sendTextToPane, skipMultilinePastePrompt, splitTermId]
  );

  const handlePaneKeyDown = useCallback(
    (pane: "primary" | "split", e: ReactKeyboardEvent<HTMLTextAreaElement>) => {
      const imeSt = paneImeRef.current[pane];
      if (
        imeSt.composing ||
        e.nativeEvent.isComposing ||
        e.keyCode === 229 ||
        e.key === "Process" ||
        e.key === "Unidentified"
      ) {
        return;
      }
      if (
        performance.now() - imeSt.justEndedAt < 40 &&
        (e.key === "Enter" || e.key === "Escape" || e.key === "Backspace" || e.key === " ")
      ) {
        return;
      }

      const isPlainCtrlC =
        e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && (e.key === "c" || e.key === "C");
      if (
        (e.metaKey && (e.key === "c" || e.key === "C")) ||
        (e.ctrlKey && e.shiftKey && (e.key === "c" || e.key === "C")) ||
        isPlainCtrlC
      ) {
        const sel = window.getSelection()?.toString() ?? "";
        if (sel) {
          e.preventDefault();
          void copyTextSafe(sel);
          if (isPlainCtrlC) {
            window.getSelection()?.removeAllRanges();
          }
          onShowToast(t("terminal.copiedSelection"));
          return;
        }
        if (!isPlainCtrlC) {
          return;
        }
      }

      const tid = pane === "split" ? splitTermId : activeTermId;
      const rt = tid ? runtimesRef.current.get(tid) : undefined;
      if (!rt) return;

      // Local scrollback shortcuts: Shift+PageUp / Shift+PageDown
      if (e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey && (e.key === "PageUp" || e.key === "PageDown")) {
        if (!rt.engine.isAlternateScreen()) {
          e.preventDefault();
          const pageLines = Math.max(4, Math.floor(rt.engine.rows * 0.75));
          const delta = e.key === "PageUp" ? pageLines : -pageLines;
          const next = Math.max(0, Math.min(rt.engine.scrollbackLength(), rt.scrollOffset + delta));
          if (next !== rt.scrollOffset) {
            rt.scrollOffset = next;
            setRenderTick((n) => (n + 1) & 0xfffffff);
          }
          return;
        }
      }

      // Explicit Ctrl+Shift+V & Shift+Insert paste (Windows WebView2 & Linux WebKitGTK do not fire native onPaste)
      const isCtrlShiftV =
        e.ctrlKey && e.shiftKey && !e.metaKey && !e.altKey && (e.key === "v" || e.key === "V");
      const isShiftInsert =
        e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey && e.key === "Insert";
      if (isCtrlShiftV || isShiftInsert) {
        e.preventDefault();
        lastPasteAtRef.current = Date.now();
        void pasteTextSafe()
          .then((txt) => {
            if (txt) {
              deliverPasteText(pane, txt);
            }
          })
          .catch(() => {});
        return;
      }

      // macOS Cmd+V fallback when native WebView menu does not dispatch onPaste
      if (e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey && (e.key === "v" || e.key === "V")) {
        const keyAt = Date.now();
        window.setTimeout(() => {
          if (lastPasteAtRef.current >= keyAt) return;
          lastPasteAtRef.current = Date.now();
          void pasteTextSafe()
            .then((txt) => {
              if (txt) {
                deliverPasteText(pane, txt);
              }
            })
            .catch(() => {});
        }, 45);
        return;
      }

      const effectiveCtrl = e.ctrlKey || ctrlArmed;
      const effectiveAlt = e.altKey || altArmed;
      const seq = encodeTerminalKeyEvent(
        {
          key: e.key,
          code: e.code,
          ctrlKey: effectiveCtrl,
          altKey: effectiveAlt,
          shiftKey: e.shiftKey,
          metaKey: e.metaKey,
        },
        rt.engine.appCursorKeys
      );
      if (seq !== null) {
        e.preventDefault();
        if (ctrlArmed) setCtrlArmed(false);
        if (altArmed) setAltArmed(false);
        sendTextToPane(pane, seq);
      }
    },
    [activeTermId, altArmed, ctrlArmed, deliverPasteText, onShowToast, sendTextToPane, splitTermId, t]
  );

  const handlePanePaste = useCallback(
    async (pane: "primary" | "split", e: ReactClipboardEvent<HTMLTextAreaElement>) => {
      if (Date.now() - lastPasteAtRef.current < 40) {
        e.preventDefault();
        return;
      }
      lastPasteAtRef.current = Date.now();
      const tid = pane === "split" ? splitTermId : activeTermId;
      const rt = tid ? runtimesRef.current.get(tid) : undefined;
      if (!rt) return;

      const items = Array.from(e.clipboardData?.items ?? []);
      const imgItem = items.find((it) => it.type.startsWith("image/"));
      if (imgItem) {
        const file = imgItem.getAsFile();
        if (file) {
          e.preventDefault();
          try {
            const buf = new Uint8Array(await file.arrayBuffer());
            let bin = "";
            for (let i = 0; i < buf.length; i++) {
              bin += String.fromCharCode(buf[i]);
            }
            const remotePath = await remoteApi.pasteImageToRemoteTerminal(
              host.host_id,
              target.id,
              btoa(bin),
              file.name || "clipboard.png"
            );
            const injected = `${shellEscapePath(
              remotePath,
              /win/i.test(host.host_platform || "")
            )} `;
            sendTextToPane(pane, rt.engine.encodePastePayload(injected));
            onShowToast(t("terminal.imageUploadedAndInserted", { path: remotePath }));
          } catch (err) {
            onShowToast(`${t("terminal.imagePasteFailed")}: ${localizeRemoteError(err, t)}`);
          }
          return;
        }
      }

      const txt = e.clipboardData?.getData("text/plain") ?? "";
      if (txt) {
        e.preventDefault();
        deliverPasteText(pane, txt);
      }
    },
    [activeTermId, deliverPasteText, host.host_id, host.host_platform, onShowToast, sendTextToPane, splitTermId, t, target.id]
  );

  const handleCloseSession = useCallback(
    async (termId: string) => {
      try {
        const remaining = await remoteApi.closeRemoteTerminal(
          host.host_id,
          target.id,
          termId,
          true
        );
        runtimesRef.current.delete(termId);
        setSessions(remaining);
        if (splitTermId === termId) {
          setSplitTermId(null);
          setFocusedPane("primary");
        }
        if (activeTermId === termId) {
          const next = remaining.find((s) => s.term_id !== splitTermId) ?? remaining[0];
          if (next) {
            await handleAttachExisting(next.term_id, false);
          } else {
            setActiveTermId(null);
          }
        }
      } catch (err) {
        onShowToast(localizeRemoteError(err, t));
      }
    },
    [activeTermId, handleAttachExisting, host.host_id, onShowToast, splitTermId, t, target.id]
  );

  const handleDetachSingleSession = useCallback(
    async (termId: string) => {
      try {
        const updated = await remoteApi.detachRemoteTerminal(host.host_id, target.id, termId);
        setSessions(updated);
        onShowToast(t("terminal.detachedKeepAliveToast"));
        const other = updated.find((s) => s.term_id !== termId && s.term_id !== splitTermId);
        if (splitTermId === termId) {
          setSplitTermId(null);
          setFocusedPane("primary");
        } else if (other) {
          await handleAttachExisting(other.term_id, false);
        } else {
          onBack();
        }
      } catch {
        onBack();
      }
    },
    [handleAttachExisting, host.host_id, onBack, onShowToast, splitTermId, t, target.id]
  );

  const handleDetachBackground = useCallback(
    async (termId: string) => {
      try {
        const updated = await remoteApi.detachRemoteTerminal(host.host_id, target.id, termId);
        setSessions(updated);
        onShowToast(t("terminal.detachedKeepAliveToast"));
        onBack();
      } catch {
        onBack();
      }
    },
    [host.host_id, onBack, onShowToast, t, target.id]
  );

  const handleSubmitRename = useCallback(
    async (termId: string) => {
      const clean = renameDraft.trim();
      setRenamingTermId(null);
      try {
        const updated = await remoteApi.renameRemoteTerminal(
          host.host_id,
          target.id,
          termId,
          clean || null
        );
        setSessions(updated);
      } catch (err) {
        onShowToast(localizeRemoteError(err, t));
      }
    },
    [host.host_id, onShowToast, renameDraft, t, target.id]
  );

  const handleOauthCallbackSubmit = useCallback(async () => {
    const url = oauthCallbackInput.trim();
    if (!url || oauthBridgeBusy) return;
    setOauthBridgeBusy(true);
    try {
      await remoteApi.bridgeRemoteOauthCallback(host.host_id, target.id, url);
      setOauthCallbackInput("");
      setOauthBridgeOpen(false);
      onShowToast(t("terminal.oauthBridgeSuccess"));
    } catch (err) {
      onShowToast(`${t("terminal.oauthBridgeFailed")}: ${localizeRemoteError(err, t)}`);
    } finally {
      setOauthBridgeBusy(false);
    }
  }, [host.host_id, oauthBridgeBusy, oauthCallbackInput, onShowToast, t, target.id]);

  const activeRuntime = activeTermId ? runtimesRef.current.get(activeTermId) : undefined;
  const splitRuntime = splitTermId ? runtimesRef.current.get(splitTermId) : undefined;
  const focusedRuntime = focusedPane === "split" && splitRuntime ? splitRuntime : activeRuntime;

  const focusTerminalInput = (pane: "primary" | "split", force = false) => {
    setFocusedPane(pane);
    if (!force) {
      const sel = window.getSelection();
      if (sel && !sel.isCollapsed && sel.toString().length > 0) {
        return;
      }
    }
    const ref = pane === "split" ? splitInputRef.current : primaryInputRef.current;
    ref?.focus({ preventScroll: true });
  };

  // Auto-focus active terminal input when entering ready state or switching tabs
  useEffect(() => {
    if (lifecycleStage !== "ready" || !activeTermId) return;
    const timer = window.setTimeout(() => {
      focusTerminalInput(focusedPane, true);
    }, 30);
    return () => window.clearTimeout(timer);
  }, [lifecycleStage, activeTermId, focusedPane]);

  // Cleanly detach active panes on unmount so unpolled term_nums never stall host PTY flow control
  useEffect(() => {
    const hostId = host.host_id;
    const targetId = target.id;
    const runtimes = runtimesRef.current;
    return () => {
      for (const tid of Array.from(runtimes.keys())) {
        void remoteApi.detachRemoteTerminal(hostId, targetId, tid).catch(() => {});
      }
    };
  }, [host.host_id, target.id]);

  const renderLifecycleGate = () => {
    if (lifecycleStage === "system" || lifecycleStage === "connection") {
      return (
        <div
          style={{
            flex: 1,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            padding: 24,
          }}
        >
          <div
            style={{
              maxWidth: 420,
              width: "100%",
              padding: "24px 22px",
              borderRadius: 14,
              background: "rgba(15, 23, 42, 0.92)",
              border: "1px solid rgba(56, 189, 248, 0.25)",
              textAlign: "center",
            }}
          >
            <div style={{ fontSize: 15, fontWeight: 700, color: "#f8fafc", marginBottom: 8 }}>
              {lifecycleStage === "system"
                ? t("terminal.stageSystemPreparing")
                : t("terminal.stageConnectingAttempt", {
                    attempt: connectAttempt.cur,
                    max: connectAttempt.max,
                  })}
            </div>
            <div style={{ fontSize: 12.5, color: "#94a3b8" }}>
              {envInfo?.mux_version ?? t("terminal.e2eeZeroVideoBadge")}
            </div>
          </div>
        </div>
      );
    }

    if (lifecycleStage === "unlock") {
      return (
        <div
          style={{
            flex: 1,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            padding: 20,
          }}
        >
          <div
            style={{
              maxWidth: 440,
              width: "100%",
              padding: "24px 22px",
              borderRadius: 14,
              background: "rgba(15, 23, 42, 0.96)",
              border: "1px solid rgba(245, 158, 11, 0.38)",
              display: "flex",
              flexDirection: "column",
              gap: 12,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span style={{ fontSize: 15, fontWeight: 700, color: "#fef3c7" }}>
                {t("terminal.unlockCardTitle")}
              </span>
              {unlockAttempts.used > 0 && (
                <span
                  style={{
                    fontSize: 11.5,
                    padding: "2px 8px",
                    borderRadius: 999,
                    background: "rgba(245, 158, 11, 0.18)",
                    color: "#fbbf24",
                  }}
                >
                  {t("terminal.unlockAttemptsBadge", {
                    used: unlockAttempts.used,
                    max: unlockAttempts.max,
                  })}
                </span>
              )}
            </div>
            <div style={{ fontSize: 12.5, color: "#cbd5e1", lineHeight: 1.55 }}>
              {unlockAutoTrying
                ? t("terminal.unlockAutoTrying")
                : t("terminal.unlockCardDesc")}
            </div>
            {!unlockAutoTrying && (
              <>
                <input
                  type="password"
                  autoFocus
                  value={unlockPassword}
                  onChange={(ev) => setUnlockPassword(ev.target.value)}
                  onKeyDown={(ev) => {
                    if (ev.key === "Enter") void handleSubmitUnlockVerify();
                  }}
                  placeholder={t("terminal.unlockInputPlaceholder")}
                  style={{
                    padding: "9px 12px",
                    borderRadius: 8,
                    border: "1px solid rgba(148, 163, 184, 0.32)",
                    background: "#090d16",
                    color: "#f8fafc",
                    fontSize: 13,
                  }}
                />
                {unlockErrorMsg ? (
                  <div style={{ fontSize: 12, color: "#fca5a5" }}>{unlockErrorMsg}</div>
                ) : null}
                <div style={{ display: "flex", gap: 8, justifyContent: "flex-end", flexWrap: "wrap" }}>
                  {supportsScreenStage ? (
                    <button
                      type="button"
                      onClick={onSwitchToDesktopStage}
                      style={{
                        padding: "7px 12px",
                        borderRadius: 8,
                        border: "1px solid rgba(148, 163, 184, 0.28)",
                        background: "rgba(30, 41, 59, 0.75)",
                        color: "#e2e8f0",
                        fontSize: 12.5,
                        cursor: "pointer",
                      }}
                    >
                      {t("terminal.switchToDesktop")}
                    </button>
                  ) : null}
                  <button
                    type="button"
                    disabled={unlockBusy || !unlockPassword.trim()}
                    onClick={() => void handleSubmitUnlockVerify()}
                    style={{
                      padding: "7px 16px",
                      borderRadius: 8,
                      border: "none",
                      background: "#0284c7",
                      color: "#ffffff",
                      fontSize: 12.5,
                      fontWeight: 600,
                      cursor: "pointer",
                    }}
                  >
                    {unlockBusy
                      ? t("terminal.unlockVerifyingBtn")
                      : t("terminal.unlockSubmitBtn")}
                  </button>
                </div>
              </>
            )}
          </div>
        </div>
      );
    }

    if (lifecycleStage === "hint") {
      return (
        <div
          style={{
            flex: 1,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            padding: 20,
          }}
        >
          <div
            style={{
              maxWidth: 440,
              width: "100%",
              padding: "24px 22px",
              borderRadius: 14,
              background: "rgba(15, 23, 42, 0.96)",
              border: "1px solid rgba(248, 113, 113, 0.35)",
              display: "flex",
              flexDirection: "column",
              gap: 12,
            }}
          >
            <div style={{ fontSize: 15, fontWeight: 700, color: "#fecaca" }}>
              {t("terminal.openFailed")}
            </div>
            <div style={{ fontSize: 12.5, color: "#cbd5e1", lineHeight: 1.55 }}>
              {hintErrorMsg || t("terminal.openFailed")}
            </div>
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end", flexWrap: "wrap" }}>
              {supportsScreenStage ? (
                <button
                  type="button"
                  onClick={onSwitchToDesktopStage}
                  style={{
                    padding: "7px 12px",
                    borderRadius: 8,
                    border: "1px solid rgba(99, 102, 241, 0.4)",
                    background: "rgba(99, 102, 241, 0.16)",
                    color: "#c7d2fe",
                    fontSize: 12.5,
                    cursor: "pointer",
                  }}
                >
                  {t("terminal.switchToDesktop")}
                </button>
              ) : null}
              <button
                type="button"
                onClick={() => setBootNonce((n) => n + 1)}
                style={{
                  padding: "7px 15px",
                  borderRadius: 8,
                  border: "1px solid rgba(56, 189, 248, 0.45)",
                  background: "rgba(56, 189, 248, 0.18)",
                  color: "#bae6fd",
                  fontSize: 12.5,
                  fontWeight: 600,
                  cursor: "pointer",
                }}
              >
                {t("terminal.retryConnectBtn")}
              </button>
            </div>
          </div>
        </div>
      );
    }

    return null;
  };

  const renderTerminalPane = (
    pane: "primary" | "split",
    termId: string | null,
    rt: AttachedPaneRuntime | undefined
  ) => {
    const summary = sessions.find((s) => s.term_id === termId) ?? null;
    const isFocused = focusedPane === pane;
    const rows = rt ? rt.engine.getViewportSpans(rt.scrollOffset, isFocused) : [];

    return (
      <div
        key={pane}
        onClick={() => focusTerminalInput(pane)}
        onContextMenu={(ev) => {
          ev.preventDefault();
          const sel = window.getSelection()?.toString() ?? "";
          if (sel) {
            void copyTextSafe(sel);
            window.getSelection()?.removeAllRanges();
            onShowToast(t("terminal.copiedSelection"));
            return;
          }
          if (rt) {
            void pasteTextSafe()
              .then((txt) => {
                if (txt) {
                  deliverPasteText(pane, txt);
                }
              })
              .catch(() => {});
          }
        }}
        style={{
          flex: 1,
          minWidth: 0,
          minHeight: 0,
          display: "flex",
          flexDirection: "column",
          background: "#0b1120",
          borderRadius: 10,
          border: isFocused
            ? "1px solid rgba(56, 189, 248, 0.55)"
            : "1px solid rgba(148, 163, 184, 0.18)",
          overflow: "hidden",
          position: "relative",
        }}
      >
        {/* Compact pane header */}
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            padding: "5px 10px",
            background: "rgba(15, 23, 42, 0.92)",
            borderBottom: "1px solid rgba(148, 163, 184, 0.14)",
            fontSize: 11.5,
            color: "#94a3b8",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
            <span
              style={{
                width: 7,
                height: 7,
                borderRadius: "50%",
                background:
                  summary?.state === "exited"
                    ? "#ef4444"
                    : summary?.bell_pending
                    ? "#f59e0b"
                    : "#22c55e",
                flexShrink: 0,
              }}
            />
            <span
              style={{
                color: "#e2e8f0",
                fontWeight: 600,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {summary?.custom_title ||
                summary?.osc_title ||
                summary?.foreground_cmd ||
                summary?.shell ||
                t("terminal.untitledSession")}
            </span>
            {rt?.engine.cwd || summary?.cwd ? (
              <span
                title={rt?.engine.cwd || summary?.cwd}
                style={{
                  color: "#7dd3fc",
                  background: "rgba(56, 189, 248, 0.1)",
                  border: "1px solid rgba(56, 189, 248, 0.25)",
                  borderRadius: 999,
                  padding: "1px 7px",
                  fontSize: 10.5,
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                  maxWidth: 260,
                }}
              >
                {rt?.engine.cwd || summary?.cwd}
              </span>
            ) : null}
            {rt && rt.engine.lastExitCode !== null ? (
              <span
                style={{
                  padding: "1px 6px",
                  borderRadius: 999,
                  fontSize: 10.5,
                  fontWeight: 700,
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                  background:
                    rt.engine.lastExitCode === 0
                      ? "rgba(16, 185, 129, 0.16)"
                      : "rgba(239, 68, 68, 0.18)",
                  border:
                    rt.engine.lastExitCode === 0
                      ? "1px solid rgba(16, 185, 129, 0.35)"
                      : "1px solid rgba(248, 113, 113, 0.4)",
                  color: rt.engine.lastExitCode === 0 ? "#34d399" : "#fca5a5",
                  flexShrink: 0,
                }}
              >
                exit {rt.engine.lastExitCode}
              </span>
            ) : null}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {rt && rt.scrollOffset > 0 ? (
              <button
                type="button"
                onClick={(ev) => {
                  ev.stopPropagation();
                  rt.scrollOffset = 0;
                  setRenderTick((n) => (n + 1) & 0xfffffff);
                }}
                style={{
                  padding: "2px 7px",
                  borderRadius: 5,
                  border: "1px solid rgba(56, 189, 248, 0.4)",
                  background: "rgba(56, 189, 248, 0.14)",
                  color: "#38bdf8",
                  fontSize: 11,
                  cursor: "pointer",
                }}
              >
                {t("terminal.jumpToBottom")}
              </button>
            ) : null}
            {rt?.detectedAuthUrl ? (
              <button
                type="button"
                onClick={(ev) => {
                  ev.stopPropagation();
                  void remoteApi.openExternalUrl(rt.detectedAuthUrl!);
                  setOauthBridgeOpen(true);
                }}
                style={{
                  padding: "2px 8px",
                  borderRadius: 5,
                  border: "1px solid rgba(168, 85, 247, 0.45)",
                  background: "rgba(168, 85, 247, 0.16)",
                  color: "#d8b4fe",
                  fontSize: 11,
                  cursor: "pointer",
                }}
              >
                {t("terminal.openAuthLink")}
              </button>
            ) : null}
            {pane === "split" ? (
              <button
                type="button"
                onClick={(ev) => {
                  ev.stopPropagation();
                  setSplitTermId(null);
                  setFocusedPane("primary");
                }}
                style={{
                  padding: "2px 6px",
                  borderRadius: 5,
                  border: "1px solid rgba(148, 163, 184, 0.25)",
                  background: "transparent",
                  color: "#94a3b8",
                  fontSize: 11,
                  cursor: "pointer",
                }}
              >
                {t("terminal.unsplit")}
              </button>
            ) : null}
          </div>
        </div>

        {/* Hidden IME / hardware keyboard capture textarea (uncontrolled so React never resets mid-IME preedit) */}
        <textarea
          ref={pane === "split" ? splitInputRef : primaryInputRef}
          aria-label={t("terminal.inputAriaLabel")}
          autoCapitalize="off"
          autoComplete="off"
          autoCorrect="off"
          spellCheck={false}
          defaultValue=""
          onCompositionStart={() => {
            paneImeRef.current[pane].composing = true;
          }}
          onCompositionUpdate={() => {
            paneImeRef.current[pane].composing = true;
          }}
          onCompositionEnd={() => {
            const st = paneImeRef.current[pane];
            st.composing = false;
            st.justEndedAt = performance.now();
            drainPaneInput(pane);
          }}
          onChange={(ev) => {
            const nativeEv = ev.nativeEvent as InputEvent | undefined;
            if (paneImeRef.current[pane].composing || nativeEv?.isComposing) {
              return;
            }
            drainPaneInput(pane);
          }}
          onKeyDown={(ev) => handlePaneKeyDown(pane, ev)}
          onPaste={(ev) => void handlePanePaste(pane, ev)}
          style={{
            position: "absolute",
            opacity: 0,
            width: 1,
            height: 1,
            left: Math.max(8, 12 + (rt ? rt.engine.cursorCol * measureMonoCharWidth(isMobile ? 12.5 : 13.5) : 0)),
            top: Math.max(36, 40 + (rt ? rt.engine.cursorRow * (isMobile ? 17 : 19) : 0)),
            pointerEvents: "none",
          }}
        />

        {/* VT Grid with SGR mouse forwarding, proportional scroll & Alternate-Screen wheel forwarding */}
        <div
          onMouseDown={(ev) => {
            if (!rt || !rt.engine.isMouseTrackingEnabled() || ev.shiftKey || ev.altKey) return;
            const rect = ev.currentTarget.getBoundingClientRect();
            const fontSizePx = isMobile ? 12.5 : 13.5;
            const charW = measureMonoCharWidth(fontSizePx);
            const lineH = isMobile ? 17 : 19;
            const col = Math.floor((ev.clientX - rect.left - 12) / charW) + 1;
            const row = Math.floor((ev.clientY - rect.top - 8) / lineH) + 1;
            const seq = rt.engine.encodeMouseEvent(ev.button, col, row, true);
            if (seq) {
              ev.preventDefault();
              focusTerminalInput(pane, true);
              sendTextToPane(pane, seq);
            }
          }}
          onMouseUp={(ev) => {
            if (!rt || !rt.engine.isMouseTrackingEnabled() || ev.shiftKey || ev.altKey) return;
            const rect = ev.currentTarget.getBoundingClientRect();
            const fontSizePx = isMobile ? 12.5 : 13.5;
            const charW = measureMonoCharWidth(fontSizePx);
            const lineH = isMobile ? 17 : 19;
            const col = Math.floor((ev.clientX - rect.left - 12) / charW) + 1;
            const row = Math.floor((ev.clientY - rect.top - 8) / lineH) + 1;
            const seq = rt.engine.encodeMouseEvent(ev.button, col, row, false);
            if (seq) {
              ev.preventDefault();
              sendTextToPane(pane, seq);
            }
          }}
          onWheel={(ev) => {
            if (!rt) return;
            const rawLines = Math.max(1, Math.min(6, Math.round(Math.abs(ev.deltaY) / 36)));
            if (rt.engine.isMouseTrackingEnabled() && !ev.shiftKey && !ev.altKey) {
              const rect = ev.currentTarget.getBoundingClientRect();
              const fontSizePx = isMobile ? 12.5 : 13.5;
              const charW = measureMonoCharWidth(fontSizePx);
              const lineH = isMobile ? 17 : 19;
              const col = Math.floor((ev.clientX - rect.left - 12) / charW) + 1;
              const row = Math.floor((ev.clientY - rect.top - 8) / lineH) + 1;
              const wheelDir = ev.deltaY < 0 ? "up" : "down";
              const seq = rt.engine.encodeMouseEvent(0, col, row, true, wheelDir);
              if (seq) {
                ev.preventDefault();
                sendTextToPane(pane, seq.repeat(Math.min(3, rawLines)));
                return;
              }
            }
            if (rt.engine.isAlternateScreen()) {
              const seq = ev.deltaY < 0
                ? (rt.engine.appCursorKeys ? "\x1bOA" : "\x1b[A")
                : (rt.engine.appCursorKeys ? "\x1bOB" : "\x1b[B");
              sendTextToPane(pane, seq.repeat(Math.min(3, rawLines)));
              return;
            }
            const deltaLines = ev.deltaY < 0 ? rawLines : -rawLines;
            const next = Math.max(
              0,
              Math.min(rt.engine.scrollbackLength(), rt.scrollOffset + deltaLines)
            );
            if (next !== rt.scrollOffset) {
              rt.scrollOffset = next;
              setRenderTick((n) => (n + 1) & 0xfffffff);
            }
          }}
          style={{
            flex: 1,
            padding: "8px 12px",
            overflow: "hidden",
            fontFamily: TERM_FONT_STACK,
            fontSize: isMobile ? 12.5 : 13.5,
            lineHeight: isMobile ? "17px" : "19px",
            color: "#e2e8f0",
            userSelect: "text",
            cursor: "text",
          }}
        >
          {rows.map((spans, rIdx) => (
            <div
              key={rIdx}
              style={{
                whiteSpace: "pre",
                height: isMobile ? 17 : 19,
                overflow: "hidden",
              }}
            >
              {spans.map((sp, sIdx) => {
                const fg = sp.style.inverse
                  ? sp.style.bg ?? "#0b1120"
                  : sp.style.fg ?? "#e2e8f0";
                const bg = sp.style.inverse
                  ? sp.style.fg ?? "#e2e8f0"
                  : sp.style.bg ?? "transparent";
                return (
                  <span
                    key={sIdx}
                    style={{
                      color: sp.isCursor ? "#0b1120" : fg,
                      background: sp.isCursor ? "#38bdf8" : bg,
                      fontWeight: sp.style.bold ? 700 : 400,
                      opacity: sp.style.dim ? 0.68 : 1,
                      fontStyle: sp.style.italic ? "italic" : "normal",
                      textDecoration: sp.style.underline ? "underline" : "none",
                    }}
                  >
                    {sp.text}
                  </span>
                );
              })}
            </div>
          ))}
        </div>

        {/* Tombstone Banner when session exited */}
        {summary?.state === "exited" || rt?.exitedReason ? (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              padding: "7px 12px",
              background: "rgba(127, 29, 29, 0.36)",
              borderTop: "1px solid rgba(248, 113, 113, 0.32)",
              fontSize: 12,
              color: "#fecaca",
            }}
          >
            <span>
              {t("terminal.exitedBanner", {
                code: String(summary?.exit_code ?? rt?.exitedCode ?? 0),
              })}
            </span>
            <div style={{ display: "flex", gap: 8 }}>
              <button
                type="button"
                onClick={(ev) => {
                  ev.stopPropagation();
                  void handleOpenNewSession(summary?.shell, pane === "split");
                }}
                style={{
                  padding: "3px 10px",
                  borderRadius: 6,
                  border: "1px solid rgba(56, 189, 248, 0.45)",
                  background: "rgba(56, 189, 248, 0.16)",
                  color: "#bae6fd",
                  fontSize: 11.5,
                  cursor: "pointer",
                }}
              >
                {t("terminal.reopenShell")}
              </button>
              {termId ? (
                <button
                  type="button"
                  onClick={(ev) => {
                    ev.stopPropagation();
                    void handleCloseSession(termId);
                  }}
                  style={{
                    padding: "3px 10px",
                    borderRadius: 6,
                    border: "1px solid rgba(248, 113, 113, 0.4)",
                    background: "rgba(248, 113, 113, 0.14)",
                    color: "#fecaca",
                    fontSize: 11.5,
                    cursor: "pointer",
                  }}
                >
                  {t("terminal.clearTombstone")}
                </button>
              ) : null}
            </div>
          </div>
        ) : null}
      </div>
    );
  };

  const gateView = renderLifecycleGate();

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        width: "100%",
        height: "100%",
        minHeight: 0,
        background: "#070b14",
        color: "#e2e8f0",
        position: "relative",
      }}
    >
      {/* Top Toolbar: Back + Host Identity + Mux Badge + Zero-Video Badge + Telemetry + Actions */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: 8,
          padding: isMobile ? "8px 10px" : "9px 14px",
          background: "rgba(15, 23, 42, 0.96)",
          borderBottom: "1px solid rgba(148, 163, 184, 0.16)",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0, flexWrap: "wrap" }}>
          <button
            type="button"
            onClick={() =>
              activeTermId ? void handleDetachBackground(activeTermId) : onBack()
            }
            style={{
              padding: "5px 10px",
              borderRadius: 7,
              border: "1px solid rgba(148, 163, 184, 0.25)",
              background: "rgba(30, 41, 59, 0.8)",
              color: "#e2e8f0",
              fontSize: 12,
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            {t("terminal.backKeepAlive")}
          </button>
          <span style={{ fontWeight: 700, fontSize: 13.5, color: "#f8fafc" }}>
            {host.host_name}
          </span>
          {(() => {
            const chip = resolveHostTransportSummary(t, host, {
              compact: false,
              includeRtt: false,
            });
            return (
              <span className={`kr-pro-transport-chip on-dark ${chip.tone}`}>
                {chip.label}
              </span>
            );
          })()}
          <span
            style={{
              padding: "2px 7px",
              borderRadius: 999,
              background: "rgba(16, 185, 129, 0.14)",
              border: "1px solid rgba(16, 185, 129, 0.35)",
              color: "#34d399",
              fontSize: 11,
              fontWeight: 600,
            }}
          >
            {t("terminal.e2eeZeroVideoBadge")} · {Math.max(1, host.rtt_ms)}ms
          </span>
          {envInfo?.mux_version ? (
            <span
              style={{
                padding: "2px 7px",
                borderRadius: 999,
                background: "rgba(56, 189, 248, 0.12)",
                border: "1px solid rgba(56, 189, 248, 0.3)",
                color: "#7dd3fc",
                fontSize: 11,
                fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
              }}
            >
              {envInfo.mux_version}
            </span>
          ) : null}
          {focusedRuntime?.engine.cwd ? (
            <span
              title={focusedRuntime.engine.cwd}
              style={{
                padding: "2px 7px",
                borderRadius: 999,
                background: "rgba(56, 189, 248, 0.12)",
                border: "1px solid rgba(56, 189, 248, 0.28)",
                color: "#7dd3fc",
                fontSize: 11,
                fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
                maxWidth: 200,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {focusedRuntime.engine.cwd}
            </span>
          ) : null}
          {focusedRuntime && focusedRuntime.engine.lastExitCode !== null ? (
            <span
              style={{
                padding: "2px 7px",
                borderRadius: 999,
                background:
                  focusedRuntime.engine.lastExitCode === 0
                    ? "rgba(16, 185, 129, 0.16)"
                    : "rgba(239, 68, 68, 0.18)",
                border:
                  focusedRuntime.engine.lastExitCode === 0
                    ? "1px solid rgba(16, 185, 129, 0.35)"
                    : "1px solid rgba(248, 113, 113, 0.4)",
                color: focusedRuntime.engine.lastExitCode === 0 ? "#34d399" : "#fca5a5",
                fontSize: 11,
                fontWeight: 600,
                fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
              }}
            >
              exit {focusedRuntime.engine.lastExitCode}
            </span>
          ) : null}
          {telemetry ? (
            <span style={{ fontSize: 11.5, color: "#94a3b8" }}>
              CPU {telemetry.cpu_usage_pct.toFixed(0)}% · RAM{" "}
              {formatBytesCompact(telemetry.mem_used_bytes)}/
              {formatBytesCompact(telemetry.mem_total_bytes)}
            </span>
          ) : null}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <select
            value={selectedShell}
            onChange={(ev) => setSelectedShell(ev.target.value)}
            style={{
              padding: "4px 8px",
              borderRadius: 6,
              border: "1px solid rgba(148, 163, 184, 0.24)",
              background: "#0f172a",
              color: "#cbd5e1",
              fontSize: 12,
            }}
          >
            <option value="">{t("terminal.defaultShell")}</option>
            {availableShells.map((sh) => (
              <option key={sh} value={sh}>
                {sh}
              </option>
            ))}
          </select>

          <button
            type="button"
            disabled={busyOpening || Boolean(gateView)}
            onClick={() => void handleOpenNewSession(undefined, false)}
            style={{
              padding: "4px 10px",
              borderRadius: 6,
              border: "1px solid rgba(56, 189, 248, 0.4)",
              background: "rgba(56, 189, 248, 0.15)",
              color: "#7dd3fc",
              fontSize: 12,
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            + {t("terminal.newTab")}
          </button>

          {envInfo?.supports_local_co_view && activeTermId && !gateView ? (
            <button
              type="button"
              disabled={coViewBusy}
              onClick={() => void handleOpenLocalCoView()}
              title={t("terminal.localCoViewHint")}
              style={{
                padding: "4px 10px",
                borderRadius: 6,
                border: "1px solid rgba(16, 185, 129, 0.38)",
                background: "rgba(16, 185, 129, 0.14)",
                color: "#6ee7b7",
                fontSize: 12,
                cursor: "pointer",
              }}
            >
              {t("terminal.localCoViewBtn")}
            </button>
          ) : null}

          {!isMobile && !gateView ? (
            <button
              type="button"
              disabled={busyOpening}
              onClick={() => {
                if (splitTermId) {
                  setSplitTermId(null);
                  setFocusedPane("primary");
                } else {
                  const other = sessions.find(
                    (s) => s.term_id !== activeTermId && s.state !== "exited"
                  );
                  if (other) {
                    void handleAttachExisting(other.term_id, true);
                  } else {
                    void handleOpenNewSession(undefined, true);
                  }
                }
              }}
              style={{
                padding: "4px 10px",
                borderRadius: 6,
                border: "1px solid rgba(148, 163, 184, 0.26)",
                background: splitTermId ? "rgba(99, 102, 241, 0.22)" : "rgba(30, 41, 59, 0.7)",
                color: "#e2e8f0",
                fontSize: 12,
                cursor: "pointer",
              }}
            >
              {splitTermId ? t("terminal.unsplit") : t("terminal.splitView")}
            </button>
          ) : null}

          <button
            type="button"
            onClick={() => setOauthBridgeOpen((v) => !v)}
            style={{
              padding: "4px 10px",
              borderRadius: 6,
              border: "1px solid rgba(168, 85, 247, 0.35)",
              background: oauthBridgeOpen
                ? "rgba(168, 85, 247, 0.24)"
                : "rgba(30, 41, 59, 0.7)",
              color: "#e9d5ff",
              fontSize: 12,
              cursor: "pointer",
            }}
          >
            {t("terminal.oauthBridgeBtn")}
          </button>

          {onOpenFileTransfer ? (
            <button
              type="button"
              onClick={onOpenFileTransfer}
              style={{
                padding: "4px 10px",
                borderRadius: 6,
                border: "1px solid rgba(148, 163, 184, 0.26)",
                background: "rgba(30, 41, 59, 0.7)",
                color: "#cbd5e1",
                fontSize: 12,
                cursor: "pointer",
              }}
            >
              {t("terminal.filesBtn")}
            </button>
          ) : null}

          {supportsScreenStage ? (
            <button
              type="button"
              onClick={onSwitchToDesktopStage}
              style={{
                padding: "4px 10px",
                borderRadius: 6,
                border: "1px solid rgba(99, 102, 241, 0.4)",
                background: "rgba(99, 102, 241, 0.16)",
                color: "#c7d2fe",
                fontSize: 12,
                cursor: "pointer",
              }}
            >
              {t("terminal.switchToDesktop")}
            </button>
          ) : null}
        </div>
      </div>

      {/* Stage 4 (`resume`): Non-intrusive Reconnecting Banner */}
      {lifecycleStage === "resume" ? (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "6px 14px",
            background: "rgba(245, 158, 11, 0.18)",
            borderBottom: "1px solid rgba(245, 158, 11, 0.35)",
            color: "#fde68a",
            fontSize: 12,
            fontWeight: 600,
          }}
        >
          <span>{t("terminal.stageResumingBanner")}</span>
          <button
            type="button"
            onClick={() => setBootNonce((n) => n + 1)}
            style={{
              padding: "3px 10px",
              borderRadius: 6,
              border: "1px solid rgba(251, 191, 36, 0.55)",
              background: "rgba(245, 158, 11, 0.25)",
              color: "#fef3c7",
              fontSize: 11.5,
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            {t("terminal.retryConnect", { defaultValue: "Reconnect Now" })}
          </button>
        </div>
      ) : null}

      {/* OAuth Localhost Callback Tunnel Bar */}
      {oauthBridgeOpen ? (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            flexWrap: "wrap",
            padding: "7px 14px",
            background: "rgba(59, 7, 100, 0.32)",
            borderBottom: "1px solid rgba(168, 85, 247, 0.28)",
            fontSize: 12,
          }}
        >
          <span style={{ color: "#e9d5ff", fontWeight: 600 }}>
            {t("terminal.oauthBridgeLabel")}
          </span>
          <input
            type="text"
            value={oauthCallbackInput}
            onChange={(ev) => setOauthCallbackInput(ev.target.value)}
            placeholder="http://localhost:54545/callback?code=..."
            style={{
              flex: 1,
              minWidth: 220,
              padding: "5px 9px",
              borderRadius: 6,
              border: "1px solid rgba(168, 85, 247, 0.4)",
              background: "#0f172a",
              color: "#f8fafc",
              fontSize: 12,
            }}
          />
          <button
            type="button"
            disabled={oauthBridgeBusy || !oauthCallbackInput.trim()}
            onClick={() => void handleOauthCallbackSubmit()}
            style={{
              padding: "5px 12px",
              borderRadius: 6,
              border: "none",
              background: "#9333ea",
              color: "#ffffff",
              fontSize: 12,
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            {t("terminal.oauthBridgeSend")}
          </button>
        </div>
      ) : null}

      {gateView ? (
        gateView
      ) : (
        <>
          {/* Persistent Multi-Session Tab Strip */}
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 6,
              padding: "6px 12px",
              overflowX: "auto",
              background: "rgba(15, 23, 42, 0.75)",
              borderBottom: "1px solid rgba(148, 163, 184, 0.14)",
            }}
          >
            {sessions.map((sess, idx) => {
              const isPrimary = sess.term_id === activeTermId;
              const isSplit = sess.term_id === splitTermId;
              const label =
                sess.custom_title ||
                sess.osc_title ||
                `${sess.foreground_cmd || sess.shell} #${idx + 1}`;
              return (
                <div
                  key={sess.term_id}
                  onClick={() => {
                    if (activeTermId && activeTermId !== sess.term_id && activeTermId !== splitTermId) {
                      void remoteApi.detachRemoteTerminal(host.host_id, target.id, activeTermId).catch(() => {});
                    }
                    void handleAttachExisting(sess.term_id, false);
                  }}
                  onDoubleClick={() => {
                    setRenamingTermId(sess.term_id);
                    setRenameDraft(sess.custom_title ?? label);
                  }}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    padding: "4px 9px",
                    borderRadius: 7,
                    border: isPrimary
                      ? "1px solid rgba(56, 189, 248, 0.55)"
                      : isSplit
                      ? "1px solid rgba(129, 140, 248, 0.45)"
                      : "1px solid rgba(148, 163, 184, 0.18)",
                    background: isPrimary
                      ? "rgba(56, 189, 248, 0.14)"
                      : isSplit
                      ? "rgba(99, 102, 241, 0.14)"
                      : "rgba(30, 41, 59, 0.55)",
                    fontSize: 12,
                    cursor: "pointer",
                    flexShrink: 0,
                  }}
                >
                  {renamingTermId === sess.term_id ? (
                    <input
                      type="text"
                      autoFocus
                      value={renameDraft}
                      onClick={(ev) => ev.stopPropagation()}
                      onChange={(ev) => setRenameDraft(ev.target.value)}
                      onBlur={() => void handleSubmitRename(sess.term_id)}
                      onKeyDown={(ev) => {
                        if (ev.key === "Enter") void handleSubmitRename(sess.term_id);
                        if (ev.key === "Escape") setRenamingTermId(null);
                      }}
                      style={{
                        width: 110,
                        padding: "1px 5px",
                        borderRadius: 4,
                        border: "1px solid #38bdf8",
                        background: "#0f172a",
                        color: "#f8fafc",
                        fontSize: 11.5,
                      }}
                    />
                  ) : (
                    <span
                      style={{
                        maxWidth: 165,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {label}
                    </span>
                  )}

                  {sess.bell_pending && !isPrimary ? (
                    <span
                      style={{
                        padding: "1px 5px",
                        borderRadius: 999,
                        background: "rgba(245, 158, 11, 0.2)",
                        color: "#fbbf24",
                        fontSize: 10.5,
                        fontWeight: 700,
                      }}
                    >
                      {t("terminal.bellPendingBadge")}
                    </span>
                  ) : null}

                  {sess.state === "exited" ? (
                    <span style={{ color: "#f87171", fontSize: 10.5 }}>
                      [{sess.exit_code ?? 0}]
                    </span>
                  ) : null}

                  <button
                    type="button"
                    title={t("terminal.closeSessionTitle")}
                    onClick={(ev) => {
                      ev.stopPropagation();
                      if (sess.state === "exited") {
                        void handleCloseSession(sess.term_id);
                      } else {
                        setClosePromptSession(sess);
                      }
                    }}
                    style={{
                      border: "none",
                      background: "transparent",
                      color: "#94a3b8",
                      fontSize: 12,
                      padding: "0 2px",
                      cursor: "pointer",
                    }}
                  >
                    ×
                  </button>
                </div>
              );
            })}
          </div>

          {/* Main Terminal Viewport (Single or Split) */}
          <div
            ref={primaryBoxRef}
            style={{
              flex: 1,
              minHeight: 0,
              display: "flex",
              gap: 8,
              padding: 8,
            }}
          >
            {renderTerminalPane("primary", activeTermId, activeRuntime)}
            {splitTermId ? renderTerminalPane("split", splitTermId, splitRuntime) : null}
          </div>

          {/* AI CLI Quick Action & Mobile Hotkey Bar */}
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 5,
              padding: isMobile ? "6px 8px 10px" : "6px 12px 8px",
              background: "rgba(15, 23, 42, 0.96)",
              borderTop: "1px solid rgba(148, 163, 184, 0.16)",
            }}
          >
            <div style={{ display: "flex", gap: 6, overflowX: "auto" }}>
              {[
                { label: "Esc", action: () => sendTextToPane(focusedPane, "\x1b") },
                { label: "Tab", action: () => sendTextToPane(focusedPane, "\t") },
                { label: "Shift+Tab", action: () => sendTextToPane(focusedPane, "\x1b[Z") },
                {
                  label: "Shift+Enter",
                  action: () => sendTextToPane(focusedPane, "\x1b[13;2u"),
                },
                {
                  label: "Ctrl+C",
                  action: () => {
                    if (focusedRuntime) {
                      void remoteApi
                        .signalRemoteTerminal(host.host_id, focusedRuntime.termNum, "sigint")
                        .catch(() => sendTextToPane(focusedPane, "\x03"));
                    }
                  },
                },
                { label: "Ctrl+D", action: () => sendTextToPane(focusedPane, "\x04") },
                { label: "Ctrl+Z", action: () => sendTextToPane(focusedPane, "\x1a") },
                { label: "y + Enter", action: () => sendTextToPane(focusedPane, "y\r") },
              ].map((btn) => (
                <button
                  key={btn.label}
                  type="button"
                  onClick={() => {
                    btn.action();
                    focusTerminalInput(focusedPane);
                  }}
                  style={{
                    padding: "4px 9px",
                    borderRadius: 6,
                    border: "1px solid rgba(148, 163, 184, 0.24)",
                    background: "rgba(30, 41, 59, 0.85)",
                    color: "#e2e8f0",
                    fontSize: 11.5,
                    fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
                    flexShrink: 0,
                    cursor: "pointer",
                  }}
                >
                  {btn.label}
                </button>
              ))}

              <button
                type="button"
                onClick={() => {
                  setCtrlArmed((v) => !v);
                  focusTerminalInput(focusedPane);
                }}
                style={{
                  padding: "4px 9px",
                  borderRadius: 6,
                  border: ctrlArmed
                    ? "1px solid #38bdf8"
                    : "1px solid rgba(148, 163, 184, 0.24)",
                  background: ctrlArmed ? "rgba(56, 189, 248, 0.22)" : "rgba(30, 41, 59, 0.85)",
                  color: "#e2e8f0",
                  fontSize: 11.5,
                  flexShrink: 0,
                  cursor: "pointer",
                }}
              >
                Ctrl
              </button>

              <button
                type="button"
                onClick={() => {
                  setAltArmed((v) => !v);
                  focusTerminalInput(focusedPane);
                }}
                style={{
                  padding: "4px 9px",
                  borderRadius: 6,
                  border: altArmed
                    ? "1px solid #38bdf8"
                    : "1px solid rgba(148, 163, 184, 0.24)",
                  background: altArmed ? "rgba(56, 189, 248, 0.22)" : "rgba(30, 41, 59, 0.85)",
                  color: "#e2e8f0",
                  fontSize: 11.5,
                  flexShrink: 0,
                  cursor: "pointer",
                }}
              >
                Alt
              </button>

              {[
                { label: "↑", seq: focusedRuntime?.engine.appCursorKeys ? "\x1bOA" : "\x1b[A" },
                { label: "↓", seq: focusedRuntime?.engine.appCursorKeys ? "\x1bOB" : "\x1b[B" },
                { label: "←", seq: focusedRuntime?.engine.appCursorKeys ? "\x1bOD" : "\x1b[D" },
                { label: "→", seq: focusedRuntime?.engine.appCursorKeys ? "\x1bOC" : "\x1b[C" },
                { label: "/", seq: "/" },
                { label: "-", seq: "-" },
                { label: "|", seq: "|" },
              ].map((k) => (
                <button
                  key={k.label}
                  type="button"
                  onClick={() => {
                    sendTextToPane(focusedPane, k.seq);
                    focusTerminalInput(focusedPane);
                  }}
                  style={{
                    padding: "4px 9px",
                    borderRadius: 6,
                    border: "1px solid rgba(148, 163, 184, 0.24)",
                    background: "rgba(30, 41, 59, 0.85)",
                    color: "#e2e8f0",
                    fontSize: 11.5,
                    fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
                    flexShrink: 0,
                    cursor: "pointer",
                  }}
                >
                  {k.label}
                </button>
              ))}

              <button
                type="button"
                onClick={async () => {
                  if (!focusedRuntime) return;
                  try {
                    const txt = await pasteTextSafe();
                    if (txt) {
                      deliverPasteText(focusedPane, txt);
                    }
                  } catch {
                    // ignore permission error
                  }
                  focusTerminalInput(focusedPane);
                }}
                style={{
                  padding: "4px 10px",
                  borderRadius: 6,
                  border: "1px solid rgba(56, 189, 248, 0.35)",
                  background: "rgba(56, 189, 248, 0.14)",
                  color: "#bae6fd",
                  fontSize: 11.5,
                  flexShrink: 0,
                  cursor: "pointer",
                }}
              >
                {t("terminal.pasteBtn")}
              </button>
            </div>
          </div>
        </>
      )}

      {/* Multiline Paste Confirmation Guard (`docs/11` §7) */}
      {pendingMultilinePaste ? (
        <div
          onClick={() => setPendingMultilinePaste(null)}
          style={{
            position: "fixed",
            inset: 0,
            zIndex: 92,
            background: "rgba(2, 6, 23, 0.74)",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            padding: 16,
          }}
        >
          <div
            onClick={(ev) => ev.stopPropagation()}
            style={{
              maxWidth: 480,
              width: "100%",
              borderRadius: 14,
              background: "#0f172a",
              border: "1px solid rgba(251, 191, 36, 0.42)",
              padding: "18px 18px",
              display: "flex",
              flexDirection: "column",
              gap: 10,
            }}
          >
            <div style={{ fontSize: 14.5, fontWeight: 700, color: "#fef3c7" }}>
              {t("terminal.multilinePasteTitle", {
                lines: pendingMultilinePaste.text.split(/\r?\n/).length,
              })}
            </div>
            <div style={{ fontSize: 12.5, color: "#94a3b8", lineHeight: 1.5 }}>
              {t("terminal.multilinePasteDesc")}
            </div>
            <pre
              style={{
                margin: 0,
                padding: "8px 10px",
                borderRadius: 8,
                background: "#020617",
                border: "1px solid rgba(148, 163, 184, 0.2)",
                color: "#e2e8f0",
                fontSize: 11.5,
                fontFamily: TERM_FONT_STACK,
                maxHeight: 180,
                overflow: "auto",
                whiteSpace: "pre-wrap",
                wordBreak: "break-all",
              }}
            >
              {pendingMultilinePaste.text.slice(0, 4000)}
            </pre>
            <label
              style={{
                display: "flex",
                alignItems: "center",
                gap: 7,
                fontSize: 12,
                color: "#cbd5e1",
                cursor: "pointer",
              }}
            >
              <input
                type="checkbox"
                checked={skipMultilinePastePrompt}
                onChange={(ev) => setSkipMultilinePastePrompt(ev.target.checked)}
              />
              <span>{t("terminal.multilinePasteSkipSession")}</span>
            </label>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <button
                type="button"
                onClick={() => {
                  setPendingMultilinePaste(null);
                  focusTerminalInput(focusedPane);
                }}
                style={{
                  padding: "7px 14px",
                  borderRadius: 8,
                  border: "1px solid rgba(148, 163, 184, 0.28)",
                  background: "transparent",
                  color: "#cbd5e1",
                  fontSize: 12.5,
                  cursor: "pointer",
                }}
              >
                {t("terminal.closeCancelBtn")}
              </button>
              <button
                type="button"
                onClick={() => {
                  const req = pendingMultilinePaste;
                  setPendingMultilinePaste(null);
                  const tid = req.pane === "split" ? splitTermId : activeTermId;
                  const rt = tid ? runtimesRef.current.get(tid) : undefined;
                  if (rt) {
                    sendTextToPane(req.pane, rt.engine.encodePastePayload(req.text));
                  }
                  focusTerminalInput(req.pane);
                }}
                style={{
                  padding: "7px 14px",
                  borderRadius: 8,
                  border: "1px solid rgba(56, 189, 248, 0.45)",
                  background: "rgba(56, 189, 248, 0.22)",
                  color: "#e0f2fe",
                  fontSize: 12.5,
                  fontWeight: 600,
                  cursor: "pointer",
                }}
              >
                {t("terminal.multilinePasteConfirm")}
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {/* 3-Way Close Session Modal (`Detach & Keep Running` vs `Close & Terminate Process` vs `Cancel`) */}
      {closePromptSession ? (
        <div
          onClick={() => setClosePromptSession(null)}
          style={{
            position: "fixed",
            inset: 0,
            zIndex: 90,
            background: "rgba(2, 6, 23, 0.72)",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            padding: 16,
          }}
        >
          <div
            onClick={(ev) => ev.stopPropagation()}
            style={{
              maxWidth: 400,
              width: "100%",
              borderRadius: 14,
              background: "#0f172a",
              border: "1px solid rgba(148, 163, 184, 0.24)",
              padding: "20px 18px",
              display: "flex",
              flexDirection: "column",
              gap: 10,
            }}
          >
            <div style={{ fontSize: 14.5, fontWeight: 700, color: "#f8fafc" }}>
              {t("terminal.closeModalTitle")}
            </div>
            <div style={{ fontSize: 12.5, color: "#94a3b8", lineHeight: 1.5 }}>
              {t("terminal.closeModalDesc")}
            </div>
            <button
              type="button"
              onClick={() => {
                const tid = closePromptSession.term_id;
                setClosePromptSession(null);
                void handleDetachSingleSession(tid);
              }}
              style={{
                padding: "9px 12px",
                borderRadius: 8,
                border: "1px solid rgba(56, 189, 248, 0.45)",
                background: "rgba(56, 189, 248, 0.16)",
                color: "#e0f2fe",
                fontSize: 13,
                fontWeight: 600,
                cursor: "pointer",
              }}
            >
              {t("terminal.closeKeepRunningBtn")}
            </button>
            <button
              type="button"
              onClick={() => {
                const tid = closePromptSession.term_id;
                setClosePromptSession(null);
                void handleCloseSession(tid);
              }}
              style={{
                padding: "9px 12px",
                borderRadius: 8,
                border: "1px solid rgba(248, 113, 113, 0.45)",
                background: "rgba(239, 68, 68, 0.16)",
                color: "#fecaca",
                fontSize: 13,
                fontWeight: 600,
                cursor: "pointer",
              }}
            >
              {t("terminal.closeKillProcessBtn")}
            </button>
            <button
              type="button"
              onClick={() => setClosePromptSession(null)}
              style={{
                padding: "8px 12px",
                borderRadius: 8,
                border: "1px solid rgba(148, 163, 184, 0.22)",
                background: "transparent",
                color: "#cbd5e1",
                fontSize: 12.5,
                cursor: "pointer",
              }}
            >
              {t("terminal.closeCancelBtn")}
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
