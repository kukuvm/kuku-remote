import { useCallback, useEffect, useState } from "react";

export interface CustomDeviceGroup {
  id: string;
  name: string;
}

export interface AssignableDeviceSummary {
  id: string;
  name: string;
  subtitle?: string;
}

const GROUPS_STORAGE_KEY = "kuku.remote.customGroups.v1";
const DEVICE_GROUP_MAP_KEY = "kuku.remote.deviceGroupMap.v1";
const DEVICE_ALIAS_MAP_KEY = "kuku.remote.deviceAliases.v1";
const HIDDEN_DEVICE_KEYS_STORAGE = "kuku.remote.hiddenDevices.v1";
const GROUPS_SYNC_EVENT = "kuku-device-groups-changed";

export function loadDeviceAliases(): Record<string, string> {
  if (typeof window === "undefined") return {};
  try {
    const raw = window.localStorage.getItem(DEVICE_ALIAS_MAP_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, string> = {};
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (typeof v === "string" && v.trim()) {
        out[k] = v.trim();
      }
    }
    return out;
  } catch {
    return {};
  }
}

export function saveDeviceAlias(deviceKey: string, rawAlias: string): Record<string, string> {
  const cur = loadDeviceAliases();
  const next = { ...cur };
  const clean = rawAlias.trim().slice(0, 40);
  if (clean) {
    next[deviceKey] = clean;
  } else {
    delete next[deviceKey];
  }
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(DEVICE_ALIAS_MAP_KEY, JSON.stringify(next));
    } catch {
      // ignore storage errors
    }
    window.dispatchEvent(new CustomEvent(GROUPS_SYNC_EVENT));
  }
  return next;
}

export function loadHiddenDeviceKeys(): string[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.localStorage.getItem(HIDDEN_DEVICE_KEYS_STORAGE);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((s): s is string => typeof s === "string" && s.length > 0);
  } catch {
    return [];
  }
}

export function saveHiddenDeviceKeys(keys: string[]) {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(HIDDEN_DEVICE_KEYS_STORAGE, JSON.stringify(Array.from(new Set(keys))));
  } catch {
    // ignore storage errors
  }
  window.dispatchEvent(new CustomEvent(GROUPS_SYNC_EVENT));
}

export function useDeviceLocalMeta() {
  const [aliases, setAliases] = useState<Record<string, string>>(() => loadDeviceAliases());
  const [hiddenKeys, setHiddenKeys] = useState<string[]>(() => loadHiddenDeviceKeys());

  useEffect(() => {
    const sync = () => {
      setAliases(loadDeviceAliases());
      setHiddenKeys(loadHiddenDeviceKeys());
    };
    window.addEventListener(GROUPS_SYNC_EVENT, sync);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener(GROUPS_SYNC_EVENT, sync);
      window.removeEventListener("storage", sync);
    };
  }, []);

  const setAlias = useCallback((deviceKey: string, alias: string) => {
    setAliases(saveDeviceAlias(deviceKey, alias));
  }, []);

  const hideDevice = useCallback((deviceKey: string) => {
    const cur = loadHiddenDeviceKeys();
    if (!cur.includes(deviceKey)) {
      const next = [...cur, deviceKey];
      saveHiddenDeviceKeys(next);
      setHiddenKeys(next);
    }
  }, []);

  const clearHiddenDevices = useCallback(() => {
    saveHiddenDeviceKeys([]);
    setHiddenKeys([]);
  }, []);

  return {
    aliases,
    hiddenKeys,
    setAlias,
    hideDevice,
    clearHiddenDevices,
  };
}

export function loadCustomDeviceGroups(): CustomDeviceGroup[] {
  if (typeof window === "undefined") return [];
  try {
    const raw = window.localStorage.getItem(GROUPS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is CustomDeviceGroup =>
        Boolean(item && typeof item.id === "string" && typeof item.name === "string" && item.name.trim())
    );
  } catch {
    return [];
  }
}

export function saveCustomDeviceGroups(groups: CustomDeviceGroup[]) {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(GROUPS_STORAGE_KEY, JSON.stringify(groups));
  } catch {
    // ignore storage errors
  }
  window.dispatchEvent(new CustomEvent(GROUPS_SYNC_EVENT));
}

export function loadDeviceGroupAssignments(): Record<string, string[]> {
  if (typeof window === "undefined") return {};
  try {
    const raw = window.localStorage.getItem(DEVICE_GROUP_MAP_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, string[]> = {};
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (Array.isArray(v)) {
        out[k] = v.filter((g): g is string => typeof g === "string");
      }
    }
    return out;
  } catch {
    return {};
  }
}

export function saveDeviceGroupAssignments(map: Record<string, string[]>) {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(DEVICE_GROUP_MAP_KEY, JSON.stringify(map));
  } catch {
    // ignore storage errors
  }
  window.dispatchEvent(new CustomEvent(GROUPS_SYNC_EVENT));
}

export function useCustomDeviceGroups() {
  const [groups, setGroups] = useState<CustomDeviceGroup[]>(() => loadCustomDeviceGroups());
  const [assignments, setAssignments] = useState<Record<string, string[]>>(() =>
    loadDeviceGroupAssignments()
  );

  useEffect(() => {
    const sync = () => {
      setGroups(loadCustomDeviceGroups());
      setAssignments(loadDeviceGroupAssignments());
    };
    window.addEventListener(GROUPS_SYNC_EVENT, sync);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener(GROUPS_SYNC_EVENT, sync);
      window.removeEventListener("storage", sync);
    };
  }, []);

  const createGroup = useCallback((rawName: string): CustomDeviceGroup | null => {
    const name = rawName.trim().slice(0, 32);
    if (!name) return null;
    const cur = loadCustomDeviceGroups();
    const id = `grp_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
    const created: CustomDeviceGroup = { id, name };
    saveCustomDeviceGroups([...cur, created]);
    return created;
  }, []);

  const renameGroup = useCallback((groupId: string, rawName: string) => {
    const name = rawName.trim().slice(0, 32);
    if (!name) return;
    const cur = loadCustomDeviceGroups();
    saveCustomDeviceGroups(cur.map((g) => (g.id === groupId ? { ...g, name } : g)));
  }, []);

  const deleteGroup = useCallback((groupId: string) => {
    const cur = loadCustomDeviceGroups().filter((g) => g.id !== groupId);
    saveCustomDeviceGroups(cur);
    const curMap = loadDeviceGroupAssignments();
    const nextMap: Record<string, string[]> = {};
    for (const [devId, gids] of Object.entries(curMap)) {
      const filtered = gids.filter((id) => id !== groupId);
      if (filtered.length > 0) nextMap[devId] = filtered;
    }
    saveDeviceGroupAssignments(nextMap);
  }, []);

  const toggleDeviceInGroup = useCallback((deviceId: string, groupId: string) => {
    if (!deviceId || !groupId) return;
    const curMap = loadDeviceGroupAssignments();
    const existing = curMap[deviceId] ?? [];
    const next = existing.includes(groupId)
      ? existing.filter((id) => id !== groupId)
      : [...existing, groupId];
    const updated = { ...curMap };
    if (next.length > 0) {
      updated[deviceId] = next;
    } else {
      delete updated[deviceId];
    }
    saveDeviceGroupAssignments(updated);
  }, []);

  const isDeviceInGroup = useCallback(
    (deviceId: string, groupId: string): boolean => {
      return Boolean(assignments[deviceId]?.includes(groupId));
    },
    [assignments]
  );

  return {
    groups,
    assignments,
    createGroup,
    renameGroup,
    deleteGroup,
    toggleDeviceInGroup,
    isDeviceInGroup,
  };
}

export function DeviceGroupManagerModal({
  open,
  onClose,
  t,
  groups,
  devices,
  isDeviceInGroup,
  onCreateGroup,
  onRenameGroup,
  onDeleteGroup,
  onToggleDeviceInGroup,
}: {
  open: boolean;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  groups: CustomDeviceGroup[];
  devices: AssignableDeviceSummary[];
  isDeviceInGroup: (deviceId: string, groupId: string) => boolean;
  onCreateGroup: (name: string) => CustomDeviceGroup | null;
  onRenameGroup: (groupId: string, name: string) => void;
  onDeleteGroup: (groupId: string) => void;
  onToggleDeviceInGroup: (deviceId: string, groupId: string) => void;
}) {
  const [newName, setNewName] = useState("");
  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(null);
  const [editingGroupId, setEditingGroupId] = useState<string | null>(null);
  const [editingName, setEditingName] = useState("");

  useEffect(() => {
    if (!open) return;
    if (groups.length > 0 && (!selectedGroupId || !groups.some((g) => g.id === selectedGroupId))) {
      setSelectedGroupId(groups[0].id);
    } else if (groups.length === 0) {
      setSelectedGroupId(null);
    }
  }, [open, groups, selectedGroupId]);

  if (!open) return null;

  const activeGroup = groups.find((g) => g.id === selectedGroupId) ?? groups[0] ?? null;

  const handleAdd = () => {
    const created = onCreateGroup(newName);
    if (created) {
      setNewName("");
      setSelectedGroupId(created.id);
    }
  };

  return (
    <div className="kr-modal-backdrop" onClick={onClose}>
      <div
        className="kr-card kr-modal"
        style={{
          width: "min(460px, 94vw)",
          maxHeight: "86vh",
          overflowY: "auto",
          display: "flex",
          flexDirection: "column",
          gap: 14,
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <strong style={{ fontSize: 16, color: "var(--text-strong)" }}>
            {t("mobile.groupModalTitle")}
          </strong>
          <button
            type="button"
            className="kr-modal-close-btn"
            aria-label="Close"
            onClick={onClose}
          >
            ✕
          </button>
        </div>

        <div style={{ display: "flex", gap: 8 }}>
          <input
            className="kr-input"
            style={{ flex: 1 }}
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder={t("mobile.groupNewPlaceholder")}
            onKeyDown={(e) => {
              if (e.key === "Enter" && newName.trim()) {
                e.preventDefault();
                handleAdd();
              }
            }}
          />
          <button
            type="button"
            className="kr-btn primary"
            disabled={!newName.trim()}
            onClick={handleAdd}
          >
            + {t("mobile.groupCreateBtn")}
          </button>
        </div>

        {groups.length === 0 ? (
          <div
            style={{
              padding: "14px 12px",
              borderRadius: 10,
              background: "var(--bg-elevated)",
              border: "1px solid var(--border-subtle)",
              fontSize: 12.5,
              color: "var(--text-secondary)",
              lineHeight: 1.55,
            }}
          >
            {t("mobile.groupEmptyHint")}
          </div>
        ) : (
          <>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {groups.map((grp) => {
                const isSelected = activeGroup?.id === grp.id;
                const isEditing = editingGroupId === grp.id;
                return (
                  <div
                    key={grp.id}
                    onClick={() => setSelectedGroupId(grp.id)}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      padding: "8px 10px",
                      borderRadius: 10,
                      cursor: "pointer",
                      background: isSelected ? "var(--accent-soft)" : "var(--bg-elevated)",
                      border: `1px solid ${isSelected ? "var(--accent-border)" : "var(--border-subtle)"}`,
                    }}
                  >
                    {isEditing ? (
                      <input
                        className="kr-input"
                        style={{ height: 30, flex: 1, fontSize: 13 }}
                        value={editingName}
                        autoFocus
                        onClick={(e) => e.stopPropagation()}
                        onChange={(e) => setEditingName(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && editingName.trim()) {
                            onRenameGroup(grp.id, editingName);
                            setEditingGroupId(null);
                          }
                        }}
                      />
                    ) : (
                      <span style={{ fontSize: 13.5, fontWeight: 600, color: "var(--text-strong)", flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {grp.name}
                      </span>
                    )}
                    <div style={{ display: "flex", gap: 6, flexShrink: 0 }} onClick={(e) => e.stopPropagation()}>
                      {isEditing ? (
                        <button
                          type="button"
                          className="kr-btn primary"
                          style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11.5 }}
                          onClick={() => {
                            if (editingName.trim()) onRenameGroup(grp.id, editingName);
                            setEditingGroupId(null);
                          }}
                        >
                          {t("mobile.groupSaveBtn")}
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="kr-btn"
                          style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11.5 }}
                          onClick={() => {
                            setEditingGroupId(grp.id);
                            setEditingName(grp.name);
                          }}
                        >
                          {t("mobile.groupRenameBtn")}
                        </button>
                      )}
                      <button
                        type="button"
                        className="kr-btn danger"
                        style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11.5 }}
                        onClick={() => onDeleteGroup(grp.id)}
                      >
                        {t("mobile.groupDeleteBtn")}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>

            {activeGroup && (
              <div
                style={{
                  borderTop: "1px solid var(--border-subtle)",
                  paddingTop: 12,
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <div style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-secondary)" }}>
                  {t("mobile.groupAssignDevicesTitle", { name: activeGroup.name })}
                </div>
                {devices.length === 0 ? (
                  <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
                    {t("mobile.groupNoDevicesHint")}
                  </div>
                ) : (
                  <div style={{ display: "flex", flexDirection: "column", gap: 6, maxHeight: 220, overflowY: "auto" }}>
                    {devices.map((dev) => {
                      const checked = isDeviceInGroup(dev.id, activeGroup.id);
                      return (
                        <label
                          key={dev.id}
                          style={{
                            display: "flex",
                            alignItems: "center",
                            gap: 10,
                            padding: "7px 10px",
                            borderRadius: 9,
                            background: "var(--bg-elevated)",
                            border: `1px solid ${checked ? "var(--accent-border)" : "var(--border-subtle)"}`,
                            cursor: "pointer",
                          }}
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={() => onToggleDeviceInGroup(dev.id, activeGroup.id)}
                          />
                          <div style={{ minWidth: 0, flex: 1 }}>
                            <div style={{ fontSize: 13, fontWeight: 600, color: "var(--text-strong)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                              {dev.name}
                            </div>
                            {dev.subtitle && (
                              <div style={{ fontSize: 11, color: "var(--text-muted)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                                {dev.subtitle}
                              </div>
                            )}
                          </div>
                        </label>
                      );
                    })}
                  </div>
                )}
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
