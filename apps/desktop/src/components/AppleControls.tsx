import React, { useEffect, useRef, useState } from "react";

export const AppleSwitch: React.FC<{
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
}> = ({ checked, onChange, disabled }) => (
  <button
    type="button"
    role="switch"
    aria-checked={checked}
    disabled={disabled}
    onClick={() => onChange(!checked)}
    className={`relative inline-flex h-[21px] w-[37px] shrink-0 items-center rounded-full transition-colors duration-150 cursor-pointer disabled:opacity-40 ${
      checked ? "bg-[var(--accent)]" : "bg-[var(--border-strong)]"
    }`}
  >
    <span
      className={`inline-block h-[17px] w-[17px] rounded-full bg-white shadow-xs transition-transform duration-150 ${
        checked ? "translate-x-[18px]" : "translate-x-[2px]"
      }`}
    />
  </button>
);

export const PageHeader: React.FC<{
  title: string;
  subtitle?: string;
  right?: React.ReactNode;
}> = ({ title, subtitle, right }) => (
  <div className="flex flex-wrap items-end justify-between gap-3">
    <div>
      <h1 className="text-[19px] font-semibold tracking-tight text-[var(--text-primary)] leading-tight">
        {title}
      </h1>
      {subtitle && (
        <p className="text-[12.5px] text-[var(--text-secondary)] mt-1 leading-snug">{subtitle}</p>
      )}
    </div>
    {right && <div className="flex items-center gap-2">{right}</div>}
  </div>
);

export const SettingsGroup: React.FC<{
  title?: string;
  subtitle?: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}> = ({ title, subtitle, action, children }) => (
  <section className="space-y-1.5">
    {(title || action) && (
      <div className="flex items-end justify-between px-0.5">
        <div>
          {title && (
            <h3 className="text-[12px] font-semibold tracking-tight text-[var(--text-secondary)]">
              {title}
            </h3>
          )}
          {subtitle && (
            <p className="text-[11.5px] text-[var(--text-tertiary)] mt-0.5">{subtitle}</p>
          )}
        </div>
        {action}
      </div>
    )}
    <div
      className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] divide-y divide-[var(--border-hairline)] overflow-hidden"
      style={{ boxShadow: "var(--shadow-card)" }}
    >
      {children}
    </div>
  </section>
);

export const SettingsRow: React.FC<{
  title: React.ReactNode;
  description?: React.ReactNode;
  right?: React.ReactNode;
  icon?: React.ReactNode;
}> = ({ title, description, right, icon }) => (
  <div className="flex items-center justify-between gap-4 px-4 py-2.5">
    <div className="flex items-center gap-2.5 min-w-0">
      {icon && <div className="shrink-0 text-[var(--text-secondary)]">{icon}</div>}
      <div className="min-w-0">
        <div className="text-[13px] font-medium text-[var(--text-primary)] leading-snug">
          {title}
        </div>
        {description && (
          <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5 leading-snug">
            {description}
          </div>
        )}
      </div>
    </div>
    {right && <div className="shrink-0">{right}</div>}
  </div>
);

export function AppleSegmented<T extends string>({
  value,
  options,
  onChange,
  size = "md",
}: {
  value: T;
  options: Array<{ value: T; label: string }>;
  onChange: (v: T) => void;
  size?: "sm" | "md";
}) {
  return (
    <div className="inline-flex rounded-lg bg-[var(--bg-input)] p-0.5 border border-[var(--border-hairline)]">
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange(opt.value)}
            className={`${
              size === "sm" ? "px-2 py-0.5 text-[11px]" : "px-2.5 py-1 text-[12px]"
            } rounded-[6px] font-medium transition cursor-pointer ${
              active
                ? "bg-[var(--bg-card)] text-[var(--text-primary)] shadow-xs"
                : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
            }`}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

export const Kbd: React.FC<{ children: React.ReactNode; active?: boolean }> = ({
  children,
  active,
}) => (
  <kbd
    className={`inline-flex items-center justify-center rounded-md border px-1.5 py-0.5 font-mono text-[11px] font-medium leading-none ${
      active
        ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
        : "border-[var(--border-strong)] bg-[var(--bg-input)] text-[var(--text-primary)]"
    }`}
  >
    {children}
  </kbd>
);

/**
 * Range slider that previews live values smoothly while committing via a ref-backed callback:
 * - Never suffers from stale closures (always invokes the latest `onCommit`).
 * - Deduplicates `pointerup` / `keyup` / `blur` / timer commits via a synchronous `draftRef`.
 * - Listens to `window` `pointerup` while dragging so releasing outside the track always commits.
 * - Cancels pending drafts cleanly when `cancelToken` increments (e.g. mode switch or peer reset).
 */
export const DebouncedSlider: React.FC<{
  value: number;
  min: number;
  max: number;
  step: number;
  onCommit: (next: number) => void;
  onDraftChange?: (draft: number | null) => void;
  delayMs?: number;
  cancelToken?: number | string;
  flushOnUnmount?: boolean;
  className?: string;
}> = ({
  value,
  min,
  max,
  step,
  onCommit,
  onDraftChange,
  delayMs = 220,
  cancelToken,
  flushOnUnmount = true,
  className = "apple-slider flex-1",
}) => {
  const [draft, setDraft] = useState<number | null>(null);
  const draftRef = useRef<number | null>(null);
  const timerRef = useRef<number | null>(null);
  const onCommitRef = useRef(onCommit);
  onCommitRef.current = onCommit;
  const onDraftChangeRef = useRef(onDraftChange);
  onDraftChangeRef.current = onDraftChange;
  const flushOnUnmountRef = useRef(flushOnUnmount);
  flushOnUnmountRef.current = flushOnUnmount;
  const draggingRef = useRef(false);

  const clearTimer = () => {
    if (timerRef.current != null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  };

  const cancel = () => {
    clearTimer();
    draggingRef.current = false;
    draftRef.current = null;
    setDraft(null);
    onDraftChangeRef.current?.(null);
  };

  const flush = () => {
    clearTimer();
    const pending = draftRef.current;
    if (pending == null) return;
    draftRef.current = null;
    setDraft(null);
    onDraftChangeRef.current?.(null);
    onCommitRef.current(pending);
  };

  const finishPointerDrag = () => {
    draggingRef.current = false;
    flush();
  };

  // Cancel any in-flight draft whenever the parent explicitly resets/switches mode or entity.
  const prevCancelTokenRef = useRef(cancelToken);
  useEffect(() => {
    if (prevCancelTokenRef.current !== cancelToken) {
      prevCancelTokenRef.current = cancelToken;
      cancel();
    }
  }, [cancelToken]);

  useEffect(() => {
    const onWinUp = () => {
      if (draggingRef.current) finishPointerDrag();
    };
    window.addEventListener("pointerup", onWinUp);
    window.addEventListener("pointercancel", onWinUp);
    return () => {
      window.removeEventListener("pointerup", onWinUp);
      window.removeEventListener("pointercancel", onWinUp);
      if (flushOnUnmountRef.current) {
        finishPointerDrag();
      } else {
        clearTimer();
        draggingRef.current = false;
        if (draftRef.current != null) {
          draftRef.current = null;
          onDraftChangeRef.current?.(null);
        }
      }
    };
  }, []);

  return (
    <input
      type="range"
      min={min}
      max={max}
      step={step}
      value={draft ?? value}
      onPointerDown={() => {
        draggingRef.current = true;
      }}
      onChange={(e) => {
        const next = Number(e.target.value);
        draftRef.current = next;
        setDraft(next);
        onDraftChangeRef.current?.(next);
        clearTimer();
        timerRef.current = window.setTimeout(flush, delayMs);
      }}
      onPointerUp={finishPointerDrag}
      onKeyUp={flush}
      onBlur={flush}
      className={className}
    />
  );
};
