import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Copy, Eye, EyeOff, Folder, Image as ImageIcon, Pin, Search, Trash2, X } from "lucide-react";
import {
  clearClipboardHistory,
  deleteClipboardEntry,
  fetchStatus,
  getClipboardHistory,
  hideClipboardPopup,
  hideClipboardPreview,
  isTauriRuntime,
  openClipboardImage,
  pasteClipboardEntry,
  pinClipboardEntry,
  readClipboardImageDataUrl,
  resizeClipboardPopup,
  showClipboardPreview,
} from "../api";
import {
  detectDesktopPlatform,
  formatShortcutCombo,
  isMacSlotKey,
  platformShortcuts,
  platformSurfaceTokens,
} from "../platforms";
import type { ClipboardEntrySummary, OsKind } from "../types";

type FilterValue =
  | { type: "all" }
  | { type: "pinned" }
  | { type: "image" }
  | { type: "host"; hostId: string; hostName: string };

interface HostTab {
  hostId: string;
  hostName: string;
}

const HOVER_PREVIEW_DELAY_MS = 240;

const DEMO_ENTRIES: ClipboardEntrySummary[] = [
  {
    id: 4,
    kind: "text",
    preview: "cargo clippy --workspace --all-targets -- -D warnings",
    char_count: 52,
    line_count: 1,
    byte_size: 52,
    source_host_id: "mac",
    source_host_name: "MacPro",
    source_os: "MacOS",
    source_app: "com.apple.Terminal",
    pinned: true,
    pin_slot: 1,
    copy_count: 3,
    created_at_ms: Date.now() - 12_000,
    updated_at_ms: Date.now() - 12_000,
  },
  {
    id: 3,
    kind: "text",
    preview: '{"status":"ok","peer":"CCPC","rtt_ms":1.4}',
    char_count: 42,
    line_count: 1,
    byte_size: 42,
    source_host_id: "win",
    source_host_name: "CCPC",
    source_os: "Windows",
    source_app: "Code.exe",
    pinned: false,
    pin_slot: null,
    copy_count: 1,
    created_at_ms: Date.now() - 95_000,
    updated_at_ms: Date.now() - 95_000,
  },
  {
    id: 2,
    kind: "text",
    preview: "#0A84FF",
    char_count: 7,
    line_count: 1,
    color_hex: "#0A84FF",
    byte_size: 7,
    source_host_id: "mac",
    source_host_name: "MacPro",
    source_os: "MacOS",
    source_app: "com.figma.Desktop",
    pinned: false,
    pin_slot: null,
    copy_count: 1,
    created_at_ms: Date.now() - 600_000,
    updated_at_ms: Date.now() - 600_000,
  },
];

function filterKey(f: FilterValue): string {
  return f.type === "host" ? `host:${f.hostId}` : f.type;
}

export default function ClipboardPopup() {
  const [hostOs, setHostOs] = useState<OsKind | null>(null);
  const [localHostId, setLocalHostId] = useState<string | null>(null);
  const [zh, setZh] = useState<boolean>(() =>
    typeof navigator !== "undefined" ? navigator.language.toLowerCase().startsWith("zh") : true
  );
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<FilterValue>({ type: "all" });
  const [hosts, setHosts] = useState<HostTab[]>([]);
  const [items, setItems] = useState<ClipboardEntrySummary[]>([]);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [previewVisible, setPreviewVisible] = useState(false);
  const [thumbMap, setThumbMap] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState(false);

  const searchRef = useRef<HTMLInputElement | null>(null);
  const headerRef = useRef<HTMLDivElement | null>(null);
  const tabsRef = useRef<HTMLDivElement | null>(null);
  const listContentRef = useRef<HTMLDivElement | null>(null);
  const footerRef = useRef<HTMLDivElement | null>(null);
  const lastHeightRef = useRef<number>(0);
  const itemRefs = useRef<Map<number, HTMLButtonElement>>(new Map());
  const thumbInFlightRef = useRef<Set<string>>(new Set());
  const hoverTimerRef = useRef<number | null>(null);
  const followUpTimerRef = useRef<number | null>(null);
  const lastOpenedAtRef = useRef(0);
  const lastMetaSyncAtRef = useRef(0);
  const skipNextFilterEffectRef = useRef(false);
  const queryRef = useRef(query);
  const filterRef = useRef(filter);
  const previewVisibleRef = useRef(previewVisible);
  const hoverPreviewEnabledRef = useRef(true);
  const fetchSeqRef = useRef(0);

  queryRef.current = query;
  filterRef.current = filter;
  previewVisibleRef.current = previewVisible;

  const platform = useMemo(() => detectDesktopPlatform(hostOs), [hostOs]);
  const shortcuts = useMemo(() => platformShortcuts(platform), [platform]);
  const surface = useMemo(() => platformSurfaceTokens(platform), [platform]);

  const cancelHoverTimer = useCallback(() => {
    if (hoverTimerRef.current != null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
  }, []);

  const closePreview = useCallback(() => {
    cancelHoverTimer();
    setPreviewVisible(false);
    void hideClipboardPreview();
  }, [cancelHoverTimer]);

  const openPreviewForItem = useCallback((entry: ClipboardEntrySummary) => {
    const node = itemRefs.current.get(entry.id);
    const rowTop = node ? node.getBoundingClientRect().top : 96;
    setPreviewVisible(true);
    void showClipboardPreview(entry.id, rowTop);
  }, []);

  // Build ordered tabs: 全部 -> 置顶 -> 图片 -> 本机 -> 其他主机按名称排序
  const allTabs = useMemo<FilterValue[]>(() => {
    const base: FilterValue[] = [{ type: "all" }, { type: "pinned" }, { type: "image" }];
    const sortedHosts = [...hosts].sort((a, b) => {
      if (localHostId) {
        if (a.hostId === localHostId && b.hostId !== localHostId) return -1;
        if (b.hostId === localHostId && a.hostId !== localHostId) return 1;
      }
      return a.hostName.localeCompare(b.hostName, undefined, { sensitivity: "base" });
    });
    for (const h of sortedHosts) {
      base.push({ type: "host", hostId: h.hostId, hostName: h.hostName });
    }
    return base;
  }, [hosts, localHostId]);

  const mergeHostsFromEntries = useCallback((entries: ClipboardEntrySummary[]) => {
    setHosts((prev) => {
      const map = new Map<string, string>();
      for (const h of prev) map.set(h.hostId, h.hostName);
      let changed = false;
      for (const e of entries) {
        if (!e.source_host_id) continue;
        const name = e.source_host_name || e.source_host_id;
        if (map.get(e.source_host_id) !== name) {
          map.set(e.source_host_id, name);
          changed = true;
        }
      }
      if (!changed) return prev;
      return Array.from(map.entries()).map(([hostId, hostName]) => ({ hostId, hostName }));
    });
  }, []);

  const applyThemeAndHosts = useCallback(async () => {
    if (!isTauriRuntime()) {
      const dark = window.matchMedia?.("(prefers-color-scheme: dark)").matches;
      document.documentElement.classList.toggle("dark", Boolean(dark));
      setLocalHostId("mac");
      setHosts([
        { hostId: "mac", hostName: "MacPro" },
        { hostId: "win", hostName: "CCPC" },
      ]);
      return;
    }
    try {
      const reply = await fetchStatus();
      const snap = reply.snapshot;
      if (!snap) return;
      setHostOs(snap.os);
      if (snap.host_id) setLocalHostId(snap.host_id);
      hoverPreviewEnabledRef.current = snap.clipboard_history?.hover_preview ?? true;
      if (snap.ui?.locale === "zh") setZh(true);
      else if (snap.ui?.locale === "en") setZh(false);
      const theme = snap.ui?.theme ?? "auto";
      const dark =
        theme === "dark" ||
        (theme === "auto" && window.matchMedia?.("(prefers-color-scheme: dark)").matches);
      document.documentElement.classList.toggle("dark", Boolean(dark));

      // Seed known hosts from daemon snapshot (self + connected + known peers).
      const hostMap = new Map<string, string>();
      if (snap.host_id) {
        hostMap.set(snap.host_id, snap.host_name || snap.host_id);
      }
      for (const p of snap.peers ?? []) {
        hostMap.set(p.host_id, p.host_name || p.host_id);
      }
      for (const kp of snap.known_peers ?? []) {
        if (kp.trusted && !hostMap.has(kp.host_id)) {
          hostMap.set(kp.host_id, kp.host_name || kp.host_id);
        }
      }
      setHosts((prev) => {
        for (const h of prev) {
          if (!hostMap.has(h.hostId)) hostMap.set(h.hostId, h.hostName);
        }
        return Array.from(hostMap.entries()).map(([hostId, hostName]) => ({ hostId, hostName }));
      });
    } catch {
      // Keep current state if daemon is briefly restarting.
    }
  }, []);

  const loadHistory = useCallback(
    async (q: string, activeFilter: FilterValue, silent = false) => {
      const seq = ++fetchSeqRef.current;
      if (!isTauriRuntime()) {
        const lower = q.trim().toLowerCase();
        const filtered = DEMO_ENTRIES.filter((entry) => {
          if (activeFilter.type === "pinned" && !entry.pinned) return false;
          if (activeFilter.type === "image" && entry.kind !== "image") return false;
          if (activeFilter.type === "host" && entry.source_host_id !== activeFilter.hostId) {
            return false;
          }
          return !lower || entry.preview.toLowerCase().includes(lower);
        });
        setItems(filtered);
        setSelectedIndex(0);
        return;
      }

      if (!silent) setLoading(true);
      try {
        const reply = await getClipboardHistory({
          query: q.trim() || null,
          kind: activeFilter.type === "image" ? "image" : null,
          sourceHostId: activeFilter.type === "host" ? activeFilter.hostId : null,
          pinnedOnly: activeFilter.type === "pinned",
          limit: 100,
        });
        if (seq !== fetchSeqRef.current) return;
        const list = reply.clipboard_history ?? [];
        setItems(list);
        mergeHostsFromEntries(list);
        setSelectedIndex((prev) => (list.length === 0 ? 0 : Math.min(prev, list.length - 1)));
      } catch {
        if (seq === fetchSeqRef.current && !silent) setItems([]);
      } finally {
        if (seq === fetchSeqRef.current && !silent) setLoading(false);
      }
    },
    [mergeHostsFromEntries]
  );

  // Lazily load inline thumbnails for the first visible image entries (Maccy-style inline rows).
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let loaded = 0;
    for (const item of items) {
      if (item.kind !== "image" || !item.blob_path) continue;
      if (++loaded > 16) break;
      const path = item.blob_path;
      if (thumbMap[path] || thumbInFlightRef.current.has(path)) continue;
      thumbInFlightRef.current.add(path);
      void readClipboardImageDataUrl(path)
        .then((url) => {
          setThumbMap((prev) => (prev[path] ? prev : { ...prev, [path]: url }));
        })
        .catch(() => {})
        .finally(() => {
          thumbInFlightRef.current.delete(path);
        });
    }
  }, [items, thumbMap]);

  const handlePopupOpened = useCallback(() => {
    const now = Date.now();
    lastOpenedAtRef.current = now;
    closePreview();
    if (followUpTimerRef.current != null) {
      window.clearTimeout(followUpTimerRef.current);
      followUpTimerRef.current = null;
    }
    const allFilter: FilterValue = { type: "all" };
    if (queryRef.current !== "" || filterRef.current.type !== "all") {
      skipNextFilterEffectRef.current = true;
      setQuery("");
      setFilter(allFilter);
    }
    setSelectedIndex(0);
    // Keep existing rows painted immediately and refresh silently in ~2ms (zero flicker).
    void loadHistory("", allFilter, true);
    if (now - lastMetaSyncAtRef.current > 10_000) {
      lastMetaSyncAtRef.current = now;
      void applyThemeAndHosts();
    }
    // Catch copies made milliseconds before invoking the popup hotkey.
    followUpTimerRef.current = window.setTimeout(() => {
      if (queryRef.current === "" && filterRef.current.type === "all") {
        void loadHistory("", allFilter, true);
      }
    }, 260);
    requestAnimationFrame(() => {
      searchRef.current?.focus();
      searchRef.current?.select();
    });
  }, [applyThemeAndHosts, closePreview, loadHistory]);

  useEffect(() => {
    document.documentElement.classList.add("popup-transparent");
    lastMetaSyncAtRef.current = Date.now();
    void applyThemeAndHosts();
    void loadHistory("", { type: "all" }, true);
    requestAnimationFrame(() => searchRef.current?.focus());

    const onWindowFocus = () => {
      if (Date.now() - lastOpenedAtRef.current > 250) {
        void loadHistory(queryRef.current, filterRef.current, true);
      }
      requestAnimationFrame(() => searchRef.current?.focus());
    };
    const onWindowBlur = () => {
      cancelHoverTimer();
    };
    window.addEventListener("focus", onWindowFocus);
    window.addEventListener("blur", onWindowBlur);

    let unlistenOpened: (() => void) | undefined;
    let unlistenHidden: (() => void) | undefined;
    let unlistenConfig: (() => void) | undefined;
    if (isTauriRuntime()) {
      void listen("clipboard-popup-opened", handlePopupOpened).then((fn) => {
        unlistenOpened = fn;
      });
      void listen("clipboard-popup-hidden", () => {
        cancelHoverTimer();
        setPreviewVisible(false);
      }).then((fn) => {
        unlistenHidden = fn;
      });
      void listen<{ hover_preview?: boolean }>("clipboard-config-updated", (event) => {
        if (typeof event.payload?.hover_preview === "boolean") {
          hoverPreviewEnabledRef.current = event.payload.hover_preview;
          if (!event.payload.hover_preview) cancelHoverTimer();
        }
      }).then((fn) => {
        unlistenConfig = fn;
      });
    }

    return () => {
      document.documentElement.classList.remove("popup-transparent");
      cancelHoverTimer();
      if (followUpTimerRef.current != null) {
        window.clearTimeout(followUpTimerRef.current);
      }
      window.removeEventListener("focus", onWindowFocus);
      window.removeEventListener("blur", onWindowBlur);
      unlistenOpened?.();
      unlistenHidden?.();
      unlistenConfig?.();
    };
  }, [applyThemeAndHosts, cancelHoverTimer, handlePopupOpened, loadHistory]);

  // Debounced search & filter refresh.
  useEffect(() => {
    if (skipNextFilterEffectRef.current) {
      skipNextFilterEffectRef.current = false;
      return;
    }
    const timer = window.setTimeout(() => {
      void loadHistory(query, filter, true);
    }, 25);
    return () => window.clearTimeout(timer);
  }, [query, filter, loadHistory]);

  const selected = items[selectedIndex] ?? null;

  // Maccy-style dynamic auto-height: keep the top search bar anchored and shrink/grow the
  // bottom edge snugly to fit visible rows (clamped cleanly to 152..468 logical px).
  useLayoutEffect(() => {
    if (!isTauriRuntime()) return;
    const headerH = headerRef.current?.offsetHeight ?? 40;
    const tabsH = tabsRef.current?.offsetHeight ?? 28;
    const listH = listContentRef.current?.offsetHeight ?? 68;
    const footerH = footerRef.current?.offsetHeight ?? 32;
    const desired = Math.max(
      152,
      Math.min(468, Math.ceil(headerH + tabsH + listH + 10 + footerH))
    );
    if (desired !== lastHeightRef.current) {
      lastHeightRef.current = desired;
      void resizeClipboardPopup(desired);
    }
  }, [items, thumbMap, loading, allTabs.length]);

  useEffect(() => {
    if (!selected) return;
    const node = itemRefs.current.get(selected.id);
    node?.scrollIntoView({ block: "nearest" });
    if (previewVisibleRef.current) {
      openPreviewForItem(selected);
    }
  }, [openPreviewForItem, selected]);

  const executePaste = useCallback(
    async (entry: ClipboardEntrySummary, plainTextOnly: boolean) => {
      closePreview();
      if (!isTauriRuntime()) return;
      await hideClipboardPopup(true);
      try {
        await pasteClipboardEntry(entry.id, {
          plainTextOnly,
          triggerPaste: null,
        });
      } catch {
        // Ignore transient IPC errors after hide.
      }
    },
    [closePreview]
  );

  const handleTogglePin = useCallback(
    async (entry: ClipboardEntrySummary) => {
      if (!isTauriRuntime()) return;
      await pinClipboardEntry(entry.id, !entry.pinned);
      await loadHistory(query, filter, true);
    },
    [filter, loadHistory, query]
  );

  const handleDelete = useCallback(
    async (entry: ClipboardEntrySummary) => {
      if (!isTauriRuntime()) return;
      await deleteClipboardEntry(entry.id);
      await loadHistory(query, filter, true);
    },
    [filter, loadHistory, query]
  );

  const handleClearUnpinned = useCallback(async () => {
    closePreview();
    if (!isTauriRuntime()) return;
    await clearClipboardHistory(false);
    await loadHistory(query, filter, true);
  }, [closePreview, filter, loadHistory, query]);

  const openExternalImage = useCallback(
    async (entry: ClipboardEntrySummary) => {
      if (entry.kind !== "image" || !entry.blob_path) return;
      closePreview();
      if (!isTauriRuntime()) return;
      await hideClipboardPopup(false);
      try {
        await openClipboardImage(entry.blob_path);
      } catch {
        // Ignore transient OS open errors after hide.
      }
    },
    [closePreview]
  );

  const togglePreviewManual = useCallback(() => {
    cancelHoverTimer();
    if (previewVisible) {
      closePreview();
    } else if (selected) {
      openPreviewForItem(selected);
    }
  }, [cancelHoverTimer, closePreview, openPreviewForItem, previewVisible, selected]);

  const scheduleHoverPreview = useCallback(
    (entry: ClipboardEntrySummary) => {
      cancelHoverTimer();
      if (previewVisibleRef.current) {
        openPreviewForItem(entry);
        return;
      }
      if (!hoverPreviewEnabledRef.current) return;
      hoverTimerRef.current = window.setTimeout(() => {
        openPreviewForItem(entry);
      }, HOVER_PREVIEW_DELAY_MS);
    },
    [cancelHoverTimer, openPreviewForItem]
  );

  // Full keyboard navigation (Maccy ergonomics).
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing) return;

      if (e.key === "Escape") {
        e.preventDefault();
        cancelHoverTimer();
        if (previewVisible) {
          closePreview();
        } else if (query.trim().length > 0) {
          setQuery("");
          setSelectedIndex(0);
          searchRef.current?.focus();
        } else {
          void hideClipboardPopup(true);
        }
        return;
      }

      if (e.key === "ArrowDown" || (e.ctrlKey && e.key.toLowerCase() === "n")) {
        e.preventDefault();
        setSelectedIndex((idx) => (items.length === 0 ? 0 : (idx + 1) % items.length));
        return;
      }

      if (e.key === "ArrowUp" || (e.ctrlKey && e.key.toLowerCase() === "p")) {
        e.preventDefault();
        setSelectedIndex((idx) =>
          items.length === 0 ? 0 : (idx - 1 + items.length) % items.length
        );
        return;
      }

      if (e.key === "Tab") {
        e.preventDefault();
        setFilter((cur) => {
          const curK = filterKey(cur);
          const idx = Math.max(
            0,
            allTabs.findIndex((t) => filterKey(t) === curK)
          );
          const nextIdx = e.shiftKey
            ? (idx - 1 + allTabs.length) % allTabs.length
            : (idx + 1) % allTabs.length;
          return allTabs[nextIdx] ?? { type: "all" };
        });
        setSelectedIndex(0);
        return;
      }

      if ((platform === "macos" ? e.metaKey : e.ctrlKey) && e.key.toLowerCase() === "o") {
        if (selected?.kind === "image" && selected.blob_path) {
          e.preventDefault();
          void openExternalImage(selected);
          return;
        }
      }

      if (e.key === " " && query === "" && selected != null) {
        e.preventDefault();
        if (selected.kind === "image" && selected.blob_path) {
          void openExternalImage(selected);
        } else {
          togglePreviewManual();
        }
        return;
      }

      if ((platform === "macos" ? e.metaKey : e.ctrlKey) && e.key.toLowerCase() === "y") {
        e.preventDefault();
        togglePreviewManual();
        return;
      }

      if (e.key === "ArrowRight" && query === "" && selected && !previewVisible) {
        e.preventDefault();
        openPreviewForItem(selected);
        return;
      }

      if (e.key === "ArrowLeft" && query === "" && previewVisible) {
        e.preventDefault();
        closePreview();
        return;
      }

      if (e.key === "Enter" && selected) {
        e.preventDefault();
        void executePaste(selected, e.shiftKey || e.altKey);
        return;
      }

      if (isMacSlotKey(e, platform) && /^[1-9]$/.test(e.key)) {
        const slot = Number(e.key);
        const byPin = items.find((it) => it.pinned && it.pin_slot === slot);
        const target = byPin ?? items[slot - 1];
        if (target) {
          e.preventDefault();
          void executePaste(target, e.shiftKey);
        }
        return;
      }

      if (e.altKey && !e.metaKey && !e.ctrlKey && e.key.toLowerCase() === "p" && selected) {
        e.preventDefault();
        void handleTogglePin(selected);
        return;
      }

      if (
        e.altKey &&
        !e.metaKey &&
        !e.ctrlKey &&
        (e.key === "Backspace" || e.key === "Delete") &&
        selected
      ) {
        e.preventDefault();
        void handleDelete(selected);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    allTabs,
    closePreview,
    executePaste,
    handleDelete,
    handleTogglePin,
    items,
    openExternalImage,
    openPreviewForItem,
    platform,
    previewVisible,
    query,
    selected,
    togglePreviewManual,
  ]);

  const tabLabel = (t: FilterValue): string => {
    switch (t.type) {
      case "all":
        return zh ? "全部" : "All";
      case "pinned":
        return zh ? "置顶" : "Pinned";
      case "image":
        return zh ? "图片" : "Images";
      case "host":
        return localHostId && t.hostId === localHostId
          ? zh
            ? "本机"
            : "Local"
          : t.hostName;
    }
  };

  return (
    <div
      className={`flex h-screen w-screen flex-col overflow-hidden ${surface.popupFrameClass}`}
      onMouseLeave={() => {
        cancelHoverTimer();
      }}
    >
      {/* Maccy-style compact search header */}
      <div ref={headerRef} className="flex items-center gap-2 px-2.5 pt-2 pb-1.5">
        <span className="shrink-0 text-[12px] font-semibold tracking-tight text-[var(--text-secondary)]">
          Rimless
        </span>
        <div className="flex h-[26px] min-w-0 flex-1 items-center gap-1.5 rounded-[6px] bg-black/[0.06] px-2 dark:bg-white/[0.09]">
          <Search className="h-3.5 w-3.5 shrink-0 text-[var(--text-tertiary)]" />
          <input
            ref={searchRef}
            type="text"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setSelectedIndex(0);
            }}
            placeholder={zh ? "搜索…" : "Search…"}
            className="w-full bg-transparent text-[12.5px] text-[var(--text-primary)] placeholder:text-[var(--text-tertiary)] focus:outline-none"
          />
          {query && (
            <button
              type="button"
              onClick={() => {
                setQuery("");
                searchRef.current?.focus();
              }}
              className="rounded p-0.5 text-[var(--text-tertiary)] hover:text-[var(--text-primary)]"
            >
              <X className="h-3 w-3" />
            </button>
          )}
        </div>
        <button
          type="button"
          onClick={togglePreviewManual}
          className={`shrink-0 rounded-[5px] p-1 transition-colors ${
            previewVisible
              ? "bg-[var(--accent)] text-white"
              : "text-[var(--text-secondary)] hover:bg-black/[0.06] dark:hover:bg-white/[0.08]"
          }`}
          title={previewVisible ? (zh ? "隐藏预览" : "Hide preview") : zh ? "显示预览" : "Preview"}
        >
          {previewVisible ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
        </button>
      </div>

      {/* Host & category filter strip: 全部 -> 置顶 -> 图片 -> 各主机 */}
      <div
        ref={tabsRef}
        className="flex items-center gap-1 overflow-x-auto border-b border-black/[0.07] px-2 pb-1.5 dark:border-white/[0.08]"
      >
        {allTabs.map((t) => {
          const k = filterKey(t);
          const active = filterKey(filter) === k;
          return (
            <button
              key={k}
              type="button"
              onClick={() => {
                setFilter(t);
                setSelectedIndex(0);
                searchRef.current?.focus();
              }}
              className={`shrink-0 px-2 py-0.5 text-[11px] font-medium transition-colors ${surface.pillRadiusClass} ${
                active
                  ? "bg-[#007aff] text-white"
                  : "text-[var(--text-secondary)] hover:bg-black/[0.06] dark:hover:bg-white/[0.08]"
              }`}
            >
              {tabLabel(t)}
            </button>
          );
        })}
      </div>

      {/* Maccy-dense 1-line list with inline image thumbnails */}
      <div className="min-h-0 flex-1 overflow-y-auto px-1.5 py-1">
        <div ref={listContentRef}>
          {items.length === 0 ? (
            <div className="flex flex-col items-center justify-center gap-1.5 py-5 text-[12px] text-[var(--text-tertiary)]">
              <Copy className="h-4 w-4 opacity-50" />
              <span>
                {loading
                  ? zh
                    ? "正在加载…"
                    : "Loading…"
                  : query
                    ? zh
                      ? "没有匹配的记录"
                      : "No matches"
                    : zh
                      ? "暂无剪贴板记录"
                      : "No clipboard items"}
              </span>
            </div>
          ) : (
            items.map((item, idx) => {
            const isSelected = idx === selectedIndex;
            const slotBadge =
              item.pinned && item.pin_slot
                ? `${shortcuts.slotPrefix}${item.pin_slot}`
                : idx < 9
                  ? `${shortcuts.slotPrefix}${idx + 1}`
                  : null;
            const thumbUrl = item.kind === "image" && item.blob_path ? thumbMap[item.blob_path] : null;
            const showHostBadge = filter.type !== "host" && hosts.length > 1;

            return (
              <button
                key={item.id}
                ref={(el) => {
                  if (el) itemRefs.current.set(item.id, el);
                  else itemRefs.current.delete(item.id);
                }}
                type="button"
                onMouseEnter={() => {
                  setSelectedIndex(idx);
                  scheduleHoverPreview(item);
                }}
                onClick={(e) => void executePaste(item, e.shiftKey || e.altKey)}
                className={`flex w-full items-center gap-1.5 px-2 text-left transition-colors ${surface.rowRadiusClass} ${
                  item.kind === "image" ? "py-1" : "h-[26px]"
                } ${
                  isSelected
                    ? "bg-[#007aff] text-white"
                    : "text-[var(--text-primary)] hover:bg-black/[0.05] dark:hover:bg-white/[0.07]"
                }`}
              >
                {item.pinned && (
                  <Pin
                    className={`h-2.5 w-2.5 shrink-0 ${
                      isSelected ? "text-white/90" : "text-[var(--amber)]"
                    }`}
                  />
                )}

                {item.kind === "image" ? (
                  <div className="flex min-w-0 flex-1 items-center gap-2">
                    {thumbUrl ? (
                      <img
                        src={thumbUrl}
                        alt={item.preview}
                        className="h-[36px] max-w-[108px] rounded-[4px] border border-black/15 bg-white/50 object-contain dark:border-white/20"
                      />
                    ) : (
                      <div
                        className={`flex h-[32px] w-[52px] items-center justify-center rounded-[4px] border ${
                          isSelected
                            ? "border-white/30 bg-white/15"
                            : "border-black/10 bg-black/[0.04] dark:border-white/15 dark:bg-white/[0.06]"
                        }`}
                      >
                        <ImageIcon className="h-3.5 w-3.5 opacity-70" />
                      </div>
                    )}
                    {item.image_dims && (
                      <span
                        className={`truncate text-[11px] ${
                          isSelected ? "text-white/80" : "text-[var(--text-tertiary)]"
                        }`}
                      >
                        {item.image_dims[0]}×{item.image_dims[1]}
                      </span>
                    )}
                  </div>
                ) : (
                  <div className="flex min-w-0 flex-1 items-center gap-1.5">
                    {item.color_hex && (
                      <span
                        className="inline-block h-3 w-3 shrink-0 rounded-[3px] border border-black/20 dark:border-white/25"
                        style={{ backgroundColor: item.color_hex }}
                      />
                    )}
                    {item.kind === "files" && (
                      <Folder
                        className={`h-3 w-3 shrink-0 ${
                          isSelected ? "text-white/90" : "text-[var(--amber)]"
                        }`}
                      />
                    )}
                    <span className="truncate text-[12.5px] leading-none">{item.preview}</span>
                  </div>
                )}

                {showHostBadge && (
                  <span
                    className={`shrink-0 rounded px-1 py-0.5 text-[9.5px] leading-none ${
                      isSelected
                        ? "bg-white/20 text-white/90"
                        : "bg-black/[0.06] text-[var(--text-tertiary)] dark:bg-white/[0.08]"
                    }`}
                  >
                    {localHostId && item.source_host_id === localHostId
                      ? zh
                        ? "本机"
                        : "Local"
                      : item.source_host_name}
                  </span>
                )}

                {slotBadge && (
                  <span
                    className={`shrink-0 font-mono text-[10.5px] leading-none ${
                      isSelected ? "text-white/90" : "text-[var(--text-tertiary)]"
                    }`}
                  >
                    {slotBadge}
                  </span>
                )}
              </button>
            );
          })
          )}
        </div>
      </div>

      {/* Maccy-style compact footer bar */}
      <div
        ref={footerRef}
        className="flex items-center justify-between border-t border-black/[0.07] px-2.5 py-1.5 text-[11.5px] text-[var(--text-secondary)] dark:border-white/[0.08]"
      >
        <button
          type="button"
          onClick={() => void handleClearUnpinned()}
          className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 hover:bg-black/[0.06] hover:text-[var(--red)] dark:hover:bg-white/[0.08]"
        >
          <Trash2 className="h-3 w-3" />
          <span>{zh ? "清除" : "Clear"}</span>
        </button>
        <div className="flex items-center gap-2 text-[10.5px] text-[var(--text-tertiary)]">
          <span>
            {formatShortcutCombo(shortcuts.paste, platform)} {zh ? "粘贴" : "Paste"}
          </span>
          <span>·</span>
          {selected?.kind === "image" ? (
            <span>Space {zh ? "大图" : "Open"}</span>
          ) : (
            <span>
              {formatShortcutCombo(shortcuts.pastePlain, platform)} {zh ? "纯文本" : "Plain"}
            </span>
          )}
          <span>·</span>
          <span>
            {formatShortcutCombo(shortcuts.pin, platform)} {zh ? "置顶" : "Pin"}
          </span>
        </div>
      </div>
    </div>
  );
}
