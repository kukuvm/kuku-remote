import { useEffect, useMemo, useRef, useState } from "react";
import { remoteApi } from "../api/remote";
import type {
  AccountSessionView,
  DesktopQrLoginChallengeView,
  PendingControlApprovalView,
  ScannedQrLoginInfo,
} from "../types/remote";
import { buildQrSvgPath, encodeQrMatrix } from "../utils/qrCodeSvg";
import { ControlCenterSsoSection } from "./ControlCenterSsoSection";

interface DesktopQrLoginPanelProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  onSuccess: (session: AccountSessionView, trustMode: string, ticketId?: string) => void;
  onSwitchOtherMethods: () => void;
  onShowToast: (msg: string) => void;
}

export function DesktopQrLoginPanel({
  t,
  onSuccess,
  onSwitchOtherMethods,
  onShowToast,
}: DesktopQrLoginPanelProps) {
  const [challenge, setChallenge] = useState<DesktopQrLoginChallengeView | null>(null);
  const [loading, setLoading] = useState(true);
  const [qrError, setQrError] = useState<string | null>(null);
  const [secondsLeft, setSecondsLeft] = useState(180);
  const onSuccessRef = useRef(onSuccess);
  onSuccessRef.current = onSuccess;

  const loadNewQr = () => {
    setLoading(true);
    setQrError(null);
    void remoteApi
      .startDesktopQrLogin()
      .then((ch) => {
        setChallenge(ch);
        setSecondsLeft(Math.max(0, Math.ceil((ch.expires_at_ms - Date.now()) / 1000)));
      })
      .catch((e) => {
        const msg = String(e);
        setQrError(msg);
        onShowToast(msg);
      })
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    loadNewQr();
  }, []);

  useEffect(() => {
    if (!challenge || challenge.status === "expired" || challenge.status === "confirmed") {
      return;
    }
    const timer = window.setInterval(() => {
      const rem = Math.max(0, Math.ceil((challenge.expires_at_ms - Date.now()) / 1000));
      setSecondsLeft(rem);
      if (rem <= 0) {
        setChallenge((prev) => (prev ? { ...prev, status: "expired" } : prev));
        return;
      }
      void remoteApi
        .pollDesktopQrLogin(challenge.qr_id)
        .then((next) => {
          setChallenge(next);
          if (next.status === "confirmed" && next.session) {
            onSuccessRef.current(next.session, next.trust_mode);
          }
        })
        .catch(() => {});
    }, 1100);
    return () => window.clearInterval(timer);
  }, [challenge?.qr_id, challenge?.status, challenge?.expires_at_ms]);

  const qrSvg = useMemo(() => {
    if (!challenge?.qr_uri) return null;
    try {
      return buildQrSvgPath(encodeQrMatrix(challenge.qr_uri));
    } catch {
      return null;
    }
  }, [challenge?.qr_uri]);

  const isExpired = challenge?.status === "expired" || secondsLeft <= 0;
  const isScanned = challenge?.status === "scanned";

  return (
    <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 12, padding: "4px 0" }}>
      <div style={{ fontSize: 12.5, color: "var(--text-secondary)", textAlign: "center", lineHeight: 1.5 }}>
        {t("kuku.qrLoginDesc")}
      </div>

      <div
        style={{
          position: "relative",
          width: 204,
          height: 204,
          borderRadius: 16,
          background: "#ffffff",
          padding: 10,
          boxShadow: "0 8px 28px rgba(0,0,0,0.18)",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          overflow: "hidden",
        }}
      >
        {loading ? (
          <div style={{ fontSize: 12.5, color: "#52525b" }}>{t("kuku.qrGenerating")}</div>
        ) : qrError || !qrSvg ? (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 8,
              padding: 10,
              textAlign: "center",
            }}
          >
            <div style={{ fontSize: 11.5, color: "#dc2626", lineHeight: 1.4, wordBreak: "break-word" }}>
              {qrError || t("kuku.qrExpiredTitle")}
            </div>
            <button type="button" className="kr-btn primary" onClick={loadNewQr}>
              {t("kuku.qrRefreshBtn")}
            </button>
          </div>
        ) : (
          <svg
            viewBox={`0 0 ${qrSvg.viewBoxSize} ${qrSvg.viewBoxSize}`}
            width="184"
            height="184"
            shapeRendering="crispEdges"
          >
            <rect width={qrSvg.viewBoxSize} height={qrSvg.viewBoxSize} fill="#ffffff" />
            <path d={qrSvg.pathData} fill="#111827" />
          </svg>
        )}

        {(isExpired || isScanned) && !loading && (
          <div
            style={{
              position: "absolute",
              inset: 0,
              background: "rgba(15, 23, 42, 0.84)",
              backdropFilter: "blur(4px)",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              justifyContent: "center",
              gap: 10,
              padding: 14,
              color: "#ffffff",
              textAlign: "center",
            }}
          >
            {isScanned ? (
              <>
                <div
                  style={{
                    width: 38,
                    height: 38,
                    borderRadius: 999,
                    background: "rgba(34, 197, 94, 0.25)",
                    border: "1px solid rgba(34, 197, 94, 0.7)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    fontSize: 18,
                  }}
                >
                  ✓
                </div>
                <div style={{ fontSize: 13, fontWeight: 700 }}>{t("kuku.qrScannedTitle")}</div>
                <div style={{ fontSize: 11.5, color: "rgba(255,255,255,0.82)", lineHeight: 1.4 }}>
                  {challenge?.scanner_name || challenge?.scanner_email
                    ? t("kuku.qrScannedBy", {
                        who: challenge.scanner_name ?? challenge.scanner_email ?? "",
                      })
                    : t("kuku.qrScannedHint")}
                </div>
              </>
            ) : (
              <>
                <div style={{ fontSize: 13, fontWeight: 700 }}>{t("kuku.qrExpiredTitle")}</div>
                <button type="button" className="kr-btn primary" onClick={loadNewQr}>
                  {t("kuku.qrRefreshBtn")}
                </button>
              </>
            )}
          </div>
        )}
      </div>

      <div style={{ fontSize: 11.5, color: "var(--text-muted)", display: "flex", alignItems: "center", gap: 10 }}>
        <span>
          {isExpired
            ? t("kuku.qrExpiredTitle")
            : t("kuku.qrExpiresIn", { sec: secondsLeft })}
        </span>
        <button
          type="button"
          style={{
            border: "none",
            background: "transparent",
            color: "var(--accent-text)",
            fontSize: 11.5,
            cursor: "pointer",
            padding: 0,
          }}
          onClick={loadNewQr}
        >
          {t("kuku.qrRefreshBtn")}
        </button>
      </div>

      <div
        style={{
          width: "100%",
          borderTop: "1px solid var(--border-subtle)",
          paddingTop: 10,
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        <ControlCenterSsoSection
          t={t}
          showDivider={false}
          onShowToast={onShowToast}
          onSuccess={onSuccess}
        />
        <button
          type="button"
          className="kr-btn"
          style={{ width: "100%" }}
          onClick={onSwitchOtherMethods}
        >
          {t("kuku.otherLoginMethodsBtn")}
        </button>
      </div>
    </div>
  );
}

interface MobileQrScannerModalProps {
  open: boolean;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  signedIn: boolean;
  onRequireSignIn: () => void;
  onConfirmed: () => void;
  onShowToast: (msg: string) => void;
  onDirectConnectQr?: (targetAddrOrId: string, pin?: string) => void;
}

export function MobileQrScannerModal({
  open,
  onClose,
  t,
  signedIn,
  onRequireSignIn,
  onConfirmed,
  onShowToast,
  onDirectConnectQr,
}: MobileQrScannerModalProps) {
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const photoInputRef = useRef<HTMLInputElement | null>(null);
  const [manualUri, setManualUri] = useState("");
  const [cameraError, setCameraError] = useState<string | null>(null);
  const [scannedInfo, setScannedInfo] = useState<ScannedQrLoginInfo | null>(null);
  const [idleMins, setIdleMins] = useState<number>(30);
  const [submitting, setSubmitting] = useState(false);
  const handlingScanRef = useRef<boolean>(false);

  const encodeRgbaToBase64 = (bytes: Uint8ClampedArray): string => {
    let bin = "";
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
      bin += String.fromCharCode(...bytes.subarray(i, Math.min(bytes.length, i + chunk)));
    }
    return btoa(bin);
  };

  const decodeCanvasViaNativeOrBarcode = async (canvas: HTMLCanvasElement): Promise<string | null> => {
    const DetectorCtor = (
      window as unknown as {
        BarcodeDetector?: new (opts: { formats: string[] }) => {
          detect: (el: CanvasImageSource) => Promise<Array<{ rawValue?: string }>>;
        };
      }
    ).BarcodeDetector;
    if (DetectorCtor) {
      try {
        const detector = new DetectorCtor({ formats: ["qr_code"] });
        const codes = await detector.detect(canvas);
        if (codes.length > 0 && codes[0].rawValue) {
          return codes[0].rawValue;
        }
      } catch {
        // Fall through to native CoreImage QR decoder
      }
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return null;
    const imgData = ctx.getImageData(0, 0, canvas.width, canvas.height);
    const b64 = encodeRgbaToBase64(imgData.data);
    return remoteApi.decodeQrRgbaFrame(canvas.width, canvas.height, b64).catch(() => null);
  };

  const handlePickQrPhoto = async (file: File | null) => {
    if (!file) return;
    const url = URL.createObjectURL(file);
    try {
      const img = await new Promise<HTMLImageElement>((resolve, reject) => {
        const el = new Image();
        el.onload = () => resolve(el);
        el.onerror = reject;
        el.src = url;
      });
      const maxDim = 960;
      const scale = Math.min(1, maxDim / Math.max(1, img.naturalWidth, img.naturalHeight));
      const w = Math.max(16, Math.round(img.naturalWidth * scale));
      const h = Math.max(16, Math.round(img.naturalHeight * scale));
      const canvas = document.createElement("canvas");
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      ctx.drawImage(img, 0, 0, w, h);
      const decoded = await decodeCanvasViaNativeOrBarcode(canvas);
      if (decoded) {
        handleDetectedRaw(decoded);
      } else {
        onShowToast(t("kuku.qrPhotoNotFound"));
      }
    } catch {
      onShowToast(t("kuku.qrPhotoNotFound"));
    } finally {
      URL.revokeObjectURL(url);
    }
  };

  const handleDetectedRaw = (raw: string) => {
    const clean = raw.trim();
    if (!clean || handlingScanRef.current) return;
    if (clean.includes("qrlogin?") || clean.includes("id=")) {
      if (!signedIn) {
        onShowToast(t("kuku.qrSignInPhoneFirst"));
        onClose();
        onRequireSignIn();
        return;
      }
      handlingScanRef.current = true;
      void remoteApi
        .scanQrLoginUri(clean)
        .then((info) => {
          setScannedInfo(info);
        })
        .catch((err) => onShowToast(String(err)))
        .finally(() => {
          handlingScanRef.current = false;
        });
      return;
    }
    if (onDirectConnectQr) {
      if (clean.startsWith("kukuremote://")) {
        try {
          const parsed = new URL(clean);
          const addr = parsed.searchParams.get("addr") || parsed.searchParams.get("peer") || "";
          const pin = parsed.searchParams.get("pin") || undefined;
          if (addr.trim()) {
            onClose();
            onDirectConnectQr(addr.trim(), pin);
            return;
          }
        } catch {
          // ignore malformed URI
        }
      }
      if (/^\d{6,12}$/.test(clean.replace(/\s+/g, "")) || /^[\w.-]+:\d{2,5}$/.test(clean)) {
        onClose();
        onDirectConnectQr(clean);
      }
    }
  };

  useEffect(() => {
    if (!open) {
      setScannedInfo(null);
      setManualUri("");
      setCameraError(null);
      setIdleMins(30);
      handlingScanRef.current = false;
      return;
    }
    if (scannedInfo) {
      return;
    }

    let cancelled = false;
    let stream: MediaStream | null = null;
    let scanTimer: number | null = null;

    void (async () => {
      try {
        await remoteApi.ensureMobileCameraPermission().catch(() => false);
        if (!navigator.mediaDevices?.getUserMedia) {
          setCameraError(t("kuku.qrCameraUnsupported"));
          return;
        }
        stream = await navigator.mediaDevices.getUserMedia({
          video: { facingMode: { ideal: "environment" } },
          audio: false,
        });
        if (cancelled) {
          stream.getTracks().forEach((tr) => tr.stop());
          return;
        }
        if (videoRef.current) {
          videoRef.current.srcObject = stream;
          await videoRef.current.play().catch(() => {});
        }
        const DetectorCtor = (window as unknown as { BarcodeDetector?: new (opts: { formats: string[] }) => { detect: (el: HTMLVideoElement) => Promise<Array<{ rawValue?: string }>> } }).BarcodeDetector;
        if (DetectorCtor) {
          const detector = new DetectorCtor({ formats: ["qr_code"] });
          scanTimer = window.setInterval(() => {
            const v = videoRef.current;
            if (!v || v.readyState < 2) return;
            void detector
              .detect(v)
              .then((codes) => {
                if (!cancelled && codes.length > 0 && codes[0].rawValue) {
                  handleDetectedRaw(codes[0].rawValue);
                }
              })
              .catch(() => {});
          }, 320);
        } else {
          // iOS WKWebView fallback: sample inline video frames into native CoreImage CIDetectorTypeQRCode
          const probeCanvas = document.createElement("canvas");
          let inFlight = false;
          scanTimer = window.setInterval(() => {
            if (inFlight || cancelled) return;
            const v = videoRef.current;
            if (!v || v.readyState < 2 || v.videoWidth === 0 || v.videoHeight === 0) return;
            const scale = Math.min(1, 360 / Math.max(v.videoWidth, v.videoHeight));
            const w = Math.max(32, Math.round(v.videoWidth * scale));
            const h = Math.max(32, Math.round(v.videoHeight * scale));
            probeCanvas.width = w;
            probeCanvas.height = h;
            const ctx = probeCanvas.getContext("2d");
            if (!ctx) return;
            ctx.drawImage(v, 0, 0, w, h);
            const imgData = ctx.getImageData(0, 0, w, h);
            inFlight = true;
            void remoteApi
              .decodeQrRgbaFrame(w, h, encodeRgbaToBase64(imgData.data))
              .then((raw) => {
                if (!cancelled && raw) {
                  handleDetectedRaw(raw);
                }
              })
              .catch(() => {})
              .finally(() => {
                inFlight = false;
              });
          }, 380);
        }
      } catch (e) {
        if (!cancelled) {
          setCameraError(String(e));
        }
      }
    })();

    return () => {
      cancelled = true;
      if (scanTimer !== null) window.clearInterval(scanTimer);
      if (stream) stream.getTracks().forEach((tr) => tr.stop());
    };
  }, [open, signedIn, scannedInfo]);

  if (!open) return null;

  const submitConfirm = (mode: "trusted" | "temporary") => {
    if (!scannedInfo || submitting) return;
    setSubmitting(true);
    void remoteApi
      .confirmQrLoginUri(scannedInfo.qr_uri, mode, idleMins)
      .then(() => {
        onShowToast(
          mode === "temporary"
            ? t("kuku.qrConfirmedTempToast", { mins: idleMins })
            : t("kuku.qrConfirmedTrustedToast")
        );
        onConfirmed();
        onClose();
      })
      .catch((err) => onShowToast(String(err)))
      .finally(() => setSubmitting(false));
  };

  return (
    <div className="kr-modal-backdrop" onClick={onClose}>
      <div
        className="kr-card"
        style={{ width: "100%", maxWidth: 400, padding: 18, display: "flex", flexDirection: "column", gap: 12 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span style={{ fontSize: 15, fontWeight: 700 }}>
            {scannedInfo ? t("kuku.qrConfirmTitle") : t("kuku.qrScanModalTitle")}
          </span>
          <button type="button" className="kr-btn" onClick={onClose}>
            ✕
          </button>
        </div>

        {scannedInfo ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div
              style={{
                padding: 12,
                borderRadius: 12,
                background: "var(--bg-elevated)",
                border: "1px solid var(--border-subtle)",
                display: "flex",
                flexDirection: "column",
                gap: 4,
              }}
            >
              <div style={{ fontSize: 14, fontWeight: 700 }}>{scannedInfo.desktop_name}</div>
              <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                {t("kuku.qrTargetPlatform", { os: scannedInfo.os_platform.toUpperCase() })}
              </div>
            </div>

            <div
              style={{
                padding: "9px 11px",
                borderRadius: 10,
                background: "rgba(245, 158, 11, 0.12)",
                border: "1px solid rgba(245, 158, 11, 0.38)",
                fontSize: 12,
                color: "var(--text-secondary)",
                lineHeight: 1.5,
              }}
            >
              {t("kuku.qrStrangerEnvNotice")}
            </div>

            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <span style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
                {t("kuku.qrTempTimeoutLabel")}
              </span>
              <div style={{ display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: 6 }}>
                {[15, 30, 60, 120].map((m) => (
                  <button
                    key={m}
                    type="button"
                    className={`kr-btn ${idleMins === m ? "primary" : ""}`}
                    style={{ padding: "0 4px", fontSize: 11.5 }}
                    onClick={() => setIdleMins(m)}
                  >
                    {t("kuku.qrTempMinsOption", { mins: m })}
                  </button>
                ))}
              </div>
            </div>

            <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 4 }}>
              <button
                type="button"
                className="kr-btn primary"
                style={{ height: 42, fontWeight: 700 }}
                disabled={submitting}
                onClick={() => submitConfirm("temporary")}
              >
                {t("kuku.qrConfirmTempBtn", { mins: idleMins })}
              </button>
              <button
                type="button"
                className="kr-btn"
                style={{ height: 40, fontWeight: 600 }}
                disabled={submitting}
                onClick={() => submitConfirm("trusted")}
              >
                {t("kuku.qrConfirmTrustedBtn")}
              </button>
            </div>
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div
              style={{
                width: "100%",
                aspectRatio: "1 / 1",
                maxHeight: 250,
                borderRadius: 14,
                overflow: "hidden",
                background: "#09090b",
                position: "relative",
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
                border: "1px solid var(--border-subtle)",
              }}
            >
              <video
                ref={videoRef}
                muted
                playsInline
                autoPlay
                style={{ width: "100%", height: "100%", objectFit: "cover" }}
              />
              <div
                style={{
                  position: "absolute",
                  width: 168,
                  height: 168,
                  border: "2px solid rgba(56, 189, 248, 0.85)",
                  borderRadius: 16,
                  boxShadow: "0 0 0 999px rgba(0,0,0,0.38)",
                  pointerEvents: "none",
                }}
              />
              {cameraError && (
                <div
                  style={{
                    position: "absolute",
                    inset: 0,
                    background: "rgba(9,9,11,0.86)",
                    padding: 16,
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    textAlign: "center",
                    fontSize: 12,
                    color: "#e4e4e7",
                  }}
                >
                  {t("kuku.qrCameraFallbackHint")}
                </div>
              )}
            </div>

            <input
              ref={photoInputRef}
              type="file"
              accept="image/*"
              style={{ display: "none" }}
              onChange={(e) => {
                const f = e.target.files?.[0] ?? null;
                e.currentTarget.value = "";
                void handlePickQrPhoto(f);
              }}
            />
            <button
              type="button"
              className="kr-btn"
              style={{ width: "100%" }}
              onClick={() => photoInputRef.current?.click()}
            >
              {t("kuku.qrPickPhotoBtn")}
            </button>

            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="kr-input"
                style={{ flex: 1 }}
                value={manualUri}
                onChange={(e) => setManualUri(e.target.value)}
                placeholder={t("kuku.qrPastePlaceholder")}
              />
              <button
                type="button"
                className="kr-btn primary"
                disabled={!manualUri.trim()}
                onClick={() => handleDetectedRaw(manualUri)}
              >
                {t("kuku.qrParseBtn")}
              </button>
            </div>

            {!signedIn && (
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  padding: "8px 10px",
                  borderRadius: 9,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--border-subtle)",
                  fontSize: 11.5,
                  color: "var(--text-secondary)",
                }}
              >
                <span style={{ flex: 1, minWidth: 0 }}>{t("kuku.qrSignInPhoneFirst")}</span>
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 11.5, flexShrink: 0 }}
                  onClick={() => {
                    onClose();
                    onRequireSignIn();
                  }}
                >
                  {t("app.modeLogin")}
                </button>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

interface IncomingApprovalModalProps {
  pending: PendingControlApprovalView | null;
  t: (key: string, params?: Record<string, string | number>) => string;
  onResolve: (requestId: string, approved: boolean) => void;
}

export function IncomingApprovalModal({ pending, t, onResolve }: IncomingApprovalModalProps) {
  const [secLeft, setSecLeft] = useState(30);

  useEffect(() => {
    if (!pending) return;
    const update = () => {
      setSecLeft(Math.max(0, Math.ceil((pending.expires_at_ms - Date.now()) / 1000)));
    };
    update();
    const timer = window.setInterval(update, 500);
    return () => window.clearInterval(timer);
  }, [pending?.request_id, pending?.expires_at_ms]);

  if (!pending || secLeft <= 0) return null;

  return (
    <div className="kr-modal-backdrop" style={{ zIndex: 95 }}>
      <div
        className="kr-card"
        style={{
          width: "100%",
          maxWidth: 380,
          padding: 18,
          display: "flex",
          flexDirection: "column",
          gap: 12,
          borderColor: "var(--accent-border)",
        }}
      >
        <div style={{ fontSize: 15, fontWeight: 700 }}>{t("kuku.incomingApprovalTitle")}</div>
        <div style={{ fontSize: 13, color: "var(--text-primary)", lineHeight: 1.55 }}>
          {t("kuku.incomingApprovalDesc", {
            name: pending.client_name,
            os: pending.client_platform,
            addr: pending.peer_addr,
          })}
        </div>
        {pending.is_self_hosted && (
          <div style={{ fontSize: 11.5, color: "#d97706" }}>
            {t("kuku.selfHostedMandatoryTag")}
          </div>
        )}
        <div style={{ display: "flex", gap: 8, marginTop: 4 }}>
          <button
            type="button"
            className="kr-btn danger"
            style={{ flex: 1 }}
            onClick={() => onResolve(pending.request_id, false)}
          >
            {t("kuku.incomingRejectBtn")}
          </button>
          <button
            type="button"
            className="kr-btn primary"
            style={{ flex: 1 }}
            onClick={() => onResolve(pending.request_id, true)}
          >
            {t("kuku.incomingAcceptBtn", { sec: secLeft })}
          </button>
        </div>
      </div>
    </div>
  );
}
