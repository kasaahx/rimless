import React, { useCallback, useEffect, useState } from "react";
import { ArrowRight, ChevronDown, ChevronRight, Radio, RotateCcw } from "lucide-react";
import { DEFAULT_HOTKEYS, DEFAULT_KEY_RULES, defaultClipboardHotkey } from "../api";
import { COPY, type Locale } from "../i18n";
import type {
  ChordRule,
  DaemonStatusSnapshot,
  HotkeysConfig,
  KeyRuleConfig,
  PeerInputOverride,
} from "../types";
import {
  formatHotkey,
  hotkeysEqual,
  isValidGlobalHotkey,
  type KeyComboCapture,
  useKeyComboRecorder,
} from "../utils/keys";
import {
  AppleSwitch,
  Kbd,
  PageHeader,
  SettingsGroup,
  SettingsRow,
} from "./AppleControls";
import { KeymapPanel } from "./KeymapPanel";
import {
  collectScopeDevices,
  hasKeyboardOverride,
  pruneEmptyOverride,
  ScopeBar,
} from "./ScopeBar";

interface KeyboardScrollViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  scope: string;
  onScopeChange: (next: string) => void;
  hotkeys: HotkeysConfig;
  highlightId: string | null;
  onUpdateKeyRules: (next: KeyRuleConfig, toastMsg?: string) => void;
  onUpdateHotkeys: (patch: Partial<HotkeysConfig>) => void;
  onSetPeerInputOverride: (hostId: string, override: PeerInputOverride | null) => void;
  onGoToClipboard?: () => void;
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
  snapshot,
  scope,
  onScopeChange,
  hotkeys,
  highlightId,
  onUpdateKeyRules,
  onUpdateHotkeys,
  onSetPeerInputOverride,
  onGoToClipboard,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const localOs = snapshot.os;
  const devices = collectScopeDevices(snapshot);
  const effectiveScope =
    scope !== "global" && devices.some((d) => d.host_id === scope) ? scope : "global";
  const isGlobal = effectiveScope === "global";
  const selectedDevice = devices.find((d) => d.host_id === effectiveScope) ?? null;

  const hasCrossOsDevice = selectedDevice
    ? selectedDevice.os !== localOs
    : devices.some((d) => d.os !== localOs);

  const [quickRulesOpen, setQuickRulesOpen] = useState<boolean | null>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [recordingHotkey, setRecordingHotkey] = useState<
    "switch_host" | "cursor_lock" | "pause" | "grab_context" | null
  >(null);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);

  useEffect(() => {
    setQuickRulesOpen(null);
    setRecordingHotkey(null);
    setHotkeyError(null);
  }, [effectiveScope]);

  useEffect(() => {
    if (highlightId === "setting-quick-rules") {
      setQuickRulesOpen(true);
    }
  }, [highlightId]);

  const overrides = snapshot.peer_overrides ?? {};
  const peerOverride = isGlobal ? null : overrides[effectiveScope] ?? null;
  const isCustomized = !isGlobal && hasKeyboardOverride(peerOverride);
  const globalKeyRules = snapshot.key_rules ?? DEFAULT_KEY_RULES;
  const activeKeyRules = isCustomized ? peerOverride!.key_rules! : globalKeyRules;

  const updateKeyRulesForScope = (next: KeyRuleConfig, toastMsg?: string) => {
    if (isGlobal) {
      onUpdateKeyRules(next, toastMsg);
    } else {
      onSetPeerInputOverride(effectiveScope, {
        ...(peerOverride ?? {}),
        key_rules: next,
      });
    }
  };

  const enablePeerKeyboard = () => {
    if (isGlobal) return;
    onSetPeerInputOverride(effectiveScope, {
      ...(peerOverride ?? {}),
      key_rules: {
        ...globalKeyRules,
        mac_to_windows_remaps: { ...globalKeyRules.mac_to_windows_remaps },
        windows_to_mac_remaps: { ...globalKeyRules.windows_to_mac_remaps },
        chord_rules: [...globalKeyRules.chord_rules],
      },
    });
  };

  const resetPeerKeyboard = () => {
    if (isGlobal || !peerOverride) return;
    const { key_rules: _drop, ...rest } = peerOverride;
    onSetPeerInputOverride(effectiveScope, pruneEmptyOverride(rest));
  };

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
      const otherBindings = [
        recordingHotkey !== "switch_host" ? hotkeys.switch_host : null,
        recordingHotkey !== "cursor_lock" ? hotkeys.cursor_lock : null,
        recordingHotkey !== "pause" ? hotkeys.pause : null,
        recordingHotkey !== "grab_context"
          ? (hotkeys.grab_context ?? DEFAULT_HOTKEYS.grab_context ?? null)
          : null,
        hotkeys.clipboard_history ?? defaultClipboardHotkey(localOs),
      ];
      if (otherBindings.some((b) => b && hotkeysEqual(b, candidate))) {
        setHotkeyError(
          zh ? "该组合键已被其他全局热键占用" : "That shortcut is already assigned to another hotkey"
        );
        return;
      }
      setHotkeyError(null);
      onUpdateHotkeys({ [recordingHotkey]: candidate });
      setRecordingHotkey(null);
    },
    [recordingHotkey, hotkeys, localOs, onUpdateHotkeys, zh]
  );

  const handleHotkeyCancel = useCallback(() => {
    setRecordingHotkey(null);
    setHotkeyError(null);
  }, []);

  const handleHotkeyUnsupported = useCallback(() => {
    setHotkeyError(zh ? "暂不支持该按键作为全局热键" : "That key is not supported as a global hotkey");
  }, [zh]);

  useKeyComboRecorder({
    active: recordingHotkey !== null && isGlobal,
    onCapture: handleHotkeyCapture,
    onCancel: handleHotkeyCancel,
    onUnsupported: handleHotkeyUnsupported,
  });

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  const toggleQuickRule = (def: QuickRuleDef, enabled: boolean) => {
    const exists = activeKeyRules.chord_rules.some((r) => r.id === def.rule.id);
    const nextRules = enabled
      ? exists
        ? activeKeyRules.chord_rules.map((r) => (r.id === def.rule.id ? { ...r, enabled: true } : r))
        : [...activeKeyRules.chord_rules, def.rule]
      : activeKeyRules.chord_rules.filter((r) => r.id !== def.rule.id);
    updateKeyRulesForScope({ ...activeKeyRules, chord_rules: nextRules });
  };

  const activeQuickCount = QUICK_RULES.filter((def) =>
    activeKeyRules.chord_rules.some((r) => r.id === def.rule.id && r.enabled)
  ).length;
  const isQuickExpanded =
    quickRulesOpen !== null ? quickRulesOpen : hasCrossOsDevice || highlightId === "setting-quick-rules";
  const disabledPeerEdit = !isGlobal && !isCustomized;

  return (
    <div className="max-w-[760px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.keyboard.title} subtitle={t.keyboard.subtitle} />

      <ScopeBar
        locale={locale}
        devices={devices}
        scope={effectiveScope}
        onScopeChange={onScopeChange}
        hasOverrideFor={(id) => hasKeyboardOverride(overrides[id])}
        isCustomized={isCustomized}
        onEnableCustom={enablePeerKeyboard}
        onResetToGlobal={resetPeerKeyboard}
      />

      {/* 1. Unified Modifier Key Mapping */}
      <section id="setting-modifiers" className={`space-y-2.5 ${hl("setting-modifiers")}`}>
        <h3 className="text-[12px] font-semibold text-[var(--text-secondary)] px-0.5">
          {t.keyboard.presetTitle}
        </h3>
        <KeymapPanel
          key={`${effectiveScope}:${isCustomized}`}
          locale={locale}
          localOs={localOs}
          keyRules={activeKeyRules}
          showPresetSelector
          readOnly={disabledPeerEdit}
          sections="modifiers"
          onUpdate={updateKeyRulesForScope}
        />
      </section>

      {/* 2. Collapsible Quick Cross-OS Shortcuts (auto-expanded only when cross-OS peer exists) */}
      <div id="setting-quick-rules" className={hl("setting-quick-rules")}>
        <SettingsGroup>
          <button
            type="button"
            onClick={() => setQuickRulesOpen(!isQuickExpanded)}
            className="w-full flex items-center justify-between px-4 py-3 text-left hover:bg-[var(--bg-card-subtle)] transition cursor-pointer"
          >
            <div>
              <div className="flex items-center gap-2 text-[13px] font-medium text-[var(--text-primary)]">
                <span>{t.keyboard.quickRulesTitle}</span>
                {activeQuickCount > 0 && (
                  <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-[var(--accent-soft)] text-[var(--accent)]">
                    {activeQuickCount}
                  </span>
                )}
              </div>
              <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5">
                {zh
                  ? "仅在 Mac ↔ Windows 跨系统控制时生效（同系统设备自动忽略）"
                  : "Applies only between Mac and Windows hosts"}
              </div>
            </div>
            {isQuickExpanded ? (
              <ChevronDown className="w-4 h-4 text-[var(--text-secondary)]" />
            ) : (
              <ChevronRight className="w-4 h-4 text-[var(--text-secondary)]" />
            )}
          </button>

          {isQuickExpanded &&
            QUICK_RULES.map((def) => {
              const active = activeKeyRules.chord_rules.some(
                (r) => r.id === def.rule.id && r.enabled
              );
              return (
                <div key={def.rule.id} className={disabledPeerEdit ? "opacity-60" : ""}>
                  <SettingsRow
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
                        disabled={disabledPeerEdit}
                        onChange={(next) => toggleQuickRule(def, next)}
                      />
                    }
                  />
                </div>
              );
            })}
        </SettingsGroup>
      </div>

      {/* 3. Collapsible Custom Shortcut Chord Rules */}
      <div>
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
                key={`${effectiveScope}:${isCustomized}-chords`}
                locale={locale}
                localOs={localOs}
                keyRules={activeKeyRules}
                readOnly={disabledPeerEdit}
                sections="chords"
                onUpdate={updateKeyRulesForScope}
              />
            </div>
          )}
        </SettingsGroup>
      </div>

      {/* 4. Global Hotkeys (Global Scope Only) */}
      {isGlobal && (
        <div id="setting-shortcuts" className={hl("setting-shortcuts")}>
          <SettingsGroup
            title={t.keyboard.shortcutsTitle}
            action={
              <button
                type="button"
                onClick={() => {
                  setHotkeyError(null);
                  setRecordingHotkey(null);
                  onUpdateHotkeys({
                    switch_host: DEFAULT_HOTKEYS.switch_host,
                    cursor_lock: DEFAULT_HOTKEYS.cursor_lock,
                    pause: DEFAULT_HOTKEYS.pause,
                    grab_context: DEFAULT_HOTKEYS.grab_context,
                  });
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
                {
                  key: "switch_host" as const,
                  label: t.keyboard.scSwitch,
                  binding: hotkeys.switch_host,
                },
                {
                  key: "cursor_lock" as const,
                  label: t.keyboard.scLock,
                  binding: hotkeys.cursor_lock,
                },
                {
                  key: "pause" as const,
                  label: t.keyboard.scPause,
                  binding: hotkeys.pause ?? DEFAULT_HOTKEYS.pause,
                },
                {
                  key: "grab_context" as const,
                  label: t.keyboard.scGrabContext,
                  binding: hotkeys.grab_context ?? DEFAULT_HOTKEYS.grab_context!,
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
            <SettingsRow
              title={t.keyboard.scEscape}
              right={<Kbd>{t.keyboard.scEscapeKeys}</Kbd>}
            />
            {onGoToClipboard && (
              <SettingsRow
                title={zh ? "呼出剪贴板历史" : "Open clipboard history"}
                description={
                  zh
                    ? "该快捷键归属「剪贴板」页面，可前往修改并测试浮窗。"
                    : "Configured in the Clipboard tab."
                }
                right={
                  <div className="flex items-center gap-2">
                    <Kbd>
                      {formatHotkey(
                        hotkeys.clipboard_history ?? defaultClipboardHotkey(localOs),
                        localOs
                      )}
                    </Kbd>
                    <button
                      type="button"
                      onClick={onGoToClipboard}
                      className="inline-flex items-center gap-1 text-[11.5px] font-medium text-[var(--accent)] hover:underline cursor-pointer"
                    >
                      {zh ? "前往设置" : "Edit"}
                      <ArrowRight className="w-3 h-3" />
                    </button>
                  </div>
                }
              />
            )}
          </SettingsGroup>
        </div>
      )}
    </div>
  );
};

