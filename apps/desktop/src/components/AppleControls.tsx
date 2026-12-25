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
    className={`relative inline-flex h-[24px] w-[42px] shrink-0 items-center rounded-full transition-colors duration-200 cursor-pointer disabled:opacity-40 ${
      checked ? "bg-[var(--accent)]" : "bg-[var(--border-strong)]"
    }`}
  >
    <span
      className={`inline-block h-[20px] w-[20px] rounded-full bg-white shadow-sm transition-transform duration-200 ${
        checked ? "translate-x-[20px]" : "translate-x-[2px]"
      }`}
    />
  </button>
);

export const SettingsGroup: React.FC<{
  title?: string;
  subtitle?: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}> = ({ title, subtitle, action, children }) => (
  <section className="space-y-2">
    {(title || action) && (
      <div className="flex items-end justify-between px-1">
        <div>
          {title && (
            <h3 className="text-[13px] font-semibold tracking-tight text-[var(--text-primary)]">
              {title}
            </h3>
          )}
          {subtitle && (
            <p className="text-[12px] text-[var(--text-secondary)] mt-0.5">{subtitle}</p>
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
  <div className="flex items-center justify-between gap-4 px-4 py-3">
    <div className="flex items-center gap-3 min-w-0">
      {icon && <div className="shrink-0">{icon}</div>}
      <div className="min-w-0">
        <div className="text-[13px] font-medium text-[var(--text-primary)] leading-snug">
          {title}
        </div>
        {description && (
          <div className="text-[12px] text-[var(--text-secondary)] mt-0.5 leading-relaxed">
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
}: {
  value: T;
  options: Array<{ value: T; label: string }>;
  onChange: (v: T) => void;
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
            className={`px-3 py-1 rounded-[6px] text-[12px] font-medium transition cursor-pointer ${
              active
                ? "bg-[var(--bg-card)] text-[var(--text-primary)] shadow-sm"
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
