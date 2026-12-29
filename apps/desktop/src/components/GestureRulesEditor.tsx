import React, { useEffect, useState } from "react";
import { Radio } from "lucide-react";
import type { Locale } from "../i18n";
import type { ChordSpec, GestureAction, GestureRuleConfig, GestureTrigger, OsKind } from "../types";
import { browserCodeToKeyCode, formatChord, MODIFIER_BROWSER_CODES } from "../utils/keys";
import { Kbd } from "./AppleControls";

interface GestureRulesEditorProps {
  locale: Locale;
  localOs?: OsKind;
  rules: GestureRuleConfig;
  onChange: (next: GestureRuleConfig) => void;
}

const TRIGGERS: Array<{
  id: GestureTrigger;
  zh: string;
  en: string;
  defaultZh: string;
  defaultEn: string;
}> = [
  { id: "swipe-left", zh: "三指左滑", en: "3-Finger Swipe Left", defaultZh: "切下一桌面", defaultEn: "Next Space / Desktop" },
  { id: "swipe-right", zh: "三指右滑", en: "3-Finger Swipe Right", defaultZh: "切上一桌面", defaultEn: "Prev Space / Desktop" },
  { id: "swipe-up", zh: "三指上滑", en: "3-Finger Swipe Up", defaultZh: "调度中心 / 任务视图", defaultEn: "Mission Control / Task View" },
  { id: "swipe-down", zh: "三指下滑", en: "3-Finger Swipe Down", defaultZh: "App Exposé", defaultEn: "App Exposé" },
  { id: "show-desktop", zh: "四指张开", en: "4-Finger Spread", defaultZh: "显示桌面", defaultEn: "Show Desktop" },
  { id: "launchpad", zh: "四指捏合", en: "4-Finger Pinch", defaultZh: "启动台 / 开始菜单", defaultEn: "Launchpad / Start" },
  { id: "look-up", zh: "三指轻点", en: "3-Finger Tap", defaultZh: "查询 (⌃⌘D)", defaultEn: "Look Up (⌃⌘D)" },
  { id: "notification-center", zh: "右缘左滑", en: "Right-Edge Swipe Left", defaultZh: "通知中心", defaultEn: "Notification Center" },
  { id: "smart-magnify", zh: "双指轻点两下", en: "2-Finger Double-Tap", defaultZh: "智能缩放", defaultEn: "Smart Zoom" },
];

export const GestureRulesEditor: React.FC<GestureRulesEditorProps> = ({
  locale,
  localOs = "MacOS",
  rules,
  onChange,
}) => {
  const zh = locale === "zh";
  const [recordingTrigger, setRecordingTrigger] = useState<GestureTrigger | null>(null);
  const [pendingNewChordTrigger, setPendingNewChordTrigger] = useState<GestureTrigger | null>(null);

  useEffect(() => {
    if (!recordingTrigger) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        setRecordingTrigger(null);
        setPendingNewChordTrigger(null);
        return;
      }
      if (MODIFIER_BROWSER_CODES.has(e.code)) {
        return;
      }
      const key = browserCodeToKeyCode(e.code);
      if (!key) return;
      const chord: ChordSpec = {
        mods: {
          ctrl: e.ctrlKey,
          alt: e.altKey,
          shift: e.shiftKey,
          super_key: e.metaKey,
        },
        key,
      };
      onChange({
        mappings: {
          ...rules.mappings,
          [recordingTrigger]: { kind: "chord", chord },
        },
      });
      setRecordingTrigger(null);
      setPendingNewChordTrigger(null);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [recordingTrigger, rules, onChange]);

  const setMode = (trigger: GestureTrigger, mode: "default" | "disabled" | "chord") => {
    const next = { ...rules.mappings };
    if (mode === "default") {
      delete next[trigger];
      setRecordingTrigger((cur) => (cur === trigger ? null : cur));
      setPendingNewChordTrigger((cur) => (cur === trigger ? null : cur));
      onChange({ mappings: next });
      return;
    }
    if (mode === "disabled") {
      next[trigger] = { kind: "disabled" };
      setRecordingTrigger((cur) => (cur === trigger ? null : cur));
      setPendingNewChordTrigger((cur) => (cur === trigger ? null : cur));
      onChange({ mappings: next });
      return;
    }
    const existing = next[trigger];
    if (existing?.kind === "chord") return;
    // Wait for actual key recording before persisting so Esc cleanly cancels without leaving a bogus chord.
    setPendingNewChordTrigger(trigger);
    setRecordingTrigger(trigger);
  };

  return (
    <div className="divide-y divide-[var(--border-hairline)]">
      {TRIGGERS.map((item) => {
        const storedAction: GestureAction = rules.mappings[item.id] ?? { kind: "default" };
        const isRecording = recordingTrigger === item.id;
        const isPendingChord = pendingNewChordTrigger === item.id && isRecording;
        const selectValue = isPendingChord ? "chord" : storedAction.kind;
        return (
          <div
            key={item.id}
            className="flex flex-wrap items-center justify-between gap-2 px-4 py-2 text-[12px]"
          >
            <div className="min-w-0">
              <span className="font-medium text-[var(--text-primary)]">
                {zh ? item.zh : item.en}
              </span>
              <span className="text-[11px] text-[var(--text-tertiary)] ml-2">
                {zh ? item.defaultZh : item.defaultEn}
              </span>
            </div>

            <div className="flex items-center gap-2 shrink-0">
              {(storedAction.kind === "chord" || isPendingChord) && (
                <button
                  type="button"
                  onClick={() => {
                    if (isRecording) {
                      setRecordingTrigger(null);
                      setPendingNewChordTrigger(null);
                    } else {
                      setPendingNewChordTrigger(null);
                      setRecordingTrigger(item.id);
                    }
                  }}
                  className={`inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-[11px] font-medium cursor-pointer transition ${
                    isRecording
                      ? "border-[var(--red)] bg-[var(--red-soft)] text-[var(--red)]"
                      : "border-[var(--border-strong)] bg-[var(--bg-card)] text-[var(--text-primary)] hover:border-[var(--accent)]"
                  }`}
                >
                  <Radio className="w-3 h-3" />
                  {isRecording ? (
                    <span>{zh ? "请按键（Esc 取消）…" : "Press keys (Esc)…"}</span>
                  ) : storedAction.kind === "chord" ? (
                    <Kbd active>{formatChord(storedAction.chord, localOs)}</Kbd>
                  ) : null}
                </button>
              )}

              <select
                aria-label={zh ? item.zh : item.en}
                value={selectValue}
                onChange={(e) =>
                  setMode(item.id, e.target.value as "default" | "disabled" | "chord")
                }
                className="rounded-md border border-[var(--border-strong)] bg-[var(--bg-card)] px-2 py-1 text-[11.5px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)] cursor-pointer"
              >
                <option value="default">{zh ? "默认动作" : "Default"}</option>
                <option value="chord">{zh ? "自定义快捷键" : "Custom Shortcut"}</option>
                <option value="disabled">{zh ? "禁用" : "Disabled"}</option>
              </select>
            </div>
          </div>
        );
      })}
    </div>
  );
};
