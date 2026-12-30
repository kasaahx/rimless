import React, { useCallback, useState } from "react";
import { Check, Keyboard, Languages, Plus, Radio, RotateCcw, Trash2 } from "lucide-react";
import type { Locale } from "../i18n";
import type {
  ChordRule,
  DirectionScope,
  KeyRuleConfig,
  KeymapPresetMode,
  ModMask,
  OsKind,
} from "../types";
import {
  formatChord,
  type KeyComboCapture,
  QUICK_RULE_IDS,
  useKeyComboRecorder,
} from "../utils/keys";
import { AppleSwitch, Kbd } from "./AppleControls";

interface KeymapPanelProps {
  locale: Locale;
  localOs?: OsKind;
  keyRules: KeyRuleConfig;
  showPresetSelector?: boolean;
  readOnly?: boolean;
  sections?: "modifiers" | "chords" | "both";
  onUpdate: (next: KeyRuleConfig, toastMsg?: string) => void;
}

const MODIFIER_SLOTS: Array<{
  code: string;
  zhMac: string;
  enMac: string;
  zhWin: string;
  enWin: string;
}> = [
  { code: "SuperLeft", zhMac: "左 Cmd (⌘)", enMac: "Left Cmd (⌘)", zhWin: "左 Win (⊞)", enWin: "Left Win (⊞)" },
  { code: "SuperRight", zhMac: "右 Cmd (⌘)", enMac: "Right Cmd (⌘)", zhWin: "右 Win (⊞)", enWin: "Right Win (⊞)" },
  { code: "AltLeft", zhMac: "左 Option (⌥)", enMac: "Left Option (⌥)", zhWin: "左 Alt", enWin: "Left Alt" },
  { code: "AltRight", zhMac: "右 Option (⌥)", enMac: "Right Option (⌥)", zhWin: "右 Alt", enWin: "Right Alt" },
  { code: "ControlLeft", zhMac: "左 Control (⌃)", enMac: "Left Control (⌃)", zhWin: "左 Ctrl", enWin: "Left Ctrl" },
  { code: "ControlRight", zhMac: "右 Control (⌃)", enMac: "Right Control (⌃)", zhWin: "右 Ctrl", enWin: "Right Ctrl" },
  { code: "CapsLock", zhMac: "Caps Lock (⇪)", enMac: "Caps Lock (⇪)", zhWin: "Caps Lock", enWin: "Caps Lock" },
];

const POSITION_M2W: Record<string, string> = {
  SuperLeft: "AltLeft",
  SuperRight: "AltRight",
  AltLeft: "SuperLeft",
  AltRight: "SuperRight",
};

const POSITION_W2M: Record<string, string> = {
  AltLeft: "SuperLeft",
  AltRight: "SuperRight",
  SuperLeft: "AltLeft",
  SuperRight: "AltRight",
};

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

const EMPTY_MODS: ModMask = { ctrl: false, alt: false, shift: false, super_key: false };

export const KeymapPanel: React.FC<KeymapPanelProps> = ({
  locale,
  localOs = "MacOS",
  keyRules,
  showPresetSelector = false,
  readOnly = false,
  sections = "both",
  onUpdate,
}) => {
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

  const activePreset = keyRules.preset_mode ?? "by-name";
  const customM2W = keyRules.mac_to_windows_remaps;
  const customW2M = keyRules.windows_to_mac_remaps;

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

  const targetKeyOptions: Array<{ code: string; label: string }> =
    dirTab === "mac_to_windows_remaps"
      ? [
          { code: "SuperLeft", label: zh ? "左 Win (⊞)" : "Left Win (⊞)" },
          { code: "SuperRight", label: zh ? "右 Win (⊞)" : "Right Win (⊞)" },
          { code: "AltLeft", label: zh ? "左 Alt" : "Left Alt" },
          { code: "AltRight", label: zh ? "右 Alt" : "Right Alt" },
          { code: "ControlLeft", label: zh ? "左 Ctrl" : "Left Ctrl" },
          { code: "ControlRight", label: zh ? "右 Ctrl" : "Right Ctrl" },
          { code: "ShiftLeft", label: zh ? "左 Shift" : "Left Shift" },
          { code: "ShiftRight", label: zh ? "右 Shift" : "Right Shift" },
          { code: "CapsLock", label: "Caps Lock" },
          { code: "Escape", label: "Esc" },
        ]
      : [
          { code: "SuperLeft", label: zh ? "左 Cmd (⌘)" : "Left Cmd (⌘)" },
          { code: "SuperRight", label: zh ? "右 Cmd (⌘)" : "Right Cmd (⌘)" },
          { code: "AltLeft", label: zh ? "左 Option (⌥)" : "Left Option (⌥)" },
          { code: "AltRight", label: zh ? "右 Option (⌥)" : "Right Option (⌥)" },
          { code: "ControlLeft", label: zh ? "左 Control (⌃)" : "Left Control (⌃)" },
          { code: "ControlRight", label: zh ? "右 Control (⌃)" : "Right Control (⌃)" },
          { code: "ShiftLeft", label: zh ? "左 Shift (⇧)" : "Left Shift (⇧)" },
          { code: "ShiftRight", label: zh ? "右 Shift (⇧)" : "Right Shift (⇧)" },
          { code: "CapsLock", label: "Caps Lock (⇪)" },
          { code: "Escape", label: "Esc" },
        ];

  const handleComboCapture = useCallback(
    ({ mods, key }: KeyComboCapture) => {
      if (recordingFor === "trigger") {
        setTrigMods(mods);
        setTrigKey(key);
      } else if (recordingFor === "target") {
        setTargMods(mods);
        setTargKey(key);
      }
      setRecordingFor(null);
    },
    [recordingFor]
  );

  const handleComboCancel = useCallback(() => setRecordingFor(null), []);

  useKeyComboRecorder({
    active: recordingFor !== null && !readOnly,
    onCapture: handleComboCapture,
    onCancel: handleComboCancel,
  });

  const selectPreset = (mode: KeymapPresetMode) => {
    if (readOnly) return;
    onUpdate({ ...keyRules, preset_mode: mode });
  };

  // Editing any individual left/right modifier forks from the currently displayed preset matrix
  // and activates Custom mode so the other dropdowns never jump unexpectedly.
  const setDirectionalKey = (
    bucket: "mac_to_windows_remaps" | "windows_to_mac_remaps",
    sourceCode: string,
    targetCode: string
  ) => {
    if (readOnly) return;
    const baseM2W: Record<string, string> =
      activePreset === "by-position"
        ? { ...POSITION_M2W }
        : activePreset === "by-name"
        ? {}
        : { ...customM2W };
    const baseW2M: Record<string, string> =
      activePreset === "by-position"
        ? { ...POSITION_W2M }
        : activePreset === "by-name"
        ? {}
        : { ...customW2M };
    const targetMap = bucket === "mac_to_windows_remaps" ? baseM2W : baseW2M;
    if (!targetCode || targetCode === sourceCode) delete targetMap[sourceCode];
    else targetMap[sourceCode] = targetCode;

    onUpdate(
      {
        ...keyRules,
        preset_mode: "custom",
        mac_to_windows_remaps: baseM2W,
        windows_to_mac_remaps: baseW2M,
      },
      zh ? "已更新自定义逐键映射" : "Updated custom key mapping"
    );
  };

  const directionOsPair = (dir: DirectionScope): [OsKind, OsKind] => {
    if (dir === "mac-to-windows") return ["MacOS", "Windows"];
    if (dir === "windows-to-mac") return ["Windows", "MacOS"];
    return [localOs, localOs];
  };

  const addCustomRule = () => {
    if (readOnly) return;
    const id = `custom-${Date.now()}`;
    const trigger = { mods: trigMods, key: trigKey };
    const target = { mods: targMods, key: targKey };
    const [srcOs, dstOs] = directionOsPair(newRuleDir);
    const name =
      newRuleName.trim() ||
      `${directionLabels[newRuleDir]}: ${formatChord(trigger, srcOs)} → ${formatChord(target, dstOs)}`;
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
    if (readOnly) return;
    onUpdate({
      ...keyRules,
      chord_rules: keyRules.chord_rules.map((r) =>
        r.id === id ? { ...r, enabled: !r.enabled } : r
      ),
    });
  };

  const removeRule = (id: string) => {
    if (readOnly) return;
    onUpdate(
      {
        ...keyRules,
        chord_rules: keyRules.chord_rules.filter((r) => r.id !== id),
      },
      zh ? "已删除快捷键规则" : "Removed shortcut rule"
    );
  };

  const renderModToggles = (mods: ModMask, setMods: (m: ModMask) => void) => (
    <div className="flex flex-wrap gap-1">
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
          className={`px-2 py-0.5 rounded-md text-[11px] font-medium border transition cursor-pointer ${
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

  const showModifiers = sections === "modifiers" || sections === "both";
  const showChords = sections === "chords" || sections === "both";
  const visibleChordRules = showPresetSelector
    ? keyRules.chord_rules
    : keyRules.chord_rules.filter((r) => !QUICK_RULE_IDS.has(r.id));

  const activeBucketMap =
    activePreset === "custom"
      ? dirTab === "mac_to_windows_remaps"
        ? customM2W
        : customW2M
      : activePreset === "by-position"
      ? dirTab === "mac_to_windows_remaps"
        ? POSITION_M2W
        : POSITION_W2M
      : {};

  return (
    <div className="space-y-4">
      {showModifiers && showPresetSelector && (
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
          {(
            [
              {
                id: "by-name" as const,
                title: zh ? "按键类型" : "Key Type",
                desc: zh ? "Option↔Alt，Cmd↔Win" : "Option↔Alt, Cmd↔Win",
              },
              {
                id: "by-position" as const,
                title: zh ? "按键位置" : "Key Position",
                desc: zh ? "Cmd↔Alt，Option↔Win" : "Cmd↔Alt, Option↔Win",
              },
              {
                id: "custom" as const,
                title: zh ? "自定义" : "Custom",
                desc: zh ? "使用下方逐键映射" : "Use custom matrix below",
              },
            ] as const
          ).map((card) => {
            const active = activePreset === card.id;
            return (
              <button
                key={card.id}
                type="button"
                disabled={readOnly}
                onClick={() => selectPreset(card.id)}
                className={`text-left rounded-xl border px-3 py-2.5 transition cursor-pointer disabled:opacity-60 disabled:cursor-not-allowed bg-[var(--bg-card)] ${
                  active
                    ? "border-[var(--accent)] ring-1 ring-[var(--accent)]/30"
                    : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-[12.5px] font-semibold text-[var(--text-primary)]">
                    {card.title}
                  </span>
                  {active && <Check className="w-3.5 h-3.5 text-[var(--accent)]" />}
                </div>
                <div className="text-[11px] text-[var(--text-secondary)] mt-0.5">{card.desc}</div>
              </button>
            );
          })}
        </div>
      )}

      {/* Per-Modifier Remap Matrix */}
      {showModifiers && (
      <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Keyboard className="w-4 h-4 text-[var(--accent)]" />
            <span className="text-[13px] font-semibold text-[var(--text-primary)]">
              {zh ? "左右独立逐键映射" : "Independent Left / Right Key Matrix"}
            </span>
            {activePreset !== "custom" && (
              <span className="text-[10.5px] text-[var(--text-tertiary)]">
                {zh ? "（修改任意键将自动切到自定义模式）" : "(editing switches to Custom)"}
              </span>
            )}
          </div>
          <div className="flex items-center gap-2">
            <div className="inline-flex rounded-lg bg-[var(--bg-input)] p-0.5">
              <button
                type="button"
                onClick={() => setDirTab("mac_to_windows_remaps")}
                className={`px-2.5 py-1 rounded-md text-[11px] font-medium transition cursor-pointer ${
                  dirTab === "mac_to_windows_remaps"
                    ? "bg-[var(--bg-card)] text-[var(--text-primary)] shadow-xs"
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
                    ? "bg-[var(--bg-card)] text-[var(--text-primary)] shadow-xs"
                    : "text-[var(--text-secondary)]"
                }`}
              >
                Win → Mac
              </button>
            </div>
            <button
              type="button"
              disabled={readOnly}
              onClick={() =>
                onUpdate(
                  {
                    ...keyRules,
                    preset_mode: "by-name",
                    mac_to_windows_remaps: {},
                    windows_to_mac_remaps: {},
                  },
                  zh ? "已重置修饰键映射（已保留自定义组合键）" : "Reset modifier remaps (custom chords kept)"
                )
              }
              className="inline-flex items-center gap-1 text-[11px] px-2 py-1 rounded-lg bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed"
            >
              <RotateCcw className="w-3 h-3" />
              {zh ? "重置修饰键" : "Reset Modifiers"}
            </button>
          </div>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
          {MODIFIER_SLOTS.map((slot) => {
            const currentVal = activeBucketMap[slot.code] || slot.code;
            const sourceLabel =
              dirTab === "mac_to_windows_remaps"
                ? zh
                  ? slot.zhMac
                  : slot.enMac
                : zh
                ? slot.zhWin
                : slot.enWin;
            return (
              <div
                key={slot.code}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] px-3 py-1.5"
              >
                <span className="text-[12px] font-medium text-[var(--text-primary)]">
                  {sourceLabel}
                </span>
                <select
                  aria-label={sourceLabel}
                  disabled={readOnly}
                  value={currentVal}
                  onChange={(e) => setDirectionalKey(dirTab, slot.code, e.target.value)}
                  className="rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2 py-1 text-[11px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)] cursor-pointer disabled:opacity-60 disabled:cursor-not-allowed"
                >
                  {targetKeyOptions.map((opt) => (
                    <option key={opt.code} value={opt.code}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>
            );
          })}
        </div>
      </div>
      )}

      {/* Custom Chord Rules with One-Shot Full Combo Recorder */}
      {showChords && (
      <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-4 space-y-3">
        <div className="flex items-center gap-2">
          <Languages className="w-4 h-4 text-[var(--accent)]" />
          <span className="text-[13px] font-semibold text-[var(--text-primary)]">
            {zh
              ? `自定义组合键规则 (${visibleChordRules.length})`
              : `Custom Shortcut Chords (${visibleChordRules.length})`}
          </span>
        </div>

        {visibleChordRules.length > 0 && (
          <div className="space-y-1.5 max-h-[180px] overflow-y-auto">
            {visibleChordRules.map((rule) => (
              <div
                key={rule.id}
                className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] px-3 py-2 flex items-center justify-between gap-2"
              >
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-[12px] font-medium text-[var(--text-primary)] truncate">
                      {rule.name}
                    </span>
                    {rule.app_filter.length > 0 && (
                      <span className="text-[10px] font-mono px-1.5 py-0.2 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
                        {rule.app_filter.join(", ")}
                      </span>
                    )}
                  </div>
                  <div className="flex items-center gap-1.5 text-[11px] text-[var(--text-secondary)] mt-0.5">
                    <span>{directionLabels[rule.direction]}</span>
                    <Kbd>{formatChord(rule.trigger, directionOsPair(rule.direction)[0])}</Kbd>
                    <span>→</span>
                    <Kbd active>{formatChord(rule.target, directionOsPair(rule.direction)[1])}</Kbd>
                  </div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <AppleSwitch
                    checked={rule.enabled}
                    disabled={readOnly}
                    onChange={() => toggleRule(rule.id)}
                  />
                  <button
                    type="button"
                    disabled={readOnly}
                    onClick={() => removeRule(rule.id)}
                    className="p-1 rounded-md text-[var(--text-tertiary)] hover:text-[var(--red)] cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        {!readOnly && (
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
              className="rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2 py-0.5 text-[11px] font-mono text-[var(--text-primary)]"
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
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] border cursor-pointer ${
                recordingFor === "trigger"
                  ? "bg-[var(--red-soft)] border-[var(--red)] text-[var(--red)]"
                  : "bg-[var(--bg-card)] border-[var(--border-hairline)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              }`}
            >
              <Radio className="w-3 h-3" />
              {recordingFor === "trigger"
                ? zh
                  ? "请按下完整组合键…"
                  : "Press full combo…"
                : zh
                ? "录制组合键"
                : "Record Combo"}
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
              className="rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] px-2 py-0.5 text-[11px] font-mono text-[var(--text-primary)]"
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
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-md text-[11px] border cursor-pointer ${
                recordingFor === "target"
                  ? "bg-[var(--red-soft)] border-[var(--red)] text-[var(--red)]"
                  : "bg-[var(--bg-card)] border-[var(--border-hairline)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              }`}
            >
              <Radio className="w-3 h-3" />
              {recordingFor === "target"
                ? zh
                  ? "请按下完整组合键…"
                  : "Press full combo…"
                : zh
                ? "录制组合键"
                : "Record Combo"}
            </button>
          </div>

          <div className="flex items-center gap-2 pt-1">
            <input
              type="text"
              value={appFilterText}
              onChange={(e) => setAppFilterText(e.target.value)}
              placeholder={
                zh
                  ? "限定应用（可选，逗号分隔如 code, chrome）"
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
        )}
      </div>
      )}
    </div>
  );
};
