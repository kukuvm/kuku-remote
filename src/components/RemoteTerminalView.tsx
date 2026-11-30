import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent as ReactClipboardEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { remoteApi } from "../api/remote";
import type {
  ConnectedHostView,
  RemoteSystemTelemetry,
  RemoteTargetSummary,
  RemoteTerminalSummary,
} from "../types/remote";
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

function shellEscapePath(p: string): string {
  if (/^[A-Za-z0-9_./:-]+$/.test(p)) return p;
  return `'${p.replace(/'/g, "'\\''")}'`;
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
  const [, setRenderTick] = useState(0);

  const runtimesRef = useRef<Map<string, AttachedPaneRuntime>>(new Map());
  const primaryBoxRef = useRef<HTMLDivElement | null>(null);
  const primaryInputRef = useRef<HTMLTextAreaElement | null>(null);
  const splitInputRef = useRef<HTMLTextAreaElement | null>(null);
  const bootInitializedRef = useRef<string>("");

  const availableShells = useMemo(() => {
    const list = target.capabilities.terminal?.available_shells ?? [];
    return list.length > 0 ? list : ["zsh", "bash", "sh"];
  }, [target.capabilities.terminal]);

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
      const charW = isMobile ? 7.4 : 8.4;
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
    async (shellOverride?: string, intoSplit = false) => {
      if (busyOpening) return;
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
      } catch (err) {
        onShowToast(`${t("terminal.openFailed")}: ${String(err)}`);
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
    async (termId: string, intoSplit = false) => {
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
      } catch (err) {
        onShowToast(`${t("terminal.attachFailed")}: ${String(err)}`);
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

  // Initial session discovery: attach to existing persistent session or open a fresh login shell!
  useEffect(() => {
    const bootKey = `${host.host_id}::${target.id}`;
    if (bootInitializedRef.current === bootKey) return;
    bootInitializedRef.current = bootKey;

    let cancelled = false;
    void (async () => {
      try {
        const existing = await remoteApi.listRemoteTerminals(host.host_id, target.id);
        if (cancelled) return;
        setSessions(existing);
        const prefer =
          existing.find((s) => s.state !== "exited") ?? existing[0] ?? null;
        if (prefer) {
          await handleAttachExisting(prefer.term_id, false);
        } else {
          await handleOpenNewSession(undefined, false);
        }
      } catch (err) {
        if (!cancelled) {
          onShowToast(`${t("terminal.openFailed")}: ${String(err)}`);
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [host.host_id, target.id, handleAttachExisting, handleOpenNewSession, onShowToast, t]);

  // Periodic metadata & system telemetry sync (every 2.5s; 0 video frames!)
  useEffect(() => {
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
  }, [host.host_id, target.id]);

  // Fast output drain loop for visible panes (`primary` + optional `split`)
  useEffect(() => {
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
            if (ev.oscClipboard && navigator.clipboard?.writeText) {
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
        } catch {
          // ignore transient poll error during reconnect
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
  }, [host.host_id, activeTermId, splitTermId]);

  // Responsive PTY resize observer (`OP_TERM_RESIZE`)
  useEffect(() => {
    const el = primaryBoxRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let debounce = 0;
    const ro = new ResizeObserver(() => {
      if (debounce) window.clearTimeout(debounce);
      debounce = window.setTimeout(() => {
        const { cols, rows } = computeGridDimensions(Boolean(splitTermId));
        for (const tid of [activeTermId, splitTermId]) {
          if (!tid) continue;
          const rt = runtimesRef.current.get(tid);
          if (rt && rt.engine.resize(cols, rows)) {
            void remoteApi
              .resizeRemoteTerminal(host.host_id, rt.termNum, cols, rows)
              .catch(() => {});
            setRenderTick((n) => (n + 1) & 0xfffffff);
          }
        }
      }, 90);
    });
    ro.observe(el);
    return () => {
      if (debounce) window.clearTimeout(debounce);
      ro.disconnect();
    };
  }, [activeTermId, splitTermId, computeGridDimensions, host.host_id]);

  const sendTextToPane = useCallback(
    (pane: "primary" | "split", rawText: string) => {
      const tid = pane === "split" ? splitTermId : activeTermId;
      if (!tid || !rawText) return;
      const rt = runtimesRef.current.get(tid);
      if (!rt) return;
      rt.scrollOffset = 0;
      void remoteApi
        .writeRemoteTerminal(host.host_id, rt.termNum, { text: rawText })
        .catch((err) => onShowToast(String(err)));
    },
    [activeTermId, splitTermId, host.host_id, onShowToast]
  );

  const handlePaneKeyDown = useCallback(
    (pane: "primary" | "split", e: ReactKeyboardEvent<HTMLTextAreaElement>) => {
      if (e.nativeEvent.isComposing) return;

      // Copy selection on Cmd+C / Ctrl+Shift+C, OR smart Ctrl+C when non-empty selection exists (`docs/11` Section 6.2.3)
      const isPlainCtrlC =
        e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && (e.key === "c" || e.key === "C");
      if (
        (e.metaKey && (e.key === "c" || e.key === "C")) ||
        (e.ctrlKey && e.shiftKey && (e.key === "c" || e.key === "C")) ||
        isPlainCtrlC
      ) {
        const sel = window.getSelection()?.toString() ?? "";
        if (sel && navigator.clipboard?.writeText) {
          e.preventDefault();
          void navigator.clipboard.writeText(sel).catch(() => {});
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
    [activeTermId, altArmed, ctrlArmed, onShowToast, sendTextToPane, splitTermId, t]
  );

  const handlePanePaste = useCallback(
    async (pane: "primary" | "split", e: ReactClipboardEvent<HTMLTextAreaElement>) => {
      const tid = pane === "split" ? splitTermId : activeTermId;
      const rt = tid ? runtimesRef.current.get(tid) : undefined;
      if (!rt) return;

      // Check for pasted image/screenshot first (`docs/11` Section 6.4.2)!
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
            const injected = `${shellEscapePath(remotePath)} `;
            sendTextToPane(pane, rt.engine.encodePastePayload(injected));
            onShowToast(t("terminal.imageUploadedAndInserted", { path: remotePath }));
          } catch (err) {
            onShowToast(`${t("terminal.imagePasteFailed")}: ${String(err)}`);
          }
          return;
        }
      }

      const txt = e.clipboardData?.getData("text/plain") ?? "";
      if (txt) {
        e.preventDefault();
        sendTextToPane(pane, rt.engine.encodePastePayload(txt));
      }
    },
    [activeTermId, host.host_id, onShowToast, sendTextToPane, splitTermId, t, target.id]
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
        onShowToast(String(err));
      }
    },
    [activeTermId, handleAttachExisting, host.host_id, onShowToast, splitTermId, target.id]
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
        onShowToast(String(err));
      }
    },
    [host.host_id, onShowToast, renameDraft, target.id]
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
      onShowToast(`${t("terminal.oauthBridgeFailed")}: ${String(err)}`);
    } finally {
      setOauthBridgeBusy(false);
    }
  }, [host.host_id, oauthBridgeBusy, oauthCallbackInput, onShowToast, t, target.id]);

  const activeRuntime = activeTermId ? runtimesRef.current.get(activeTermId) : undefined;
  const splitRuntime = splitTermId ? runtimesRef.current.get(splitTermId) : undefined;
  const focusedRuntime = focusedPane === "split" && splitRuntime ? splitRuntime : activeRuntime;

  const focusTerminalInput = (pane: "primary" | "split") => {
    setFocusedPane(pane);
    const ref = pane === "split" ? splitInputRef.current : primaryInputRef.current;
    ref?.focus({ preventScroll: true });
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
            {summary?.cwd ? (
              <span
                style={{
                  color: "#64748b",
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                {summary.cwd}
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

        {/* Hidden IME / hardware keyboard capture textarea */}
        <textarea
          ref={pane === "split" ? splitInputRef : primaryInputRef}
          aria-label={t("terminal.inputAriaLabel")}
          autoCapitalize="off"
          autoComplete="off"
          autoCorrect="off"
          spellCheck={false}
          value=""
          onChange={(ev) => {
            const val = ev.target.value;
            if (val) {
              sendTextToPane(pane, val);
            }
          }}
          onKeyDown={(ev) => handlePaneKeyDown(pane, ev)}
          onPaste={(ev) => void handlePanePaste(pane, ev)}
          style={{
            position: "absolute",
            opacity: 0,
            width: 1,
            height: 1,
            left: 8,
            top: 36,
            pointerEvents: "none",
          }}
        />

        {/* VT Grid */}
        <div
          onWheel={(ev) => {
            if (!rt || rt.engine.isAlternateScreen()) return;
            const deltaLines = ev.deltaY < 0 ? 3 : -3;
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
            fontFamily:
              "'JetBrains Mono', 'SF Mono', Menlo, Monaco, Consolas, 'Liberation Mono', monospace",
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

        {/* Tombstone Banner when session exited (`docs/11` Section 6.5.1) */}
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
      }}
    >
      {/* Top Toolbar: Back + Host Identity + Zero-Video Badge + Telemetry + Actions */}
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
        <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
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
            disabled={busyOpening}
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

          {!isMobile ? (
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

      {/* OAuth Localhost Callback Tunnel Bar (`docs/11` Section 6.4.1) */}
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
              onClick={() => void handleAttachExisting(sess.term_id, false)}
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
                <span style={{ maxWidth: 165, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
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
                  void handleCloseSession(sess.term_id);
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

      {/* AI CLI Quick Action & Mobile 2-Row Hotkey Bar (`docs/11` Section 6.4.4) */}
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
              if (!focusedRuntime || !navigator.clipboard?.readText) return;
              try {
                const txt = await navigator.clipboard.readText();
                if (txt) {
                  sendTextToPane(focusedPane, focusedRuntime.engine.encodePastePayload(txt));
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
    </div>
  );
}
