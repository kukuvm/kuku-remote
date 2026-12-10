import { useEffect, useId, useRef, useState } from "react";
import { remoteApi, triggerHapticSafe } from "../api/remote";
import type { AccountSessionView } from "../types/remote";

export const LOCAL_AVATAR_STORAGE_KEY = "kuku.remote.localAvatar.v1";

export interface AvatarPresetMeta {
  id: string;
  key: string;
  labelKey: string;
  bgFrom: string;
  bgTo: string;
}

export const AVATAR_PRESETS: AvatarPresetMeta[] = [
  {
    id: "kuku-bot",
    key: "preset:kuku-bot",
    labelKey: "avatar.presetKukuBot",
    bgFrom: "#4f46e5",
    bgTo: "#7c3aed",
  },
  {
    id: "astral-cat",
    key: "preset:astral-cat",
    labelKey: "avatar.presetAstralCat",
    bgFrom: "#0284c7",
    bgTo: "#2563eb",
  },
  {
    id: "neon-fox",
    key: "preset:neon-fox",
    labelKey: "avatar.presetNeonFox",
    bgFrom: "#ea580c",
    bgTo: "#f59e0b",
  },
  {
    id: "shiba",
    key: "preset:shiba",
    labelKey: "avatar.presetShiba",
    bgFrom: "#d97706",
    bgTo: "#fb7185",
  },
  {
    id: "panda",
    key: "preset:panda",
    labelKey: "avatar.presetPanda",
    bgFrom: "#059669",
    bgTo: "#0d9488",
  },
  {
    id: "astronaut",
    key: "preset:astronaut",
    labelKey: "avatar.presetAstronaut",
    bgFrom: "#6d28d9",
    bgTo: "#db2777",
  },
  {
    id: "dragon",
    key: "preset:dragon",
    labelKey: "avatar.presetDragon",
    bgFrom: "#0ea5e9",
    bgTo: "#10b981",
  },
  {
    id: "origami",
    key: "preset:origami",
    labelKey: "avatar.presetOrigami",
    bgFrom: "#e11d48",
    bgTo: "#6366f1",
  },
];

export function loadLocalAvatar(): string {
  if (typeof window === "undefined") return "";
  try {
    return window.localStorage.getItem(LOCAL_AVATAR_STORAGE_KEY) || "";
  } catch {
    return "";
  }
}

export function saveLocalAvatar(value: string) {
  if (typeof window === "undefined") return;
  try {
    if (value) {
      window.localStorage.setItem(LOCAL_AVATAR_STORAGE_KEY, value);
    } else {
      window.localStorage.removeItem(LOCAL_AVATAR_STORAGE_KEY);
    }
  } catch {
    // ignore storage quota errors
  }
}

export function resolveEffectiveAvatar(
  account?: AccountSessionView | null,
  localAvatar?: string | null
): string {
  if (account?.signed_in) {
    return (account.avatar || "").trim();
  }
  return (localAvatar || "").trim();
}

export function pickDeterministicPresetId(seed?: string | null): string {
  const s = (seed || "kuku").trim();
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  const idx = Math.abs(h) % AVATAR_PRESETS.length;
  return AVATAR_PRESETS[idx].id;
}

export function isValidCustomAvatarDataUrl(val?: string | null): boolean {
  if (!val) return false;
  return (
    val.startsWith("data:image/webp;base64,") ||
    val.startsWith("data:image/jpeg;base64,") ||
    val.startsWith("data:image/png;base64,")
  );
}

export function PresetAvatarSvg({
  presetId,
  size = 36,
}: {
  presetId: string;
  size?: number;
}) {
  const uid = useId().replace(/:/g, "");
  const meta =
    AVATAR_PRESETS.find((p) => p.id === presetId) ?? AVATAR_PRESETS[0];
  const gradId = `kukuAv_${uid}`;

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 64 64"
      fill="none"
      aria-hidden="true"
      style={{ display: "block", width: "100%", height: "100%" }}
    >
      <defs>
        <linearGradient id={gradId} x1="6" y1="6" x2="58" y2="58" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor={meta.bgFrom} />
          <stop offset="100%" stopColor={meta.bgTo} />
        </linearGradient>
      </defs>
      <rect width="64" height="64" rx="32" fill={`url(#${gradId})`} />
      <circle cx="50" cy="14" r="14" fill="#ffffff" fillOpacity="0.12" />
      <circle cx="14" cy="52" r="12" fill="#000000" fillOpacity="0.1" />

      {meta.id === "kuku-bot" && (
        <g>
          <rect x="16" y="20" width="32" height="26" rx="9" fill="#ffffff" fillOpacity="0.95" />
          <rect x="21" y="26" width="22" height="12" rx="6" fill="#1e1b4b" />
          <circle cx="27.5" cy="32" r="3" fill="#38bdf8" />
          <circle cx="36.5" cy="32" r="3" fill="#a855f7" />
          <path d="M28 41.5h8" stroke="#4f46e5" strokeWidth="2.4" strokeLinecap="round" />
          <path d="M32 13v7" stroke="#ffffff" strokeWidth="2.8" strokeLinecap="round" />
          <circle cx="32" cy="12" r="3" fill="#fde047" />
        </g>
      )}

      {meta.id === "astral-cat" && (
        <g>
          <path d="M18 28L16 14l11 7h10l11-7-2 14c2 3 3 6.5 3 10.5C49 47.5 41.5 53 32 53s-17-5.5-17-14.5c0-4 1-7.5 3-10.5Z" fill="#f8fafc" />
          <path d="M19 18l5 3.5-4 4-1-7.5ZM45 18l-5 3.5 4 4 1-7.5Z" fill="#fda4af" />
          <circle cx="25.5" cy="34.5" r="2.8" fill="#0f172a" />
          <circle cx="38.5" cy="34.5" r="2.8" fill="#0f172a" />
          <circle cx="26.5" cy="33.5" r="0.9" fill="#ffffff" />
          <circle cx="39.5" cy="33.5" r="0.9" fill="#ffffff" />
          <path d="M30 39.5l2 2 2-2" stroke="#f43f5e" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M27.5 43.2c1.4 1.3 3.1 1.6 4.5.3 1.4 1.3 3.1 1 4.5-.3" stroke="#334155" strokeWidth="1.8" strokeLinecap="round" />
        </g>
      )}

      {meta.id === "neon-fox" && (
        <g>
          <path d="M15 24l3-11 10 8h8l10-8 3 11c2 4 2 9-1 14-4 6.5-10.5 11-16 12-5.5-1-12-5.5-16-12-3-5-3-10-1-14Z" fill="#fff7ed" />
          <path d="M15 24l17 26c-5.5-1-12-5.5-16-12-3-5-3-10-1-14Z" fill="#fb923c" fillOpacity="0.45" />
          <path d="M49 24L32 50c5.5-1 12-5.5 16-12 3-5 3-10 1-14Z" fill="#fb923c" fillOpacity="0.45" />
          <circle cx="25" cy="33" r="2.7" fill="#1c1917" />
          <circle cx="39" cy="33" r="2.7" fill="#1c1917" />
          <polygon points="32,42 29,38.5 35,38.5" fill="#1c1917" />
        </g>
      )}

      {meta.id === "shiba" && (
        <g>
          <path d="M18 25l1-11 9 7h8l9-7 1 11c3 3.5 4 8 3 13-1.5 8-8 14-17 14s-15.5-6-17-14c-1-5 0-9.5 3-13Z" fill="#fde68a" />
          <ellipse cx="32" cy="40.5" rx="13.5" ry="10.5" fill="#fffbeb" />
          <circle cx="25.5" cy="33.5" r="2.6" fill="#1f2937" />
          <circle cx="38.5" cy="33.5" r="2.6" fill="#1f2937" />
          <circle cx="21" cy="38.5" r="2.6" fill="#fb7185" fillOpacity="0.55" />
          <circle cx="43" cy="38.5" r="2.6" fill="#fb7185" fillOpacity="0.55" />
          <ellipse cx="32" cy="38" rx="3" ry="2.2" fill="#1f2937" />
          <path d="M29 42.5c1.5 1.6 4.5 1.6 6 0" stroke="#1f2937" strokeWidth="1.9" strokeLinecap="round" />
        </g>
      )}

      {meta.id === "panda" && (
        <g>
          <circle cx="20" cy="20" r="6.5" fill="#111827" />
          <circle cx="44" cy="20" r="6.5" fill="#111827" />
          <circle cx="32" cy="35" r="16.5" fill="#ffffff" />
          <ellipse cx="25" cy="34" rx="4.8" ry="5.6" transform="rotate(-14 25 34)" fill="#111827" />
          <ellipse cx="39" cy="34" rx="4.8" ry="5.6" transform="rotate(14 39 34)" fill="#111827" />
          <circle cx="25.5" cy="33.5" r="1.8" fill="#34d399" />
          <circle cx="38.5" cy="33.5" r="1.8" fill="#34d399" />
          <ellipse cx="32" cy="40.5" rx="2.8" ry="2" fill="#111827" />
          <path d="M29.2 44c1.6 1.5 4 1.5 5.6 0" stroke="#111827" strokeWidth="1.8" strokeLinecap="round" />
        </g>
      )}

      {meta.id === "astronaut" && (
        <g>
          <circle cx="32" cy="33" r="16.5" fill="#f8fafc" />
          <rect x="20" y="23.5" width="24" height="17" rx="8.5" fill="#1e1b4b" />
          <path d="M24 27.5c3-2 9-2 13 0" stroke="#38bdf8" strokeWidth="2.2" strokeLinecap="round" strokeOpacity="0.8" />
          <circle cx="28" cy="33" r="2.2" fill="#f472b6" />
          <circle cx="36" cy="33" r="2.2" fill="#38bdf8" />
          <path d="M22 49c3-3 17-3 20 0" stroke="#e2e8f0" strokeWidth="5" strokeLinecap="round" />
          <circle cx="46" cy="18" r="2.2" fill="#fde047" />
          <circle cx="17" cy="21" r="1.5" fill="#ffffff" />
        </g>
      )}

      {meta.id === "dragon" && (
        <g>
          <path d="M22 22l-4-9 8 5M42 22l4-9-8 5" stroke="#fef08a" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round" />
          <rect x="17" y="20" width="30" height="28" rx="13" fill="#ecfeff" />
          <path d="M23 32c1.8-2 4.2-2 6 0M35 32c1.8-2 4.2-2 6 0" stroke="#0f766e" strokeWidth="2.6" strokeLinecap="round" />
          <circle cx="23.5" cy="38" r="2.4" fill="#38bdf8" fillOpacity="0.55" />
          <circle cx="40.5" cy="38" r="2.4" fill="#38bdf8" fillOpacity="0.55" />
          <path d="M27.5 40.5c2.5 2.4 6.5 2.4 9 0" stroke="#0f766e" strokeWidth="2.2" strokeLinecap="round" />
        </g>
      )}

      {meta.id === "origami" && (
        <g>
          <polygon points="32,14 48,34 32,46" fill="#ffffff" fillOpacity="0.95" />
          <polygon points="32,14 16,34 32,46" fill="#e0e7ff" fillOpacity="0.92" />
          <polygon points="16,34 32,46 24,52" fill="#fda4af" fillOpacity="0.9" />
          <polygon points="48,34 32,46 40,52" fill="#c7d2fe" fillOpacity="0.95" />
          <polygon points="32,24 41,34 32,40 23,34" fill="#6366f1" fillOpacity="0.28" />
        </g>
      )}
    </svg>
  );
}

export function UserAvatar({
  avatar,
  seed,
  size = 34,
  online = false,
  signedIn = true,
  showOnlineDot = false,
}: {
  avatar?: string | null;
  seed?: string | null;
  size?: number;
  online?: boolean;
  signedIn?: boolean;
  showOnlineDot?: boolean;
}) {
  const clean = (avatar || "").trim();
  const isCustomImg = isValidCustomAvatarDataUrl(clean);
  const presetId = clean.startsWith("preset:")
    ? clean.slice("preset:".length)
    : pickDeterministicPresetId(seed);
  const dotSize = Math.max(8, Math.round(size * 0.28));

  return (
    <span
      className="kr-user-avatar-wrap"
      style={{
        width: size,
        height: size,
        position: "relative",
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        borderRadius: 999,
        flexShrink: 0,
      }}
    >
      <span
        style={{
          width: size,
          height: size,
          borderRadius: 999,
          overflow: "hidden",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          border: signedIn
            ? "1.5px solid var(--accent-border)"
            : "1.5px solid var(--border-strong)",
          background: "var(--bg-elevated)",
        }}
      >
        {isCustomImg ? (
          <img
            src={clean}
            alt="avatar"
            style={{
              width: "100%",
              height: "100%",
              objectFit: "cover",
              display: "block",
            }}
          />
        ) : signedIn || clean.startsWith("preset:") ? (
          <PresetAvatarSvg presetId={presetId} size={size} />
        ) : (
          <svg
            width={Math.round(size * 0.62)}
            height={Math.round(size * 0.62)}
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.9"
            strokeLinecap="round"
            strokeLinejoin="round"
            style={{ color: "var(--text-secondary)" }}
          >
            <circle cx="12" cy="8.5" r="4" />
            <path d="M5 19.5c1.5-3.3 4-5 7-5s5.5 1.7 7 5" />
          </svg>
        )}
      </span>
      {showOnlineDot && signedIn && (
        <span
          style={{
            position: "absolute",
            right: -1,
            bottom: -1,
            width: dotSize,
            height: dotSize,
            borderRadius: 999,
            background: online ? "var(--online)" : "#94a3b8",
            border: "2px solid var(--bg-chrome)",
            boxSizing: "border-box",
          }}
        />
      )}
    </span>
  );
}

/**
 * Center-crops any user-selected image file to a square and compresses it to
 * 128x128 WebP (or JPEG fallback) strictly <= 28 KB (`docs/15` §2.1).
 */
export async function compressAvatarImageFile(
  file: File
): Promise<{ dataUrl: string; byteLength: number }> {
  const objectUrl = URL.createObjectURL(file);
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error("AVATAR_DECODE_FAILED"));
      el.src = objectUrl;
    });

    const sw = Math.max(1, img.naturalWidth || img.width);
    const sh = Math.max(1, img.naturalHeight || img.height);
    const side = Math.min(sw, sh);
    const sx = Math.floor((sw - side) / 2);
    const sy = Math.floor((sh - side) / 2);

    const encodeAt = (dim: number, mime: "image/webp" | "image/jpeg", quality: number): string => {
      const canvas = document.createElement("canvas");
      canvas.width = dim;
      canvas.height = dim;
      const ctx = canvas.getContext("2d");
      if (!ctx) throw new Error("Canvas 2D unavailable");
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(0, 0, dim, dim);
      ctx.drawImage(img, sx, sy, side, side, 0, 0, dim, dim);
      return canvas.toDataURL(mime, quality);
    };

    const MAX_URI_LEN = 38_000; // ~28 KB binary
    const candidates: Array<[number, "image/webp" | "image/jpeg", number]> = [
      [128, "image/webp", 0.82],
      [128, "image/jpeg", 0.82],
      [128, "image/jpeg", 0.7],
      [128, "image/jpeg", 0.56],
      [96, "image/jpeg", 0.68],
      [96, "image/jpeg", 0.52],
    ];

    for (const [dim, mime, q] of candidates) {
      const dataUrl = encodeAt(dim, mime, q);
      if (mime === "image/webp" && !dataUrl.startsWith("data:image/webp;base64,")) {
        continue;
      }
      if (dataUrl.length <= MAX_URI_LEN) {
        const b64 = dataUrl.slice(dataUrl.indexOf(",") + 1);
        return { dataUrl, byteLength: Math.floor((b64.length * 3) / 4) };
      }
    }
    const fallback96 = encodeAt(96, "image/jpeg", 0.45);
    if (fallback96.length <= MAX_URI_LEN) {
      const b64 = fallback96.slice(fallback96.indexOf(",") + 1);
      return { dataUrl: fallback96, byteLength: Math.floor((b64.length * 3) / 4) };
    }
    const fallback64 = encodeAt(64, "image/jpeg", 0.35);
    if (fallback64.length <= MAX_URI_LEN) {
      const b64 = fallback64.slice(fallback64.indexOf(",") + 1);
      return { dataUrl: fallback64, byteLength: Math.floor((b64.length * 3) / 4) };
    }
    throw new Error("Avatar image is still too large after compression (max ~28 KB). Please choose a simpler image.");
  } finally {
    URL.revokeObjectURL(objectUrl);
  }
}

interface AvatarPickerModalProps {
  open: boolean;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  account: AccountSessionView | null;
  localAvatar: string;
  onSaved: (nextAccount: AccountSessionView | null, nextAvatar: string) => void;
  onOpenMePage?: () => void;
  onShowToast: (msg: string) => void;
}

export function AvatarPickerModal({
  open,
  onClose,
  t,
  account,
  localAvatar,
  onSaved,
  onOpenMePage,
  onShowToast,
}: AvatarPickerModalProps) {
  const effectiveInitial = resolveEffectiveAvatar(account, localAvatar);
  const [draftAvatar, setDraftAvatar] = useState<string>(effectiveInitial);
  const [draftName, setDraftName] = useState<string>(account?.display_name || "");
  const [compressedBytes, setCompressedBytes] = useState<number | null>(null);
  const [saving, setSaving] = useState(false);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setDraftAvatar(resolveEffectiveAvatar(account, localAvatar));
    setDraftName(account?.display_name || "");
    setCompressedBytes(null);
  }, [open, account, localAvatar]);

  if (!open) return null;

  const seed = account?.email || account?.device_id || "kuku";

  const handleFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    try {
      const { dataUrl, byteLength } = await compressAvatarImageFile(file);
      setDraftAvatar(dataUrl);
      setCompressedBytes(byteLength);
      triggerHapticSafe("light");
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onShowToast(msg === "AVATAR_DECODE_FAILED" ? t("avatar.decodeErr") : msg);
    }
  };

  const handleSave = async () => {
    setSaving(true);
    try {
      const updated = await remoteApi.updateAccountProfile({
        displayName: account?.signed_in && draftName.trim() ? draftName.trim() : null,
        avatar: draftAvatar,
      });
      if (account?.signed_in) {
        saveLocalAvatar("");
      } else {
        saveLocalAvatar(draftAvatar);
      }
      triggerHapticSafe("medium");
      onSaved(updated, account?.signed_in ? "" : draftAvatar);
      onShowToast(t("avatar.savedToast"));
      onClose();
    } catch (err) {
      onShowToast(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="kr-modal-backdrop" onClick={onClose}>
      <div
        className="kr-card"
        style={{
          width: "100%",
          maxWidth: 420,
          padding: 18,
          display: "flex",
          flexDirection: "column",
          gap: 14,
          maxHeight: typeof CSS !== "undefined" && CSS.supports?.("height", "100dvh") ? "90dvh" : "90vh",
          overflowY: "auto",
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ fontSize: 15.5, fontWeight: 700, color: "var(--text-strong)" }}>
            {t("avatar.modalTitle")}
          </div>
          <button type="button" className="kr-btn" style={{ height: 30, minHeight: 30 }} onClick={onClose}>
            {t("common.cancel")}
          </button>
        </div>

        {/* Live Circular Preview + Upload Button */}
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 14,
            padding: 12,
            borderRadius: 12,
            background: "var(--bg-elevated)",
            border: "1px solid var(--border-subtle)",
          }}
        >
          <UserAvatar
            avatar={draftAvatar}
            seed={seed}
            size={64}
            signedIn={Boolean(account?.signed_in || draftAvatar)}
          />
          <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
            <div style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-strong)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              {draftName.trim() || account?.email || t("avatar.guestLabel")}
            </div>
            <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
              {compressedBytes !== null
                ? t("avatar.compressedInfo", {
                    kb: (compressedBytes / 1024).toFixed(1),
                  })
                : t("avatar.uploadHint")}
            </div>
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
              <input
                ref={fileInputRef}
                type="file"
                accept="image/*"
                style={{ display: "none" }}
                onChange={(e) => void handleFileChange(e)}
              />
              <button
                type="button"
                className="kr-btn"
                style={{ height: 30, minHeight: 30, fontSize: 12 }}
                onClick={() => fileInputRef.current?.click()}
              >
                {t("avatar.uploadBtn")}
              </button>
              {draftAvatar && (
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 30, minHeight: 30, fontSize: 12 }}
                  onClick={() => {
                    setDraftAvatar("");
                    setCompressedBytes(null);
                  }}
                >
                  {t("avatar.resetBtn")}
                </button>
              )}
            </div>
          </div>
        </div>

        {/* 8 Handcrafted SVG Default Avatars */}
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <span style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
            {t("avatar.presetsTitle")}
          </span>
          <div className="kr-avatar-preset-grid">
            {AVATAR_PRESETS.map((preset) => {
              const selected = draftAvatar === preset.key;
              return (
                <button
                  key={preset.id}
                  type="button"
                  className={`kr-avatar-preset-btn${selected ? " active" : ""}`}
                  onClick={() => {
                    triggerHapticSafe("light");
                    setDraftAvatar(preset.key);
                    setCompressedBytes(null);
                  }}
                >
                  <span style={{ width: 44, height: 44, display: "block" }}>
                    <PresetAvatarSvg presetId={preset.id} size={44} />
                  </span>
                  <span className="kr-avatar-preset-label">
                    {t(preset.labelKey)}
                  </span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Optional Nickname Input */}
        {account?.signed_in && (
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
              {t("avatar.nicknameLabel")}
            </span>
            <input
              className="kr-input"
              maxLength={48}
              value={draftName}
              placeholder={account.email ?? ""}
              onChange={(e) => setDraftName(e.target.value)}
            />
          </div>
        )}

        <div style={{ display: "flex", gap: 8, marginTop: 2 }}>
          {onOpenMePage && (
            <button
              type="button"
              className="kr-btn"
              style={{ flex: 1, height: 38 }}
              onClick={() => {
                onClose();
                onOpenMePage();
              }}
            >
              {t("avatar.openMeCenterBtn")}
            </button>
          )}
          <button
            type="button"
            className="kr-btn primary"
            style={{ flex: 1.4, height: 38, fontWeight: 700 }}
            disabled={saving}
            onClick={() => void handleSave()}
          >
            {saving ? t("avatar.savingBtn") : t("avatar.saveBtn")}
          </button>
        </div>
      </div>
    </div>
  );
}
