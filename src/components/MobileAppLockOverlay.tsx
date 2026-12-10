import { useEffect, useRef, useState } from "react";
import { capturePointerSafe, remoteApi } from "../api/remote";

export interface AppLockConfig {
  enabled: boolean;
  mode: "pin" | "gesture";
  secretHash: string;
  biometricEnabled: boolean;
}

const APP_LOCK_STORAGE_KEY = "kuku.remote.appLock.v1";

export function loadAppLockConfig(): AppLockConfig {
  if (typeof window === "undefined") {
    return { enabled: false, mode: "pin", secretHash: "", biometricEnabled: false };
  }
  try {
    const raw = window.localStorage.getItem(APP_LOCK_STORAGE_KEY);
    if (!raw) return { enabled: false, mode: "pin", secretHash: "", biometricEnabled: false };
    const parsed = JSON.parse(raw) as Partial<AppLockConfig>;
    return {
      enabled: Boolean(parsed.enabled && parsed.secretHash),
      mode: parsed.mode === "gesture" ? "gesture" : "pin",
      secretHash: parsed.secretHash ?? "",
      biometricEnabled: Boolean(parsed.biometricEnabled),
    };
  } catch {
    return { enabled: false, mode: "pin", secretHash: "", biometricEnabled: false };
  }
}

export function saveAppLockConfig(cfg: AppLockConfig): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(APP_LOCK_STORAGE_KEY, JSON.stringify(cfg));
  } catch {
    // ignore quota errors
  }
}

export function hashLockSecret(secret: string): string {
  // Deterministic FNV-1a dual-lane 64-bit hex digest (synchronous & WebView-universal even on non-HTTPS origins)
  let h1 = 0x811c9dc5;
  let h2 = 0x811c9dc5;
  const salted = `kuku-lock-v1:${secret}`;
  for (let i = 0; i < salted.length; i++) {
    const c = salted.charCodeAt(i);
    h1 ^= c;
    h1 = Math.imul(h1, 0x01000193);
    h2 ^= c ^ (i * 31);
    h2 = Math.imul(h2, 0x01000193);
  }
  return `${(h1 >>> 0).toString(16).padStart(8, "0")}${(h2 >>> 0).toString(16).padStart(8, "0")}`;
}

interface GesturePadProps {
  onComplete: (pattern: string) => void;
  errorFlash?: boolean;
  surface?: "dark" | "card";
}

function NineDotGesturePad({ onComplete, errorFlash, surface = "dark" }: GesturePadProps) {
  const padRef = useRef<HTMLDivElement | null>(null);
  const [selected, setSelected] = useState<number[]>([]);
  const [cursor, setCursor] = useState<{ x: number; y: number } | null>(null);
  const drawingRef = useRef(false);

  const dotCenters = [
    { x: 50, y: 50 },
    { x: 130, y: 50 },
    { x: 210, y: 50 },
    { x: 50, y: 130 },
    { x: 130, y: 130 },
    { x: 210, y: 130 },
    { x: 50, y: 210 },
    { x: 130, y: 210 },
    { x: 210, y: 210 },
  ];

  const hitTestDot = (clientX: number, clientY: number) => {
    const el = padRef.current;
    if (!el) return null;
    const rect = el.getBoundingClientRect();
    const lx = ((clientX - rect.left) / rect.width) * 260;
    const ly = ((clientY - rect.top) / rect.height) * 260;
    setCursor({ x: lx, y: ly });
    for (let i = 0; i < dotCenters.length; i++) {
      const dx = lx - dotCenters[i].x;
      const dy = ly - dotCenters[i].y;
      if (dx * dx + dy * dy <= 28 * 28) {
        return i;
      }
    }
    return null;
  };

  const finishGesture = () => {
    if (!drawingRef.current) return;
    drawingRef.current = false;
    setCursor(null);
    if (selected.length > 0) {
      const code = selected.join("-");
      setSelected([]);
      onComplete(code);
    }
  };

  const isCard = surface === "card";
  const strokeColor = errorFlash ? "#ef4444" : isCard ? "#6366f1" : "#38bdf8";
  const activeRingFill = errorFlash
    ? "rgba(239, 68, 68, 0.16)"
    : isCard
    ? "rgba(99, 102, 241, 0.16)"
    : "rgba(56, 189, 248, 0.2)";
  const idleRingFill = isCard
    ? "rgba(99, 102, 241, 0.07)"
    : "rgba(255, 255, 255, 0.06)";
  const idleRingStroke = isCard
    ? "rgba(100, 116, 139, 0.52)"
    : "rgba(255, 255, 255, 0.28)";
  const idleDotFill = isCard
    ? "var(--text-secondary, #475569)"
    : "rgba(255, 255, 255, 0.72)";

  return (
    <div
      ref={padRef}
      style={{
        width: 248,
        height: 248,
        touchAction: "none",
        userSelect: "none",
        position: "relative",
        borderRadius: isCard ? 16 : undefined,
        background: isCard ? "var(--bg-muted, rgba(148, 163, 184, 0.1))" : undefined,
        border: isCard ? "1px solid var(--border-subtle, rgba(148, 163, 184, 0.28))" : undefined,
      }}
      onPointerDown={(e) => {
        capturePointerSafe(e.currentTarget, e.pointerId);
        drawingRef.current = true;
        const hit = hitTestDot(e.clientX, e.clientY);
        setSelected(hit !== null ? [hit] : []);
      }}
      onPointerMove={(e) => {
        if (!drawingRef.current) return;
        const hit = hitTestDot(e.clientX, e.clientY);
        if (hit !== null) {
          setSelected((prev) => (prev.includes(hit) ? prev : [...prev, hit]));
        }
      }}
      onPointerUp={finishGesture}
      onPointerCancel={finishGesture}
    >
      <svg viewBox="0 0 260 260" width="100%" height="100%">
        {selected.length > 1 &&
          selected.slice(0, -1).map((fromIdx, idx) => {
            const toIdx = selected[idx + 1];
            return (
              <line
                key={`${fromIdx}-${toIdx}`}
                x1={dotCenters[fromIdx].x}
                y1={dotCenters[fromIdx].y}
                x2={dotCenters[toIdx].x}
                y2={dotCenters[toIdx].y}
                stroke={strokeColor}
                strokeWidth="5"
                strokeLinecap="round"
              />
            );
          })}
        {selected.length > 0 && cursor && (
          <line
            x1={dotCenters[selected[selected.length - 1]].x}
            y1={dotCenters[selected[selected.length - 1]].y}
            x2={cursor.x}
            y2={cursor.y}
            stroke={strokeColor}
            strokeWidth="3.5"
            strokeOpacity="0.65"
            strokeLinecap="round"
          />
        )}
        {dotCenters.map((pt, idx) => {
          const active = selected.includes(idx);
          return (
            <g key={idx}>
              <circle
                cx={pt.x}
                cy={pt.y}
                r={22}
                fill={active ? activeRingFill : idleRingFill}
                stroke={active ? strokeColor : idleRingStroke}
                strokeWidth="2.2"
              />
              <circle
                cx={pt.x}
                cy={pt.y}
                r={active ? 7.5 : 5.5}
                fill={active ? strokeColor : idleDotFill}
              />
            </g>
          );
        })}
      </svg>
    </div>
  );
}

interface MobileAppLockOverlayProps {
  locked: boolean;
  config: AppLockConfig;
  t: (key: string, params?: Record<string, string | number>) => string;
  onUnlock: () => void;
}

export function MobileAppLockOverlay({
  locked,
  config,
  t,
  onUnlock,
}: MobileAppLockOverlayProps) {
  const [pinBuf, setPinBuf] = useState("");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [errorFlash, setErrorFlash] = useState(false);

  const triggerBiometric = () => {
    void remoteApi
      .authenticateMobileBiometric(
        t("kuku.appLockTitle"),
        t("kuku.appLockBioPrompt"),
        t("kuku.appLockUseSecretBtn")
      )
      .then((ok) => {
        if (ok) {
          setPinBuf("");
          setErrorMsg(null);
          onUnlock();
        }
      })
      .catch(() => {});
  };

  useEffect(() => {
    if (locked && config.enabled && config.biometricEnabled) {
      triggerBiometric();
    }
  }, [locked, config.enabled, config.biometricEnabled]);

  if (!locked || !config.enabled) return null;

  const verifySecret = (raw: string) => {
    if (hashLockSecret(raw) === config.secretHash) {
      setPinBuf("");
      setErrorMsg(null);
      onUnlock();
    } else {
      setPinBuf("");
      setErrorMsg(t("kuku.appLockWrongError"));
      setErrorFlash(true);
      navigator.vibrate?.(40);
      window.setTimeout(() => setErrorFlash(false), 500);
    }
  };

  const appendPinDigit = (d: string) => {
    const next = (pinBuf + d).slice(0, 6);
    setPinBuf(next);
    setErrorMsg(null);
    if (hashLockSecret(next) === config.secretHash) {
      setPinBuf("");
      onUnlock();
    } else if (next.length >= 6) {
      verifySecret(next);
    }
  };

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 120,
        background: "linear-gradient(180deg, #090d16 0%, #111827 100%)",
        color: "#f8fafc",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "safe center",
        gap: 14,
        padding:
          "calc(16px + max(var(--kuku-safe-top, 0px), env(safe-area-inset-top, 0px))) 20px calc(16px + max(var(--kuku-safe-bottom, 0px), env(safe-area-inset-bottom, 0px)))",
        overflowY: "auto",
      }}
    >
      <div style={{ fontSize: 18, fontWeight: 700 }}>{t("kuku.appLockTitle")}</div>
      <div style={{ fontSize: 12.5, color: errorMsg ? "#f87171" : "rgba(248,250,252,0.7)" }}>
        {errorMsg ??
          (config.mode === "gesture"
            ? t("kuku.appLockDrawGestureHint")
            : t("kuku.appLockEnterPinHint"))}
      </div>

      {config.mode === "gesture" ? (
        <NineDotGesturePad
          errorFlash={errorFlash}
          onComplete={(pattern) => verifySecret(pattern)}
        />
      ) : (
        <>
          <div style={{ display: "flex", gap: 12, margin: "6px 0 8px" }}>
            {[0, 1, 2, 3, 4, 5].map((idx) => (
              <span
                key={idx}
                style={{
                  width: 12,
                  height: 12,
                  borderRadius: 999,
                  background: idx < pinBuf.length ? "#38bdf8" : "rgba(255,255,255,0.18)",
                  border: "1px solid rgba(255,255,255,0.35)",
                }}
              />
            ))}
          </div>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(3, 68px)",
              gap: 14,
            }}
          >
            {["1", "2", "3", "4", "5", "6", "7", "8", "9"].map((d) => (
              <button
                key={d}
                type="button"
                onClick={() => appendPinDigit(d)}
                style={{
                  width: 68,
                  height: 68,
                  borderRadius: 999,
                  border: "1px solid rgba(255,255,255,0.18)",
                  background: "rgba(255,255,255,0.07)",
                  color: "#fff",
                  fontSize: 22,
                  fontWeight: 600,
                  cursor: "pointer",
                }}
              >
                {d}
              </button>
            ))}
            <button
              type="button"
              onClick={() => {
                if (config.biometricEnabled) triggerBiometric();
              }}
              style={{
                width: 68,
                height: 68,
                borderRadius: 999,
                border: "none",
                background: "transparent",
                color: config.biometricEnabled ? "#38bdf8" : "transparent",
                fontSize: 12,
                fontWeight: 600,
                cursor: config.biometricEnabled ? "pointer" : "default",
              }}
            >
              {config.biometricEnabled ? t("kuku.appLockBioShort") : ""}
            </button>
            <button
              type="button"
              onClick={() => appendPinDigit("0")}
              style={{
                width: 68,
                height: 68,
                borderRadius: 999,
                border: "1px solid rgba(255,255,255,0.18)",
                background: "rgba(255,255,255,0.07)",
                color: "#fff",
                fontSize: 22,
                fontWeight: 600,
                cursor: "pointer",
              }}
            >
              0
            </button>
            <button
              type="button"
              onClick={() => setPinBuf((p) => p.slice(0, -1))}
              style={{
                width: 68,
                height: 68,
                borderRadius: 999,
                border: "none",
                background: "transparent",
                color: "rgba(255,255,255,0.8)",
                fontSize: 18,
                cursor: "pointer",
              }}
            >
              ⌫
            </button>
          </div>
        </>
      )}

      {config.biometricEnabled && config.mode === "gesture" && (
        <button type="button" className="kr-btn" onClick={triggerBiometric}>
          {t("kuku.appLockBioBtn")}
        </button>
      )}
    </div>
  );
}

interface AppLockSetupModalProps {
  open: boolean;
  config: AppLockConfig;
  biometricAvailable: boolean;
  t: (key: string, params?: Record<string, string | number>) => string;
  onSave: (next: AppLockConfig) => void;
  onClose: () => void;
}

export function AppLockSetupModal({
  open,
  config,
  biometricAvailable,
  t,
  onSave,
  onClose,
}: AppLockSetupModalProps) {
  const [mode, setMode] = useState<"pin" | "gesture">(config.mode);
  const [pin1, setPin1] = useState("");
  const [pin2, setPin2] = useState("");
  const [gesture1, setGesture1] = useState<string | null>(null);
  const [bioOn, setBioOn] = useState(config.biometricEnabled);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setMode(config.mode);
      setPin1("");
      setPin2("");
      setGesture1(null);
      setBioOn(config.biometricEnabled);
      setErr(null);
    }
  }, [open, config]);

  if (!open) return null;

  const handleSavePin = () => {
    const clean1 = pin1.trim();
    if (!/^\d{4,6}$/.test(clean1)) {
      setErr(t("kuku.appLockPinFormatErr"));
      return;
    }
    if (clean1 !== pin2.trim()) {
      setErr(t("kuku.appLockMismatchErr"));
      return;
    }
    onSave({
      enabled: true,
      mode: "pin",
      secretHash: hashLockSecret(clean1),
      biometricEnabled: biometricAvailable && bioOn,
    });
    onClose();
  };

  return (
    <div className="kr-modal-backdrop" onClick={onClose}>
      <div
        className="kr-card"
        style={{ width: "100%", maxWidth: 380, padding: 18, display: "flex", flexDirection: "column", gap: 12 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <span style={{ fontSize: 15, fontWeight: 700 }}>{t("kuku.appLockSetupTitle")}</span>
          <button type="button" className="kr-btn" onClick={onClose}>
            ✕
          </button>
        </div>

        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
          <button
            type="button"
            className={`kr-btn ${mode === "pin" ? "primary" : ""}`}
            onClick={() => {
              setMode("pin");
              setErr(null);
            }}
          >
            {t("kuku.appLockModePin")}
          </button>
          <button
            type="button"
            className={`kr-btn ${mode === "gesture" ? "primary" : ""}`}
            onClick={() => {
              setMode("gesture");
              setGesture1(null);
              setErr(null);
            }}
          >
            {t("kuku.appLockModeGesture")}
          </button>
        </div>

        {biometricAvailable && (
          <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: 13 }}>
            <span>{t("kuku.appLockEnableBioLabel")}</span>
            <input
              type="checkbox"
              checked={bioOn}
              onChange={(e) => setBioOn(e.target.checked)}
            />
          </label>
        )}

        {err && <div style={{ fontSize: 12, color: "var(--danger-text)" }}>{err}</div>}

        {mode === "pin" ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <input
              className="kr-input"
              type="password"
              inputMode="numeric"
              maxLength={6}
              value={pin1}
              onChange={(e) => setPin1(e.target.value.replace(/\D/g, ""))}
              placeholder={t("kuku.appLockPinPlaceholder1")}
            />
            <input
              className="kr-input"
              type="password"
              inputMode="numeric"
              maxLength={6}
              value={pin2}
              onChange={(e) => setPin2(e.target.value.replace(/\D/g, ""))}
              placeholder={t("kuku.appLockPinPlaceholder2")}
            />
            <button type="button" className="kr-btn primary" onClick={handleSavePin}>
              {t("kuku.appLockSaveBtn")}
            </button>
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 8 }}>
            <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
              {gesture1 ? t("kuku.appLockGestureConfirmHint") : t("kuku.appLockGestureFirstHint")}
            </div>
            <NineDotGesturePad
              surface="card"
              onComplete={(pat) => {
                const count = pat.split("-").length;
                if (count < 4) {
                  setErr(t("kuku.appLockGestureMinDotsErr"));
                  return;
                }
                if (!gesture1) {
                  setGesture1(pat);
                  setErr(null);
                } else if (gesture1 === pat) {
                  onSave({
                    enabled: true,
                    mode: "gesture",
                    secretHash: hashLockSecret(pat),
                    biometricEnabled: biometricAvailable && bioOn,
                  });
                  onClose();
                } else {
                  setGesture1(null);
                  setErr(t("kuku.appLockMismatchErr"));
                }
              }}
            />
          </div>
        )}

        {config.enabled && (
          <button
            type="button"
            className="kr-btn danger"
            onClick={() => {
              onSave({ enabled: false, mode: "pin", secretHash: "", biometricEnabled: false });
              onClose();
            }}
          >
            {t("kuku.appLockDisableBtn")}
          </button>
        )}
      </div>
    </div>
  );
}
