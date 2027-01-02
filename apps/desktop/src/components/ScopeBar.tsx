import React from "react";
import { Globe, Laptop, Monitor, RotateCcw } from "lucide-react";
import type { Locale } from "../i18n";
import type { DaemonStatusSnapshot, OsKind, PeerInputOverride } from "../types";

export interface ScopeDevice {
  host_id: string;
  host_name: string;
  os: OsKind;
  connected: boolean;
}

export function collectScopeDevices(snapshot: DaemonStatusSnapshot): ScopeDevice[] {
  const seen = new Set<string>();
  const list: ScopeDevice[] = [];
  for (const p of snapshot.peers ?? []) {
    if (p.awaiting_approval || seen.has(p.host_id)) continue;
    seen.add(p.host_id);
    list.push({ host_id: p.host_id, host_name: p.host_name, os: p.os, connected: true });
  }
  for (const k of snapshot.known_peers ?? []) {
    if (!k.trusted || seen.has(k.host_id)) continue;
    seen.add(k.host_id);
    list.push({ host_id: k.host_id, host_name: k.host_name, os: k.os, connected: false });
  }
  return list;
}

export function hasKeyboardOverride(ov?: PeerInputOverride | null): boolean {
  return Boolean(ov?.key_rules);
}

export function hasPointerOverride(ov?: PeerInputOverride | null): boolean {
  return Boolean(
    ov?.pointer_speed != null ||
      ov?.mouse_wheel_scroll ||
      ov?.trackpad_scroll ||
      ov?.gesture_mode != null ||
      ov?.gesture_rules
  );
}

export function pruneEmptyOverride(ov: PeerInputOverride): PeerInputOverride | null {
  if (
    !ov.key_rules &&
    ov.pointer_speed == null &&
    !ov.mouse_wheel_scroll &&
    !ov.trackpad_scroll &&
    ov.gesture_mode == null &&
    !ov.gesture_rules
  ) {
    return null;
  }
  return ov;
}

interface ScopeBarProps {
  locale: Locale;
  devices: ScopeDevice[];
  scope: string; // "global" or host_id
  onScopeChange: (next: string) => void;
  hasOverrideFor: (hostId: string) => boolean;
  isCustomized: boolean;
  onEnableCustom: () => void;
  onResetToGlobal: () => void;
}

export const ScopeBar: React.FC<ScopeBarProps> = ({
  locale,
  devices,
  scope,
  onScopeChange,
  hasOverrideFor,
  isCustomized,
  onEnableCustom,
  onResetToGlobal,
}) => {
  const zh = locale === "zh";
  const selectedDevice = devices.find((d) => d.host_id === scope) ?? null;

  if (devices.length === 0) {
    return null;
  }

  return (
    <div className="space-y-2.5">
      <div className="flex flex-wrap items-center gap-1.5 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-1.5">
        <button
          type="button"
          onClick={() => onScopeChange("global")}
          className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-[12px] font-medium transition cursor-pointer ${
            scope === "global"
              ? "bg-[var(--accent)] text-white shadow-xs"
              : "text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-input)]"
          }`}
        >
          <Globe className="w-3.5 h-3.5" />
          {zh ? "全局默认" : "Global Default"}
        </button>

        {devices.map((dev) => {
          const active = scope === dev.host_id;
          const customized = hasOverrideFor(dev.host_id);
          return (
            <button
              key={dev.host_id}
              type="button"
              onClick={() => onScopeChange(dev.host_id)}
              className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-[12px] font-medium transition cursor-pointer ${
                active
                  ? "bg-[var(--accent)] text-white shadow-xs"
                  : "text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-input)]"
              }`}
            >
              {dev.os === "MacOS" ? (
                <Laptop className="w-3.5 h-3.5" />
              ) : (
                <Monitor className="w-3.5 h-3.5" />
              )}
              <span className="truncate max-w-[140px]">{dev.host_name}</span>
              {customized && (
                <span
                  title={zh ? "已单独配置" : "Customized"}
                  className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                    active ? "bg-white" : "bg-[var(--accent)]"
                  }`}
                />
              )}
            </button>
          );
        })}
      </div>

      {selectedDevice && (
        <div
          className={`rounded-xl border px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2 ${
            isCustomized
              ? "border-[var(--accent)]/35 bg-[var(--accent-soft)]"
              : "border-[var(--border-hairline)] bg-[var(--bg-card)]"
          }`}
        >
          <div className="text-[12px] text-[var(--text-primary)]">
            {isCustomized ? (
              <span>
                {zh
                  ? `已为「${selectedDevice.host_name}」启用独立配置，仅控制该设备时生效`
                  : `Custom override active when controlling ${selectedDevice.host_name}`}
              </span>
            ) : (
              <span className="text-[var(--text-secondary)]">
                {zh
                  ? `「${selectedDevice.host_name}」当前继承全局默认`
                  : `${selectedDevice.host_name} currently inherits Global Default`}
              </span>
            )}
          </div>
          {isCustomized ? (
            <button
              type="button"
              onClick={onResetToGlobal}
              className="inline-flex items-center gap-1 rounded-md border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] font-medium text-[var(--text-primary)] px-2.5 py-1 cursor-pointer"
            >
              <RotateCcw className="w-3 h-3" />
              {zh ? "恢复继承全局" : "Inherit Global"}
            </button>
          ) : (
            <button
              type="button"
              onClick={onEnableCustom}
              className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-2.5 py-1 cursor-pointer"
            >
              {zh ? "为此设备独立配置" : "Customize Device"}
            </button>
          )}
        </div>
      )}
    </div>
  );
};
