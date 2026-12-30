import React, { useState } from "react";
import { Mouse, Sliders } from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { ScrollProfile } from "../types";
import { AppleSwitch, DebouncedSlider } from "./AppleControls";

interface ScrollProfilesSectionProps {
  locale: Locale;
  mouseWheel: ScrollProfile;
  trackpad: ScrollProfile;
  cancelToken?: string | number;
  flushOnUnmount?: boolean;
  onChange: (mouseWheel: ScrollProfile, trackpad: ScrollProfile) => void;
}

export const ScrollProfilesSection: React.FC<ScrollProfilesSectionProps> = ({
  locale,
  mouseWheel,
  trackpad,
  cancelToken,
  flushOnUnmount,
  onChange,
}) => {
  const t = COPY[locale];
  const [wheelPreview, setWheelPreview] = useState<number | null>(null);
  const [trackpadPreview, setTrackpadPreview] = useState<number | null>(null);

  const rows = [
    {
      key: "wheel",
      icon: <Mouse className="w-4 h-4 text-[var(--text-secondary)]" />,
      label: t.keyboard.mouseWheel,
      profile: mouseWheel,
      preview: wheelPreview,
      setPreview: setWheelPreview,
      update: (next: ScrollProfile) => onChange(next, trackpad),
    },
    {
      key: "trackpad",
      icon: <Sliders className="w-4 h-4 text-[var(--text-secondary)]" />,
      label: t.keyboard.trackpad,
      profile: trackpad,
      preview: trackpadPreview,
      setPreview: setTrackpadPreview,
      update: (next: ScrollProfile) => onChange(mouseWheel, next),
    },
  ];

  return (
    <>
      {rows.map((row) => (
        <div key={row.key} className="px-4 py-3 space-y-2.5">
          <div className="flex items-center justify-between gap-4">
            <div className="flex items-center gap-2 text-[13px] font-medium text-[var(--text-primary)]">
              {row.icon}
              {row.label}
            </div>
            <div className="flex items-center gap-3">
              <span className="text-[11.5px] text-[var(--text-secondary)]">
                {t.keyboard.naturalScroll}
              </span>
              <AppleSwitch
                checked={row.profile.invert_vertical}
                onChange={(v) => row.update({ ...row.profile, invert_vertical: v })}
              />
            </div>
          </div>
          <div className="flex items-center gap-3">
            <span className="text-[11.5px] text-[var(--text-secondary)] w-12">
              {t.keyboard.scrollSpeed}
            </span>
            <DebouncedSlider
              key={`${cancelToken ?? "global"}-${row.key}`}
              min={0.5}
              max={3.0}
              step={0.1}
              value={row.profile.multiplier}
              cancelToken={cancelToken}
              flushOnUnmount={flushOnUnmount}
              onDraftChange={row.setPreview}
              onCommit={(v) => row.update({ ...row.profile, multiplier: v })}
              className="apple-slider flex-1"
            />
            <span className="text-[11.5px] font-mono text-[var(--text-secondary)] w-9 text-right">
              {(row.preview ?? row.profile.multiplier).toFixed(1)}×
            </span>
          </div>
        </div>
      ))}
    </>
  );
};
