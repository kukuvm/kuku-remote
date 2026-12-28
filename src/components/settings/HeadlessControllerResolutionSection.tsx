import { useEffect, useRef, useState } from "react";
import { ChevronDown } from "lucide-react";
import { remoteApi } from "../../api/remote";
import type {
  HeadlessControllerResolutionRule,
  HeadlessControllerResolutionStatus,
  VirtualDisplayHostStatus,
} from "../../types/remote";
import { Button } from "../ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "../ui/collapsible";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../ui/dialog";
import { Switch } from "../ui/switch";

const MIN_CTRL_DIM = 320;
const MAX_CTRL_DIM = 16384;
const MIN_WIDTH = 800;
const MAX_WIDTH = 3840;
const MIN_HEIGHT = 600;
const MAX_HEIGHT = 2160;
const MAX_NAME_LEN = 128;

interface EditableRuleRow extends HeadlessControllerResolutionRule {
  rowId: string;
}

/** Matches backend `headless_vd_policy::sanitize_preset_dims` (`width <= 3840`, `height <= 2160`). */
function clampPresetDims(width: number, height: number): [number, number] | null {
  if (
    width < MIN_CTRL_DIM ||
    width > MAX_CTRL_DIM ||
    height < MIN_CTRL_DIM ||
    height > MAX_CTRL_DIM
  ) {
    return null;
  }
  let w = width;
  let h = height;
  if (w > MAX_WIDTH) {
    const scale = MAX_WIDTH / w;
    w = MAX_WIDTH;
    h *= scale;
  }
  if (h > MAX_HEIGHT) {
    const scale = MAX_HEIGHT / h;
    h = MAX_HEIGHT;
    w *= scale;
  }
  const outW = Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, Math.round(w))) & ~1;
  const outH = Math.min(MAX_HEIGHT, Math.max(MIN_HEIGHT, Math.round(h))) & ~1;
  return [outW, outH];
}

function stripRowId(row: EditableRuleRow): HeadlessControllerResolutionRule {
  return {
    name: row.name,
    width: row.width,
    height: row.height,
    hi_dpi: row.hi_dpi,
    enabled: row.enabled,
  };
}

export interface HeadlessControllerResolutionSectionProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  status: HeadlessControllerResolutionStatus | null;
  onStatusChange: (next: HeadlessControllerResolutionStatus) => void;
  vddStatus: VirtualDisplayHostStatus | null;
  isMacDesktop: boolean;
}

export function HeadlessControllerResolutionSection({
  t,
  status,
  onStatusChange,
  vddStatus,
  isMacDesktop,
}: HeadlessControllerResolutionSectionProps) {
  const nextRowSeqRef = useRef(1);
  const makeRowId = () => `hcrr-${nextRowSeqRef.current++}`;

  const [rows, setRows] = useState<EditableRuleRow[]>([]);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [confirmState, setConfirmState] = useState<{
    rules: HeadlessControllerResolutionRule[];
    ruleName: string;
    fromLabel: string;
    toLabel: string;
  } | null>(null);

  const syncRowsFromStatus = (nextStatus: HeadlessControllerResolutionStatus) => {
    setRows(
      nextStatus.rules.map((r) => ({
        ...r,
        rowId: makeRowId(),
      }))
    );
  };

  useEffect(() => {
    if (!status) return;
    setRows((prev) =>
      status.rules.map((r, i) => ({
        ...r,
        rowId:
          prev[i] && prev[i].name === r.name
            ? prev[i].rowId
            : makeRowId(),
      }))
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status]);

  if (status && !status.supported) {
    return null;
  }

  const enabledCount = rows.filter((r) => r.enabled).length;

  const saveRules = (nextRules: HeadlessControllerResolutionRule[], okMsg?: string) => {
    setBusy(true);
    setMsg(null);
    void remoteApi
      .setHeadlessControllerResolutions(nextRules)
      .then((st) => {
        onStatusChange(st);
        syncRowsFromStatus(st);
        if (okMsg) setMsg(okMsg);
      })
      .catch((err: unknown) => setMsg(String(err)))
      .finally(() => setBusy(false));
  };

  const handleImport = () => {
    setBusy(true);
    setMsg(null);
    void remoteApi
      .importRecentHeadlessControllers()
      .then((st) => {
        onStatusChange(st);
        syncRowsFromStatus(st);
        setMsg(t("kuku.headlessCtrlResImportedToast", { count: st.rules.length }));
      })
      .catch((err: unknown) => setMsg(String(err)))
      .finally(() => setBusy(false));
  };

  const handleAdd = () => {
    setRows((prev) => [
      ...prev,
      {
        rowId: makeRowId(),
        name: "",
        width: 1920,
        height: 1080,
        hi_dpi: isMacDesktop,
        enabled: true,
      },
    ]);
  };

  const handleSaveClick = () => {
    const plainRules = rows.map(stripRowId);
    const activeName = status?.active_rule_name;
    const activeW = status?.active_width ?? 0;
    const activeH = status?.active_height ?? 0;
    const activeHi = Boolean(status?.active_hi_dpi);
    const hasActiveVd = Boolean(vddStatus && vddStatus.virtual_display_count > 0);
    const matched = activeName
      ? plainRules.find(
          (r) =>
            r.enabled &&
            r.width > 0 &&
            r.height > 0 &&
            r.name.trim().toLowerCase() === activeName.trim().toLowerCase()
        )
      : undefined;
    const clampedTarget = matched ? clampPresetDims(matched.width, matched.height) : null;
    const samePreset =
      matched && clampedTarget
        ? Math.abs(clampedTarget[0] - activeW) <= 2 &&
          Math.abs(clampedTarget[1] - activeH) <= 2 &&
          Boolean(matched.hi_dpi) === activeHi
        : true;
    if (hasActiveVd && matched && clampedTarget && activeW > 0 && activeH > 0 && !samePreset) {
      setConfirmState({
        rules: plainRules,
        ruleName: matched.name,
        fromLabel: `${activeW}×${activeH}${activeHi ? " HiDPI" : ""}`,
        toLabel: `${clampedTarget[0]}×${clampedTarget[1]}${matched.hi_dpi ? " HiDPI" : ""}`,
      });
      return;
    }
    saveRules(plainRules, t("kuku.headlessCtrlResSavedToast"));
  };

  return (
    <div
      style={{
        marginTop: 6,
        paddingTop: 8,
        borderTop: "1px solid var(--border-subtle)",
      }}
    >
      <Collapsible defaultOpen={false}>
        <CollapsibleTrigger asChild>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="group w-full justify-between px-1"
          >
            <span style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
              <span style={{ fontSize: 12.5, fontWeight: 600 }}>
                {t("kuku.headlessCtrlResTitle")}
              </span>
              {enabledCount > 0 && (
                <span className="kr-status-pill" style={{ fontSize: 10.5 }}>
                  {enabledCount}
                </span>
              )}
              {status?.active_rule_name && (
                <span className="kr-status-pill online" style={{ fontSize: 10.5 }}>
                  {t("kuku.headlessCtrlResActiveBadge", {
                    name: status.active_rule_name,
                    res: `${status.active_width}×${status.active_height}`,
                  })}
                </span>
              )}
            </span>
            <ChevronDown className="size-4 shrink-0 text-muted-foreground transition-transform group-data-[state=open]:rotate-180" />
          </Button>
        </CollapsibleTrigger>
        <CollapsibleContent
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            paddingTop: 8,
          }}
        >
          <div style={{ fontSize: 11, color: "var(--text-muted)", lineHeight: 1.5 }}>
            {t("kuku.headlessCtrlResDesc")}
          </div>
          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={busy}
              onClick={handleImport}
            >
              {t("kuku.headlessCtrlResImportBtn")}
            </Button>
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={busy}
              onClick={handleAdd}
            >
              {t("kuku.headlessCtrlResAddBtn")}
            </Button>
            <Button type="button" size="xs" disabled={busy} onClick={handleSaveClick}>
              {t("kuku.headlessCtrlResSaveBtn")}
            </Button>
            <Dialog
              open={Boolean(confirmState)}
              onOpenChange={(open) => {
                if (!open && !busy) setConfirmState(null);
              }}
            >
              <DialogContent className="max-w-md">
                <DialogHeader>
                  <DialogTitle>{t("kuku.headlessCtrlResConfirmTitle")}</DialogTitle>
                  <DialogDescription>
                    {t("kuku.headlessCtrlResConfirmDesc", {
                      name: confirmState?.ruleName ?? "",
                      from: confirmState?.fromLabel ?? "",
                      to: confirmState?.toLabel ?? "",
                    })}
                  </DialogDescription>
                </DialogHeader>
                <DialogFooter>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => setConfirmState(null)}
                  >
                    {t("kuku.headlessCtrlResCancelBtn")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    disabled={busy}
                    onClick={() => {
                      if (!confirmState) return;
                      const pendingRules = confirmState.rules;
                      setConfirmState(null);
                      saveRules(pendingRules, t("kuku.headlessCtrlResSwitchingToast"));
                    }}
                  >
                    {t("kuku.headlessCtrlResConfirmBtn")}
                  </Button>
                </DialogFooter>
              </DialogContent>
            </Dialog>
          </div>
          {rows.length === 0 ? (
            <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
              {t("kuku.headlessCtrlResEmptyHint")}
            </div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {rows.map((rule) => (
                <div
                  key={rule.rowId}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 6,
                    flexWrap: "wrap",
                    padding: "6px 8px",
                    borderRadius: 7,
                    background: "var(--bg-elevated)",
                    border: "1px solid var(--border-subtle)",
                  }}
                >
                  <Switch
                    disabled={busy}
                    checked={rule.enabled}
                    onCheckedChange={(checked) => {
                      setRows((prev) =>
                        prev.map((r) => (r.rowId === rule.rowId ? { ...r, enabled: checked } : r))
                      );
                    }}
                  />
                  <input
                    type="text"
                    value={rule.name}
                    maxLength={MAX_NAME_LEN}
                    placeholder={t("kuku.headlessCtrlResNamePlaceholder")}
                    disabled={busy}
                    onChange={(e) => {
                      const val = e.target.value;
                      setRows((prev) =>
                        prev.map((r) => (r.rowId === rule.rowId ? { ...r, name: val } : r))
                      );
                    }}
                    style={{
                      flex: "1 1 130px",
                      minWidth: 110,
                      padding: "4px 7px",
                      fontSize: 12,
                      borderRadius: 6,
                      border: "1px solid var(--border-subtle)",
                      background: "var(--bg-surface)",
                      color: "var(--text-primary)",
                    }}
                  />
                  <input
                    type="number"
                    min={0}
                    max={MAX_WIDTH}
                    step={2}
                    value={rule.width}
                    disabled={busy}
                    onChange={(e) => {
                      const val = Math.max(0, Number.parseInt(e.target.value || "0", 10) || 0);
                      setRows((prev) =>
                        prev.map((r) => (r.rowId === rule.rowId ? { ...r, width: val } : r))
                      );
                    }}
                    style={{
                      width: 70,
                      padding: "4px 6px",
                      fontSize: 12,
                      borderRadius: 6,
                      border: "1px solid var(--border-subtle)",
                      background: "var(--bg-surface)",
                      color: "var(--text-primary)",
                    }}
                  />
                  <span style={{ fontSize: 11, color: "var(--text-muted)" }}>×</span>
                  <input
                    type="number"
                    min={0}
                    max={MAX_HEIGHT}
                    step={2}
                    value={rule.height}
                    disabled={busy}
                    onChange={(e) => {
                      const val = Math.max(0, Number.parseInt(e.target.value || "0", 10) || 0);
                      setRows((prev) =>
                        prev.map((r) => (r.rowId === rule.rowId ? { ...r, height: val } : r))
                      );
                    }}
                    style={{
                      width: 70,
                      padding: "4px 6px",
                      fontSize: 12,
                      borderRadius: 6,
                      border: "1px solid var(--border-subtle)",
                      background: "var(--bg-surface)",
                      color: "var(--text-primary)",
                    }}
                  />
                  <Button
                    type="button"
                    size="xs"
                    variant={rule.hi_dpi ? "default" : "outline"}
                    disabled={busy}
                    onClick={() => {
                      setRows((prev) =>
                        prev.map((r) => (r.rowId === rule.rowId ? { ...r, hi_dpi: !r.hi_dpi } : r))
                      );
                    }}
                  >
                    HiDPI
                  </Button>
                  <Button
                    type="button"
                    size="xs"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => {
                      setRows((prev) => prev.filter((r) => r.rowId !== rule.rowId));
                    }}
                  >
                    ×
                  </Button>
                </div>
              ))}
            </div>
          )}
          {status?.last_error && (
            <div style={{ fontSize: 11, color: "var(--destructive, #ef4444)" }}>
              {status.last_error}
            </div>
          )}
          {msg && (
            <div style={{ fontSize: 11, color: "var(--accent-primary, #6366f1)", fontWeight: 500 }}>
              {msg}
            </div>
          )}
        </CollapsibleContent>
      </Collapsible>
    </div>
  );
}
