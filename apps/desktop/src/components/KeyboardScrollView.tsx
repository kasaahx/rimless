import React, { useCallback, useState } from "react";
import { ChevronDown, ChevronRight, Radio, RotateCcw } from "lucide-react";
import { DEFAULT_HOTKEYS } from "../api";
import { COPY, type Locale } from "../i18n";
import type {
  ChordRule,
  GestureMode,
  GestureRuleConfig,
  HotkeysConfig,
  KeyRuleConfig,
  OsKind,
  ScrollProfile,
} from "../types";
import {
  formatHotkey,
  hotkeysEqual,
  isValidGlobalHotkey,
  type KeyComboCapture,
  useKeyComboRecorder,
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
import { ScrollProfilesSection } from "./ScrollProfilesSection";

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
  zhTitle: string;
  enTitle: string;
  shortcutPreview: string;
}

const QUICK_RULES: QuickRuleDef[] = [
  {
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
  const [recordingHotkey, setRecordingHotkey] = useState<keyof HotkeysConfig | null>(null);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);

  const handleHotkeyCapture = useCallback(
    ({ mods, key }: KeyComboCapture) => {
      if (!recordingHotkey) return;
      const candidate = { ...mods, key };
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
    },
    [recordingHotkey, hotkeys, onUpdateHotkeys, zh]
  );

  const handleHotkeyCancel = useCallback(() => {
    setRecordingHotkey(null);
    setHotkeyError(null);
  }, []);

  const handleHotkeyUnsupported = useCallback(() => {
    setHotkeyError(zh ? "暂不支持该按键作为全局热键" : "That key is not supported as a global hotkey");
  }, [zh]);

  useKeyComboRecorder({
    active: recordingHotkey !== null,
    onCapture: handleHotkeyCapture,
    onCancel: handleHotkeyCancel,
    onUnsupported: handleHotkeyUnsupported,
  });

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  const toggleQuickRule = (def: QuickRuleDef, enabled: boolean) => {
    const exists = keyRules.chord_rules.some((r) => r.id === def.rule.id);
    const nextRules = enabled
      ? exists
        ? keyRules.chord_rules.map((r) => (r.id === def.rule.id ? { ...r, enabled: true } : r))
        : [...keyRules.chord_rules, def.rule]
      : keyRules.chord_rules.filter((r) => r.id !== def.rule.id);
    onUpdateKeyRules({ ...keyRules, chord_rules: nextRules });
  };

  const customGestureCount = Object.values(gestureRules.mappings ?? {}).filter(
    (a) => a && a.kind !== "default"
  ).length;

  return (
    <div className="max-w-[760px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.keyboard.title} subtitle={t.keyboard.subtitle} />

      {/* 1. Unified Modifier Key Mapping */}
      <section id="setting-modifiers" className={`space-y-2.5 ${hl("setting-modifiers")}`}>
        <h3 className="text-[12px] font-semibold text-[var(--text-secondary)] px-0.5">
          {t.keyboard.presetTitle}
        </h3>
        <KeymapPanel
          locale={locale}
          localOs={localOs}
          keyRules={keyRules}
          showPresetSelector
          sections="modifiers"
          onUpdate={onUpdateKeyRules}
        />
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
          <ScrollProfilesSection
            locale={locale}
            mouseWheel={mouseWheel}
            trackpad={trackpad}
            onChange={onUpdateScroll}
          />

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

      {/* 5. Collapsible Custom Shortcut Chord Rules */}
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
              sections="chords"
              onUpdate={onUpdateKeyRules}
            />
          </div>
        )}
      </SettingsGroup>
    </div>
  );
};
