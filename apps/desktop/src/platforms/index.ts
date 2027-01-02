import type { OsKind } from "../types";

export type DesktopPlatform = "macos" | "windows" | "linux";

/** Detects the host desktop platform for native keyboard hints and window surface styling. */
export function detectDesktopPlatform(osHint?: OsKind | null): DesktopPlatform {
  if (osHint === "MacOS") return "macos";
  if (osHint === "Windows") return "windows";
  if (typeof navigator !== "undefined") {
    const ua = `${navigator.platform ?? ""} ${navigator.userAgent ?? ""}`.toLowerCase();
    if (ua.includes("mac")) return "macos";
    if (ua.includes("win")) return "windows";
  }
  return "linux";
}

export interface PlatformShortcutLabels {
  primaryMod: string;
  altMod: string;
  shiftMod: string;
  enter: string;
  backspace: string;
  paste: string[];
  pastePlain: string[];
  pin: string[];
  remove: string[];
  slotPrefix: string;
  openClipboard: string[];
}

export function platformShortcuts(platform: DesktopPlatform): PlatformShortcutLabels {
  if (platform === "macos") {
    return {
      primaryMod: "⌘",
      altMod: "⌥",
      shiftMod: "⇧",
      enter: "⏎",
      backspace: "⌫",
      paste: ["⏎"],
      pastePlain: ["⇧", "⏎"],
      pin: ["⌥", "P"],
      remove: ["⌥", "⌫"],
      slotPrefix: "⌘",
      openClipboard: ["⇧", "⌘", "V"],
    };
  }
  return {
    primaryMod: "Ctrl",
    altMod: "Alt",
    shiftMod: "Shift",
    enter: "Enter",
    backspace: "Del",
    paste: ["Enter"],
    pastePlain: ["Shift", "Enter"],
    pin: ["Alt", "P"],
    remove: ["Alt", "Del"],
    slotPrefix: "Alt+",
    openClipboard: ["Ctrl", "Shift", "V"],
  };
}

export interface PlatformSurfaceTokens {
  popupFrameClass: string;
  rowRadiusClass: string;
  pillRadiusClass: string;
  keycapClass: string;
}

/** Platform-adapted geometry & native translucent glass surface tokens (ADR-004). */
export function platformSurfaceTokens(platform: DesktopPlatform): PlatformSurfaceTokens {
  if (platform === "macos") {
    return {
      popupFrameClass:
        "rounded-[12px] border border-black/12 dark:border-white/16 bg-white/62 dark:bg-[#1e1e22]/68",
      rowRadiusClass: "rounded-[6px]",
      pillRadiusClass: "rounded-full",
      keycapClass:
        "inline-flex items-center justify-center min-w-[16px] h-[16px] px-1 rounded-[4px] text-[10px] font-medium leading-none border border-black/12 dark:border-white/15 bg-black/[0.05] dark:bg-white/[0.08] text-[var(--text-secondary)]",
    };
  }
  return {
    popupFrameClass:
      "rounded-[8px] border border-black/14 dark:border-white/16 bg-white/74 dark:bg-[#1b1b1f]/78",
    rowRadiusClass: "rounded-[5px]",
    pillRadiusClass: "rounded-[5px]",
    keycapClass:
      "inline-flex items-center justify-center min-w-[18px] h-[16px] px-1 rounded-[3px] text-[10px] font-medium leading-none border border-black/12 dark:border-white/15 bg-black/[0.05] dark:bg-white/[0.08] text-[var(--text-secondary)]",
  };
}

export function formatShortcutCombo(keys: string[], platform: DesktopPlatform): string {
  return platform === "macos" ? keys.join("") : keys.join("+");
}

export function isMacSlotKey(e: KeyboardEvent, platform: DesktopPlatform): boolean {
  if (platform === "macos") {
    return e.metaKey && !e.ctrlKey && !e.altKey;
  }
  return e.altKey && !e.ctrlKey && !e.metaKey;
}
