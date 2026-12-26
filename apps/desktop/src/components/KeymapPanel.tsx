import React, { useEffect, useState } from "react";
import {
  Keyboard,
  Languages,
  Plus,
  Radio,
  RotateCcw,
  Trash2,
} from "lucide-react";
import type { Locale } from "../i18n";
import type { ChordRule, DirectionScope, KeyRuleConfig, ModMask } from "../types";
import { DEFAULT_KEY_RULES } from "../api";
import { AppleSwitch } from "./AppleControls";

interface KeymapPanelProps {
  locale: Locale;
  keyRules: KeyRuleConfig;
  onUpdate: (next: KeyRuleConfig, toastMsg?: string) => void;
}

const MODIFIER_SLOTS: Array<{ code: string; macLabel: string; winLabel: string }> = [
  { code: "SuperLeft", macLabel: "左 Cmd (⌘)", winLabel: "左 Win (⊞)" },
  { code: "SuperRight", macLabel: "右 Cmd (⌘)", winLabel: "右 Win (⊞)" },
  { code: "AltLeft", macLabel: "左 Option (⌥)", winLabel: "左 Alt" },
  { code: "AltRight", macLabel: "右 Option (⌥)", winLabel: "右 Alt" },
  { code: "ControlLeft", macLabel: "左 Control (⌃)", winLabel: "左 Ctrl" },
  { code: "ControlRight", macLabel: "右 Control (⌃)", winLabel: "右 Ctrl" },
  { code: "CapsLock", macLabel: "Caps Lock (⇪)", winLabel: "Caps Lock" },
];

const MODIFIER_SLOTS_EN: Array<{ code: string; macLabel: string; winLabel: string }> = [
  { code: "SuperLeft", macLabel: "Left Cmd (⌘)", winLabel: "Left Win (⊞)" },
  { code: "SuperRight", macLabel: "Right Cmd (⌘)", winLabel: "Right Win (⊞)" },
  { code: "AltLeft", macLabel: "Left Option (⌥)", winLabel: "Left Alt" },
  { code: "AltRight", macLabel: "Right Option (⌥)", winLabel: "Right Alt" },
  { code: "ControlLeft", macLabel: "Left Control (⌃)", winLabel: "Left Ctrl" },
  { code: "ControlRight", macLabel: "Right Control (⌃)", winLabel: "Right Ctrl" },
  { code: "CapsLock", macLabel: "Caps Lock (⇪)", winLabel: "Caps Lock" },
];

const CHORD_KEY_OPTIONS: Array<{ code: string; label: string }> = [
  { code: "Space", label: "Space" },
  { code: "CapsLock", label: "CapsLock" },
  { code: "ShiftLeft", label: "ShiftLeft" },
  { code: "ShiftRight", label: "ShiftRight" },
  { code: "ControlLeft", label: "ControlLeft" },
  { code: "SuperLeft", label: "SuperLeft" },
  { code: "Tab", label: "Tab" },
  { code: "Backquote", label: "` (Backquote)" },
  { code: "KeyQ", label: "Q" },
  { code: "KeyW", label: "W" },
  { code: "KeyC", label: "C" },
  { code: "KeyV", label: "V" },
  { code: "KeyL", label: "L" },
  { code: "F4", label: "F4" },
  { code: "Escape", label: "Escape" },
  { code: "Enter", label: "Enter" },
];

function browserCodeToKeyCode(code: string): string {
  if (code === "MetaLeft") return "SuperLeft";
  if (code === "MetaRight") return "SuperRight";
  return code;
}

function formatChord(spec: { mods: ModMask; key: string }): string {
  const parts: string[] = [];
  if (spec.mods.ctrl) parts.push("Ctrl");
  if (spec.mods.alt) parts.push("Alt/Opt");
  if (spec.mods.shift) parts.push("Shift");
  if (spec.mods.super_key) parts.push("Cmd/Win");
  parts.push(spec.key);
  return parts.join(" + ");
}

const EMPTY_MODS: ModMask = { ctrl: false, alt: false, shift: false, super_key: false };

export const KeymapPanel: React.FC<KeymapPanelProps> = ({ locale, keyRules, onUpdate }) => {
  const zh = locale === "zh";
  const [dirTab, setDirTab] = useState<"mac_to_windows_remaps" | "windows_to_mac_remaps">(
    "mac_to_windows_remaps"
  );
  const [newRuleName, setNewRuleName] = useState("");
  const [newRuleDir, setNewRuleDir] = useState<DirectionScope>("mac-to-windows");
  const [trigMods, setTrigMods] = useState<ModMask>({ ...EMPTY_MODS, ctrl: true });
  const [trigKey, setTrigKey] = useState("Space");
  const [targMods, setTargMods] = useState<ModMask>({ ...EMPTY_MODS, super_key: true });
  const [targKey, setTargKey] = useState("Space");
  const [appFilterText, setAppFilterText] = useState("");
  const [recordingFor, setRecordingFor] = useState<"trigger" | "target" | null>(null);
  const [newPreserveApp, setNewPreserveApp] = useState("");

  const directionLabels: Record<DirectionScope, string> = zh
    ? {
        "mac-to-windows": "Mac → Win",
        "windows-to-mac": "Win → Mac",
        "cross-os": "跨系统通用",
        any: "所有设备",
        "same-os": "同系统设备",
      }
    : {
        "mac-to-windows": "Mac → Win",
        "windows-to-mac": "Win → Mac",
        "cross-os": "Cross-OS",
        any: "Any Host",
        "same-os": "Same-OS",
      };

  const targetKeyOptions: Array<{ code: string; label: string }> = [
    { code: "", label: zh ? "默认不改" : "Default / Auto" },
    { code: "SuperLeft", label: zh ? "左 Cmd / Win" : "Left Super (Cmd / Win)" },
    { code: "SuperRight", label: zh ? "右 Cmd / Win" : "Right Super (Cmd / Win)" },
    { code: "AltLeft", label: zh ? "左 Alt / Option" : "Left Alt / Option" },
    { code: "AltRight", label: zh ? "右 Alt / Option" : "Right Alt / Option" },
    { code: "ControlLeft", label: zh ? "左 Ctrl" : "Left Ctrl" },
    { code: "ControlRight", label: zh ? "右 Ctrl" : "Right Ctrl" },
    { code: "ShiftLeft", label: zh ? "左 Shift" : "Left Shift" },
    { code: "ShiftRight", label: zh ? "右 Shift" : "Right Shift" },
    { code: "CapsLock", label: "Caps Lock" },
    { code: "Escape", label: "Esc" },
  ];

  useEffect(() => {
    if (!recordingFor) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const mapped = browserCodeToKeyCode(e.code);
      if (recordingFor === "trigger") {
        setTrigKey(mapped);
      } else {
        setTargKey(mapped);
      }
      setRecordingFor(null);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [recordingFor]);

  const setDirectionalKey = (
    bucket: "mac_to_windows_remaps" | "windows_to_mac_remaps",
    sourceCode: string,
    targetCode: string
  ) => {
    const nextMap = { ...keyRules[bucket] };
    if (!targetCode) {
      delete nextMap[sourceCode];
    } else {
      nextMap[sourceCode] = targetCode;
    }
    onUpdate(
      { ...keyRules, [bucket]: nextMap },
      zh ? "已更新逐键映射" : targetCode ? `Mapped ${sourceCode} → ${targetCode}` : `Reset ${sourceCode}`
    );
  };

  const addCustomRule = () => {
    const id = `custom-${Date.now()}`;
    const trigger = { mods: trigMods, key: trigKey };
    const target = { mods: targMods, key: targKey };
    const name =
      newRuleName.trim() ||
      `${directionLabels[newRuleDir]}: ${formatChord(trigger)} → ${formatChord(target)}`;
    const app_filter = appFilterText
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const rule: ChordRule = {
      id,
      name,
      enabled: true,
      direction: newRuleDir,
      trigger,
      target,
      app_filter,
    };
    onUpdate(
      { ...keyRules, chord_rules: [...keyRules.chord_rules, rule] },
      zh ? `已添加组合键规则：${name}` : `Added rule: ${name}`
    );
    setNewRuleName("");
    setAppFilterText("");
  };

  const toggleRule = (id: string) => {
    onUpdate({
      ...keyRules,
      chord_rules: keyRules.chord_rules.map((r) =>
        r.id === id ? { ...r, enabled: !r.enabled } : r
      ),
    });
  };

  const removeRule = (id: string) => {
    onUpdate(
      {
        ...keyRules,
        chord_rules: keyRules.chord_rules.filter((r) => r.id !== id),
      },
      zh ? "已删除快捷键规则" : "Removed shortcut rule"
    );
  };

  const renderModToggles = (mods: ModMask, setMods: (m: ModMask) => void) => (
    <div className="flex flex-wrap gap-1.5">
      {(
        [
          ["ctrl", "Ctrl"],
          ["alt", "Alt/Opt"],
          ["shift", "Shift"],
          ["super_key", "Cmd/Win"],
        ] as Array<[keyof ModMask, string]>
      ).map(([k, label]) => (
        <button
          key={k}
          type="button"
          onClick={() => setMods({ ...mods, [k]: !mods[k] })}
          className={`px-2 py-1 rounded-md text-[11px] font-medium border transition cursor-pointer ${
            mods[k]
              ? "bg-[var(--accent)] border-[var(--accent)] text-white"
              : "bg-[var(--bg-card)] border-[var(--border-hairline)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
          }`}
        >
          {label}
        </button>
      ))}
    </div>
  );

  const slots = zh ? MODIFIER_SLOTS : MODIFIER_SLOTS_EN;

  return (
    <div className="space-y-5">
      {/* Per-Modifier Remap Matrix */}
      <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-4 space-y-3">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Keyboard className="w-4 h-4 text-[var(--accent)]" />
            <span className="text-[13px] font-semibold text-[var(--text-primary)]">
              {zh ? "左右独立逐键映射" : "Independent Left / Right Key Matrix"}
            </span>
          </div>
          <div className="flex items-center gap-2">
            <div className="inline-flex rounded-lg bg-[var(--bg-input)] p-0.5">
              <button
                type="button"
                onClick={() => setDirTab("mac_to_windows_remaps")}
                className={`px-2.5 py-1 rounded-md text-[11px] font-medium transition cursor-pointer ${
                  dirTab === "mac_to_windows_remaps"
                    ? "bg-[var(--bg-card)] text-[var(--text-primary)] shadow-sm"
                    : "text-[var(--text-secondary)]"
                }`}
              >
                Mac → Win
              </button>
              <button
                type="button"
                onClick={() => setDirTab("windows_to_mac_remaps")}
                className={`px-2.5 py-1 rounded-md text-[11px] font-medium transition cursor-pointer ${
                  dirTab === "windows_to_mac_remaps"
                    ? "bg-[var(--bg-card)] text-[var(--text-primary)] shadow-sm"
                    : "text-[var(--text-secondary)]"
                }`}
              >
                Win → Mac
              </button>
            </div>
            <button
              type="button"
              onClick={() =>
                onUpdate(DEFAULT_KEY_RULES, zh ? "已恢复全部按键默认规则" : "Reset keymap to defaults")
              }
              className="inline-flex items-center gap-1 text-[11px] px-2 py-1 rounded-lg bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
            >
              <RotateCcw className="w-3 h-3" />
              {zh ? "重置" : "Reset"}
            </button>
          </div>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
          {slots.map((slot) => {
            const currentVal = keyRules[dirTab][slot.code] ?? "";
            const sourceLabel =
              dirTab === "mac_to_windows_remaps" ? slot.macLabel : slot.winLabel;
            return (
              <div
                key={slot.code}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] px-3 py-1.5"
              >
                <span className="text-[12px] font-medium text-[var(--text-primary)]">
                  {sourceLabel}
                </span>
                <select
                  value={currentVal}
                  onChange={(e) => setDirectionalKey(dirTab, slot.code, e.target.value)}
                  className="rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2 py-1 text-[11px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)]"
                >
                  {targetKeyOptions.map((opt) => (
                    <option key={opt.code || "auto"} value={opt.code}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>
            );
          })}
        </div>

        {/* Terminal / IDE Native Ctrl Allowlist */}
        <div className="pt-2 border-t border-[var(--border-hairline)] space-y-2">
          <div className="text-[11.5px] font-medium text-[var(--text-secondary)]">
            {zh
              ? "以下终端 / 编辑器始终保留原生 Ctrl（防止 Ctrl+C 中断失效）："
              : "Always preserve native Ctrl in these terminals & IDEs:"}
          </div>
          <div className="flex flex-wrap gap-1.5">
            {keyRules.preserve_native_ctrl_apps.map((app) => (
              <span
                key={app}
                className="inline-flex items-center gap-1 text-[11px] font-mono px-2 py-0.5 rounded-md bg-[var(--bg-input)] text-[var(--text-primary)]"
              >
                {app}
                <button
                  type="button"
                  onClick={() =>
                    onUpdate({
                      ...keyRules,
                      preserve_native_ctrl_apps: keyRules.preserve_native_ctrl_apps.filter(
                        (a) => a !== app
                      ),
                    })
                  }
                  className="text-[var(--text-tertiary)] hover:text-[var(--red)] cursor-pointer"
                >
                  ×
                </button>
              </span>
            ))}
          </div>
          <div className="flex gap-2">
            <input
              type="text"
              value={newPreserveApp}
              onChange={(e) => setNewPreserveApp(e.target.value)}
              placeholder={
                zh ? "输入进程或应用名片段（如 tabby、idea64）" : "Add app name (e.g. tabby, idea64)"
              }
              className="flex-1 rounded-lg bg-[var(--bg-input)] border border-[var(--border-hairline)] px-2.5 py-1.5 text-[12px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)]"
            />
            <button
              type="button"
              onClick={() => {
                const v = newPreserveApp.trim().toLowerCase();
                if (!v || keyRules.preserve_native_ctrl_apps.includes(v)) return;
                onUpdate({
                  ...keyRules,
                  preserve_native_ctrl_apps: [...keyRules.preserve_native_ctrl_apps, v],
                });
                setNewPreserveApp("");
              }}
              className="px-3 py-1.5 rounded-lg bg-[var(--bg-input)] hover:opacity-80 text-[12px] font-medium text-[var(--text-primary)] cursor-pointer"
            >
              {zh ? "添加" : "Add"}
            </button>
          </div>
        </div>
      </div>

      {/* Custom Chord Rules */}
      <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-4 space-y-3">
        <div className="flex items-center gap-2">
          <Languages className="w-4 h-4 text-[var(--accent)]" />
          <span className="text-[13px] font-semibold text-[var(--text-primary)]">
            {zh
              ? `自定义组合键规则 (${keyRules.chord_rules.length})`
              : `Custom Shortcut Chords (${keyRules.chord_rules.length})`}
          </span>
        </div>

        {keyRules.chord_rules.length > 0 && (
          <div className="space-y-1.5 max-h-[180px] overflow-y-auto">
            {keyRules.chord_rules.map((rule) => (
              <div
                key={rule.id}
                className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] px-3 py-2 flex items-center justify-between gap-2"
              >
                <div className="min-w-0">
                  <div className="text-[12px] font-medium text-[var(--text-primary)] truncate">
                    {rule.name}
                  </div>
                  <div className="text-[11px] font-mono text-[var(--text-secondary)] mt-0.5">
                    {directionLabels[rule.direction]} · {formatChord(rule.trigger)} →{" "}
                    {formatChord(rule.target)}
                  </div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <AppleSwitch checked={rule.enabled} onChange={() => toggleRule(rule.id)} />
                  <button
                    type="button"
                    onClick={() => removeRule(rule.id)}
                    className="p-1 rounded-md text-[var(--text-tertiary)] hover:text-[var(--red)] cursor-pointer"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        {/* Builder */}
        <div className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] p-3 space-y-2.5">
          <div className="grid grid-cols-2 gap-2">
            <input
              type="text"
              value={newRuleName}
              onChange={(e) => setNewRuleName(e.target.value)}
              placeholder={zh ? "规则名称（可选）" : "Rule name (optional)"}
              className="rounded-lg bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2.5 py-1.5 text-[12px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)]"
            />
            <select
              value={newRuleDir}
              onChange={(e) => setNewRuleDir(e.target.value as DirectionScope)}
              className="rounded-lg bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2.5 py-1.5 text-[12px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)]"
            >
              {(Object.keys(directionLabels) as DirectionScope[]).map((d) => (
                <option key={d} value={d}>
                  {directionLabels[d]}
                </option>
              ))}
            </select>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[11px] text-[var(--text-secondary)] w-12">
              {zh ? "按下：" : "Press:"}
            </span>
            {renderModToggles(trigMods, setTrigMods)}
            <select
              value={trigKey}
              onChange={(e) => setTrigKey(e.target.value)}
              className="rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2 py-1 text-[11px] font-mono text-[var(--text-primary)]"
            >
              {!CHORD_KEY_OPTIONS.some((o) => o.code === trigKey) && (
                <option value={trigKey}>{trigKey}</option>
              )}
              {CHORD_KEY_OPTIONS.map((o) => (
                <option key={o.code} value={o.code}>
                  {o.label}
                </option>
              ))}
            </select>
            <button
              type="button"
              onClick={() => setRecordingFor(recordingFor === "trigger" ? null : "trigger")}
              className={`inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] border cursor-pointer ${
                recordingFor === "trigger"
                  ? "bg-[var(--red-soft)] border-[var(--red)] text-[var(--red)]"
                  : "bg-[var(--bg-card)] border-[var(--border-hairline)] text-[var(--text-secondary)]"
              }`}
            >
              <Radio className="w-3 h-3" />
              {recordingFor === "trigger"
                ? zh
                  ? "请按键…"
                  : "Press key…"
                : zh
                ? "录制"
                : "Record"}
            </button>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[11px] text-[var(--text-secondary)] w-12">
              {zh ? "发送：" : "Send:"}
            </span>
            {renderModToggles(targMods, setTargMods)}
            <select
              value={targKey}
              onChange={(e) => setTargKey(e.target.value)}
              className="rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2 py-1 text-[11px] font-mono text-[var(--text-primary)]"
            >
              {!CHORD_KEY_OPTIONS.some((o) => o.code === targKey) && (
                <option value={targKey}>{targKey}</option>
              )}
              {CHORD_KEY_OPTIONS.map((o) => (
                <option key={o.code} value={o.code}>
                  {o.label}
                </option>
              ))}
            </select>
            <button
              type="button"
              onClick={() => setRecordingFor(recordingFor === "target" ? null : "target")}
              className={`inline-flex items-center gap-1 px-2 py-1 rounded-md text-[11px] border cursor-pointer ${
                recordingFor === "target"
                  ? "bg-[var(--red-soft)] border-[var(--red)] text-[var(--red)]"
                  : "bg-[var(--bg-card)] border-[var(--border-hairline)] text-[var(--text-secondary)]"
              }`}
            >
              <Radio className="w-3 h-3" />
              {recordingFor === "target"
                ? zh
                  ? "请按键…"
                  : "Press key…"
                : zh
                ? "录制"
                : "Record"}
            </button>
          </div>

          <div className="flex items-center gap-2 pt-1">
            <input
              type="text"
              value={appFilterText}
              onChange={(e) => setAppFilterText(e.target.value)}
              placeholder={
                zh
                  ? "仅限特定应用生效（可选，逗号分隔如 code, chrome）"
                  : "Optional app filter (comma-separated, e.g. code, chrome)"
              }
              className="flex-1 rounded-lg bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2.5 py-1.5 text-[12px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)]"
            />
            <button
              type="button"
              onClick={addCustomRule}
              className="inline-flex items-center gap-1 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white font-medium text-[12px] px-3 py-1.5 transition cursor-pointer"
            >
              <Plus className="w-3.5 h-3.5" />
              {zh ? "添加规则" : "Add Rule"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
