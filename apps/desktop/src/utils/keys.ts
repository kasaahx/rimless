import { useEffect } from "react";
import type { ChordSpec, HotkeyBinding, ModMask, OsKind } from "../types";

export const MODIFIER_BROWSER_CODES = new Set([
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
]);

/** Valid `rimless_proto::KeyCode` names accepted by the Rust daemon serde schema. */
export const VALID_KEY_CODES = new Set([
  // Letters
  "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ",
  "KeyK", "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT",
  "KeyU", "KeyV", "KeyW", "KeyX", "KeyY", "KeyZ",
  // Digits
  "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9",
  // Function keys
  "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
  "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
  // Punctuation & symbols
  "Minus", "Equal", "BracketLeft", "BracketRight", "Backslash", "Semicolon", "Quote",
  "Backquote", "Comma", "Period", "Slash", "IntlBackslash",
  // Whitespace & editing
  "Enter", "Tab", "Space", "Backspace", "Escape", "Delete", "Insert",
  "Home", "End", "PageUp", "PageDown",
  // Arrows
  "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
  // Locks & system
  "CapsLock", "NumLock", "ScrollLock", "PrintScreen", "Pause", "ContextMenu",
  // Modifiers
  "ControlLeft", "ControlRight", "AltLeft", "AltRight",
  "ShiftLeft", "ShiftRight", "SuperLeft", "SuperRight",
  // Numpad
  "Numpad0", "Numpad1", "Numpad2", "Numpad3", "Numpad4",
  "Numpad5", "Numpad6", "Numpad7", "Numpad8", "Numpad9",
  "NumpadAdd", "NumpadSubtract", "NumpadMultiply", "NumpadDivide",
  "NumpadDecimal", "NumpadEnter", "NumpadEqual",
  // Media
  "AudioVolumeUp", "AudioVolumeDown", "AudioVolumeMute",
  "MediaPlayPause", "MediaStop", "MediaTrackNext", "MediaTrackPrevious",
]);

export const QUICK_RULE_IDS = new Set([
  "ime-mac-capslock-to-win-shift",
  "ime-mac-ctrl-space-to-win-space",
  "quit-cmd-q-to-alt-f4",
  "launcher-cmd-space-to-alt-space",
  "switch-win-alt-tab-to-mac-cmd-tab",
]);

export function browserCodeToKeyCode(code: string): string | null {
  const mapped =
    code === "MetaLeft"
      ? "SuperLeft"
      : code === "MetaRight"
      ? "SuperRight"
      : code;
  return VALID_KEY_CODES.has(mapped) ? mapped : null;
}

export function isFunctionKeyCode(code: string): boolean {
  return /^F([1-9]|1\d|2[0-4])$/.test(code) || code === "Pause" || code === "ScrollLock" || code === "PrintScreen";
}

export function isValidGlobalHotkey(binding: HotkeyBinding): boolean {
  if (!VALID_KEY_CODES.has(binding.key)) return false;
  if (
    binding.key === "ControlLeft" ||
    binding.key === "ControlRight" ||
    binding.key === "AltLeft" ||
    binding.key === "AltRight" ||
    binding.key === "ShiftLeft" ||
    binding.key === "ShiftRight" ||
    binding.key === "SuperLeft" ||
    binding.key === "SuperRight"
  ) {
    return false;
  }
  const hasMod = binding.ctrl || binding.alt || binding.shift || binding.super_key;
  return hasMod || isFunctionKeyCode(binding.key);
}

export function hotkeysEqual(a: HotkeyBinding, b: HotkeyBinding): boolean {
  return (
    a.ctrl === b.ctrl &&
    a.alt === b.alt &&
    a.shift === b.shift &&
    a.super_key === b.super_key &&
    a.key === b.key
  );
}

function shortKeyLabel(key: string): string {
  return key.replace(/^Key/, "").replace(/^Digit/, "");
}

export function formatHotkey(b: HotkeyBinding, localOs: OsKind = "MacOS"): string {
  const isMac = localOs === "MacOS";
  const parts: string[] = [];
  if (b.ctrl) parts.push(isMac ? "⌃" : "Ctrl");
  if (b.alt) parts.push(isMac ? "⌥" : "Alt");
  if (b.shift) parts.push(isMac ? "⇧" : "Shift");
  if (b.super_key) parts.push(isMac ? "⌘" : "Win");
  parts.push(shortKeyLabel(b.key));
  return isMac ? parts.join(" ") : parts.join("+");
}

export function formatChord(chord: ChordSpec, localOs: OsKind = "MacOS"): string {
  const isMac = localOs === "MacOS";
  const parts: string[] = [];
  if (chord.mods.ctrl) parts.push(isMac ? "⌃" : "Ctrl");
  if (chord.mods.alt) parts.push(isMac ? "⌥" : "Alt");
  if (chord.mods.shift) parts.push(isMac ? "⇧" : "Shift");
  if (chord.mods.super_key) parts.push(isMac ? "⌘" : "Win");
  parts.push(shortKeyLabel(chord.key));
  return isMac ? parts.join(" ") : parts.join("+");
}

export function isPlainTypingKey(code: string | null | undefined): boolean {
  return Boolean(code && /^(Key[A-Z]|Digit[0-9]|Numpad[0-9])$/.test(code));
}

export function displayKeyLabel(code: string, os?: OsKind): string {
  const altLeft = os === "MacOS" ? "L-Opt" : os === "Windows" ? "L-Alt" : "L-Alt/Opt";
  const altRight = os === "MacOS" ? "R-Opt" : os === "Windows" ? "R-Alt" : "R-Alt/Opt";
  const superLeft = os === "MacOS" ? "L-Cmd" : os === "Windows" ? "L-Win" : "L-Cmd/Win";
  const superRight = os === "MacOS" ? "R-Cmd" : os === "Windows" ? "R-Win" : "R-Cmd/Win";
  return code
    .replace(/^Key/, "")
    .replace(/^Digit/, "")
    .replace(/^ControlLeft$/, "L-Ctrl")
    .replace(/^ControlRight$/, "R-Ctrl")
    .replace(/^AltLeft$/, altLeft)
    .replace(/^AltRight$/, altRight)
    .replace(/^SuperLeft$/, superLeft)
    .replace(/^SuperRight$/, superRight)
    .replace(/^ShiftLeft$/, "L-Shift")
    .replace(/^ShiftRight$/, "R-Shift");
}

export interface KeyComboCapture {
  mods: ModMask;
  key: string;
}

/** Captures a single non-modifier keystroke (+ held modifiers) while `active` is true; bare Esc cancels. */
export function useKeyComboRecorder(opts: {
  active: boolean;
  onCapture: (combo: KeyComboCapture) => void;
  onCancel: () => void;
  onUnsupported?: () => void;
}): void {
  const { active, onCapture, onCancel, onUnsupported } = opts;
  useEffect(() => {
    if (!active) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        onCancel();
        return;
      }
      if (MODIFIER_BROWSER_CODES.has(e.code)) return;
      const key = browserCodeToKeyCode(e.code);
      if (!key) {
        onUnsupported?.();
        return;
      }
      onCapture({
        mods: {
          ctrl: e.ctrlKey,
          alt: e.altKey,
          shift: e.shiftKey,
          super_key: e.metaKey,
        },
        key,
      });
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [active, onCapture, onCancel, onUnsupported]);
}
