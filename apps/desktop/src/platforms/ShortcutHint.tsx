import type { DesktopPlatform } from "./index";
import { platformSurfaceTokens } from "./index";

interface ShortcutHintProps {
  keys: string[];
  platform: DesktopPlatform;
  label?: string;
}

export function ShortcutHint({ keys, platform, label }: ShortcutHintProps) {
  const { keycapClass } = platformSurfaceTokens(platform);
  return (
    <span className="inline-flex items-center gap-1 text-[11px] text-[var(--text-secondary)]">
      <span className="inline-flex items-center gap-0.5">
        {keys.map((k, idx) => (
          <kbd key={`${k}-${idx}`} className={keycapClass}>
            {k}
          </kbd>
        ))}
      </span>
      {label ? <span className="text-[var(--text-tertiary)]">{label}</span> : null}
    </span>
  );
}
