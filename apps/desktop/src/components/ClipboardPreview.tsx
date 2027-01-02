import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Braces, ExternalLink, Laptop, Monitor } from "lucide-react";
import {
  fetchStatus,
  getClipboardEntry,
  hideClipboardPopup,
  isTauriRuntime,
  openClipboardImage,
  readClipboardImageDataUrl,
  resizeClipboardPreview,
} from "../api";
import {
  detectDesktopPlatform,
  formatShortcutCombo,
  platformShortcuts,
  platformSurfaceTokens,
} from "../platforms";
import type { ClipboardEntryDetail, OsKind } from "../types";

function formatTimestamp(ms: number, zh: boolean): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  if (zh) {
    return `${d.getFullYear()}年${d.getMonth() + 1}月${d.getDate()}日 ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function shortAppName(raw?: string | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const clean = trimmed.replace(/\.exe$/i, "");
  if (clean.includes(".") && !clean.includes(" ")) {
    const parts = clean.split(".").filter(Boolean);
    return parts[parts.length - 1] ?? clean;
  }
  return clean;
}

function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.ceil(bytes / 1024)} KB`;
  return `${bytes} B`;
}

function tryPrettyJson(raw?: string | null): string | null {
  if (!raw) return null;
  const t = raw.trim();
  if (!(t.startsWith("{") && t.endsWith("}")) && !(t.startsWith("[") && t.endsWith("]"))) {
    return null;
  }
  if (t.length > 100_000) return null;
  try {
    return JSON.stringify(JSON.parse(t), null, 2);
  } catch {
    return null;
  }
}

export default function ClipboardPreview() {
  const [hostOs, setHostOs] = useState<OsKind | null>(null);
  const [zh, setZh] = useState<boolean>(() =>
    typeof navigator !== "undefined" ? navigator.language.toLowerCase().startsWith("zh") : true
  );
  const [detail, setDetail] = useState<ClipboardEntryDetail | null>(null);
  const [imageUrl, setImageUrl] = useState<string | null>(null);
  const [prettyJson, setPrettyJson] = useState(false);

  const imageCacheRef = useRef<Map<string, string>>(new Map());
  const loadSeqRef = useRef(0);
  const bodyContentRef = useRef<HTMLDivElement | null>(null);
  const footerMetaRef = useRef<HTMLDivElement | null>(null);
  const lastHeightRef = useRef<number>(0);

  const platform = useMemo(() => detectDesktopPlatform(hostOs), [hostOs]);
  const shortcuts = useMemo(() => platformShortcuts(platform), [platform]);
  const surface = useMemo(() => platformSurfaceTokens(platform), [platform]);

  const applyThemeAndLocale = useCallback(async () => {
    if (!isTauriRuntime()) {
      const dark = window.matchMedia?.("(prefers-color-scheme: dark)").matches;
      document.documentElement.classList.toggle("dark", Boolean(dark));
      return;
    }
    try {
      const reply = await fetchStatus();
      const snap = reply.snapshot;
      if (!snap) return;
      setHostOs(snap.os);
      if (snap.ui?.locale === "zh") setZh(true);
      else if (snap.ui?.locale === "en") setZh(false);
      const theme = snap.ui?.theme ?? "auto";
      const dark =
        theme === "dark" ||
        (theme === "auto" && window.matchMedia?.("(prefers-color-scheme: dark)").matches);
      document.documentElement.classList.toggle("dark", Boolean(dark));
    } catch {}
  }, []);

  const loadEntry = useCallback(async (id: number) => {
    const seq = ++loadSeqRef.current;
    setPrettyJson(false);
    if (!isTauriRuntime()) return;
    try {
      const res = await getClipboardEntry(id);
      if (seq !== loadSeqRef.current) return;
      const d = res.clipboard_entry ?? null;
      setDetail(d);
      if (d?.summary.kind === "image" && d.summary.blob_path) {
        const path = d.summary.blob_path;
        const cached = imageCacheRef.current.get(path);
        if (cached) {
          setImageUrl(cached);
        } else {
          setImageUrl(null);
          const url = await readClipboardImageDataUrl(path);
          imageCacheRef.current.set(path, url);
          if (seq === loadSeqRef.current) setImageUrl(url);
        }
      } else {
        setImageUrl(null);
      }
    } catch {
      if (seq === loadSeqRef.current) {
        setDetail(null);
        setImageUrl(null);
      }
    }
  }, []);

  const detailRef = useRef<ClipboardEntryDetail | null>(null);
  detailRef.current = detail;

  const openExternal = useCallback(async () => {
    const blobPath = detailRef.current?.summary.blob_path;
    if (!blobPath || !isTauriRuntime()) return;
    await hideClipboardPopup(false);
    try {
      await openClipboardImage(blobPath);
    } catch {
      // Ignore transient OS open errors after hide.
    }
  }, []);

  useEffect(() => {
    document.documentElement.classList.add("popup-transparent");
    void applyThemeAndLocale();

    let unlisten: (() => void) | undefined;
    if (isTauriRuntime()) {
      void listen<number>("clipboard-preview-entry", (event) => {
        void applyThemeAndLocale();
        void loadEntry(event.payload);
      }).then((fn) => {
        unlisten = fn;
      });
    }

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void hideClipboardPopup(true);
        return;
      }
      if (
        e.key === " " ||
        ((platform === "macos" ? e.metaKey : e.ctrlKey) && e.key.toLowerCase() === "o")
      ) {
        if (detailRef.current?.summary.kind === "image" && detailRef.current.summary.blob_path) {
          e.preventDefault();
          void openExternal();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);

    return () => {
      document.documentElement.classList.remove("popup-transparent");
      window.removeEventListener("keydown", onKeyDown);
      unlisten?.();
    };
  }, [applyThemeAndLocale, loadEntry, openExternal, platform]);

  const formattedJson = useMemo(() => tryPrettyJson(detail?.text), [detail?.text]);
  const summary = detail?.summary ?? null;
  const appLabel = shortAppName(summary?.source_app);
  const textBody = prettyJson && formattedJson ? formattedJson : detail?.text ?? summary?.preview;

  const fitPreviewHeight = useCallback(() => {
    if (!isTauriRuntime() || !summary) return;
    const bodyH = bodyContentRef.current?.offsetHeight ?? 80;
    const footerH = footerMetaRef.current?.offsetHeight ?? 108;
    const desired = Math.max(156, Math.min(440, Math.ceil(bodyH + 24 + footerH + 2)));
    if (desired !== lastHeightRef.current) {
      lastHeightRef.current = desired;
      void resizeClipboardPreview(desired);
    }
  }, [summary]);

  useLayoutEffect(() => {
    fitPreviewHeight();
  }, [fitPreviewHeight, detail, imageUrl, prettyJson]);

  return (
    <div className={`flex h-screen w-screen flex-col overflow-hidden ${surface.popupFrameClass}`}>
      {summary ? (
        <>
          {/* Content preview area */}
          <div className="relative min-h-0 flex-1 overflow-auto p-3">
            <div ref={bodyContentRef}>
              {formattedJson && (
                <button
                  type="button"
                  onClick={() => setPrettyJson((v) => !v)}
                  className={`absolute right-2.5 top-2.5 rounded p-1 transition-colors ${
                    prettyJson
                      ? "bg-[var(--accent)] text-white"
                      : "bg-black/[0.06] text-[var(--text-secondary)] hover:text-[var(--text-primary)] dark:bg-white/[0.08]"
                  }`}
                  title={zh ? "格式化 JSON" : "Pretty JSON"}
                >
                  <Braces className="h-3.5 w-3.5" />
                </button>
              )}

              {summary.color_hex && (
                <div className="mb-2.5 flex items-center gap-2.5 rounded-lg border border-black/10 bg-white/50 p-2 dark:border-white/12 dark:bg-black/20">
                  <div
                    className="h-9 w-9 shrink-0 rounded-md border border-black/15 dark:border-white/20"
                    style={{ backgroundColor: summary.color_hex }}
                  />
                  <div className="font-mono text-[13px] font-semibold">{summary.color_hex}</div>
                </div>
              )}

              {summary.kind === "image" ? (
                <div className="group relative flex min-h-[72px] items-center justify-center">
                  {imageUrl ? (
                    <>
                      <img
                        src={imageUrl}
                        alt={summary.preview}
                        onLoad={fitPreviewHeight}
                        onClick={() => void openExternal()}
                        title={zh ? "点击或按 Space 在系统预览中查看大图" : "Click or press Space to open full size"}
                        className="max-h-[270px] max-w-full cursor-zoom-in rounded-[6px] border border-black/12 object-contain shadow-sm transition-opacity hover:opacity-95 dark:border-white/15"
                      />
                      <button
                        type="button"
                        onClick={() => void openExternal()}
                        title={zh ? "在系统预览中查看大图 (Space)" : "Open full size (Space)"}
                        className="absolute right-1.5 top-1.5 inline-flex items-center gap-1 rounded-md bg-black/60 px-1.5 py-0.5 text-[10.5px] font-medium text-white opacity-0 shadow-sm backdrop-blur-sm transition-opacity group-hover:opacity-100 cursor-pointer"
                      >
                        <ExternalLink className="h-3 w-3" />
                        <span>{zh ? "查看大图" : "Open"}</span>
                      </button>
                    </>
                  ) : (
                    <span className="text-[11.5px] text-[var(--text-tertiary)]">
                      {zh ? "加载图片中…" : "Loading image…"}
                    </span>
                  )}
                </div>
              ) : summary.kind === "files" ? (
                <div className="space-y-1.5">
                  {(summary.file_paths ?? []).map((fp) => (
                    <div
                      key={fp}
                      className="break-all rounded-md border border-black/10 bg-white/40 px-2 py-1 font-mono text-[11px] dark:border-white/12 dark:bg-black/20"
                    >
                      {fp}
                    </div>
                  ))}
                </div>
              ) : (
                <div
                  className={`whitespace-pre-wrap break-words text-[var(--text-primary)] select-text ${
                    prettyJson && formattedJson
                      ? "font-mono text-[11.5px] leading-relaxed"
                      : "font-sans text-[12.5px] leading-[1.55]"
                  }`}
                >
                  {textBody}
                </div>
              )}
            </div>
          </div>

          {/* Maccy-style structured metadata footer */}
          <div
            ref={footerMetaRef}
            className="space-y-1 border-t border-black/[0.08] px-3 py-2.5 text-[11px] leading-snug text-[var(--text-secondary)] dark:border-white/[0.1]"
          >
            <div className="flex items-center gap-1.5">
              <span className="text-[var(--text-tertiary)]">{zh ? "设备：" : "Host:"}</span>
              <span className="inline-flex items-center gap-1 font-medium text-[var(--text-primary)]">
                {summary.source_os === "Windows" ? (
                  <Monitor className="h-3 w-3 text-[var(--accent)]" />
                ) : (
                  <Laptop className="h-3 w-3 text-[var(--accent)]" />
                )}
                {summary.source_host_name}
              </span>
              {summary.image_dims && (
                <span className="ml-auto text-[10.5px] text-[var(--text-tertiary)]">
                  {summary.image_dims[0]}×{summary.image_dims[1]} · {formatBytes(summary.byte_size)}
                </span>
              )}
              {!summary.image_dims && (
                <span className="ml-auto text-[10.5px] text-[var(--text-tertiary)]">
                  {formatBytes(summary.byte_size)}
                </span>
              )}
            </div>

            {appLabel && (
              <div className="flex items-center gap-1.5">
                <span className="text-[var(--text-tertiary)]">{zh ? "应用：" : "App:"}</span>
                <span className="truncate text-[var(--text-primary)]">{appLabel}</span>
              </div>
            )}

            <div className="text-[10.5px] text-[var(--text-tertiary)]">
              <div>
                {zh ? "首次复制时间：" : "First copied: "}
                {formatTimestamp(summary.created_at_ms, zh)}
              </div>
              <div>
                {zh ? "上次复制时间：" : "Last copied: "}
                {formatTimestamp(summary.updated_at_ms, zh)}
              </div>
              <div>
                {zh ? "复制次数：" : "Copies: "}
                {summary.copy_count ?? 1}
              </div>
            </div>

            <div className="pt-1 text-[10.5px] text-[var(--text-tertiary)]">
              {summary.kind === "image"
                ? zh
                  ? `按 Space 查看大图 · ${formatShortcutCombo(shortcuts.pin, platform)} 固定 · ${formatShortcutCombo(shortcuts.remove, platform)} 删除`
                  : `Space to open · ${formatShortcutCombo(shortcuts.pin, platform)} pin · ${formatShortcutCombo(shortcuts.remove, platform)} delete`
                : zh
                ? `按 ${formatShortcutCombo(shortcuts.pin, platform)} (取消)固定 · 按 ${formatShortcutCombo(shortcuts.remove, platform)} 删除`
                : `Press ${formatShortcutCombo(shortcuts.pin, platform)} to pin · ${formatShortcutCombo(shortcuts.remove, platform)} to delete`}
            </div>
          </div>
        </>
      ) : (
        <div className="flex flex-1 items-center justify-center text-[11.5px] text-[var(--text-tertiary)]">
          {zh ? "正在加载预览…" : "Loading preview…"}
        </div>
      )}
    </div>
  );
}
