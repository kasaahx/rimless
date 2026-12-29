import React, { useEffect, useRef, useState } from "react";
import {
  ArrowRight,
  Check,
  ChevronDown,
  ChevronRight,
  Mouse,
  Radio,
  RotateCcw,
  Sliders,
} from "lucide-react";
import { DEFAULT_HOTKEYS } from "../api";
import { COPY, type Locale } from "../i18n";
import type {
  ChordRule,
  GestureMode,
  GestureRuleConfig,
  HotkeysConfig,
  KeyRuleConfig,
  KeymapPresetMode,
  OsKind,
  ScrollProfile,
} from "../types";
import {
  browserCodeToKeyCode,
  formatHotkey,
  hotkeysEqual,
  isValidGlobalHotkey,
  MODIFIER_BROWSER_CODES,
} from "../utils/keys";
import {
  AppleSegmented,
  AppleSwitch,
  Kbd,
  PageHeader,
  SettingsGroup,
  SettingsRow,
} from "./AppleControls";
import { GestureRulesEditor } from "./GestureRulesEditor";
import { KeymapPanel } from "./KeymapPanel";

interface KeyboardScrollViewProps {
  locale: Locale;
  localOs: OsKind;
  keyRules: KeyRuleConfig;
  mouseWheel: ScrollProfile;
  trackpad: ScrollProfile;
  gestureMode: GestureMode;
  gestureRules: GestureRuleConfig;
  hotkeys: HotkeysConfig;
  highlightId: string | null;
  onUpdateKeyRules: (next: KeyRuleConfig, toastMsg?: string) => void;
  onUpdateScroll: (mouseWheel: ScrollProfile, trackpad: ScrollProfile) => void;
  onGestureModeChange: (mode: GestureMode) => void;
  onUpdateGestureRules: (next: GestureRuleConfig) => void;
  onUpdateHotkeys: (patch: Partial<HotkeysConfig>) => void;
}

interface QuickRuleDef {
  rule: ChordRule;
  dirBadge: string;
  zhTitle: string;
  enTitle: string;
  shortcutPreview: string;
}

const QUICK_RULES: QuickRuleDef[] = [
  {
    dirBadge: "Mac → Win",
    zhTitle: "CapsLock 切换 Windows 中英文",
    enTitle: "CapsLock switches Windows IME",
    shortcutPreview: "⇪ → Shift",
    rule: {
      id: "ime-mac-capslock-to-win-shift",
      name: "IME: Mac CapsLock → Win Shift Tap (中/英)",
      enabled: true,
      direction: "mac-to-windows",
      trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: false }, key: "CapsLock" },
      target: { mods: { ctrl: false, alt: false, shift: false, super_key: false }, key: "ShiftLeft" },
      app_filter: [],
    },
  },
  {
    dirBadge: "Mac → Win",
    zhTitle: "Ctrl+Space 切换 Windows 输入法",
    enTitle: "Ctrl+Space switches Windows input source",
    shortcutPreview: "⌃ Space → ⊞ Space",
    rule: {
      id: "ime-mac-ctrl-space-to-win-space",
      name: "IME: Mac Ctrl+Space → Win+Space",
      enabled: true,
      direction: "mac-to-windows",
      trigger: { mods: { ctrl: true, alt: false, shift: false, super_key: false }, key: "Space" },
      target: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Space" },
      app_filter: [],
    },
  },
  {
    dirBadge: "Mac → Win",
    zhTitle: "⌘Q 关闭 Windows 窗口",
    enTitle: "⌘Q closes Windows apps",
    shortcutPreview: "⌘ Q → Alt F4",
    rule: {
      id: "quit-cmd-q-to-alt-f4",
      name: "Quit App: Mac Cmd+Q → Win Alt+F4",
      enabled: true,
      direction: "mac-to-windows",
      trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "KeyQ" },
      target: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "F4" },
      app_filter: [],
    },
  },
  {
    dirBadge: "Mac → Win",
    zhTitle: "⌘Space 唤起 Windows 搜索启动器",
    enTitle: "⌘Space opens Windows Launcher",
    shortcutPreview: "⌘ Space → Alt Space",
    rule: {
      id: "launcher-cmd-space-to-alt-space",
      name: "Launcher: Mac Cmd+Space → Win Alt+Space",
      enabled: true,
      direction: "mac-to-windows",
      trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Space" },
      target: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "Space" },
      app_filter: [],
    },
  },
  {
    dirBadge: "Win → Mac",
    zhTitle: "Alt+Tab 切换 Mac 应用",
    enTitle: "Alt+Tab switches macOS apps",
    shortcutPreview: "Alt Tab → ⌘ Tab",
    rule: {
      id: "switch-win-alt-tab-to-mac-cmd-tab",
      name: "Switch App: Win Alt+Tab → Mac Cmd+Tab",
      enabled: true,
      direction: "windows-to-mac",
      trigger: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "Tab" },
      target: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Tab" },
      app_filter: [],
    },
  },
];

type ModifierSlotId = "ctrl" | "alt" | "super" | "caps";
type ModifierTargetId = "ctrl" | "alt" | "super" | "caps" | "escape";

const SLOT_KEYCODES: Record<ModifierSlotId, { left: string; right?: string }> = {
  ctrl: { left: "ControlLeft", right: "ControlRight" },
  alt: { left: "AltLeft", right: "AltRight" },
  super: { left: "SuperLeft", right: "SuperRight" },
  caps: { left: "CapsLock" },
};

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

function targetCodeForSide(target: ModifierTargetId, isRight: boolean): string {
  switch (target) {
    case "ctrl":
      return isRight ? "ControlRight" : "ControlLeft";
    case "alt":
      return isRight ? "AltRight" : "AltLeft";
    case "super":
      return isRight ? "SuperRight" : "SuperLeft";
    case "caps":
      return "CapsLock";
    case "escape":
      return "Escape";
  }
}

function keyCodeToTargetId(code: string | undefined, fallback: ModifierSlotId): ModifierTargetId {
  switch (code) {
    case "ControlLeft":
    case "ControlRight":
      return "ctrl";
    case "AltLeft":
    case "AltRight":
      return "alt";
    case "SuperLeft":
    case "SuperRight":
      return "super";
    case "CapsLock":
      return "caps";
    case "Escape":
      return "escape";
    default:
      return fallback;
  }
}

function inferActivePreset(keyRules: KeyRuleConfig): KeymapPresetMode {
  if (keyRules.preset_mode) return keyRules.preset_mode;
  const m2wKeys = Object.keys(keyRules.mac_to_windows_remaps);
  const w2mKeys = Object.keys(keyRules.windows_to_mac_remaps);
  if (!keyRules.swap_super_control_cross_os && m2wKeys.length === 0 && w2mKeys.length === 0) {
    return "by-name";
  }
  const isPos =
    !keyRules.swap_super_control_cross_os &&
    m2wKeys.length === 4 &&
    w2mKeys.length === 4 &&
    keyRules.mac_to_windows_remaps.SuperLeft === "AltLeft" &&
    keyRules.mac_to_windows_remaps.AltLeft === "SuperLeft" &&
    keyRules.windows_to_mac_remaps.AltLeft === "SuperLeft" &&
    keyRules.windows_to_mac_remaps.SuperLeft === "AltLeft";
  return isPos ? "by-position" : "custom";
}

export const KeyboardScrollView: React.FC<KeyboardScrollViewProps> = ({
  locale,
  localOs,
  keyRules,
  mouseWheel,
  trackpad,
  gestureMode,
  gestureRules,
  hotkeys,
  highlightId,
  onUpdateKeyRules,
  onUpdateScroll,
  onGestureModeChange,
  onUpdateGestureRules,
  onUpdateHotkeys,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const isMac = localOs === "MacOS";
  const [gestureMapOpen, setGestureMapOpen] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [mapDir, setMapDir] = useState<"m2w" | "w2m">("m2w");
  const [recordingHotkey, setRecordingHotkey] = useState<keyof HotkeysConfig | null>(null);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [wheelSpeedDraft, setWheelSpeedDraft] = useState<number | null>(null);
  const [trackpadSpeedDraft, setTrackpadSpeedDraft] = useState<number | null>(null);
  const wheelTimerRef = useRef<number | null>(null);
  const trackpadTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (wheelTimerRef.current != null) window.clearTimeout(wheelTimerRef.current);
      if (trackpadTimerRef.current != null) window.clearTimeout(trackpadTimerRef.current);
    };
  }, []);

  useEffect(() => {
    if (!recordingHotkey) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        setRecordingHotkey(null);
        setHotkeyError(null);
        return;
      }
      if (MODIFIER_BROWSER_CODES.has(e.code)) {
        return;
      }
      const mapped = browserCodeToKeyCode(e.code);
      if (!mapped) {
        setHotkeyError(zh ? "暂不支持该按键作为全局热键" : "That key is not supported as a global hotkey");
        return;
      }
      const candidate = {
        ctrl: e.ctrlKey,
        alt: e.altKey,
        shift: e.shiftKey,
        super_key: e.metaKey,
        key: mapped,
      };
      if (!isValidGlobalHotkey(candidate)) {
        setHotkeyError(
          zh
            ? "全局热键至少需要包含一个修饰键（或使用 F1–F24 功能键）"
            : "Global hotkeys must include a modifier key (or use F1–F24)"
        );
        return;
      }
      const otherKeys = (["switch_host", "cursor_lock", "pause"] as const).filter(
        (k) => k !== recordingHotkey
      );
      if (otherKeys.some((k) => hotkeys[k] && hotkeysEqual(hotkeys[k], candidate))) {
        setHotkeyError(
          zh ? "该组合键已被其他全局热键占用" : "That shortcut is already assigned to another hotkey"
        );
        return;
      }
      setHotkeyError(null);
      onUpdateHotkeys({ [recordingHotkey]: candidate });
      setRecordingHotkey(null);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [recordingHotkey, onUpdateHotkeys, hotkeys, zh]);

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  const activePreset = inferActivePreset(keyRules);
  const savedCustomM2W = keyRules.custom_mac_to_windows_remaps ?? {};
  const savedCustomW2M = keyRules.custom_windows_to_mac_remaps ?? {};

  // Select one of the 3 top-level options while NEVER erasing remembered custom maps!
  const selectPreset = (mode: KeymapPresetMode) => {
    // If migrating from legacy custom state where custom_* wasn't populated yet, preserve it
    const nextCustomM2W =
      Object.keys(savedCustomM2W).length > 0
        ? savedCustomM2W
        : activePreset === "custom"
        ? keyRules.mac_to_windows_remaps
        : {};
    const nextCustomW2M =
      Object.keys(savedCustomW2M).length > 0
        ? savedCustomW2M
        : activePreset === "custom"
        ? keyRules.windows_to_mac_remaps
        : {};

    if (mode === "by-name") {
      onUpdateKeyRules(
        {
          ...keyRules,
          preset_mode: "by-name",
          mac_to_windows_remaps: {},
          windows_to_mac_remaps: {},
          custom_mac_to_windows_remaps: nextCustomM2W,
          custom_windows_to_mac_remaps: nextCustomW2M,
          swap_super_control_cross_os: false,
        },
        zh ? "已切换为「按键类型」映射" : "Switched to Key Type preset"
      );
    } else if (mode === "by-position") {
      onUpdateKeyRules(
        {
          ...keyRules,
          preset_mode: "by-position",
          mac_to_windows_remaps: { ...POSITION_M2W },
          windows_to_mac_remaps: { ...POSITION_W2M },
          custom_mac_to_windows_remaps: nextCustomM2W,
          custom_windows_to_mac_remaps: nextCustomW2M,
          swap_super_control_cross_os: false,
        },
        zh ? "已切换为「按键位置」映射" : "Switched to Key Position preset"
      );
    } else {
      onUpdateKeyRules(
        {
          ...keyRules,
          preset_mode: "custom",
          mac_to_windows_remaps: { ...nextCustomM2W },
          windows_to_mac_remaps: { ...nextCustomW2M },
          custom_mac_to_windows_remaps: nextCustomM2W,
          custom_windows_to_mac_remaps: nextCustomW2M,
          swap_super_control_cross_os: false,
        },
        zh ? "已切换为「自定义」映射（已还原上次自定义）" : "Switched to Custom preset"
      );
    }
  };

  const resolveEffectiveTarget = (dir: "m2w" | "w2m", slot: ModifierSlotId): ModifierTargetId => {
    if (activePreset === "by-name") return slot;
    if (activePreset === "by-position") {
      if (slot === "alt") return "super";
      if (slot === "super") return "alt";
      return slot;
    }
    const leftCode = SLOT_KEYCODES[slot].left;
    const map =
      dir === "m2w"
        ? Object.keys(savedCustomM2W).length > 0
          ? savedCustomM2W
          : keyRules.mac_to_windows_remaps
        : Object.keys(savedCustomW2M).length > 0
        ? savedCustomW2M
        : keyRules.windows_to_mac_remaps;
    return keyCodeToTargetId(map[leftCode], slot);
  };

  const updateCustomSlot = (dir: "m2w" | "w2m", slot: ModifierSlotId, target: ModifierTargetId) => {
    const nextCustomM2W = {
      ...(Object.keys(savedCustomM2W).length > 0 ? savedCustomM2W : keyRules.mac_to_windows_remaps),
    };
    const nextCustomW2M = {
      ...(Object.keys(savedCustomW2M).length > 0 ? savedCustomW2M : keyRules.windows_to_mac_remaps),
    };
    const targetMap = dir === "m2w" ? nextCustomM2W : nextCustomW2M;
    const codes = SLOT_KEYCODES[slot];
    if (target === slot) {
      delete targetMap[codes.left];
      if (codes.right) delete targetMap[codes.right];
    } else {
      targetMap[codes.left] = targetCodeForSide(target, false);
      if (codes.right) targetMap[codes.right] = targetCodeForSide(target, true);
    }
    onUpdateKeyRules({
      ...keyRules,
      preset_mode: "custom",
      mac_to_windows_remaps: { ...nextCustomM2W },
      windows_to_mac_remaps: { ...nextCustomW2M },
      custom_mac_to_windows_remaps: nextCustomM2W,
      custom_windows_to_mac_remaps: nextCustomW2M,
      swap_super_control_cross_os: false,
    });
  };

  const resetCustomMaps = () => {
    onUpdateKeyRules(
      {
        ...keyRules,
        preset_mode: "custom",
        mac_to_windows_remaps: {},
        windows_to_mac_remaps: {},
        custom_mac_to_windows_remaps: {},
        custom_windows_to_mac_remaps: {},
        swap_super_control_cross_os: false,
      },
      zh ? "已重置自定义映射" : "Reset custom mappings"
    );
  };

  const toggleQuickRule = (def: QuickRuleDef, enabled: boolean) => {
    const exists = keyRules.chord_rules.some((r) => r.id === def.rule.id);
    const nextRules = enabled
      ? exists
        ? keyRules.chord_rules.map((r) => (r.id === def.rule.id ? { ...r, enabled: true } : r))
        : [...keyRules.chord_rules, def.rule]
      : keyRules.chord_rules.filter((r) => r.id !== def.rule.id);
    onUpdateKeyRules({ ...keyRules, chord_rules: nextRules });
  };

  const macToWinRows: Array<{ slot: ModifierSlotId; sourceLabel: string }> = [
    { slot: "ctrl", sourceLabel: "⌃ Control" },
    { slot: "alt", sourceLabel: "⌥ Option" },
    { slot: "super", sourceLabel: "⌘ Command" },
    { slot: "caps", sourceLabel: "⇪ Caps Lock" },
  ];
  const winToMacRows: Array<{ slot: ModifierSlotId; sourceLabel: string }> = [
    { slot: "ctrl", sourceLabel: "Ctrl" },
    { slot: "super", sourceLabel: "⊞ Win" },
    { slot: "alt", sourceLabel: "Alt" },
    { slot: "caps", sourceLabel: "Caps Lock" },
  ];
  const winTargetOptions: Array<{ value: ModifierTargetId; label: string }> = [
    { value: "ctrl", label: "Ctrl" },
    { value: "alt", label: "Alt" },
    { value: "super", label: "⊞ Win" },
    { value: "caps", label: "Caps Lock" },
    { value: "escape", label: "Esc" },
  ];
  const macTargetOptions: Array<{ value: ModifierTargetId; label: string }> = [
    { value: "ctrl", label: "⌃ Control" },
    { value: "alt", label: "⌥ Option" },
    { value: "super", label: "⌘ Command" },
    { value: "caps", label: "⇪ Caps Lock" },
    { value: "escape", label: "Esc" },
  ];

  const targetLabel = (dir: "m2w" | "w2m", val: ModifierTargetId) => {
    const list = dir === "m2w" ? winTargetOptions : macTargetOptions;
    return list.find((o) => o.value === val)?.label ?? val;
  };

  const customGestureCount = Object.values(gestureRules.mappings ?? {}).filter(
    (a) => a && a.kind !== "default"
  ).length;

  return (
    <div className="max-w-[760px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.keyboard.title} subtitle={t.keyboard.subtitle} />

      {/* 1. Three Top-Level Modifier Mapping Modes + Always-Visible Active Detail Table */}
      <section id="setting-modifiers" className={`space-y-2.5 ${hl("setting-modifiers")}`}>
        <h3 className="text-[12px] font-semibold text-[var(--text-secondary)] px-0.5">
          {t.keyboard.presetTitle}
        </h3>

        <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
          {(
            [
              {
                id: "by-name" as const,
                title: zh ? "按键类型" : "Key Type",
                badge: zh ? "默认" : "Default",
                desc: zh ? "按语义名称对应：Option↔Alt，Cmd↔Win" : "By key name: Option↔Alt, Cmd↔Win",
              },
              {
                id: "by-position" as const,
                title: zh ? "按键位置" : "Key Position",
                badge: null,
                desc: zh ? "按空格旁位置对应：Cmd↔Alt，Option↔Win" : "By thumb layout: Cmd↔Alt, Option↔Win",
              },
              {
                id: "custom" as const,
                title: zh ? "自定义" : "Custom",
                badge: null,
                desc: zh ? "自由配置各修饰键，并自动记住上次设置" : "Configure freely; remembers your custom map",
              },
            ] as const
          ).map((card) => {
            const active = activePreset === card.id;
            return (
              <button
                key={card.id}
                type="button"
                onClick={() => selectPreset(card.id)}
                className={`text-left rounded-xl border p-3.5 transition cursor-pointer bg-[var(--bg-card)] space-y-1.5 ${
                  active
                    ? "border-[var(--accent)] ring-1 ring-[var(--accent)]/30"
                    : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5">
                    <span className="text-[13px] font-semibold text-[var(--text-primary)]">
                      {card.title}
                    </span>
                    {card.badge && (
                      <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
                        {card.badge}
                      </span>
                    )}
                  </div>
                  {active && <Check className="w-3.5 h-3.5 text-[var(--accent)] shrink-0" />}
                </div>
                <p className="text-[11.5px] text-[var(--text-secondary)] leading-snug">
                  {card.desc}
                </p>
              </button>
            );
          })}
        </div>

        {/* Always-visible mapping detail for the selected option (editable ONLY in Custom mode!) */}
        <SettingsGroup>
          <div className="px-4 py-2.5 flex flex-wrap items-center justify-between gap-2 bg-[var(--bg-card-subtle)]">
            <div className="flex items-center gap-2.5">
              <AppleSegmented<"m2w" | "w2m">
                size="sm"
                value={mapDir}
                onChange={setMapDir}
                options={[
                  { value: "m2w", label: t.keyboard.dirMacToWin },
                  { value: "w2m", label: t.keyboard.dirWinToMac },
                ]}
              />
              <span className="text-[11px] text-[var(--text-tertiary)]">
                {activePreset === "custom"
                  ? zh
                    ? "可编辑 · 修改立即生效并记住"
                    : "Editable · saved to Custom"
                  : zh
                  ? "内置预设（切到「自定义」即可调整）"
                  : "Built-in preset (switch to Custom to edit)"}
              </span>
            </div>

            {activePreset === "custom" && (
              <button
                type="button"
                onClick={resetCustomMaps}
                className="inline-flex items-center gap-1 text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
              >
                <RotateCcw className="w-3 h-3" />
                {zh ? "重置自定义" : "Reset Custom"}
              </button>
            )}
          </div>

          {(mapDir === "m2w" ? macToWinRows : winToMacRows).map((row) => {
            const current = resolveEffectiveTarget(mapDir, row.slot);
            const options = mapDir === "m2w" ? winTargetOptions : macTargetOptions;
            const changed = current !== row.slot;
            return (
              <SettingsRow
                key={`${mapDir}-${row.slot}`}
                title={<Kbd>{row.sourceLabel}</Kbd>}
                right={
                  <div className="flex items-center gap-2.5">
                    <ArrowRight className="w-3.5 h-3.5 text-[var(--text-tertiary)]" />
                    {activePreset === "custom" ? (
                      <select
                        aria-label={`${mapDir}-${row.slot}`}
                        value={current}
                        onChange={(e) =>
                          updateCustomSlot(mapDir, row.slot, e.target.value as ModifierTargetId)
                        }
                        className={`rounded-md border bg-[var(--bg-card)] px-2.5 py-1 text-[12px] font-medium cursor-pointer focus:outline-none focus:border-[var(--accent)] ${
                          changed
                            ? "border-[var(--accent)] text-[var(--accent)]"
                            : "border-[var(--border-strong)] text-[var(--text-primary)]"
                        }`}
                      >
                        {options.map((opt) => (
                          <option key={opt.value} value={opt.value}>
                            {opt.label}
                          </option>
                        ))}
                      </select>
                    ) : (
                      <Kbd active={changed}>{targetLabel(mapDir, current)}</Kbd>
                    )}
                  </div>
                }
              />
            );
          })}
        </SettingsGroup>
      </section>

      {/* 2. Quick Cross-OS Shortcuts */}
      <div id="setting-quick-rules" className={hl("setting-quick-rules")}>
        <SettingsGroup title={t.keyboard.quickRulesTitle}>
          {QUICK_RULES.map((def) => {
            const active = keyRules.chord_rules.some((r) => r.id === def.rule.id && r.enabled);
            return (
              <SettingsRow
                key={def.rule.id}
                title={
                  <div className="flex items-center gap-2 flex-wrap">
                    <span>{zh ? def.zhTitle : def.enTitle}</span>
                    <span className="font-mono text-[10.5px] px-1.5 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
                      {def.shortcutPreview}
                    </span>
                  </div>
                }
                right={
                  <AppleSwitch
                    checked={active}
                    onChange={(next) => toggleQuickRule(def, next)}
                  />
                }
              />
            );
          })}
        </SettingsGroup>
      </div>

      {/* 3. Scroll & Trackpad Gestures */}
      <div id="setting-scroll" className={hl("setting-scroll")}>
        <SettingsGroup title={t.keyboard.scrollTitle}>
          <div className="px-4 py-3 space-y-2.5">
            <div className="flex items-center justify-between gap-4">
              <div className="flex items-center gap-2 text-[13px] font-medium text-[var(--text-primary)]">
                <Mouse className="w-4 h-4 text-[var(--text-secondary)]" />
                {t.keyboard.mouseWheel}
              </div>
              <div className="flex items-center gap-3">
                <span className="text-[11.5px] text-[var(--text-secondary)]">
                  {t.keyboard.naturalScroll}
                </span>
                <AppleSwitch
                  checked={mouseWheel.invert_vertical}
                  onChange={(v) => onUpdateScroll({ ...mouseWheel, invert_vertical: v }, trackpad)}
                />
              </div>
            </div>
            <div className="flex items-center gap-3">
              <span className="text-[11.5px] text-[var(--text-secondary)] w-12">
                {t.keyboard.scrollSpeed}
              </span>
              <input
                type="range"
                min={0.5}
                max={3.0}
                step={0.1}
                value={wheelSpeedDraft ?? mouseWheel.multiplier}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setWheelSpeedDraft(v);
                  if (wheelTimerRef.current != null) window.clearTimeout(wheelTimerRef.current);
                  wheelTimerRef.current = window.setTimeout(() => {
                    wheelTimerRef.current = null;
                    onUpdateScroll({ ...mouseWheel, multiplier: v }, trackpad);
                    setWheelSpeedDraft(null);
                  }, 240);
                }}
                onPointerUp={() => {
                  if (wheelTimerRef.current != null) {
                    window.clearTimeout(wheelTimerRef.current);
                    wheelTimerRef.current = null;
                  }
                  if (wheelSpeedDraft != null) {
                    onUpdateScroll({ ...mouseWheel, multiplier: wheelSpeedDraft }, trackpad);
                    setWheelSpeedDraft(null);
                  }
                }}
                onKeyUp={() => {
                  if (wheelTimerRef.current != null) {
                    window.clearTimeout(wheelTimerRef.current);
                    wheelTimerRef.current = null;
                  }
                  if (wheelSpeedDraft != null) {
                    onUpdateScroll({ ...mouseWheel, multiplier: wheelSpeedDraft }, trackpad);
                    setWheelSpeedDraft(null);
                  }
                }}
                onBlur={() => {
                  if (wheelTimerRef.current != null) {
                    window.clearTimeout(wheelTimerRef.current);
                    wheelTimerRef.current = null;
                  }
                  if (wheelSpeedDraft != null) {
                    onUpdateScroll({ ...mouseWheel, multiplier: wheelSpeedDraft }, trackpad);
                    setWheelSpeedDraft(null);
                  }
                }}
                className="apple-slider flex-1"
              />
              <span className="text-[11.5px] font-mono text-[var(--text-secondary)] w-9 text-right">
                {(wheelSpeedDraft ?? mouseWheel.multiplier).toFixed(1)}×
              </span>
            </div>
          </div>

          <div className="px-4 py-3 space-y-2.5">
            <div className="flex items-center justify-between gap-4">
              <div className="flex items-center gap-2 text-[13px] font-medium text-[var(--text-primary)]">
                <Sliders className="w-4 h-4 text-[var(--text-secondary)]" />
                {t.keyboard.trackpad}
              </div>
              <div className="flex items-center gap-3">
                <span className="text-[11.5px] text-[var(--text-secondary)]">
                  {t.keyboard.naturalScroll}
                </span>
                <AppleSwitch
                  checked={trackpad.invert_vertical}
                  onChange={(v) => onUpdateScroll(mouseWheel, { ...trackpad, invert_vertical: v })}
                />
              </div>
            </div>
            <div className="flex items-center gap-3">
              <span className="text-[11.5px] text-[var(--text-secondary)] w-12">
                {t.keyboard.scrollSpeed}
              </span>
              <input
                type="range"
                min={0.5}
                max={3.0}
                step={0.1}
                value={trackpadSpeedDraft ?? trackpad.multiplier}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setTrackpadSpeedDraft(v);
                  if (trackpadTimerRef.current != null) window.clearTimeout(trackpadTimerRef.current);
                  trackpadTimerRef.current = window.setTimeout(() => {
                    trackpadTimerRef.current = null;
                    onUpdateScroll(mouseWheel, { ...trackpad, multiplier: v });
                    setTrackpadSpeedDraft(null);
                  }, 240);
                }}
                onPointerUp={() => {
                  if (trackpadTimerRef.current != null) {
                    window.clearTimeout(trackpadTimerRef.current);
                    trackpadTimerRef.current = null;
                  }
                  if (trackpadSpeedDraft != null) {
                    onUpdateScroll(mouseWheel, { ...trackpad, multiplier: trackpadSpeedDraft });
                    setTrackpadSpeedDraft(null);
                  }
                }}
                onKeyUp={() => {
                  if (trackpadTimerRef.current != null) {
                    window.clearTimeout(trackpadTimerRef.current);
                    trackpadTimerRef.current = null;
                  }
                  if (trackpadSpeedDraft != null) {
                    onUpdateScroll(mouseWheel, { ...trackpad, multiplier: trackpadSpeedDraft });
                    setTrackpadSpeedDraft(null);
                  }
                }}
                onBlur={() => {
                  if (trackpadTimerRef.current != null) {
                    window.clearTimeout(trackpadTimerRef.current);
                    trackpadTimerRef.current = null;
                  }
                  if (trackpadSpeedDraft != null) {
                    onUpdateScroll(mouseWheel, { ...trackpad, multiplier: trackpadSpeedDraft });
                    setTrackpadSpeedDraft(null);
                  }
                }}
                className="apple-slider flex-1"
              />
              <span className="text-[11.5px] font-mono text-[var(--text-secondary)] w-9 text-right">
                {(trackpadSpeedDraft ?? trackpad.multiplier).toFixed(1)}×
              </span>
            </div>
          </div>

          {isMac && (
            <div id="setting-gestures" className={hl("setting-gestures")}>
              <SettingsRow
                title={t.keyboard.gesturesLabel}
                description={t.keyboard.gesturesDesc}
                right={
                  <AppleSegmented<GestureMode>
                    size="sm"
                    value={gestureMode}
                    onChange={onGestureModeChange}
                    options={[
                      { value: "off", label: t.keyboard.gestureOff },
                      { value: "multitouch", label: t.keyboard.gestureShortcut },
                      { value: "multitouch-dock", label: t.keyboard.gestureDock },
                    ]}
                  />
                }
              />
              {gestureMode !== "off" && (
                <div className="border-t border-[var(--border-hairline)]">
                  <button
                    type="button"
                    onClick={() => setGestureMapOpen((v) => !v)}
                    className="w-full flex items-center justify-between px-4 py-2 text-left text-[12px] text-[var(--text-secondary)] hover:bg-[var(--bg-card-subtle)] cursor-pointer transition"
                  >
                    <span className="flex items-center gap-2 font-medium">
                      <span>{t.keyboard.gestureCustomTitle}</span>
                      {customGestureCount > 0 && (
                        <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-[var(--accent-soft)] text-[var(--accent)]">
                          {customGestureCount}
                        </span>
                      )}
                    </span>
                    {gestureMapOpen ? (
                      <ChevronDown className="w-3.5 h-3.5" />
                    ) : (
                      <ChevronRight className="w-3.5 h-3.5" />
                    )}
                  </button>
                  {gestureMapOpen && (
                    <div className="bg-[var(--bg-card-subtle)] border-t border-[var(--border-hairline)]">
                      <GestureRulesEditor
                        locale={locale}
                        localOs={localOs}
                        rules={gestureRules}
                        onChange={onUpdateGestureRules}
                      />
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </SettingsGroup>
      </div>

      {/* 4. Global Hotkeys with Press-to-Record */}
      <div id="setting-shortcuts" className={hl("setting-shortcuts")}>
        <SettingsGroup
          title={t.keyboard.shortcutsTitle}
          action={
            <button
              type="button"
              onClick={() => {
                setHotkeyError(null);
                setRecordingHotkey(null);
                onUpdateHotkeys(DEFAULT_HOTKEYS);
              }}
              className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] px-2 py-0.5 cursor-pointer"
            >
              <RotateCcw className="w-3 h-3" />
              {zh ? "恢复默认" : "Reset Defaults"}
            </button>
          }
        >
          {hotkeyError && (
            <div className="px-4 py-2 text-[11.5px] text-[var(--amber)] bg-[var(--amber-soft)]">
              {hotkeyError}
            </div>
          )}
          {(
            [
              { key: "switch_host" as const, label: t.keyboard.scSwitch, binding: hotkeys.switch_host },
              { key: "cursor_lock" as const, label: t.keyboard.scLock, binding: hotkeys.cursor_lock },
              {
                key: "pause" as const,
                label: t.keyboard.scPause,
                binding: hotkeys.pause ?? DEFAULT_HOTKEYS.pause,
              },
            ] as const
          ).map((item) => {
            const isRec = recordingHotkey === item.key;
            return (
              <SettingsRow
                key={item.key}
                title={item.label}
                right={
                  <div className="flex items-center gap-2">
                    <Kbd active={isRec}>{formatHotkey(item.binding, localOs)}</Kbd>
                    <button
                      type="button"
                      onClick={() => {
                        setHotkeyError(null);
                        setRecordingHotkey(isRec ? null : item.key);
                      }}
                      className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[11.5px] font-medium transition cursor-pointer ${
                        isRec
                          ? "border-[var(--red)] bg-[var(--red-soft)] text-[var(--red)]"
                          : "border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <Radio className="w-3 h-3" />
                      {isRec ? t.keyboard.recordingHotkey : t.keyboard.recordHotkey}
                    </button>
                  </div>
                }
              />
            );
          })}
          <SettingsRow title={t.keyboard.scEscape} right={<Kbd>{t.keyboard.scEscapeKeys}</Kbd>} />
        </SettingsGroup>
      </div>

      {/* 5. Collapsible Advanced Custom Keymap Studio */}
      <SettingsGroup>
        <button
          type="button"
          onClick={() => setAdvancedOpen((v) => !v)}
          className="w-full flex items-center justify-between px-4 py-3 text-left hover:bg-[var(--bg-card-subtle)] transition cursor-pointer"
        >
          <div>
            <div className="text-[13px] font-medium text-[var(--text-primary)]">
              {t.keyboard.advancedTitle}
            </div>
            <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5">
              {t.keyboard.advancedDesc}
            </div>
          </div>
          {advancedOpen ? (
            <ChevronDown className="w-4 h-4 text-[var(--text-secondary)]" />
          ) : (
            <ChevronRight className="w-4 h-4 text-[var(--text-secondary)]" />
          )}
        </button>

        {advancedOpen && (
          <div className="p-4 bg-[var(--bg-card-subtle)]">
            <KeymapPanel
              locale={locale}
              localOs={localOs}
              keyRules={keyRules}
              onUpdate={onUpdateKeyRules}
            />
          </div>
        )}
      </SettingsGroup>
    </div>
  );
};
