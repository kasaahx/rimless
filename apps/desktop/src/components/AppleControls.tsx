import React from "react";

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
