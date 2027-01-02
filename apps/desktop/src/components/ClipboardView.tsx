import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  ClipboardCopy,
  ExternalLink,
  History,
  Plus,
  Radio,
  RotateCcw,
  Shield,
  Trash2,
  X,
} from "lucide-react";
import {
  DEFAULT_CLIPBOARD_HISTORY,
  DEFAULT_IGNORED_CLIPBOARD_APPS,
  defaultClipboardHotkey,
  getClipboardHistory,
  isTauriRuntime,
  openClipboardPopup,
  type SafetyPatch,
} from "../api";
import { COPY, type Locale } from "../i18n";
import { detectDesktopPlatform, formatShortcutCombo, platformShortcuts } from "../platforms";
import type {
  ClipboardHistoryConfig,
  ClipboardMode,
  ClipboardPopupPosition,
  DaemonStatusSnapshot,
  HotkeysConfig,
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
  DebouncedSlider,
  Kbd,
  PageHeader,
  SettingsGroup,
  SettingsRow,
} from "./AppleControls";

interface ClipboardViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  hotkeys: HotkeysConfig;
  highlightId: string | null;
  onUpdateSafety: (opts: SafetyPatch) => void;
  onUpdateHistoryConfig: (next: ClipboardHistoryConfig) => void;
  onUpdateHotkeys: (patch: Partial<HotkeysConfig>) => void;
  onClearHistory: (includePinned: boolean) => Promise<boolean>;
}

const ENTRY_LIMIT_PRESETS = [50, 200, 500, 1000] as const;
const BLOB_MB_PRESETS = [50, 200, 500, 1024] as const;

function listsMatchCaseInsensitive(a: string[], b: string[]): boolean {
  if (a.length !== b.length) return false;
  const norm = (xs: string[]) => xs.map((s) => s.trim().toLowerCase()).sort();
  const sa = norm(a);
  const sb = norm(b);
  return sa.every((v, i) => v === sb[i]);
}

export const ClipboardView: React.FC<ClipboardViewProps> = ({
  locale,
  snapshot,
  hotkeys,
  highlightId,
  onUpdateSafety,
  onUpdateHistoryConfig,
  onUpdateHotkeys,
  onClearHistory,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const localOs = snapshot.os;
  const inTauri = useMemo(() => isTauriRuntime(), []);
  const platform = useMemo(() => detectDesktopPlatform(localOs), [localOs]);
  const shortcuts = useMemo(() => platformShortcuts(platform), [platform]);

  const clipboardMode: ClipboardMode = snapshot.clipboard_mode ?? "bidirectional";
  const autoFilePeerCount = (snapshot.auto_file_peers ?? []).length;
  const historyConfig: ClipboardHistoryConfig =
    snapshot.clipboard_history ?? DEFAULT_CLIPBOARD_HISTORY;
  const defaultBinding = useMemo(() => defaultClipboardHotkey(localOs), [localOs]);
  const clipboardBinding = hotkeys.clipboard_history ?? defaultBinding;

  const [maxMbPreview, setMaxMbPreview] = useState<number | null>(null);
  const [recordingHotkey, setRecordingHotkey] = useState(false);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [newAppInput, setNewAppInput] = useState("");
  const [cheatsheetOpen, setCheatsheetOpen] = useState(false);
  const [clearBusy, setClearBusy] = useState(false);
  const [confirmClearAll, setConfirmClearAll] = useState(false);
  const [stats, setStats] = useState<{ total: number; pinned: number } | null>(null);

  const displayedMaxMb = maxMbPreview ?? (snapshot.clipboard_max_mb ?? 16);

  const refreshStats = useCallback(async () => {
    if (!inTauri || !historyConfig.enabled) {
      setStats(null);
      return;
    }
    try {
      const res = await getClipboardHistory({ limit: 500 });
      const entries = res.clipboard_history ?? [];
      setStats({
        total: entries.length,
        pinned: entries.filter((e) => e.pinned).length,
      });
    } catch {
      setStats(null);
    }
  }, [historyConfig.enabled, inTauri]);

  useEffect(() => {
    void refreshStats();
  }, [refreshStats]);

  const patchHistory = useCallback(
    (patch: Partial<ClipboardHistoryConfig>) => {
      onUpdateHistoryConfig({ ...historyConfig, ...patch });
    },
    [historyConfig, onUpdateHistoryConfig]
  );

  const handleHotkeyCapture = useCallback(
    ({ mods, key }: KeyComboCapture) => {
      const candidate = { ...mods, key };
      if (!isValidGlobalHotkey(candidate)) {
        setHotkeyError(
          zh
            ? "全局热键至少需要包含一个修饰键（或使用 F1–F24 功能键）"
            : "Global hotkeys must include a modifier key (or use F1–F24)"
        );
        return;
      }
      const conflict = (["switch_host", "cursor_lock", "pause", "grab_context"] as const).some(
        (k) => hotkeys[k] && hotkeysEqual(hotkeys[k]!, candidate)
      );
      if (conflict) {
        setHotkeyError(
          zh
            ? "该组合键已被跨屏全局热键占用"
            : "That shortcut is already assigned to a KVM global hotkey"
        );
        return;
      }
      setHotkeyError(null);
      onUpdateHotkeys({ clipboard_history: candidate });
      setRecordingHotkey(false);
    },
    [hotkeys, onUpdateHotkeys, zh]
  );

  const handleHotkeyCancel = useCallback(() => {
    setRecordingHotkey(false);
    setHotkeyError(null);
  }, []);

  const handleHotkeyUnsupported = useCallback(() => {
    setHotkeyError(
      zh ? "暂不支持该按键作为全局热键" : "That key is not supported as a global hotkey"
    );
  }, [zh]);

  useKeyComboRecorder({
    active: recordingHotkey,
    onCapture: handleHotkeyCapture,
    onCancel: handleHotkeyCancel,
    onUnsupported: handleHotkeyUnsupported,
  });

  const handleAddIgnoredApp = () => {
    const trimmed = newAppInput.trim();
    if (!trimmed) return;
    const exists = historyConfig.ignored_apps.some(
      (a) => a.trim().toLowerCase() === trimmed.toLowerCase()
    );
    if (!exists) {
      patchHistory({ ignored_apps: [...historyConfig.ignored_apps, trimmed] });
    }
    setNewAppInput("");
  };

  const handleRemoveIgnoredApp = (app: string) => {
    patchHistory({
      ignored_apps: historyConfig.ignored_apps.filter((a) => a !== app),
    });
  };

  const handleClear = async (includePinned: boolean) => {
    if (clearBusy) return;
    setClearBusy(true);
    try {
      const ok = await onClearHistory(includePinned);
      if (ok) {
        setConfirmClearAll(false);
        await refreshStats();
      }
    } finally {
      setClearBusy(false);
    }
  };

  const entryLimitOptions = useMemo(() => {
    const cur = historyConfig.max_entries;
    const vals: number[] = [...ENTRY_LIMIT_PRESETS];
    if (!vals.includes(cur)) {
      vals.push(cur);
      vals.sort((a, b) => a - b);
    }
    return vals.map((v) => ({ value: String(v), label: String(v) }));
  }, [historyConfig.max_entries]);

  const blobLimitOptions = useMemo(() => {
    const cur = historyConfig.max_blob_mb;
    const vals: number[] = [...BLOB_MB_PRESETS];
    if (!vals.includes(cur)) {
      vals.push(cur);
      vals.sort((a, b) => a - b);
    }
    return vals.map((v) => ({
      value: String(v),
      label: v >= 1024 && v % 1024 === 0 ? `${v / 1024} GiB` : `${v} MiB`,
    }));
  }, [historyConfig.max_blob_mb]);

  const ignoredIsDefault = useMemo(
    () => listsMatchCaseInsensitive(historyConfig.ignored_apps, DEFAULT_IGNORED_CLIPBOARD_APPS),
    [historyConfig.ignored_apps]
  );

  const hotkeyIsDefault = hotkeysEqual(clipboardBinding, defaultBinding);
  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  return (
    <div className="max-w-[760px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.clipboard.title} subtitle={t.clipboard.subtitle} />

      {/* 1. Cross-Device Clipboard Sync */}
      <div id="setting-clipboard-sync" className={hl("setting-clipboard-sync")}>
        <SettingsGroup title={t.clipboard.syncTitle}>
          <SettingsRow
            icon={<ClipboardCopy className="w-4 h-4" />}
            title={t.crossing.clipboardEnabledLabel}
            description={
              zh
                ? "设置本机与其他已连接设备之间的实时剪贴板收发方向（每台设备独立生效）。"
                : "Control real-time clipboard sync direction for this computer (each device manages its own policy)."
            }
            right={
              <AppleSegmented<ClipboardMode>
                size="sm"
                value={clipboardMode}
                onChange={(mode) => onUpdateSafety({ clipboardMode: mode })}
                options={[
                  { value: "off", label: t.crossing.clipboardModeOff },
                  { value: "bidirectional", label: t.crossing.clipboardModeBidirectional },
                  { value: "send-only", label: t.crossing.clipboardModeSendOnly },
                  { value: "receive-only", label: t.crossing.clipboardModeReceiveOnly },
                ]}
              />
            }
          />

          {(clipboardMode !== "off" || autoFilePeerCount > 0) && (
            <div className="px-4 py-3 space-y-1.5 bg-[var(--bg-card-subtle)]">
              <div className="flex items-center justify-between gap-3">
                <span className="text-[12.5px] font-medium text-[var(--text-primary)]">
                  {t.crossing.clipboardMaxMbLabel}
                </span>
                <span className="font-mono text-[12px] text-[var(--accent)]">
                  {displayedMaxMb} MiB
                </span>
              </div>
              <DebouncedSlider
                min={1}
                max={64}
                step={1}
                value={snapshot.clipboard_max_mb ?? 16}
                onDraftChange={setMaxMbPreview}
                onCommit={(v) => onUpdateSafety({ clipboardMaxMb: v })}
                className="apple-slider w-full"
              />
              <p className="text-[11px] text-[var(--text-tertiary)]">
                {zh
                  ? "控制图片剪贴板与复制文件自动发送的单文件大小上限（手动发送文件上限为 256 MiB）。"
                  : "Applies to clipboard images and auto-sent copied files (manual file send supports up to 256 MiB)."}
              </p>
            </div>
          )}
        </SettingsGroup>
      </div>

      {/* 2. Clipboard History & Popup */}
      <div id="setting-clipboard-history" className={hl("setting-clipboard-history")}>
        <SettingsGroup title={t.clipboard.historyTitle}>
          <SettingsRow
            icon={<History className="w-4 h-4" />}
            title={zh ? "启用剪贴板历史" : "Enable Clipboard History"}
            description={
              zh
                ? "离线时也持续记录本机复制内容，联网后汇总各设备历史并支持快捷浮窗检索。"
                : "Record local copies even offline and browse cross-device history from the quick popup."
            }
            right={
              <AppleSwitch
                checked={historyConfig.enabled}
                onChange={(v) => {
                  setRecordingHotkey(false);
                  setHotkeyError(null);
                  patchHistory({ enabled: v });
                }}
              />
            }
          />

          {historyConfig.enabled && (
            <>
              {hotkeyError && (
                <div className="px-4 py-2 text-[11.5px] text-[var(--amber)] bg-[var(--amber-soft)]">
                  {hotkeyError}
                </div>
              )}

              <div id="setting-clipboard-hotkey" className={hl("setting-clipboard-hotkey")}>
                <SettingsRow
                  title={zh ? "呼出快捷键" : "Open History Shortcut"}
                  description={
                    zh
                      ? "在任意应用中按下即可在光标附近唤起历史浮窗。"
                      : "Press anywhere to summon the clipboard history popup near your cursor."
                  }
                  right={
                    <div className="flex items-center gap-1.5 flex-wrap justify-end">
                      <Kbd active={recordingHotkey}>
                        {formatHotkey(clipboardBinding, localOs)}
                      </Kbd>
                      <button
                        type="button"
                        onClick={() => {
                          setHotkeyError(null);
                          setRecordingHotkey((v) => !v);
                        }}
                        className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[11.5px] font-medium transition cursor-pointer ${
                          recordingHotkey
                            ? "border-[var(--red)] bg-[var(--red-soft)] text-[var(--red)]"
                            : "border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        <Radio className="w-3 h-3" />
                        {recordingHotkey ? t.keyboard.recordingHotkey : t.keyboard.recordHotkey}
                      </button>
                      {!hotkeyIsDefault && (
                        <button
                          type="button"
                          title={zh ? "恢复默认快捷键" : "Reset shortcut to default"}
                          onClick={() => {
                            setHotkeyError(null);
                            setRecordingHotkey(false);
                            onUpdateHotkeys({ clipboard_history: defaultBinding });
                          }}
                          className="inline-flex items-center justify-center rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] p-1.5 transition cursor-pointer"
                        >
                          <RotateCcw className="w-3 h-3" />
                        </button>
                      )}
                      {inTauri && (
                        <button
                          type="button"
                          onClick={() => void openClipboardPopup().catch(console.error)}
                          className="inline-flex items-center gap-1 rounded-md border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] font-medium text-[var(--text-primary)] px-2 py-1 transition cursor-pointer"
                        >
                          <ExternalLink className="w-3 h-3 text-[var(--text-secondary)]" />
                          {zh ? "打开浮窗" : "Open"}
                        </button>
                      )}
                    </div>
                  }
                />
              </div>

              <SettingsRow
                title={zh ? "选中后自动粘贴" : "Paste Automatically"}
                description={
                  zh
                    ? "开启后回车或点击直接粘贴到原应用（Shift+Enter 仅粘贴纯文本）；关闭则仅写入系统剪贴板。"
                    : "Automatically paste into the previous app on Enter or click (Shift+Enter pastes plain text). Turn off to copy only."
                }
                right={
                  <AppleSwitch
                    checked={historyConfig.auto_paste}
                    onChange={(v) => patchHistory({ auto_paste: v })}
                  />
                }
              />

              <SettingsRow
                title={zh ? "浮窗弹出位置" : "Popup Position"}
                description={
                  zh
                    ? "设置呼出剪贴板历史浮窗时的位置（多屏下始终出现在当前鼠标所在屏幕）。"
                    : "Choose where the clipboard popup opens (always on the monitor containing the cursor)."
                }
                right={
                  <AppleSegmented<ClipboardPopupPosition>
                    size="sm"
                    value={historyConfig.popup_position ?? "cursor"}
                    onChange={(v) => patchHistory({ popup_position: v })}
                    options={[
                      { value: "cursor", label: zh ? "跟随鼠标" : "At Cursor" },
                      { value: "center", label: zh ? "屏幕居中" : "Screen Center" },
                    ]}
                  />
                }
              />

              <SettingsRow
                title={zh ? "悬停自动预览" : "Hover Auto-Preview"}
                description={
                  zh
                    ? "开启后鼠标停留在条目上自动展开右侧预览；关闭后仅按键（→ / ⌘Y）或点击眼睛图标展开。"
                    : "Automatically show the side preview popover on hover; turn off for manual toggle only (→ / eye button)."
                }
                right={
                  <AppleSwitch
                    checked={historyConfig.hover_preview ?? true}
                    onChange={(v) => patchHistory({ hover_preview: v })}
                  />
                }
              />

              <SettingsRow
                title={zh ? "保留条数上限" : "History Limit"}
                description={
                  zh
                    ? "未置顶条目的最大保留数量，置顶条目永不自动过期。"
                    : "Maximum unpinned entries kept; pinned items never expire."
                }
                right={
                  <AppleSegmented<string>
                    size="sm"
                    value={String(historyConfig.max_entries)}
                    onChange={(v) => patchHistory({ max_entries: Number(v) })}
                    options={entryLimitOptions}
                  />
                }
              />

              <SettingsRow
                title={zh ? "图片与大内容空间上限" : "Media Storage Cap"}
                description={
                  zh
                    ? "限制本地缓存截图与大文本占用的磁盘空间。"
                    : "Maximum disk cache used by stored screenshots and large text blobs."
                }
                right={
                  <AppleSegmented<string>
                    size="sm"
                    value={String(historyConfig.max_blob_mb)}
                    onChange={(v) => patchHistory({ max_blob_mb: Number(v) })}
                    options={blobLimitOptions}
                  />
                }
              />

              <SettingsRow
                title={zh ? "重启后保留历史" : "Keep History Across Restarts"}
                description={
                  zh
                    ? "关闭后仅在内存中保留当前会话历史，服务退出即清空。"
                    : "When off, history stays in memory only and clears when the service exits."
                }
                right={
                  <AppleSwitch
                    checked={historyConfig.persist}
                    onChange={(v) => patchHistory({ persist: v })}
                  />
                }
              />

              <SettingsRow
                title={zh ? "清理历史记录" : "Clear History"}
                description={
                  stats
                    ? zh
                      ? `当前已保存 ${stats.total}${stats.total >= 500 ? "+" : ""} 条（其中 ${stats.pinned} 条已置顶）。`
                      : `${stats.total}${stats.total >= 500 ? "+" : ""} items stored (${stats.pinned} pinned).`
                    : zh
                    ? "清理本机保存的剪贴板历史缓存。"
                    : "Remove stored clipboard history on this computer."
                }
                right={
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      disabled={clearBusy}
                      onClick={() => void handleClear(false)}
                      className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] disabled:opacity-50 text-[11.5px] font-medium text-[var(--text-primary)] px-2.5 py-1 transition cursor-pointer"
                    >
                      {zh ? "清空非置顶" : "Clear Unpinned"}
                    </button>
                    {confirmClearAll ? (
                      <>
                        <button
                          type="button"
                          disabled={clearBusy}
                          onClick={() => void handleClear(true)}
                          className="inline-flex items-center gap-1 rounded-md bg-[var(--red)] hover:opacity-90 disabled:opacity-50 text-white text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                        >
                          {zh ? "确认清空全部" : "Confirm All"}
                        </button>
                        <button
                          type="button"
                          disabled={clearBusy}
                          onClick={() => setConfirmClearAll(false)}
                          className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] text-[var(--text-secondary)] px-2 py-1 cursor-pointer"
                        >
                          {zh ? "取消" : "Cancel"}
                        </button>
                      </>
                    ) : (
                      <button
                        type="button"
                        disabled={clearBusy}
                        onClick={() => setConfirmClearAll(true)}
                        className="inline-flex items-center gap-1 rounded-md bg-[var(--red-soft)] text-[var(--red)] hover:opacity-85 disabled:opacity-50 text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                      >
                        <Trash2 className="w-3 h-3" />
                        {zh ? "清空全部" : "Clear All"}
                      </button>
                    )}
                  </div>
                }
              />

              {/* Compact collapsible popup shortcut cheatsheet */}
              <div>
                <button
                  type="button"
                  onClick={() => setCheatsheetOpen((v) => !v)}
                  className="w-full flex items-center justify-between px-4 py-2.5 text-left hover:bg-[var(--bg-card-subtle)] transition cursor-pointer"
                >
                  <span className="text-[12px] font-medium text-[var(--text-secondary)]">
                    {zh ? "浮窗内快捷操作速查" : "Popup Keyboard Shortcuts"}
                  </span>
                  {cheatsheetOpen ? (
                    <ChevronDown className="w-3.5 h-3.5 text-[var(--text-tertiary)]" />
                  ) : (
                    <ChevronRight className="w-3.5 h-3.5 text-[var(--text-tertiary)]" />
                  )}
                </button>
                {cheatsheetOpen && (
                  <div className="px-4 pb-3 pt-1 grid grid-cols-2 sm:grid-cols-3 gap-2 bg-[var(--bg-card-subtle)] text-[11.5px]">
                    {[
                      {
                        label: zh ? "粘贴 / 复制" : "Paste / Copy",
                        keys: formatShortcutCombo(shortcuts.paste, platform),
                      },
                      {
                        label: zh ? "纯文本粘贴" : "Plain text",
                        keys: formatShortcutCombo(shortcuts.pastePlain, platform),
                      },
                      {
                        label: zh ? "快速粘贴 1–9" : "Quick slot 1–9",
                        keys: `${shortcuts.slotPrefix}1–9`,
                      },
                      {
                        label: zh ? "置顶 / 取消" : "Pin / Unpin",
                        keys: formatShortcutCombo(shortcuts.pin, platform),
                      },
                      {
                        label: zh ? "删除条目" : "Delete item",
                        keys: formatShortcutCombo(shortcuts.remove, platform),
                      },
                      {
                        label: zh ? "图片大图预览" : "Open image viewer",
                        keys: "Space",
                      },
                      {
                        label: zh ? "展开 / 收起气泡预览" : "Toggle popover preview",
                        keys: "→ / ←",
                      },
                    ].map((row) => (
                      <div
                        key={row.label}
                        className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] px-2.5 py-1.5"
                      >
                        <span className="text-[var(--text-secondary)] truncate">{row.label}</span>
                        <Kbd>{row.keys}</Kbd>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </>
          )}
        </SettingsGroup>
      </div>

      {/* 3. Privacy & Ignored Apps */}
      <div id="setting-clipboard-privacy" className={hl("setting-clipboard-privacy")}>
        <SettingsGroup
          title={t.clipboard.privacyTitle}
          action={
            !ignoredIsDefault ? (
              <button
                type="button"
                onClick={() =>
                  patchHistory({ ignored_apps: [...DEFAULT_IGNORED_CLIPBOARD_APPS] })
                }
                className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] px-2 py-0.5 cursor-pointer"
              >
                <RotateCcw className="w-3 h-3" />
                {zh ? "恢复默认" : "Reset Defaults"}
              </button>
            ) : undefined
          }
        >
          <div className="px-4 py-3 space-y-3">
            <div className="flex items-start gap-2.5">
              <span className="text-[var(--text-secondary)] shrink-0 mt-0.5">
                <Shield className="w-4 h-4" />
              </span>
              <div className="min-w-0">
                <div className="text-[13px] font-medium text-[var(--text-primary)] leading-snug">
                  {zh ? "自动忽略的应用" : "Ignored Applications"}
                </div>
                <p className="text-[11.5px] text-[var(--text-secondary)] mt-0.5 leading-snug">
                  {zh
                    ? "来自这些应用（按进程名或 Bundle ID 子串匹配）以及系统标记为敏感/临时的剪贴板内容，既不记入历史也不跨机同步。"
                    : "Copies from these apps (matched by process name or bundle ID) and OS concealed/transient pasteboard items are excluded from history and sync."}
                </p>
              </div>
            </div>

            {historyConfig.ignored_apps.length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {historyConfig.ignored_apps.map((app) => (
                  <span
                    key={app}
                    className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-input)] pl-2 pr-1 py-0.5 text-[11.5px] font-mono text-[var(--text-primary)]"
                  >
                    <span>{app}</span>
                    <button
                      type="button"
                      onClick={() => handleRemoveIgnoredApp(app)}
                      aria-label={zh ? `移除 ${app}` : `Remove ${app}`}
                      className="rounded p-0.5 text-[var(--text-tertiary)] hover:text-[var(--text-primary)] hover:bg-black/5 dark:hover:bg-white/10 transition cursor-pointer"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  </span>
                ))}
              </div>
            )}

            <div className="flex items-center gap-2">
              <input
                type="text"
                value={newAppInput}
                onChange={(e) => setNewAppInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    handleAddIgnoredApp();
                  }
                }}
                placeholder={
                  zh
                    ? "输入应用关键词，如 keepassxc、com.agilebits.onepassword"
                    : "App keyword, e.g. keepassxc, com.agilebits.onepassword"
                }
                className="flex-1 rounded-lg bg-[var(--bg-input)] border border-[var(--border-hairline)] focus:border-[var(--accent)] px-2.5 py-1.5 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-tertiary)] focus:outline-none"
              />
              <button
                type="button"
                disabled={!newAppInput.trim()}
                onClick={handleAddIgnoredApp}
                className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] disabled:opacity-40 text-[12px] font-medium text-[var(--text-primary)] px-3 py-1.5 transition cursor-pointer"
              >
                <Plus className="w-3.5 h-3.5" />
                {zh ? "添加" : "Add"}
              </button>
            </div>
          </div>
        </SettingsGroup>
      </div>
    </div>
  );
};
