//! Pure, OS-independent Windows Raw Input (`WM_INPUT`) pointer ballistics, online gain
//! calibration, and hybrid `WM_INPUT` / `WH_MOUSE_LL` source arbitration.
//!
//! Kept OS-free so every equation and edge case is unit-tested on both macOS and Windows.

use rimless_proto::LogicalRect;

/// Standard Windows 10/11 default `SmoothMouseXCurve` control points (16.16 fixed-point decoded
/// into inches/sec at Microsoft's 400 CPI reference mouse).
pub const DEFAULT_SMOOTH_MOUSE_X: [f64; 5] = [0.0, 0.43, 1.25, 3.86, 40.0];

/// Standard Windows 10/11 default `SmoothMouseYCurve` control points (16.16 fixed-point decoded).
pub const DEFAULT_SMOOTH_MOUSE_Y: [f64; 5] = [0.0, 1.0703, 4.1406, 18.9844, 443.75];

/// Reference CPI used by Windows' `SmoothMouseXCurve` / `SmoothMouseYCurve` ballistics model.
const WINDOWS_REFERENCE_CPI: f64 = 400.0;
/// Windows 10/11 EPP divisor matching Microsoft's `win32k` ballistics gain scaling.
const WINDOWS_EPP_DIVISOR: f64 = 3.5;
/// Standard Windows baseline DPI (100% scaling = 96 DPI).
const WINDOWS_STANDARD_DPI: f64 = 96.0;
/// Windows `win32k` EPP reference DPI (`SmoothMouseYCurve` scales by `effective_dpi / 150.0`).
const WINDOWS_EPP_REFERENCE_DPI: f64 = 150.0;
/// Velocity EMA time constant (seconds) so high-polling mice (1K–8K Hz) and 125 Hz mice
/// evaluate at the same smooth hand velocity without micro-interval spikes.
const VELOCITY_EMA_TAU_S: f64 = 0.016;
/// Idle gap (microseconds) after which velocity EMA resets cleanly to 0.
const VELOCITY_IDLE_RESET_US: u64 = 50_000;
/// Minimum effective dt (seconds) when estimating instantaneous packet rate to prevent USB
/// packet coalescing (two packets arriving in the same ~50us) from spiking velocity.
const MIN_VEL_DT_S: f64 = 0.0005;
/// Number of consecutive `WH_MOUSE_LL` moves without any `WM_INPUT` relative mouse packet
/// before automatically falling back to `WH_MOUSE_LL` (e.g. Precision Touchpad / RDP).
const LL_FALLBACK_MISS_THRESHOLD: u32 = 4;
/// Empirical calibration multiplier bounds (`actual_os_px / predicted_px`).
/// Wide lower bound (`0.12`) ensures high-polling gaming mice (1K–8K Hz) on 60 Hz displays
/// with Windows EPP enabled can fully calibrate down to real Windows desktop speed.
const CALIB_SCALE_MIN: f64 = 0.12;
const CALIB_SCALE_MAX: f64 = 3.0;
/// Velocity band boundaries (counts/sec) and representative log-centers for multi-band EPP
/// calibration across slow precision aiming, normal navigation, brisk sweeps, and fast flicks.
const VEL_BAND_BOUNDS: [f64; 3] = [500.0, 1500.0, 4000.0];
const VEL_BAND_CENTERS: [f64; 4] = [250.0, 900.0, 2500.0, 6000.0];

/// Snapshot of the local Windows pointer speed & Enhance Pointer Precision settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowsPointerProfile {
    /// `SPI_GETMOUSESPEED` slider value (`1..=20`, default `10`).
    pub sensitivity: i32,
    /// `SPI_GETMOUSE[2] != 0` ("Enhance pointer precision").
    pub enhance_precision: bool,
    /// Primary monitor effective DPI scale (`dpi / 96.0`, e.g. `1.0`, `1.5`, `1.75`, `2.0`).
    pub dpi_scale: f32,
    /// 5-point `SmoothMouseXCurve` in floating point.
    pub smooth_x: [f64; 5],
    /// 5-point `SmoothMouseYCurve` in floating point.
    pub smooth_y: [f64; 5],
}

impl Default for WindowsPointerProfile {
    fn default() -> Self {
        Self {
            sensitivity: 10,
            enhance_precision: true,
            dpi_scale: 1.0,
            smooth_x: DEFAULT_SMOOTH_MOUSE_X,
            smooth_y: DEFAULT_SMOOTH_MOUSE_Y,
        }
    }
}

impl WindowsPointerProfile {
    /// Decodes a 40-byte Windows registry `SmoothMouseXCurve` or `SmoothMouseYCurve` blob
    /// (5 signed 64-bit little-endian 16.16 fixed-point entries).
    pub fn decode_smooth_curve(bytes: &[u8]) -> Option<[f64; 5]> {
        if bytes.len() < 40 {
            return None;
        }
        let mut pts = [0.0f64; 5];
        for (i, slot) in pts.iter_mut().enumerate() {
            let chunk: [u8; 8] = bytes[i * 8..(i + 1) * 8].try_into().ok()?;
            let raw = i64::from_le_bytes(chunk);
            *slot = raw as f64 / 65536.0;
        }
        // Validate monotonic non-decreasing curve starting at 0 with positive span.
        if pts[0] < 0.0 || pts[4] <= 0.0 || pts.windows(2).any(|w| w[1] < w[0]) {
            return None;
        }
        Some(pts)
    }

    /// Exact Windows linear pointer speed table (`MouseSpeed == 0`, EPP off).
    pub fn linear_sensitivity_factor(sensitivity: i32) -> f64 {
        match sensitivity.clamp(1, 20) {
            1 => 1.0 / 32.0,
            2 => 1.0 / 16.0,
            s @ 3..=9 => (s - 2) as f64 / 8.0,
            s => (s - 6) as f64 / 4.0,
        }
    }

    /// Computes base desktop pixels per raw hardware count at smoothed hand velocity
    /// `vel_counts_per_sec` (counts/sec).
    pub fn base_gain(&self, vel_counts_per_sec: f64) -> f64 {
        if !self.enhance_precision {
            return Self::linear_sensitivity_factor(self.sensitivity);
        }
        let x = (vel_counts_per_sec.max(0.0)) / WINDOWS_REFERENCE_CPI;
        let curve_gain = eval_curve_gain(&self.smooth_x, &self.smooth_y, x);
        let sens_factor = self.sensitivity.clamp(1, 20) as f64 / 10.0;
        let dpi_factor = (self.dpi_scale as f64).clamp(1.0, 4.0)
            * (WINDOWS_STANDARD_DPI / WINDOWS_EPP_REFERENCE_DPI);
        ((curve_gain / WINDOWS_EPP_DIVISOR) * sens_factor * dpi_factor).clamp(0.05, 20.0)
    }
}

fn eval_curve_gain(xs: &[f64; 5], ys: &[f64; 5], x: f64) -> f64 {
    if x <= 1e-6 {
        let dx = (xs[1] - xs[0]).max(1e-6);
        return ((ys[1] - ys[0]) / dx).max(0.1);
    }
    for i in 1..5 {
        if x <= xs[i] {
            let x0 = xs[i - 1];
            let y0 = ys[i - 1];
            let dx = (xs[i] - x0).max(1e-6);
            let t = ((x - x0) / dx).clamp(0.0, 1.0);
            let y = y0 + t * (ys[i] - y0);
            return (y / x).max(0.1);
        }
    }
    // Extrapolate smoothly beyond pt4 using the final segment slope.
    let dx = (xs[4] - xs[3]).max(1e-6);
    let slope = (ys[4] - ys[3]) / dx;
    let y = ys[4] + (x - xs[4]) * slope;
    (y / x).max(0.1)
}

fn velocity_band(vel_counts_per_sec: f64) -> usize {
    if vel_counts_per_sec < VEL_BAND_BOUNDS[0] {
        0
    } else if vel_counts_per_sec < VEL_BAND_BOUNDS[1] {
        1
    } else if vel_counts_per_sec < VEL_BAND_BOUNDS[2] {
        2
    } else {
        3
    }
}

/// Stateful per-hook-thread Windows Raw Input motion processor.
///
/// Responsibilities:
/// 1. Converts lossless `WM_INPUT` relative hardware counts `(lLastX, lLastY)` into floating-point
///    Windows desktop pixels using the active [`WindowsPointerProfile`], with polling-rate-invariant
///    velocity smoothing (125 Hz – 8000 Hz).
/// 2. Continuously self-calibrates against actual local `WH_MOUSE_LL` desktop motion while
///    `!swallowing` (strictly interior to monitors and outside warp windows) across 4 velocity
///    bands so high-polling mice on low-refresh monitors (where Windows `win32k` EPP flattens
///    curve acceleration) and custom driver curves are matched accurately at both slow and fast
///    hand speeds.
/// 3. Arbitrates between `WM_INPUT` (preferred for physical mice: zero warp race, zero sub-pixel
///    loss) and `WH_MOUSE_LL` fallback (automatic takeover for Precision Touchpads / RDP cursors
///    that do not emit relative `RIM_TYPEMOUSE` packets).
#[derive(Debug, Clone)]
pub struct RawMotionTracker {
    profile: WindowsPointerProfile,
    /// Microsecond timestamp of the previous raw mouse packet.
    last_raw_us: Option<u64>,
    /// Monotonic millisecond timestamp of the most recent physical relative `WM_INPUT` packet.
    last_raw_ms: u64,
    /// Polling-rate-invariant smoothed velocity in hardware counts/sec.
    vel_counts_per_sec: f64,
    /// Overall empirical correction multiplier (`actual_os_px / predicted_px`), clamped to
    /// `[CALIB_SCALE_MIN, CALIB_SCALE_MAX]`.
    calib_scale: f64,
    /// Per-velocity-band empirical multipliers for EPP mode so slow aiming and fast flicks
    /// each converge to Windows' actual `win32k` ballistics slope without over-accelerating.
    band_scales: [Option<f64>; 4],
    /// Whether the first calibration window has already locked in.
    calibrated: bool,
    /// Pending local calibration accumulators (reset after idle gaps or each calibration step).
    accum_pred_px: f64,
    accum_os_px: f64,
    accum_vel_weighted: f64,
    last_calib_ms: u64,
    /// True once a physical relative `WM_INPUT` packet has been observed; cleared automatically
    /// if `LL_FALLBACK_MISS_THRESHOLD` consecutive swallowed `WH_MOUSE_LL` moves occur with no
    /// `WM_INPUT` packets (indicating a touchpad / virtual pointer took over).
    prefer_raw_input: bool,
    ll_moves_without_raw: u32,
}

impl RawMotionTracker {
    pub fn new(profile: WindowsPointerProfile) -> Self {
        Self {
            profile,
            last_raw_us: None,
            last_raw_ms: 0,
            vel_counts_per_sec: 0.0,
            calib_scale: 1.0,
            band_scales: [None; 4],
            calibrated: false,
            accum_pred_px: 0.0,
            accum_os_px: 0.0,
            accum_vel_weighted: 0.0,
            last_calib_ms: 0,
            prefer_raw_input: false,
            ll_moves_without_raw: 0,
        }
    }

    pub fn set_profile(&mut self, profile: WindowsPointerProfile) {
        if self.profile != profile {
            self.profile = profile;
            // Re-lock calibration quickly when Windows mouse sensitivity/DPI changes.
            self.calibrated = false;
            self.calib_scale = 1.0;
            self.band_scales = [None; 4];
            self.reset_calib_accum();
        }
    }

    fn reset_calib_accum(&mut self) {
        self.accum_pred_px = 0.0;
        self.accum_os_px = 0.0;
        self.accum_vel_weighted = 0.0;
    }

    pub fn calib_scale(&self) -> f64 {
        self.calib_scale
    }

    /// Returns the active empirical calibration multiplier at `vel_counts_per_sec`,
    /// smoothly interpolating across calibrated velocity bands in log-velocity space when
    /// Windows EPP is active.
    pub fn effective_calib_scale(&self, vel_counts_per_sec: f64) -> f64 {
        if !self.profile.enhance_precision {
            return self.calib_scale;
        }
        let mut pts = [(0.0f64, 0.0f64); 4];
        let mut count = 0usize;
        for (idx, maybe_scale) in self.band_scales.iter().enumerate() {
            if let Some(scale) = *maybe_scale {
                pts[count] = (VEL_BAND_CENTERS[idx], scale);
                count += 1;
            }
        }
        if count == 0 {
            return self.calib_scale;
        }
        let v = vel_counts_per_sec.max(1.0);
        if count == 1 || v <= pts[0].0 {
            return pts[0].1;
        }
        if v >= pts[count - 1].0 {
            return pts[count - 1].1;
        }
        for i in 1..count {
            let (c0, s0) = pts[i - 1];
            let (c1, s1) = pts[i];
            if v <= c1 {
                let denom = (c1.ln() - c0.ln()).max(1e-6);
                let t = ((v.ln() - c0.ln()) / denom).clamp(0.0, 1.0);
                return s0 + t * (s1 - s0);
            }
        }
        pts[count - 1].1
    }

    pub fn prefers_raw_input(&self) -> bool {
        self.prefer_raw_input
    }

    /// Processes one physical relative `WM_INPUT` mouse packet (`lLastX`, `lLastY`).
    ///
    /// Returns `Some((dx, dy))` in Windows desktop pixels when `swallowing` is `true`;
    /// returns `None` when `!swallowing` (updating velocity & local calibration only).
    pub fn on_raw_move(
        &mut self,
        raw_dx: i32,
        raw_dy: i32,
        now_us: u64,
        now_ms: u64,
        swallowing: bool,
        interior_for_calib: bool,
    ) -> Option<(f32, f32)> {
        if raw_dx == 0 && raw_dy == 0 {
            return None;
        }

        self.prefer_raw_input = true;
        self.ll_moves_without_raw = 0;
        self.last_raw_ms = now_ms;

        let dist = ((raw_dx as f64).powi(2) + (raw_dy as f64).powi(2)).sqrt();
        match self.last_raw_us {
            Some(prev) if now_us > prev && now_us - prev <= VELOCITY_IDLE_RESET_US => {
                let dt_s = ((now_us - prev) as f64 / 1_000_000.0).max(MIN_VEL_DT_S);
                let inst_vel = dist / dt_s;
                let decay = (-dt_s / VELOCITY_EMA_TAU_S).exp();
                self.vel_counts_per_sec =
                    self.vel_counts_per_sec * decay + inst_vel * (1.0 - decay);
            }
            Some(prev) if now_us == prev => {
                // Same-microsecond burst: add smoothly without dividing by zero.
                let dt_s = MIN_VEL_DT_S;
                let inst_vel = dist / dt_s;
                let decay = (-dt_s / VELOCITY_EMA_TAU_S).exp();
                self.vel_counts_per_sec =
                    self.vel_counts_per_sec * decay + inst_vel * (1.0 - decay);
            }
            _ => {
                // Fresh stroke after an idle pause: seed gently at low velocity.
                self.vel_counts_per_sec = dist / VELOCITY_EMA_TAU_S;
            }
        }
        self.last_raw_us = Some(now_us);

        let base_gain = self.profile.base_gain(self.vel_counts_per_sec);
        let pred_dx = raw_dx as f64 * base_gain;
        let pred_dy = raw_dy as f64 * base_gain;

        if !swallowing {
            if interior_for_calib {
                if self.last_calib_ms > 0 && now_ms.saturating_sub(self.last_calib_ms) > 300 {
                    self.reset_calib_accum();
                }
                self.last_calib_ms = now_ms;
                let pred_mag = (pred_dx * pred_dx + pred_dy * pred_dy).sqrt();
                self.accum_pred_px += pred_mag;
                self.accum_vel_weighted += pred_mag * self.vel_counts_per_sec;
                self.try_finish_calibration();
            } else {
                // Cursor hit a screen edge or warp; discard partial bucket so clamping never biases gain.
                self.reset_calib_accum();
            }
            return None;
        }

        let scale = self.effective_calib_scale(self.vel_counts_per_sec);
        let gain = (base_gain * scale).clamp(0.05, 20.0);
        Some(((raw_dx as f64 * gain) as f32, (raw_dy as f64 * gain) as f32))
    }

    /// Feeds one local (non-swallowing) `WH_MOUSE_LL` displacement `(os_dx, os_dy)` into the
    /// online gain calibrator when the cursor is strictly interior to a display and outside
    /// any synthetic warp window.
    pub fn on_ll_local_move(
        &mut self,
        os_dx: f32,
        os_dy: f32,
        now_ms: u64,
        interior_for_calib: bool,
    ) {
        if !interior_for_calib || now_ms.saturating_sub(self.last_raw_ms) > 50 {
            if !interior_for_calib {
                self.reset_calib_accum();
            }
            return;
        }
        let mag = ((os_dx as f64).powi(2) + (os_dy as f64).powi(2)).sqrt();
        if mag <= 0.0 || mag > 200.0 {
            return;
        }
        if self.last_calib_ms > 0 && now_ms.saturating_sub(self.last_calib_ms) > 300 {
            self.reset_calib_accum();
        }
        self.last_calib_ms = now_ms;
        self.accum_os_px += mag;
        self.try_finish_calibration();
    }

    /// Called by `WH_MOUSE_LL` when a non-zero `WM_MOUSEMOVE` arrives while `swallowing == true`.
    ///
    /// Returns `true` if `WH_MOUSE_LL` should emit `MouseMoveRel` (fallback mode for touchpads /
    /// virtual cursors), or `false` when `WM_INPUT` is actively owning relative mouse deltas.
    pub fn on_ll_swallowed_move(&mut self) -> bool {
        if !self.prefer_raw_input {
            return true;
        }
        self.ll_moves_without_raw = self.ll_moves_without_raw.saturating_add(1);
        if self.ll_moves_without_raw >= LL_FALLBACK_MISS_THRESHOLD {
            self.prefer_raw_input = false;
            true
        } else {
            false
        }
    }

    fn try_finish_calibration(&mut self) {
        if self.accum_pred_px >= 80.0 && self.accum_os_px >= 16.0 {
            let observed =
                (self.accum_os_px / self.accum_pred_px).clamp(CALIB_SCALE_MIN, CALIB_SCALE_MAX);
            if self.calibrated {
                self.calib_scale = self.calib_scale * 0.65 + observed * 0.35;
            } else {
                self.calib_scale = observed;
                self.calibrated = true;
            }
            if self.profile.enhance_precision {
                let avg_vel = self.accum_vel_weighted / self.accum_pred_px.max(1e-6);
                let band = velocity_band(avg_vel);
                self.band_scales[band] = Some(match self.band_scales[band] {
                    Some(prev) => prev * 0.65 + observed * 0.35,
                    None => observed,
                });
            }
            self.reset_calib_accum();
        }
    }
}

/// Returns `true` when `(x, y)` lies strictly inside at least one monitor's logical bounds with
/// an edge margin of `margin_px` (so Windows edge clamping cannot corrupt gain calibration).
pub fn is_interior_to_displays(x: i32, y: i32, bounds: &[LogicalRect], margin_px: i32) -> bool {
    bounds.iter().any(|r| {
        let min_x = r.x + margin_px;
        let max_x = r.x + (r.width as i32) - 1 - margin_px;
        let min_y = r.y + margin_px;
        let max_y = r.y + (r.height as i32) - 1 - margin_px;
        min_x < max_x && min_y < max_y && x >= min_x && x <= max_x && y >= min_y && y <= max_y
    })
}

/// Fallback spike guard used only when `WM_INPUT` is unavailable (e.g. Precision Touchpad) and
/// `WH_MOUSE_LL` computes `mouse.pt - GetCursorPos()` near a `SetCursorPos(anchor)` warp.
pub fn filter_ll_pinned_delta(dx: f32, dy: f32, recently_warped: bool) -> Option<(f32, f32)> {
    if (dx == 0.0 && dy == 0.0) || (recently_warped && dx.abs().max(dy.abs()) > 160.0) {
        return None;
    }
    Some((dx, dy))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_real_windows_11_smooth_mouse_curves() {
        let x_bytes: [u8; 40] = [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x15, 0x6E, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x40, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x29, 0xDC, 0x03, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let y_bytes: [u8; 40] = [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFD, 0x11, 0x01, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x24, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFC, 0x12, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0xBB, 0x01, 0x00, 0x00, 0x00, 0x00,
        ];
        let xs = WindowsPointerProfile::decode_smooth_curve(&x_bytes).unwrap();
        let ys = WindowsPointerProfile::decode_smooth_curve(&y_bytes).unwrap();
        assert!((xs[1] - 0.43).abs() < 0.001);
        assert!((xs[4] - 40.0).abs() < 0.001);
        assert!((ys[1] - 1.0703).abs() < 0.001);
        assert!((ys[4] - 443.75).abs() < 0.01);
    }

    #[test]
    fn linear_sensitivity_matches_windows_lut() {
        assert!((WindowsPointerProfile::linear_sensitivity_factor(1) - 1.0 / 32.0).abs() < 1e-6);
        assert!((WindowsPointerProfile::linear_sensitivity_factor(6) - 0.5).abs() < 1e-6);
        assert!((WindowsPointerProfile::linear_sensitivity_factor(10) - 1.0).abs() < 1e-6);
        assert!((WindowsPointerProfile::linear_sensitivity_factor(13) - 1.75).abs() < 1e-6);
        assert!((WindowsPointerProfile::linear_sensitivity_factor(20) - 3.5).abs() < 1e-6);
    }

    #[test]
    fn high_polling_subpixel_motion_never_truncates_to_zero() {
        // 8000 Hz slow aiming (1 count every 5ms = 200 counts/sec) with EPP on:
        // every packet must preserve its exact fractional f32 delta without dropping to 0.
        let profile = WindowsPointerProfile {
            sensitivity: 10,
            enhance_precision: true,
            dpi_scale: 1.0,
            ..Default::default()
        };
        let mut tracker = RawMotionTracker::new(profile);
        let mut total_dx = 0.0f32;
        for i in 0..100u64 {
            let (dx, dy) = tracker
                .on_raw_move(1, 0, (i + 1) * 5_000, (i + 1) * 5, true, false)
                .unwrap();
            assert!(dx > 0.35 && dx < 0.75, "unexpected slow delta {dx}");
            assert_eq!(dy, 0.0);
            total_dx += dx;
        }
        // Under WH_MOUSE_LL LRESULT(1) integer truncation, <1.0px/packet dropped to 0.
        // With lossless f32 Raw Input + 150-DPI reference scaling, 100 counts accumulate cleanly.
        assert!(total_dx > 40.0 && total_dx < 70.0, "total_dx={total_dx}");
    }

    #[test]
    fn epp_base_gain_uses_windows_150_dpi_reference() {
        let p100 = WindowsPointerProfile {
            sensitivity: 10,
            enhance_precision: true,
            dpi_scale: 1.0,
            ..Default::default()
        };
        let p175 = WindowsPointerProfile {
            sensitivity: 13,
            enhance_precision: true,
            dpi_scale: 1.75,
            ..Default::default()
        };
        // At x = 0.43 (172 counts/sec), curve_gain = 1.0703 / 0.43 ≈ 2.489.
        // Windows win32k scales by (dpi / 150.0) / 3.5 * (sens / 10.0).
        let g100 = p100.base_gain(172.0);
        let expected_100 = (1.0703 / 0.43 / 3.5) * (96.0 / 150.0);
        assert!(
            (g100 - expected_100).abs() < 0.01,
            "g100={g100} expected={expected_100}"
        );

        let g175 = p175.base_gain(172.0);
        let expected_175 = (1.0703 / 0.43 / 3.5) * 1.3 * (168.0 / 150.0);
        assert!(
            (g175 - expected_175).abs() < 0.01,
            "g175={g175} expected={expected_175}"
        );
    }

    #[test]
    fn multi_band_calibrator_matches_high_polling_mouse_below_old_floor() {
        // Simulate a 1000 Hz gaming mouse on a 60 Hz 4K 175%-scaled monitor with EPP ON
        // (sensitivity=13): Windows win32k evaluates EPP near the bottom of the curve at both
        // slow (300 counts/s -> ~0.95 px/count) and fast (3000 counts/s -> ~1.10 px/count) speeds,
        // meaning actual/predicted drops below the old 0.4 floor during fast sweeps.
        let profile = WindowsPointerProfile {
            sensitivity: 13,
            enhance_precision: true,
            dpi_scale: 1.75,
            ..Default::default()
        };
        let mut tracker = RawMotionTracker::new(profile);

        // Calibrate slow band (~333 counts/s, real Windows gain = 0.95 px/count).
        let mut t_us = 0u64;
        for _ in 0..120 {
            t_us += 3_000;
            tracker.on_raw_move(1, 0, t_us, t_us / 1_000, false, true);
            tracker.on_ll_local_move(0.95, 0.0, t_us / 1_000, true);
        }

        // Idle gap, then calibrate fast band (~3000 counts/s, real Windows gain = 1.10 px/count).
        t_us += 400_000;
        for _ in 0..80 {
            t_us += 1_000;
            tracker.on_raw_move(3, 0, t_us, t_us / 1_000, false, true);
            tracker.on_ll_local_move(3.30, 0.0, t_us / 1_000, true);
        }

        // Now swallow (sending to remote Mac): both slow and fast sweeps must match real Windows!
        t_us += 400_000;
        let mut slow_sum = 0.0f32;
        for _ in 0..50 {
            t_us += 3_000;
            let (dx, _) = tracker
                .on_raw_move(1, 0, t_us, t_us / 1_000, true, false)
                .unwrap();
            slow_sum += dx;
        }
        let slow_gain = slow_sum as f64 / 50.0;
        assert!(
            (slow_gain - 0.95).abs() < 0.12,
            "slow_gain={slow_gain} did not match real Windows 0.95"
        );

        t_us += 400_000;
        let mut fast_sum = 0.0f32;
        for _ in 0..50 {
            t_us += 1_000;
            let (dx, _) = tracker
                .on_raw_move(3, 0, t_us, t_us / 1_000, true, false)
                .unwrap();
            fast_sum += dx;
        }
        let fast_gain = fast_sum as f64 / 150.0;
        assert!(
            (fast_gain - 1.10).abs() < 0.18,
            "fast_gain={fast_gain} did not match real Windows 1.10 (old 0.4 floor would exceed 1.4)"
        );
    }

    #[test]
    fn velocity_estimator_is_polling_rate_invariant_between_125hz_and_4000hz() {
        let profile = WindowsPointerProfile {
            sensitivity: 13,
            enhance_precision: true,
            dpi_scale: 1.75,
            ..Default::default()
        };
        let mut slow_poll = RawMotionTracker::new(profile);
        let mut fast_poll = RawMotionTracker::new(profile);

        // Same physical speed: 1000 counts/sec for 200ms (= 200 total counts).
        // 125 Hz -> 8 counts every 8ms (25 packets)
        let mut sum_125 = 0.0f32;
        for i in 0..25u64 {
            let (dx, _) = slow_poll
                .on_raw_move(8, 0, (i + 1) * 8_000, (i + 1) * 8, true, false)
                .unwrap();
            sum_125 += dx;
        }
        // 1000 Hz -> 1 count every 1ms (200 packets)
        let mut sum_1000 = 0.0f32;
        for i in 0..200u64 {
            let (dx, _) = fast_poll
                .on_raw_move(1, 0, (i + 1) * 1_000, i + 1, true, false)
                .unwrap();
            sum_1000 += dx;
        }
        let ratio = sum_1000 / sum_125;
        assert!(
            (ratio - 1.0).abs() < 0.06,
            "125Hz ({sum_125}) vs 1000Hz ({sum_1000}) diverged: ratio={ratio}"
        );
    }

    #[test]
    fn online_calibrator_matches_actual_windows_desktop_gain() {
        // Suppose Windows desktop actually moves 1.4x our initial profile prediction.
        let profile = WindowsPointerProfile {
            sensitivity: 13,
            enhance_precision: true,
            dpi_scale: 1.0,
            ..Default::default()
        };
        let mut tracker = RawMotionTracker::new(profile);
        for i in 0..80u64 {
            let t_us = (i + 1) * 2_000;
            let t_ms = (i + 1) * 2;
            tracker.on_raw_move(2, 0, t_us, t_ms, false, true);
            let base = profile.base_gain(1000.0);
            tracker.on_ll_local_move((2.0 * base * 1.4) as f32, 0.0, t_ms, true);
        }
        assert!(
            (tracker.calib_scale() - 1.4).abs() < 0.15,
            "calib_scale={} did not converge near 1.4",
            tracker.calib_scale()
        );
    }

    #[test]
    fn hybrid_source_prefers_raw_input_and_falls_back_for_touchpad() {
        let mut tracker = RawMotionTracker::new(WindowsPointerProfile::default());
        // Before any raw packet, WH_MOUSE_LL is allowed.
        assert!(tracker.on_ll_swallowed_move());

        // Once a physical raw mouse packet arrives, WH_MOUSE_LL suppresses duplicate emission.
        assert!(tracker.on_raw_move(3, 1, 10_000, 10, true, false).is_some());
        assert!(tracker.prefers_raw_input());
        assert!(!tracker.on_ll_swallowed_move());
        assert!(!tracker.on_ll_swallowed_move());
        assert!(!tracker.on_ll_swallowed_move());

        // After 4 consecutive LL moves without any WM_INPUT (e.g. Precision Touchpad),
        // WH_MOUSE_LL seamlessly takes over.
        assert!(tracker.on_ll_swallowed_move());
        assert!(!tracker.prefers_raw_input());
    }

    #[test]
    fn ll_fallback_spike_guard_drops_stale_anchor_jump() {
        assert_eq!(filter_ll_pinned_delta(0.0, 2159.0 - 1080.0, true), None);
        assert_eq!(filter_ll_pinned_delta(-378.0, -1079.0, true), None);
        assert_eq!(filter_ll_pinned_delta(0.0, 0.0, true), None);
        assert_eq!(filter_ll_pinned_delta(4.0, -19.0, true), Some((4.0, -19.0)));
        assert_eq!(
            filter_ll_pinned_delta(0.0, 300.0, false),
            Some((0.0, 300.0))
        );
    }
}
