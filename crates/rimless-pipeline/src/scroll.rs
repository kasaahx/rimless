use rimless_proto::{OsKind, ScrollDelta, ScrollSource};
use serde::{Deserialize, Serialize};

/// Per-source scroll tuning parameters for a target host.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScrollProfile {
    pub invert_vertical: bool,
    pub invert_horizontal: bool,
    /// Speed multiplier applied to incoming deltas (`1.0` = unchanged).
    pub multiplier: f32,
    /// Conversion factor used when translating pixel trackpad deltas to notched lines.
    pub pixels_per_line: f32,
}

impl Default for ScrollProfile {
    fn default() -> Self {
        Self {
            invert_vertical: false,
            invert_horizontal: false,
            multiplier: 1.0,
            pixels_per_line: 36.0,
        }
    }
}

/// Output ready for injection on the target OS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TargetScrollOutput {
    /// Windows `WHEEL_DELTA` units (120 = 1 standard notch; sub-notch precision preserved).
    WindowsWheelUnits { dx: i32, dy: i32 },
    /// macOS pixel deltas (smooth continuous) or line deltas.
    MacOSScroll {
        continuous_pixels: bool,
        dx: i32,
        dy: i32,
    },
}

/// Stateful per-target scroll processor with separate MouseWheel and Trackpad
/// profiles plus fractional remainder accumulation so fine scrolls never drop to zero.
#[derive(Debug, Clone)]
pub struct ScrollPipeline {
    pub target_os: OsKind,
    pub mouse_wheel: ScrollProfile,
    pub trackpad: ScrollProfile,
    rem_x: f32,
    rem_y: f32,
}

impl ScrollPipeline {
    pub fn new(target_os: OsKind) -> Self {
        Self {
            target_os,
            mouse_wheel: ScrollProfile::default(),
            trackpad: ScrollProfile::default(),
            rem_x: 0.0,
            rem_y: 0.0,
        }
    }

    pub fn reset_remainder(&mut self) {
        self.rem_x = 0.0;
        self.rem_y = 0.0;
    }

    pub fn process(
        &mut self,
        source: ScrollSource,
        delta: ScrollDelta,
    ) -> Option<TargetScrollOutput> {
        let profile = match source {
            ScrollSource::MouseWheel => self.mouse_wheel,
            ScrollSource::Trackpad => self.trackpad,
        };

        let sign_x = if profile.invert_horizontal { -1.0 } else { 1.0 };
        let sign_y = if profile.invert_vertical { -1.0 } else { 1.0 };

        match self.target_os {
            OsKind::Windows => {
                // Convert to fractional Windows WHEEL_DELTA units (120 per notch).
                let (units_x, units_y) = match delta {
                    ScrollDelta::Line { dx, dy } => (
                        dx * 120.0 * profile.multiplier * sign_x,
                        dy * 120.0 * profile.multiplier * sign_y,
                    ),
                    ScrollDelta::Pixel { dx, dy } => {
                        let ppl = profile.pixels_per_line.max(1.0);
                        (
                            (dx / ppl) * 120.0 * profile.multiplier * sign_x,
                            (dy / ppl) * 120.0 * profile.multiplier * sign_y,
                        )
                    }
                };
                self.rem_x += units_x;
                self.rem_y += units_y;

                let out_x = self.rem_x.trunc() as i32;
                let out_y = self.rem_y.trunc() as i32;
                self.rem_x -= out_x as f32;
                self.rem_y -= out_y as f32;

                if out_x == 0 && out_y == 0 {
                    None
                } else {
                    Some(TargetScrollOutput::WindowsWheelUnits {
                        dx: out_x,
                        dy: out_y,
                    })
                }
            }
            OsKind::MacOS => {
                let (continuous_pixels, raw_x, raw_y) = match delta {
                    ScrollDelta::Pixel { dx, dy } => (
                        true,
                        dx * profile.multiplier * sign_x,
                        dy * profile.multiplier * sign_y,
                    ),
                    ScrollDelta::Line { dx, dy } => (
                        false,
                        dx * profile.multiplier * sign_x,
                        dy * profile.multiplier * sign_y,
                    ),
                };
                self.rem_x += raw_x;
                self.rem_y += raw_y;

                let out_x = self.rem_x.trunc() as i32;
                let out_y = self.rem_y.trunc() as i32;
                self.rem_x -= out_x as f32;
                self.rem_y -= out_y as f32;

                if out_x == 0 && out_y == 0 {
                    None
                } else {
                    Some(TargetScrollOutput::MacOSScroll {
                        continuous_pixels,
                        dx: out_x,
                        dy: out_y,
                    })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_fractional_trackpad_scroll_for_windows_and_separates_mouse_inversion() {
        let mut pipe = ScrollPipeline::new(OsKind::Windows);
        pipe.mouse_wheel.invert_vertical = true;
        pipe.trackpad.invert_vertical = false;
        pipe.trackpad.pixels_per_line = 120.0;

        // Mouse wheel 1 notch up -> inverted to -120 on Windows.
        assert_eq!(
            pipe.process(
                ScrollSource::MouseWheel,
                ScrollDelta::Line { dx: 0.0, dy: 1.0 }
            ),
            Some(TargetScrollOutput::WindowsWheelUnits { dx: 0, dy: -120 })
        );

        // Trackpad small sub-unit pixel deltas accumulate cleanly without being dropped.
        assert_eq!(
            pipe.process(
                ScrollSource::Trackpad,
                ScrollDelta::Pixel { dx: 0.0, dy: 0.4 }
            ),
            None
        );
        assert_eq!(
            pipe.process(
                ScrollSource::Trackpad,
                ScrollDelta::Pixel { dx: 0.0, dy: 0.4 }
            ),
            None
        );
        assert_eq!(
            pipe.process(
                ScrollSource::Trackpad,
                ScrollDelta::Pixel { dx: 0.0, dy: 0.4 }
            ),
            Some(TargetScrollOutput::WindowsWheelUnits { dx: 0, dy: 1 })
        );
    }
}
