import React, { useEffect, useState } from "react";
import {
  Keyboard,
  Languages,
  Plus,
  Radio,
  RotateCcw,
  Sparkles,
  Trash2,
} from "lucide-react";
import type { ChordRule, DirectionScope, KeyRuleConfig, ModMask } from "../types";
import { DEFAULT_KEY_RULES } from "../api";

interface KeymapPanelProps {
  keyRules: KeyRuleConfig;
  onUpdate: (next: KeyRuleConfig, toastMsg?: string) => void;
}

const MODIFIER_SLOTS: Array<{ code: string; macLabel: string; winLabel: string }> = [
  { code: "SuperLeft", macLabel: "Left Cmd (⌘)", winLabel: "Left Win (⊞)" },
  { code: "SuperRight", macLabel: "Right Cmd (⌘)", winLabel: "Right Win (⊞)" },
  { code: "AltLeft", macLabel: "Left Option (⌥)", winLabel: "Left Alt" },
  { code: "AltRight", macLabel: "Right Option (⌥)", winLabel: "Right Alt" },
  { code: "ControlLeft", macLabel: "Left Control (⌃)", winLabel: "Left Ctrl" },
  { code: "ControlRight", macLabel: "Right Control (⌃)", winLabel: "Right Ctrl" },
  { code: "CapsLock", macLabel: "Caps Lock (⇪)", winLabel: "Caps Lock" },
];

const TARGET_KEY_OPTIONS: Array<{ code: string; label: string }> = [
  { code: "", label: "Default / Auto" },
  { code: "SuperLeft", label: "Left Super (Cmd / Win)" },
  { code: "SuperRight", label: "Right Super (Cmd / Win)" },
  { code: "AltLeft", label: "Left Alt / Option" },
  { code: "AltRight", label: "Right Alt / Option" },
  { code: "ControlLeft", label: "Left Ctrl" },
  { code: "ControlRight", label: "Right Ctrl" },
  { code: "ShiftLeft", label: "Left Shift" },
  { code: "ShiftRight", label: "Right Shift" },
  { code: "CapsLock", label: "Caps Lock" },
  { code: "Escape", label: "Escape" },
];

const CHORD_KEY_OPTIONS: Array<{ code: string; label: string }> = [
  { code: "Space", label: "Space" },
  { code: "CapsLock", label: "CapsLock" },
  { code: "ShiftLeft", label: "ShiftLeft (Tap)" },
  { code: "ShiftRight", label: "ShiftRight (Tap)" },
  { code: "ControlLeft", label: "ControlLeft (Tap)" },
  { code: "SuperLeft", label: "SuperLeft (Tap)" },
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

const DIRECTION_LABELS: Record<DirectionScope, string> = {
  "mac-to-windows": "Mac → Win",
  "windows-to-mac": "Win → Mac",
  "cross-os": "Cross-OS",
  "any": "Any Host",
  "same-os": "Same-OS",
};

const BUILTIN_TEMPLATES: ChordRule[] = [
  {
    id: "ime-mac-ctrl-space-to-win-space",
    name: "IME: Mac Ctrl+Space → Win+Space",
    enabled: true,
    direction: "mac-to-windows",
    trigger: { mods: { ctrl: true, alt: false, shift: false, super_key: false }, key: "Space" },
    target: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Space" },
    app_filter: [],
  },
  {
    id: "ime-mac-ctrl-space-to-win-shift",
    name: "IME: Mac Ctrl+Space → Win Shift Tap (中/英)",
    enabled: true,
    direction: "mac-to-windows",
    trigger: { mods: { ctrl: true, alt: false, shift: false, super_key: false }, key: "Space" },
    target: { mods: { ctrl: false, alt: false, shift: false, super_key: false }, key: "ShiftLeft" },
    app_filter: [],
  },
  {
    id: "ime-mac-capslock-to-win-shift",
    name: "IME: Mac CapsLock → Win Shift Tap (中/英)",
    enabled: true,
    direction: "mac-to-windows",
    trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: false }, key: "CapsLock" },
    target: { mods: { ctrl: false, alt: false, shift: false, super_key: false }, key: "ShiftLeft" },
    app_filter: [],
  },
  {
    id: "ime-mac-capslock-to-win-space",
    name: "IME: Mac CapsLock → Win+Space",
    enabled: true,
    direction: "mac-to-windows",
    trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: false }, key: "CapsLock" },
    target: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Space" },
    app_filter: [],
  },
  {
    id: "ime-win-space-to-mac-ctrl-space",
    name: "IME: Win+Space → Mac Ctrl+Space",
    enabled: true,
    direction: "windows-to-mac",
    trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Space" },
    target: { mods: { ctrl: true, alt: false, shift: false, super_key: false }, key: "Space" },
    app_filter: [],
  },
  {
    id: "launcher-cmd-space-to-alt-space",
    name: "Launcher: Mac Cmd+Space → Win Alt+Space",
    enabled: true,
    direction: "mac-to-windows",
    trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Space" },
    target: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "Space" },
    app_filter: [],
  },
  {
    id: "quit-cmd-q-to-alt-f4",
    name: "Quit App: Mac Cmd+Q → Win Alt+F4",
    enabled: true,
    direction: "mac-to-windows",
    trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "KeyQ" },
    target: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "F4" },
    app_filter: [],
  },
  {
    id: "switch-win-alt-tab-to-mac-cmd-tab",
    name: "Switch App: Win Alt+Tab → Mac Cmd+Tab",
    enabled: true,
    direction: "windows-to-mac",
    trigger: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "Tab" },
    target: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Tab" },
    app_filter: [],
  },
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

export const KeymapPanel: React.FC<KeymapPanelProps> = ({ keyRules, onUpdate }) => {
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

  const applyPreset = (preset: "semantic" | "physical" | "passthrough") => {
    if (preset === "semantic") {
      onUpdate(
        {
          ...keyRules,
          mac_to_windows_remaps: {},
          windows_to_mac_remaps: {},
          swap_super_control_cross_os: true,
        },
        "Applied preset: Semantic (Cmd ↔ Ctrl)"
      );
    } else if (preset === "physical") {
      onUpdate(
        {
          ...keyRules,
          mac_to_windows_remaps: {
            SuperLeft: "AltLeft",
            SuperRight: "AltRight",
            AltLeft: "SuperLeft",
            AltRight: "SuperRight",
          },
          windows_to_mac_remaps: {
            AltLeft: "SuperLeft",
            AltRight: "SuperRight",
            SuperLeft: "AltLeft",
            SuperRight: "AltRight",
          },
          swap_super_control_cross_os: false,
        },
        "Applied preset: Physical Position (Cmd ↔ Alt, Option ↔ Win)"
      );
    } else {
      onUpdate(
        {
          ...keyRules,
          mac_to_windows_remaps: {},
          windows_to_mac_remaps: {},
          swap_super_control_cross_os: false,
        },
        "Applied preset: Pass-Through (Raw Keys)"
      );
    }
  };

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
      targetCode ? `Mapped ${sourceCode} → ${targetCode}` : `Reset ${sourceCode}`
    );
  };

  const addTemplateRule = (tpl: ChordRule) => {
    const exists = keyRules.chord_rules.some((r) => r.id === tpl.id);
    if (exists) {
      onUpdate(
        {
          ...keyRules,
          chord_rules: keyRules.chord_rules.filter((r) => r.id !== tpl.id),
        },
        `Removed rule: ${tpl.name}`
      );
    } else {
      onUpdate(
        {
          ...keyRules,
          chord_rules: [...keyRules.chord_rules, tpl],
        },
        `Enabled rule: ${tpl.name}`
      );
    }
  };

  const addCustomRule = () => {
    const id = `custom-${Date.now()}`;
    const trigger = { mods: trigMods, key: trigKey };
    const target = { mods: targMods, key: targKey };
    const name =
      newRuleName.trim() ||
      `${DIRECTION_LABELS[newRuleDir]}: ${formatChord(trigger)} → ${formatChord(target)}`;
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
      `Added custom rule: ${name}`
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
      "Removed shortcut rule"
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
          className={`px-2 py-1 rounded-lg text-[11px] font-medium border transition cursor-pointer ${
            mods[k]
              ? "bg-sky-500/25 border-sky-400 text-sky-200"
              : "bg-slate-900 border-slate-700 text-slate-400 hover:text-slate-200"
          }`}
        >
          {label}
        </button>
      ))}
    </div>
  );

  return (
    <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
      {/* Left Column: Modifier Matrix & Presets */}
      <section className="lg:col-span-6 flex flex-col gap-4 rounded-2xl border border-slate-800/90 bg-[#0c0f17] p-4 shadow-xl">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Keyboard className="w-4 h-4 text-sky-400" />
            <h2 className="text-xs font-semibold uppercase tracking-wide text-slate-200">
              Cross-OS Modifier Remapping
            </h2>
          </div>
          <button
            type="button"
            onClick={() => onUpdate(DEFAULT_KEY_RULES, "Reset keymap to defaults")}
            className="inline-flex items-center gap-1 text-[11px] px-2 py-1 rounded-lg bg-slate-900 hover:bg-slate-800 text-slate-400 border border-slate-800 cursor-pointer"
          >
            <RotateCcw className="w-3 h-3" />
            Reset
          </button>
        </div>

        {/* One-Click Presets */}
        <div className="grid grid-cols-3 gap-2">
          <button
            type="button"
            onClick={() => applyPreset("semantic")}
            className={`rounded-xl border p-2.5 text-left transition cursor-pointer ${
              keyRules.swap_super_control_cross_os &&
              Object.keys(keyRules.mac_to_windows_remaps).length === 0
                ? "border-sky-400/70 bg-sky-500/15"
                : "border-slate-800 bg-slate-900/60 hover:border-slate-700"
            }`}
          >
            <div className="text-xs font-semibold text-slate-100">Semantic</div>
            <div className="text-[11px] text-slate-400 mt-0.5">Cmd ↔ Ctrl</div>
          </button>

          <button
            type="button"
            onClick={() => applyPreset("physical")}
            className={`rounded-xl border p-2.5 text-left transition cursor-pointer ${
              keyRules.mac_to_windows_remaps.SuperLeft === "AltLeft" &&
              keyRules.mac_to_windows_remaps.AltLeft === "SuperLeft"
                ? "border-emerald-400/70 bg-emerald-500/15"
                : "border-slate-800 bg-slate-900/60 hover:border-slate-700"
            }`}
          >
            <div className="text-xs font-semibold text-slate-100">Physical Thumb</div>
            <div className="text-[11px] text-slate-400 mt-0.5">Cmd ↔ Alt · Opt ↔ Win</div>
          </button>

          <button
            type="button"
            onClick={() => applyPreset("passthrough")}
            className={`rounded-xl border p-2.5 text-left transition cursor-pointer ${
              !keyRules.swap_super_control_cross_os &&
              Object.keys(keyRules.mac_to_windows_remaps).length === 0 &&
              Object.keys(keyRules.windows_to_mac_remaps).length === 0
                ? "border-violet-400/70 bg-violet-500/15"
                : "border-slate-800 bg-slate-900/60 hover:border-slate-700"
            }`}
          >
            <div className="text-xs font-semibold text-slate-100">Pass-Through</div>
            <div className="text-[11px] text-slate-400 mt-0.5">100% Raw Keys</div>
          </button>
        </div>

        {/* Direction Tab Switcher */}
        <div className="flex items-center gap-2 border-b border-slate-800 pb-2">
          <button
            type="button"
            onClick={() => setDirTab("mac_to_windows_remaps")}
            className={`px-3 py-1.5 rounded-lg text-xs font-medium transition cursor-pointer ${
              dirTab === "mac_to_windows_remaps"
                ? "bg-sky-500/20 text-sky-200 border border-sky-400/50"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            Mac → Windows
          </button>
          <button
            type="button"
            onClick={() => setDirTab("windows_to_mac_remaps")}
            className={`px-3 py-1.5 rounded-lg text-xs font-medium transition cursor-pointer ${
              dirTab === "windows_to_mac_remaps"
                ? "bg-emerald-500/20 text-emerald-200 border border-emerald-400/50"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            Windows → Mac
          </button>
          <span className="ml-auto text-[11px] text-slate-500">
            Explicit entries override Auto swap
          </span>
        </div>

        {/* Per-Modifier Dropdown Rows */}
        <div className="space-y-2">
          {MODIFIER_SLOTS.map((slot) => {
            const currentVal = keyRules[dirTab][slot.code] ?? "";
            const sourceLabel =
              dirTab === "mac_to_windows_remaps" ? slot.macLabel : slot.winLabel;
            return (
              <div
                key={slot.code}
                className="flex items-center justify-between gap-3 rounded-xl border border-slate-800/80 bg-slate-950/50 px-3 py-2"
              >
                <div className="text-xs font-medium text-slate-200">{sourceLabel}</div>
                <select
                  value={currentVal}
                  onChange={(e) => setDirectionalKey(dirTab, slot.code, e.target.value)}
                  className="rounded-lg bg-slate-900 border border-slate-700 px-2.5 py-1 text-xs text-slate-100 focus:outline-none focus:border-sky-400"
                >
                  {TARGET_KEY_OPTIONS.map((opt) => (
                    <option key={opt.code || "auto"} value={opt.code}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>
            );
          })}
        </div>

        {/* Semantic Fallback & Terminal/IDE Preserve Apps */}
        <div className="rounded-xl border border-slate-800/80 bg-slate-950/60 p-3 space-y-2.5">
          <label className="flex items-center justify-between text-xs text-slate-200 cursor-pointer">
            <span>Auto Cmd ↔ Ctrl swap for unmapped keys</span>
            <input
              type="checkbox"
              checked={keyRules.swap_super_control_cross_os}
              onChange={(e) =>
                onUpdate({
                  ...keyRules,
                  swap_super_control_cross_os: e.target.checked,
                })
              }
              className="accent-sky-400 w-4 h-4 cursor-pointer"
            />
          </label>
          <div className="text-[11px] text-slate-400">
            Preserve native <kbd className="font-mono text-slate-200">Ctrl</kbd> (SIGINT) in apps:
          </div>
          <div className="flex flex-wrap gap-1.5">
            {keyRules.preserve_native_ctrl_apps.map((app) => (
              <span
                key={app}
                className="inline-flex items-center gap-1 text-[11px] font-mono px-2 py-0.5 rounded-md bg-slate-900 border border-slate-700 text-slate-300"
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
                  className="text-slate-500 hover:text-rose-300 cursor-pointer"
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
              placeholder="Add app substring (e.g. tabby, idea64)"
              className="flex-1 rounded-lg bg-slate-900 border border-slate-700 px-2.5 py-1 text-xs text-slate-100 focus:outline-none focus:border-sky-400"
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
              className="px-2.5 py-1 rounded-lg bg-slate-800 hover:bg-slate-700 text-xs text-slate-200 border border-slate-700 cursor-pointer"
            >
              Add
            </button>
          </div>
        </div>
      </section>

      {/* Right Column: IME Switching & Custom Chord Rules */}
      <section className="lg:col-span-6 flex flex-col gap-4 rounded-2xl border border-slate-800/90 bg-[#0c0f17] p-4 shadow-xl">
        <div className="flex items-center gap-2">
          <Languages className="w-4 h-4 text-emerald-400" />
          <h2 className="text-xs font-semibold uppercase tracking-wide text-slate-200">
            IME Switching & Custom Shortcut Chords
          </h2>
        </div>

        {/* One-Click IME & Hotkey Templates */}
        <div className="space-y-1.5">
          <div className="flex items-center gap-1.5 text-[11px] text-slate-400">
            <Sparkles className="w-3.5 h-3.5 text-cyan-400" />
            Click any template to toggle on/off immediately:
          </div>
          <div className="flex flex-wrap gap-1.5">
            {BUILTIN_TEMPLATES.map((tpl) => {
              const active = keyRules.chord_rules.some((r) => r.id === tpl.id);
              return (
                <button
                  key={tpl.id}
                  type="button"
                  onClick={() => addTemplateRule(tpl)}
                  className={`text-[11px] px-2.5 py-1 rounded-lg border transition cursor-pointer ${
                    active
                      ? "bg-emerald-500/20 border-emerald-400/70 text-emerald-200"
                      : "bg-slate-900/70 border-slate-800 text-slate-300 hover:border-slate-600"
                  }`}
                >
                  {active ? "✓ " : "+ "}
                  {tpl.name}
                </button>
              );
            })}
          </div>
        </div>

        {/* Active Rules List */}
        <div className="space-y-2 max-h-[210px] overflow-y-auto pr-0.5">
          {keyRules.chord_rules.length === 0 ? (
            <div className="rounded-xl border border-dashed border-slate-800 p-4 text-center text-xs text-slate-500">
              No IME / shortcut chord rules enabled yet. Click a template above or add a custom rule below.
            </div>
          ) : (
            keyRules.chord_rules.map((rule) => (
              <div
                key={rule.id}
                className={`rounded-xl border px-3 py-2 flex items-center justify-between gap-2 ${
                  rule.enabled
                    ? "border-slate-700/90 bg-slate-900/60"
                    : "border-slate-800/60 bg-slate-950/40 opacity-60"
                }`}
              >
                <div className="min-w-0">
                  <div className="text-xs font-semibold text-slate-100 truncate">
                    {rule.name}
                  </div>
                  <div className="text-[11px] font-mono text-slate-400 mt-0.5 flex flex-wrap items-center gap-1.5">
                    <span className="px-1.5 py-0.5 rounded bg-slate-800 text-sky-300">
                      {DIRECTION_LABELS[rule.direction]}
                    </span>
                    <span>{formatChord(rule.trigger)}</span>
                    <span className="text-slate-500">→</span>
                    <span className="text-emerald-300">{formatChord(rule.target)}</span>
                    {rule.app_filter.length > 0 && (
                      <span className="text-amber-300">[{rule.app_filter.join(", ")}]</span>
                    )}
                  </div>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <input
                    type="checkbox"
                    checked={rule.enabled}
                    onChange={() => toggleRule(rule.id)}
                    className="accent-emerald-400 w-4 h-4 cursor-pointer"
                  />
                  <button
                    type="button"
                    onClick={() => removeRule(rule.id)}
                    className="p-1 rounded-lg text-slate-500 hover:text-rose-300 hover:bg-rose-500/10 cursor-pointer"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            ))
          )}
        </div>

        {/* Custom Chord Builder */}
        <div className="rounded-xl border border-slate-800 bg-slate-950/70 p-3 space-y-2.5">
          <div className="text-xs font-semibold text-slate-200 flex items-center gap-1.5">
            <Plus className="w-3.5 h-3.5 text-sky-400" />
            Custom Shortcut / IME Rule Builder
          </div>

          <div className="grid grid-cols-2 gap-2">
            <input
              type="text"
              value={newRuleName}
              onChange={(e) => setNewRuleName(e.target.value)}
              placeholder="Rule name (optional)"
              className="rounded-lg bg-slate-900 border border-slate-700 px-2.5 py-1.5 text-xs text-slate-100 focus:outline-none focus:border-sky-400"
            />
            <select
              value={newRuleDir}
              onChange={(e) => setNewRuleDir(e.target.value as DirectionScope)}
              className="rounded-lg bg-slate-900 border border-slate-700 px-2.5 py-1.5 text-xs text-slate-100 focus:outline-none focus:border-sky-400"
            >
              {(Object.keys(DIRECTION_LABELS) as DirectionScope[]).map((d) => (
                <option key={d} value={d}>
                  {DIRECTION_LABELS[d]}
                </option>
              ))}
            </select>
          </div>

          {/* Trigger */}
          <div className="space-y-1.5">
            <div className="text-[11px] text-slate-400">When I press (raw source keys):</div>
            <div className="flex flex-wrap items-center gap-2">
              {renderModToggles(trigMods, setTrigMods)}
              <select
                value={trigKey}
                onChange={(e) => setTrigKey(e.target.value)}
                className="rounded-lg bg-slate-900 border border-slate-700 px-2 py-1 text-xs font-mono text-slate-100"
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
                className={`inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] border cursor-pointer ${
                  recordingFor === "trigger"
                    ? "bg-rose-500/20 border-rose-400 text-rose-200"
                    : "bg-slate-900 border-slate-700 text-slate-300 hover:border-slate-500"
                }`}
              >
                <Radio className="w-3 h-3" />
                {recordingFor === "trigger" ? "Press key..." : "Record"}
              </button>
            </div>
          </div>

          {/* Target */}
          <div className="space-y-1.5">
            <div className="text-[11px] text-slate-400">Send to remote host:</div>
            <div className="flex flex-wrap items-center gap-2">
              {renderModToggles(targMods, setTargMods)}
              <select
                value={targKey}
                onChange={(e) => setTargKey(e.target.value)}
                className="rounded-lg bg-slate-900 border border-slate-700 px-2 py-1 text-xs font-mono text-slate-100"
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
                className={`inline-flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] border cursor-pointer ${
                  recordingFor === "target"
                    ? "bg-rose-500/20 border-rose-400 text-rose-200"
                    : "bg-slate-900 border-slate-700 text-slate-300 hover:border-slate-500"
                }`}
              >
                <Radio className="w-3 h-3" />
                {recordingFor === "target" ? "Press key..." : "Record"}
              </button>
            </div>
          </div>

          <div className="flex items-center gap-2 pt-1">
            <input
              type="text"
              value={appFilterText}
              onChange={(e) => setAppFilterText(e.target.value)}
              placeholder="Optional app filter (comma-separated, e.g. code, chrome)"
              className="flex-1 rounded-lg bg-slate-900 border border-slate-700 px-2.5 py-1.5 text-xs text-slate-100 focus:outline-none focus:border-sky-400"
            />
            <button
              type="button"
              onClick={addCustomRule}
              className="inline-flex items-center gap-1.5 rounded-lg bg-sky-500 hover:bg-sky-400 text-slate-950 font-semibold text-xs px-3 py-1.5 transition cursor-pointer"
            >
              <Plus className="w-3.5 h-3.5" />
              Add Rule
            </button>
          </div>
        </div>
      </section>
    </div>
  );
};
