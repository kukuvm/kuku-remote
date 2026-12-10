import { useState } from "react";
import { capturePointerSafe } from "../api/remote";

interface MobileGestureGuideProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  open: boolean;
  onClose: () => void;
}

/**
 * 3-step interactive KuKu mobile remote control tutorial.
 */
export function MobileGestureGuide({ t, open, onClose }: MobileGestureGuideProps) {
  const [step, setStep] = useState<0 | 1 | 2>(0);

  if (!open) return null;

  const nextOrDone = () => {
    if (step < 2) {
      setStep((s) => (s + 1) as 0 | 1 | 2);
    } else {
      setStep(0);
      onClose();
    }
  };

  return (
    <div
      className="kr-kuku-guide-backdrop kr-kuku-floating-ctl"
      onClick={nextOrDone}
    >
      <div
        className="kr-kuku-guide-card"
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span className="kr-kuku-guide-step-badge">
            {t("kuku.guideBadge", { step: step + 1 })}
          </span>
          <button
            type="button"
            className="kr-kuku-kbd-close"
            onClick={() => {
              setStep(0);
              onClose();
            }}
          >
            ✕
          </button>
        </div>

        {step === 0 && (
          <>
            <div style={{ fontSize: 16, fontWeight: 700, color: "#fff" }}>
              {t("kuku.guideS1Title")}
            </div>
            <div className="kr-kuku-guide-grid">
              <div className="kr-kuku-guide-item">
                <div className="kr-kuku-guide-icon">👆</div>
                <div>
                  <div style={{ fontWeight: 600, fontSize: 13 }}>{t("kuku.guideS1A")}</div>
                  <div style={{ fontSize: 11.5, color: "rgba(212,212,216,0.78)" }}>
                    {t("kuku.guideS1ADesc")}
                  </div>
                </div>
              </div>
              <div className="kr-kuku-guide-item">
                <div className="kr-kuku-guide-icon">🤏</div>
                <div>
                  <div style={{ fontWeight: 600, fontSize: 13 }}>{t("kuku.guideS1B")}</div>
                  <div style={{ fontSize: 11.5, color: "rgba(212,212,216,0.78)" }}>
                    {t("kuku.guideS1BDesc")}
                  </div>
                </div>
              </div>
              <div className="kr-kuku-guide-item">
                <div className="kr-kuku-guide-icon">✌️</div>
                <div>
                  <div style={{ fontWeight: 600, fontSize: 13 }}>{t("kuku.guideS1C")}</div>
                  <div style={{ fontSize: 11.5, color: "rgba(212,212,216,0.78)" }}>
                    {t("kuku.guideS1CDesc")}
                  </div>
                </div>
              </div>
            </div>
          </>
        )}

        {step === 1 && (
          <>
            <div style={{ fontSize: 16, fontWeight: 700, color: "#fff" }}>
              {t("kuku.guideS2Title")}
            </div>
            <div className="kr-kuku-guide-grid">
              <div className="kr-kuku-guide-item">
                <div className="kr-kuku-guide-icon">🖱</div>
                <div>
                  <div style={{ fontWeight: 600, fontSize: 13 }}>{t("kuku.guideS2A")}</div>
                  <div style={{ fontSize: 11.5, color: "rgba(212,212,216,0.78)" }}>
                    {t("kuku.guideS2ADesc")}
                  </div>
                </div>
              </div>
              <div className="kr-kuku-guide-item">
                <div className="kr-kuku-guide-icon">⌨️</div>
                <div>
                  <div style={{ fontWeight: 600, fontSize: 13 }}>{t("kuku.guideS2B")}</div>
                  <div style={{ fontSize: 11.5, color: "rgba(212,212,216,0.78)" }}>
                    {t("kuku.guideS2BDesc")}
                  </div>
                </div>
              </div>
            </div>
          </>
        )}

        {step === 2 && (
          <>
            <div style={{ fontSize: 16, fontWeight: 700, color: "#fff" }}>
              {t("kuku.guideS3Title")}
            </div>
            <div className="kr-kuku-guide-grid">
              <div className="kr-kuku-guide-item">
                <div className="kr-kuku-guide-icon">🎛</div>
                <div>
                  <div style={{ fontWeight: 600, fontSize: 13 }}>{t("kuku.guideS3A")}</div>
                  <div style={{ fontSize: 11.5, color: "rgba(212,212,216,0.78)" }}>
                    {t("kuku.guideS3ADesc")}
                  </div>
                </div>
              </div>
              <div className="kr-kuku-guide-item">
                <div className="kr-kuku-guide-icon">⚡</div>
                <div>
                  <div style={{ fontWeight: 600, fontSize: 13 }}>{t("kuku.guideS3B")}</div>
                  <div style={{ fontSize: 11.5, color: "rgba(212,212,216,0.78)" }}>
                    {t("kuku.guideS3BDesc")}
                  </div>
                </div>
              </div>
            </div>
          </>
        )}

        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginTop: 4 }}>
          <div style={{ display: "flex", gap: 6 }}>
            {[0, 1, 2].map((idx) => (
              <button
                key={idx}
                type="button"
                className={`kr-kuku-page-dot ${step === idx ? "active" : ""}`}
                onClick={() => setStep(idx as 0 | 1 | 2)}
              />
            ))}
          </div>
          <div style={{ display: "flex", gap: 8 }}>
            {step > 0 && (
              <button
                type="button"
                className="kr-btn"
                style={{ height: 34, minHeight: 34 }}
                onClick={() => setStep((s) => (s - 1) as 0 | 1 | 2)}
              >
                {t("kuku.guidePrev")}
              </button>
            )}
            <button
              type="button"
              className="kr-btn primary"
              style={{ height: 34, minHeight: 34, padding: "0 16px" }}
              onClick={nextOrDone}
            >
              {step < 2 ? t("kuku.guideNext") : t("kuku.guideStart")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

interface LandscapeEdgeTriggersProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  visible: boolean;
  isMacTarget: boolean;
  rightClickModeHeld: boolean;
  onRightClickModeHold: (held: boolean) => void;
  onModifierHold: (bit: number, held: boolean) => void;
}

/**
 * Translucent left-edge hold zones in landscape mode.
 */
export function LandscapeEdgeTriggers(props: LandscapeEdgeTriggersProps) {
  const {
    t,
    visible,
    isMacTarget,
    rightClickModeHeld,
    onRightClickModeHold,
    onModifierHold,
  } = props;
  const [shiftHeld, setShiftHeld] = useState(false);
  const [cmdHeld, setCmdHeld] = useState(false);

  if (!visible) return null;

  return (
    <div className="kr-kuku-edge-zones kr-kuku-floating-ctl">
      <button
        type="button"
        className={`kr-kuku-edge-pill ${rightClickModeHeld ? "pressed" : ""}`}
        onPointerDown={(e) => {
          e.stopPropagation();
          capturePointerSafe(e.currentTarget, e.pointerId);
          navigator.vibrate?.(8);
          onRightClickModeHold(true);
        }}
        onPointerUp={(e) => {
          e.stopPropagation();
          onRightClickModeHold(false);
        }}
        onPointerCancel={() => onRightClickModeHold(false)}
      >
        {t("kuku.edgeRightClick")}
      </button>

      <button
        type="button"
        className={`kr-kuku-edge-pill ${shiftHeld ? "pressed" : ""}`}
        onPointerDown={(e) => {
          e.stopPropagation();
          capturePointerSafe(e.currentTarget, e.pointerId);
          setShiftHeld(true);
          onModifierHold(0x02, true);
        }}
        onPointerUp={(e) => {
          e.stopPropagation();
          setShiftHeld(false);
          onModifierHold(0x02, false);
        }}
        onPointerCancel={() => {
          setShiftHeld(false);
          onModifierHold(0x02, false);
        }}
      >
        Shift
      </button>

      <button
        type="button"
        className={`kr-kuku-edge-pill ${cmdHeld ? "pressed" : ""}`}
        onPointerDown={(e) => {
          e.stopPropagation();
          capturePointerSafe(e.currentTarget, e.pointerId);
          setCmdHeld(true);
          onModifierHold(isMacTarget ? 0x08 : 0x01, true);
        }}
        onPointerUp={(e) => {
          e.stopPropagation();
          setCmdHeld(false);
          onModifierHold(isMacTarget ? 0x08 : 0x01, false);
        }}
        onPointerCancel={() => {
          setCmdHeld(false);
          onModifierHold(isMacTarget ? 0x08 : 0x01, false);
        }}
      >
        {isMacTarget ? "⌘" : "Ctrl"}
      </button>
    </div>
  );
}
