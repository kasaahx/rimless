use std::collections::HashMap;

use rimless_proto::{DisplayDescriptor, Edge, OsKind};
use serde::{Deserialize, Serialize};

use crate::display::{CanvasPointMm, DisplayNode};

/// Alignment along the shared seam when placing a remote host adjacent to a local host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SeamAlign {
    /// Center the remote anchor display along the shared seam (default).
    #[default]
    Center,
    /// Align top edges (for `Left`/`Right`) or left edges (for `Top`/`Bottom`) flush.
    Start,
    /// Align bottom edges (for `Left`/`Right`) or right edges (for `Top`/`Bottom`) flush.
    End,
}

/// Resolved cross-host transition target when the cursor crosses an outer edge.
#[derive(Debug, Clone, PartialEq)]
pub struct CrossingTarget {
    pub source_display_id: String,
    pub target_host_id: String,
    pub target_display_id: String,
    pub exit_edge: Edge,
    pub entry_edge: Edge,
    pub entry_x: i32,
    pub entry_y: i32,
    /// Perpendicular coordinate in canvas millimeters along the shared seam.
    pub seam_mm: f32,
    /// Perpendicular offset in millimeters relative to `source_display`'s own origin
    /// (`0..width_mm` for Top/Bottom, `0..height_mm` for Left/Right) so `Leave` frames
    /// are invariant to each host's local canvas origin shift.
    pub display_offset_mm: f32,
}

/// Unified physical-millimeter graph of all monitors across all connected hosts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayGraph {
    displays: Vec<DisplayNode>,
    /// Maximum seam gap (in mm) still considered adjacent on the canvas.
    pub seam_tolerance_mm: f32,
    /// Dead-corner margin (in mm) near display corners where crossing is suppressed
    /// so aiming for window close/menu buttons does not accidentally jump hosts.
    pub dead_corner_mm: f32,
    /// Pixel inset applied when warping into a target display to prevent immediate bounce-back.
    pub entry_inset_px: i32,
}

impl Default for DisplayGraph {
    fn default() -> Self {
        Self {
            displays: Vec::new(),
            seam_tolerance_mm: 15.0,
            dead_corner_mm: 8.0,
            entry_inset_px: 8,
        }
    }
}

impl DisplayGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_display(&mut self, node: DisplayNode) {
        self.displays
            .retain(|d| !(d.host_id == node.host_id && d.display_id == node.display_id));
        self.displays.push(node);
    }

    pub fn remove_host(&mut self, host_id: &str) {
        self.displays.retain(|d| d.host_id != host_id);
    }

    /// Initializes the local host's displays onto the millimeter canvas at origin `(0, 0)`.
    pub fn set_local_host_displays(
        &mut self,
        local_host_id: &str,
        local_displays: &[DisplayDescriptor],
        origin_overrides: &HashMap<(String, String), CanvasPointMm>,
    ) {
        self.remove_host(local_host_id);
        for mut node in layout_host_cluster(local_host_id, local_displays) {
            if let Some(&override_mm) =
                origin_overrides.get(&(node.host_id.clone(), node.display_id.clone()))
            {
                node.canvas_origin_mm = override_mm;
            }
            self.add_display(node);
        }
    }

    /// Adds (or replaces) a remote peer's displays onto the existing multi-host canvas,
    /// snapping flush against `remote_side` of the local host's anchor display (or applying
    /// explicit per-display millimeter overrides from `origin_overrides`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_peer_displays(
        &mut self,
        local_host_id: &str,
        local_descriptors: &[DisplayDescriptor],
        remote_host_id: &str,
        remote_displays: &[DisplayDescriptor],
        remote_side: Edge,
        align: SeamAlign,
        origin_overrides: &HashMap<(String, String), CanvasPointMm>,
    ) {
        self.remove_host(remote_host_id);
        let local_nodes: Vec<DisplayNode> = self
            .displays
            .iter()
            .filter(|d| d.host_id == local_host_id)
            .cloned()
            .collect();
        let mut remote_nodes = layout_host_cluster(remote_host_id, remote_displays);

        if let (Some(local_anchor), Some(remote_anchor)) = (
            pick_anchor_bounds(&local_nodes, local_descriptors, remote_side),
            pick_anchor_bounds(&remote_nodes, remote_displays, remote_side.opposite()),
        ) {
            let (lx0, lx1, ly0, ly1) = local_anchor;
            let (rx0, rx1, ry0, ry1) = remote_anchor;
            let l_cx = (lx0 + lx1) * 0.5;
            let l_cy = (ly0 + ly1) * 0.5;
            let r_cx = (rx0 + rx1) * 0.5;
            let r_cy = (ry0 + ry1) * 0.5;

            let (dx, dy) = match remote_side {
                Edge::Right => {
                    let y_shift = match align {
                        SeamAlign::Center => l_cy - r_cy,
                        SeamAlign::Start => ly0 - ry0,
                        SeamAlign::End => ly1 - ry1,
                    };
                    (lx1 - rx0, y_shift)
                }
                Edge::Left => {
                    let y_shift = match align {
                        SeamAlign::Center => l_cy - r_cy,
                        SeamAlign::Start => ly0 - ry0,
                        SeamAlign::End => ly1 - ry1,
                    };
                    (lx0 - rx1, y_shift)
                }
                Edge::Bottom => {
                    let x_shift = match align {
                        SeamAlign::Center => l_cx - r_cx,
                        SeamAlign::Start => lx0 - rx0,
                        SeamAlign::End => lx1 - rx1,
                    };
                    (x_shift, ly1 - ry0)
                }
                Edge::Top => {
                    let x_shift = match align {
                        SeamAlign::Center => l_cx - r_cx,
                        SeamAlign::Start => lx0 - rx0,
                        SeamAlign::End => lx1 - rx1,
                    };
                    (x_shift, ly0 - ry1)
                }
            };
            for node in &mut remote_nodes {
                node.canvas_origin_mm.x += dx;
                node.canvas_origin_mm.y += dy;
            }
        }

        for mut node in remote_nodes {
            if let Some(&override_mm) =
                origin_overrides.get(&(node.host_id.clone(), node.display_id.clone()))
            {
                node.canvas_origin_mm = override_mm;
            }
            self.add_display(node);
        }
    }

    pub fn displays(&self) -> &[DisplayNode] {
        &self.displays
    }

    /// Returns `true` if any display belonging to `host_id` shares an active crossing seam
    /// (within 2.0 mm gap and >= 1.0 mm overlap) with a display of any other host.
    pub fn host_has_any_seam(&self, host_id: &str) -> bool {
        const GAP_TOL_MM: f32 = 2.0;
        const MIN_OVERLAP_MM: f32 = 1.0;

        for a in self.displays.iter().filter(|d| d.host_id == host_id) {
            let a_left = a.canvas_origin_mm.x;
            let a_right = a_left + a.physical_mm.width_mm;
            let a_top = a.canvas_origin_mm.y;
            let a_bottom = a_top + a.physical_mm.height_mm;

            for b in self.displays.iter().filter(|d| d.host_id != host_id) {
                let b_left = b.canvas_origin_mm.x;
                let b_right = b_left + b.physical_mm.width_mm;
                let b_top = b.canvas_origin_mm.y;
                let b_bottom = b_top + b.physical_mm.height_mm;

                let x_overlap = a_right.min(b_right) - a_left.max(b_left);
                let y_overlap = a_bottom.min(b_bottom) - a_top.max(b_top);
                let horiz_touch = ((a_right - b_left).abs() <= GAP_TOL_MM
                    || (b_right - a_left).abs() <= GAP_TOL_MM)
                    && y_overlap >= MIN_OVERLAP_MM;
                let vert_touch = ((a_bottom - b_top).abs() <= GAP_TOL_MM
                    || (b_bottom - a_top).abs() <= GAP_TOL_MM)
                    && x_overlap >= MIN_OVERLAP_MM;
                if horiz_touch || vert_touch {
                    return true;
                }
            }
        }
        false
    }

    /// Computes the UI-logical pointer speed multiplier when moving from `source_display_id`
    /// on `source_host_id` (`source_os`) to `target_display_id` on `target_host_id` (`target_os`)
    /// so equal hand motion traverses equal UI logical units (buttons / text width) across
    /// different OS coordinate spaces and display DPI scaling factors.
    pub fn ui_pointer_speed_ratio(
        &self,
        source_host_id: &str,
        source_display_id: &str,
        source_os: OsKind,
        target_host_id: &str,
        target_display_id: &str,
        target_os: OsKind,
    ) -> f32 {
        let src = self
            .displays
            .iter()
            .find(|d| d.host_id == source_host_id && d.display_id == source_display_id);
        let dst = self
            .displays
            .iter()
            .find(|d| d.host_id == target_host_id && d.display_id == target_display_id);
        match (src, dst) {
            (Some(s), Some(t)) => {
                let s_scale = s.coord_units_per_ui_point(source_os);
                let t_scale = t.coord_units_per_ui_point(target_os);
                if s_scale > 0.1 && t_scale > 0.1 {
                    (t_scale / s_scale).clamp(0.25, 4.0)
                } else {
                    1.0
                }
            }
            _ => 1.0,
        }
    }

    /// Computes the physical pointer speed normalization multiplier when moving from
    /// `source_display_id` on `source_host_id` to `target_display_id` on `target_host_id`
    /// so equal physical hand motion travels equal physical millimeters on both screens.
    pub fn pointer_speed_ratio(
        &self,
        source_host_id: &str,
        source_display_id: &str,
        target_host_id: &str,
        target_display_id: &str,
    ) -> f32 {
        let src = self
            .displays
            .iter()
            .find(|d| d.host_id == source_host_id && d.display_id == source_display_id);
        let dst = self
            .displays
            .iter()
            .find(|d| d.host_id == target_host_id && d.display_id == target_display_id);
        match (src, dst) {
            (Some(s), Some(t)) => {
                let s_ppm = s.px_per_mm();
                let t_ppm = t.px_per_mm();
                if s_ppm > 0.1 && t_ppm > 0.1 {
                    (t_ppm / s_ppm).clamp(0.5, 2.0)
                } else {
                    1.0
                }
            }
            _ => 1.0,
        }
    }

    pub fn find_display(&self, host_id: &str, x: i32, y: i32) -> Option<&DisplayNode> {
        self.displays
            .iter()
            .find(|d| d.host_id == host_id && d.contains_logical(x, y))
    }

    /// Finds the display containing `(x, y)` or, when an OS hook such as Windows `WH_MOUSE_LL`
    /// reports an unclamped overshoot coordinate slightly beyond an outer monitor edge, clamps
    /// `(x, y)` onto the nearest display belonging to `host_id` (within `max_overshoot_px`).
    fn find_display_clamped(
        &self,
        host_id: &str,
        x: i32,
        y: i32,
        max_overshoot_px: i32,
    ) -> Option<(&DisplayNode, i32, i32)> {
        if let Some(d) = self.find_display(host_id, x, y) {
            return Some((d, x, y));
        }
        let max_dist_sq = i64::from(max_overshoot_px) * i64::from(max_overshoot_px);
        let mut best: Option<(&DisplayNode, i32, i32, i64)> = None;
        for d in self.displays.iter().filter(|d| d.host_id == host_id) {
            let r = d.logical_rect;
            let max_x = r.x + (r.width as i32 - 1).max(0);
            let max_y = r.y + (r.height as i32 - 1).max(0);
            let cx = x.clamp(r.x, max_x);
            let cy = y.clamp(r.y, max_y);
            let dx = i64::from(x) - i64::from(cx);
            let dy = i64::from(y) - i64::from(cy);
            let dist_sq = dx * dx + dy * dy;
            if dist_sq <= max_dist_sq {
                match best {
                    None => best = Some((d, cx, cy, dist_sq)),
                    Some((_, _, _, best_dist_sq)) if dist_sq < best_dist_sq => {
                        best = Some((d, cx, cy, dist_sq));
                    }
                    _ => {}
                }
            }
        }
        best.map(|(d, cx, cy, _)| (d, cx, cy))
    }

    /// Builds a physical-millimeter [`DisplayGraph`] for two hosts by preserving each host's
    /// internal multi-monitor arrangement and snapping `remote_displays` flush against
    /// `remote_side` of `local_displays`.
    ///
    /// - For `Top` / `Bottom`, snaps flush against the **primary** display's top/bottom edge
    ///   (horizontally centered on the primary display) so tall rotated side monitors never
    ///   create an uncrossable floating gap above or below the primary monitor.
    /// - For `Left` / `Right`, snaps flush against the outermost display on that side,
    ///   vertically centered on that anchor display.
    ///
    /// Optional `origin_overrides` keyed by `(host_id, display_id)` replace the computed
    /// millimeter origin for fine-grained desk alignment.
    pub fn build_adjacent_layout(
        local_host_id: &str,
        local_displays: &[DisplayDescriptor],
        remote_host_id: &str,
        remote_displays: &[DisplayDescriptor],
        remote_side: Edge,
        origin_overrides: &HashMap<(String, String), CanvasPointMm>,
    ) -> Self {
        Self::build_adjacent_layout_aligned(
            local_host_id,
            local_displays,
            remote_host_id,
            remote_displays,
            remote_side,
            SeamAlign::Center,
            origin_overrides,
        )
    }

    /// Like [`Self::build_adjacent_layout`] with explicit [`SeamAlign`] (`Start`, `Center`, `End`)
    /// along the shared seam (e.g. `Edge::Bottom` + `SeamAlign::Start` aligns left edges flush).
    pub fn build_adjacent_layout_aligned(
        local_host_id: &str,
        local_displays: &[DisplayDescriptor],
        remote_host_id: &str,
        remote_displays: &[DisplayDescriptor],
        remote_side: Edge,
        align: SeamAlign,
        origin_overrides: &HashMap<(String, String), CanvasPointMm>,
    ) -> Self {
        let mut graph = Self::new();
        graph.set_local_host_displays(local_host_id, local_displays, origin_overrides);
        graph.add_peer_displays(
            local_host_id,
            local_displays,
            remote_host_id,
            remote_displays,
            remote_side,
            align,
            origin_overrides,
        );
        graph
    }

    /// Evaluates whether a cursor at logical `(x, y)` on `host_id` crosses into
    /// an adjacent display belonging to a *different* host.
    ///
    /// Note: if another display of the **same** host shares that edge seamlessly
    /// in OS coordinates, the OS handles that transition locally—unless the user
    /// intentionally interleaved a remote display directly adjacent to that edge
    /// on the physical canvas.
    pub fn check_crossing(
        &self,
        host_id: &str,
        x: i32,
        y: i32,
        edge_threshold_px: i32,
    ) -> Option<CrossingTarget> {
        const MAX_EDGE_OVERSHOOT_PX: i32 = 2000;
        let (src, cx, cy) = self.find_display_clamped(host_id, x, y, MAX_EDGE_OVERSHOOT_PX)?;
        let exit_edge = src.hit_edge(cx, cy, edge_threshold_px)?;
        let canvas_pt = src.logical_to_canvas_mm(cx, cy);
        let (sx0, sx1, sy0, sy1) = src.bounds_mm();

        // Suppress crossing inside dead corners.
        let (along, span_start, span_end) = match exit_edge {
            Edge::Left | Edge::Right => (canvas_pt.y, sy0, sy1),
            Edge::Top | Edge::Bottom => (canvas_pt.x, sx0, sx1),
        };
        if self.dead_corner_mm > 0.0
            && (span_end - span_start) > 2.0 * self.dead_corner_mm
            && (along < span_start + self.dead_corner_mm || along > span_end - self.dead_corner_mm)
        {
            return None;
        }

        let mut best: Option<(&DisplayNode, f32)> = None;
        for candidate in &self.displays {
            if candidate.host_id == host_id {
                continue;
            }
            let (cx0, cx1, cy0, cy1) = candidate.bounds_mm();

            let (gap, in_perp_span) = match exit_edge {
                Edge::Right => ((cx0 - sx1).abs(), canvas_pt.y >= cy0 && canvas_pt.y <= cy1),
                Edge::Left => ((sx0 - cx1).abs(), canvas_pt.y >= cy0 && canvas_pt.y <= cy1),
                Edge::Bottom => ((cy0 - sy1).abs(), canvas_pt.x >= cx0 && canvas_pt.x <= cx1),
                Edge::Top => ((sy0 - cy1).abs(), canvas_pt.x >= cx0 && canvas_pt.x <= cx1),
            };

            if in_perp_span && gap <= self.seam_tolerance_mm {
                match best {
                    None => best = Some((candidate, gap)),
                    Some((_, best_gap)) if gap < best_gap => best = Some((candidate, gap)),
                    _ => {}
                }
            }
        }

        let (target, _) = best?;
        let entry_edge = exit_edge.opposite();
        let (entry_x, entry_y) =
            target.project_entry_logical(entry_edge, canvas_pt, self.entry_inset_px);
        let display_offset_mm = (along - span_start).max(0.0);

        Some(CrossingTarget {
            source_display_id: src.display_id.clone(),
            target_host_id: target.host_id.clone(),
            target_display_id: target.display_id.clone(),
            exit_edge,
            entry_edge,
            entry_x,
            entry_y,
            seam_mm: along,
            display_offset_mm,
        })
    }

    /// Projects a remote host's `Leave` transition back into a logical entry coordinate
    /// on `local_host_id`, using `display_offset_mm` relative to the remote display's own
    /// top-left millimeter origin so mismatched local canvas origins still align 1:1.
    pub fn resolve_return_position(
        &self,
        local_host_id: &str,
        remote_host_id: &str,
        remote_display_id: &str,
        remote_exit_edge: Edge,
        display_offset_mm: f32,
    ) -> Option<(i32, i32)> {
        if !display_offset_mm.is_finite() || display_offset_mm < 0.0 {
            return None;
        }
        let remote = self
            .displays
            .iter()
            .find(|d| d.host_id == remote_host_id && d.display_id == remote_display_id)?;
        let entry_edge = remote_exit_edge.opposite();

        let (sx0, sx1, sy0, sy1) = remote.bounds_mm();
        let canvas_pt = match remote_exit_edge {
            Edge::Left => CanvasPointMm {
                x: sx0,
                y: (sy0 + display_offset_mm).clamp(sy0, sy1),
            },
            Edge::Right => CanvasPointMm {
                x: sx1,
                y: (sy0 + display_offset_mm).clamp(sy0, sy1),
            },
            Edge::Top => CanvasPointMm {
                x: (sx0 + display_offset_mm).clamp(sx0, sx1),
                y: sy0,
            },
            Edge::Bottom => CanvasPointMm {
                x: (sx0 + display_offset_mm).clamp(sx0, sx1),
                y: sy1,
            },
        };

        // Prefer a local display whose seam directly spans `canvas_pt`; if slightly outside
        // due to mismatched monitor sizes, clamp onto the closest adjacent local display edge
        // rather than teleporting to the center of the screen.
        let mut best_exact: Option<(&DisplayNode, f32)> = None;
        let mut best_nearest: Option<(&DisplayNode, f32)> = None;
        for candidate in &self.displays {
            if candidate.host_id != local_host_id {
                continue;
            }
            let (cx0, cx1, cy0, cy1) = candidate.bounds_mm();
            let (gap, perp_dist) = match remote_exit_edge {
                Edge::Right => (
                    (cx0 - sx1).abs(),
                    if canvas_pt.y < cy0 {
                        cy0 - canvas_pt.y
                    } else if canvas_pt.y > cy1 {
                        canvas_pt.y - cy1
                    } else {
                        0.0
                    },
                ),
                Edge::Left => (
                    (sx0 - cx1).abs(),
                    if canvas_pt.y < cy0 {
                        cy0 - canvas_pt.y
                    } else if canvas_pt.y > cy1 {
                        canvas_pt.y - cy1
                    } else {
                        0.0
                    },
                ),
                Edge::Bottom => (
                    (cy0 - sy1).abs(),
                    if canvas_pt.x < cx0 {
                        cx0 - canvas_pt.x
                    } else if canvas_pt.x > cx1 {
                        canvas_pt.x - cx1
                    } else {
                        0.0
                    },
                ),
                Edge::Top => (
                    (sy0 - cy1).abs(),
                    if canvas_pt.x < cx0 {
                        cx0 - canvas_pt.x
                    } else if canvas_pt.x > cx1 {
                        canvas_pt.x - cx1
                    } else {
                        0.0
                    },
                ),
            };
            if gap <= self.seam_tolerance_mm {
                if perp_dist == 0.0 {
                    match best_exact {
                        None => best_exact = Some((candidate, gap)),
                        Some((_, g)) if gap < g => best_exact = Some((candidate, gap)),
                        _ => {}
                    }
                } else {
                    match best_nearest {
                        None => best_nearest = Some((candidate, perp_dist)),
                        Some((_, d)) if perp_dist < d => {
                            best_nearest = Some((candidate, perp_dist))
                        }
                        _ => {}
                    }
                }
            }
        }

        let target = best_exact.or(best_nearest).map(|(n, _)| n)?;
        Some(target.project_entry_logical(entry_edge, canvas_pt, self.entry_inset_px))
    }
}

fn layout_host_cluster(host_id: &str, displays: &[DisplayDescriptor]) -> Vec<DisplayNode> {
    let Some(primary) = displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| displays.first())
    else {
        return Vec::new();
    };
    let pr = primary.logical_rect;
    let scale_x = primary.physical_mm.width_mm / pr.width.max(1) as f32;
    let scale_y = primary.physical_mm.height_mm / pr.height.max(1) as f32;

    displays
        .iter()
        .map(|d| {
            let r = d.logical_rect;
            let mut x_mm = (r.x - pr.x) as f32 * scale_x;
            let mut y_mm = (r.y - pr.y) as f32 * scale_y;

            // Snap directly adjacent secondary monitors flush to primary's physical mm edge
            // so slight aspect-ratio differences never create gaps or overlaps.
            if d.display_id != primary.display_id {
                if r.x + r.width as i32 == pr.x {
                    x_mm = -d.physical_mm.width_mm;
                } else if r.x == pr.x + pr.width as i32 {
                    x_mm = primary.physical_mm.width_mm;
                }
                if r.y + r.height as i32 == pr.y {
                    y_mm = -d.physical_mm.height_mm;
                } else if r.y == pr.y + pr.height as i32 {
                    y_mm = primary.physical_mm.height_mm;
                }
            } else {
                x_mm = 0.0;
                y_mm = 0.0;
            }

            DisplayNode::from_descriptor(host_id, d.clone(), CanvasPointMm { x: x_mm, y: y_mm })
        })
        .collect()
}

fn pick_anchor_bounds(
    nodes: &[DisplayNode],
    descriptors: &[DisplayDescriptor],
    side: Edge,
) -> Option<(f32, f32, f32, f32)> {
    if nodes.is_empty() {
        return None;
    }
    let primary_id = descriptors
        .iter()
        .find(|d| d.primary)
        .or_else(|| descriptors.first())
        .map(|d| d.display_id.as_str());

    let anchor = match side {
        // Snap Top/Bottom against the primary display so tall rotated side monitors never
        // float the remote display away from the primary monitor's top/bottom seam.
        Edge::Top | Edge::Bottom => primary_id
            .and_then(|pid| nodes.iter().find(|n| n.display_id == pid))
            .or_else(|| nodes.first()),
        // Snap Left/Right against the outermost display on that side so the remote display
        // never overlaps a secondary monitor.
        Edge::Left => nodes
            .iter()
            .min_by(|a, b| a.bounds_mm().0.total_cmp(&b.bounds_mm().0)),
        Edge::Right => nodes
            .iter()
            .max_by(|a, b| a.bounds_mm().1.total_cmp(&b.bounds_mm().1)),
    }?;
    Some(anchor.bounds_mm())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::CanvasPointMm;
    use rimless_proto::{LogicalRect, PhysicalSizeMm};

    fn make_node(
        host: &str,
        id: &str,
        logical: LogicalRect,
        mm: PhysicalSizeMm,
        origin: CanvasPointMm,
    ) -> DisplayNode {
        DisplayNode {
            host_id: host.into(),
            display_id: id.into(),
            name: id.into(),
            logical_rect: logical,
            dpi_scale: 1.0,
            physical_mm: mm,
            canvas_origin_mm: origin,
            online: true,
        }
    }

    #[test]
    fn supports_interleaved_monitors_from_same_host() {
        // Physical desk: [Win-Left (530x300mm)] [Mac-Center (600x340mm)] [Win-Right (530x300mm)]
        let mut graph = DisplayGraph::new();
        graph.dead_corner_mm = 0.0;

        graph.add_display(make_node(
            "win",
            "win-left",
            LogicalRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            PhysicalSizeMm {
                width_mm: 530.0,
                height_mm: 300.0,
            },
            CanvasPointMm { x: 0.0, y: 20.0 },
        ));
        graph.add_display(make_node(
            "mac",
            "mac-center",
            LogicalRect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            },
            PhysicalSizeMm {
                width_mm: 600.0,
                height_mm: 340.0,
            },
            CanvasPointMm { x: 530.0, y: 0.0 },
        ));
        graph.add_display(make_node(
            "win",
            "win-right",
            LogicalRect {
                x: 1920,
                y: 0,
                width: 1920,
                height: 1080,
            },
            PhysicalSizeMm {
                width_mm: 530.0,
                height_mm: 300.0,
            },
            CanvasPointMm { x: 1130.0, y: 20.0 },
        ));

        // Crossing right edge of Win-Left at vertical midpoint (y=540 -> canvas y=170mm)
        // must land on Mac-Center's left edge at physical y=170mm -> logical y=720!
        let to_mac = graph.check_crossing("win", 1919, 540, 0).unwrap();
        assert_eq!(to_mac.target_host_id, "mac");
        assert_eq!(to_mac.target_display_id, "mac-center");
        assert_eq!(to_mac.entry_edge, Edge::Left);
        assert_eq!(to_mac.entry_x, graph.entry_inset_px);
        assert!((to_mac.entry_y - 720).abs() <= 1);

        // Crossing right edge of Mac-Center at midpoint (y=720 -> canvas y=170mm)
        // must land on Win-Right's left edge at logical x=1920+inset, y=540!
        let to_win_right = graph.check_crossing("mac", 2559, 720, 0).unwrap();
        assert_eq!(to_win_right.target_host_id, "win");
        assert_eq!(to_win_right.target_display_id, "win-right");
        assert_eq!(to_win_right.entry_x, 1920 + graph.entry_inset_px);
        assert!((to_win_right.entry_y - 540).abs() <= 1);

        // Top 20mm of Mac-Center does NOT overlap Win-Left (which starts at y=20mm),
        // so pushing left at y=0 is blocked like a real physical wall.
        assert!(graph.check_crossing("mac", 0, 10, 0).is_none());
    }

    #[test]
    fn dead_corner_suppresses_accidental_corner_hops() {
        let mut graph = DisplayGraph::new();
        graph.dead_corner_mm = 15.0;

        graph.add_display(make_node(
            "mac",
            "mac-1",
            LogicalRect {
                x: 0,
                y: 0,
                width: 2000,
                height: 1000,
            },
            PhysicalSizeMm {
                width_mm: 600.0,
                height_mm: 300.0,
            },
            CanvasPointMm { x: 0.0, y: 0.0 },
        ));
        graph.add_display(make_node(
            "win",
            "win-1",
            LogicalRect {
                x: 0,
                y: 0,
                width: 2000,
                height: 1000,
            },
            PhysicalSizeMm {
                width_mm: 600.0,
                height_mm: 300.0,
            },
            CanvasPointMm { x: 600.0, y: 0.0 },
        ));

        // Top-right corner (y=5 -> 1.5mm < 15mm dead corner) is suppressed.
        assert!(graph.check_crossing("mac", 1999, 5, 0).is_none());
        // Center of right edge crosses cleanly.
        assert!(graph.check_crossing("mac", 1999, 500, 0).is_some());
    }

    #[test]
    fn adjacent_layout_places_multi_monitor_desk_and_supports_roundtrip_crossing() {
        let desk_displays = vec![
            DisplayDescriptor {
                display_id: "cg-3".into(),
                name: "Display 1 (Main)".into(),
                primary: true,
                logical_rect: LogicalRect {
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
                dpi_scale: 2.0,
                physical_mm: PhysicalSizeMm {
                    width_mm: 599.3,
                    height_mm: 340.2,
                },
            },
            DisplayDescriptor {
                display_id: "cg-1".into(),
                name: "Display 2 (Vertical)".into(),
                primary: false,
                logical_rect: LogicalRect {
                    x: -1440,
                    y: -519,
                    width: 1440,
                    height: 2560,
                },
                dpi_scale: 2.0,
                physical_mm: PhysicalSizeMm {
                    width_mm: 340.2,
                    height_mm: 599.3,
                },
            },
        ];
        let laptop_displays = vec![DisplayDescriptor {
            display_id: "cg-1".into(),
            name: "MacBook".into(),
            primary: true,
            logical_rect: LogicalRect {
                x: 0,
                y: 0,
                width: 1710,
                height: 1107,
            },
            dpi_scale: 2.0,
            physical_mm: PhysicalSizeMm {
                width_mm: 326.6,
                height_mm: 211.4,
            },
        }];

        let graph = DisplayGraph::build_adjacent_layout(
            "desk",
            &desk_displays,
            "laptop",
            &laptop_displays,
            Edge::Right,
            &HashMap::new(),
        );

        // Crossing right edge of Main 27" at vertical midpoint enters MacBook's left edge.
        let cross = graph.check_crossing("desk", 2559, 720, 1).unwrap();
        assert_eq!(cross.target_host_id, "laptop");
        assert_eq!(cross.target_display_id, "cg-1");
        assert_eq!(cross.entry_edge, Edge::Left);
        assert_eq!(cross.entry_x, graph.entry_inset_px);

        // Returning off MacBook's left edge using display-relative `display_offset_mm` from
        // MacBook's own canvas MUST project back onto Main 27"'s right edge at exact midpoint y=720!
        let graph_laptop_right = DisplayGraph::build_adjacent_layout(
            "laptop",
            &laptop_displays,
            "desk",
            &desk_displays,
            Edge::Left,
            &HashMap::new(),
        );
        let back_from_laptop = graph_laptop_right
            .check_crossing("laptop", 0, cross.entry_y, 2)
            .unwrap();
        let ret = graph
            .resolve_return_position(
                "desk",
                "laptop",
                "cg-1",
                back_from_laptop.exit_edge,
                back_from_laptop.display_offset_mm,
            )
            .unwrap();
        assert_eq!(ret.0, 2559 - graph.entry_inset_px);
        assert!((ret.1 - 720).abs() <= 5);

        // Now verify `--side top` on Desk (with tall vertical left monitor) + `--side bottom` on MacBook!
        let graph_top = DisplayGraph::build_adjacent_layout(
            "desk",
            &desk_displays,
            "laptop",
            &laptop_displays,
            Edge::Top,
            &HashMap::new(),
        );
        // Pushing UP at top-center of Main 27" (x=1280, y=0) MUST cross directly into MacBook's bottom edge!
        let to_top = graph_top.check_crossing("desk", 1280, 0, 2).unwrap();
        assert_eq!(to_top.target_host_id, "laptop");
        assert_eq!(to_top.entry_edge, Edge::Bottom);
        assert_eq!(to_top.entry_y, 1106 - graph_top.entry_inset_px);
        assert!((to_top.entry_x - 855).abs() <= 3);

        // Symmetrically on MacBook (`--side bottom`), pushing DOWN at bottom-center (x=855, y=1106)
        // MUST cross directly into Main 27"'s top edge at x=1280, AND returning via `display_offset_mm`
        // MUST land back on Main 27"'s top edge at x=1280 (NEVER center of screen)!
        let graph_bottom = DisplayGraph::build_adjacent_layout(
            "laptop",
            &laptop_displays,
            "desk",
            &desk_displays,
            Edge::Bottom,
            &HashMap::new(),
        );
        let to_desk = graph_bottom.check_crossing("laptop", 855, 1106, 2).unwrap();
        assert_eq!(to_desk.target_host_id, "desk");
        assert_eq!(to_desk.target_display_id, "cg-3");
        assert_eq!(to_desk.entry_edge, Edge::Top);
        assert!((to_desk.entry_x - 1280).abs() <= 3);

        let ret_to_desk = graph_top
            .resolve_return_position(
                "desk",
                "laptop",
                "cg-1",
                to_desk.exit_edge,
                to_desk.display_offset_mm,
            )
            .unwrap();
        assert!((ret_to_desk.0 - 1280).abs() <= 3);
        assert_eq!(ret_to_desk.1, graph_top.entry_inset_px);

        // L-shaped dual-seam desk layout: MacBook below Main 27" (`Bottom + Start`), flush with
        // BOTH Main 27"'s bottom edge AND Left Vertical 27"'s lower-right edge!
        let graph_l_desk = DisplayGraph::build_adjacent_layout_aligned(
            "desk",
            &desk_displays,
            "laptop",
            &laptop_displays,
            Edge::Bottom,
            SeamAlign::Start,
            &HashMap::new(),
        );
        let graph_l_laptop = DisplayGraph::build_adjacent_layout_aligned(
            "laptop",
            &laptop_displays,
            "desk",
            &desk_displays,
            Edge::Top,
            SeamAlign::Start,
            &HashMap::new(),
        );

        // Seam 1: Main 27" Bottom (left side, x=640) <-> MacBook Top
        let down = graph_l_desk.check_crossing("desk", 640, 1439, 2).unwrap();
        assert_eq!(down.target_host_id, "laptop");
        assert_eq!(down.entry_edge, Edge::Top);
        let up = graph_l_laptop
            .check_crossing("laptop", down.entry_x, 0, 2)
            .unwrap();
        assert_eq!(up.target_host_id, "desk");
        assert_eq!(up.target_display_id, "cg-3");
        assert!((up.entry_x - 640).abs() <= 3);

        // Seam 2: Left Vertical 27" lower-right edge (x=-1, y=1700 -> y_mm ~ 400mm) <-> MacBook Left!
        let side_in = graph_l_desk.check_crossing("desk", -1, 1700, 2).unwrap();
        assert_eq!(side_in.target_host_id, "laptop");
        assert_eq!(side_in.entry_edge, Edge::Left);
        let side_back = graph_l_laptop
            .check_crossing("laptop", 0, side_in.entry_y, 2)
            .unwrap();
        assert_eq!(side_back.target_host_id, "desk");
        assert_eq!(side_back.target_display_id, "cg-1");
        assert_eq!(side_back.entry_edge, Edge::Right);
        assert!((side_back.entry_y - 1700).abs() <= 5);
    }

    #[test]
    fn unclamped_windows_hook_overshoot_crosses_all_four_outer_edges() {
        let win_displays = vec![DisplayDescriptor {
            display_id: r"\\.\DISPLAY1".into(),
            name: "DELL U2723QE".into(),
            primary: true,
            logical_rect: LogicalRect {
                x: 0,
                y: 0,
                width: 3840,
                height: 2160,
            },
            dpi_scale: 1.75,
            physical_mm: PhysicalSizeMm {
                width_mm: 597.0,
                height_mm: 336.0,
            },
        }];
        let mac_displays = vec![DisplayDescriptor {
            display_id: "cg-1".into(),
            name: "MacBook Pro".into(),
            primary: true,
            logical_rect: LogicalRect {
                x: 0,
                y: 0,
                width: 1728,
                height: 1117,
            },
            dpi_scale: 2.0,
            physical_mm: PhysicalSizeMm {
                width_mm: 344.2,
                height_mm: 222.5,
            },
        }];

        // PC on top, Mac on bottom (`--side bottom` on PC)
        let graph_bottom = DisplayGraph::build_adjacent_layout(
            "win",
            &win_displays,
            "mac",
            &mac_displays,
            Edge::Bottom,
            &HashMap::new(),
        );
        // Windows `WH_MOUSE_LL` delivers unclamped `y = 2168` (> 2159) when pushing downward.
        let down = graph_bottom.check_crossing("win", 1920, 2168, 2).unwrap();
        assert_eq!(down.target_host_id, "mac");
        assert_eq!(down.exit_edge, Edge::Bottom);
        assert_eq!(down.entry_edge, Edge::Top);
        assert!((down.entry_x - 864).abs() <= 3);
        assert_eq!(down.entry_y, graph_bottom.entry_inset_px);

        // Far bogus coordinates beyond overshoot guard must still be ignored.
        assert!(graph_bottom
            .check_crossing("win", 1920, 10_000, 2)
            .is_none());

        // Also verify Top, Left, Right overshoots.
        let graph_top = DisplayGraph::build_adjacent_layout(
            "win",
            &win_displays,
            "mac",
            &mac_displays,
            Edge::Top,
            &HashMap::new(),
        );
        assert_eq!(
            graph_top
                .check_crossing("win", 1920, -12, 2)
                .unwrap()
                .exit_edge,
            Edge::Top
        );

        let graph_left = DisplayGraph::build_adjacent_layout(
            "win",
            &win_displays,
            "mac",
            &mac_displays,
            Edge::Left,
            &HashMap::new(),
        );
        assert_eq!(
            graph_left
                .check_crossing("win", -15, 1080, 2)
                .unwrap()
                .exit_edge,
            Edge::Left
        );

        let graph_right = DisplayGraph::build_adjacent_layout(
            "win",
            &win_displays,
            "mac",
            &mac_displays,
            Edge::Right,
            &HashMap::new(),
        );
        assert_eq!(
            graph_right
                .check_crossing("win", 3855, 1080, 2)
                .unwrap()
                .exit_edge,
            Edge::Right
        );
    }

    #[test]
    fn ui_pointer_speed_ratio_aligns_ui_logical_units_across_os_and_dpi() {
        let mut graph = DisplayGraph::new();
        let mut win_175 = make_node(
            "win1",
            "d-4k",
            LogicalRect {
                x: 0,
                y: 0,
                width: 3840,
                height: 2160,
            },
            PhysicalSizeMm {
                width_mm: 597.0,
                height_mm: 336.0,
            },
            CanvasPointMm { x: 0.0, y: 0.0 },
        );
        win_175.dpi_scale = 1.75;
        let mut win_200 = make_node(
            "win2",
            "d-4k-200",
            LogicalRect {
                x: 0,
                y: 0,
                width: 3840,
                height: 2160,
            },
            PhysicalSizeMm {
                width_mm: 597.0,
                height_mm: 336.0,
            },
            CanvasPointMm { x: 597.0, y: 0.0 },
        );
        win_200.dpi_scale = 2.0;
        let mut mac_16 = make_node(
            "mac1",
            "d-mbp",
            LogicalRect {
                x: 0,
                y: 0,
                width: 1728,
                height: 1117,
            },
            PhysicalSizeMm {
                width_mm: 344.2,
                height_mm: 222.5,
            },
            CanvasPointMm { x: 0.0, y: 336.0 },
        );
        mac_16.dpi_scale = 2.0;
        let mut mac_27 = make_node(
            "mac2",
            "d-studio",
            LogicalRect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            },
            PhysicalSizeMm {
                width_mm: 597.0,
                height_mm: 336.0,
            },
            CanvasPointMm { x: 344.2, y: 336.0 },
        );
        mac_27.dpi_scale = 2.0;
        let win_100 = make_node(
            "win3",
            "d-1080",
            LogicalRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            PhysicalSizeMm {
                width_mm: 527.0,
                height_mm: 296.0,
            },
            CanvasPointMm { x: -527.0, y: 0.0 },
        );
        for node in [win_175, win_200, mac_16, mac_27, win_100] {
            graph.add_display(node);
        }

        // Windows 175% -> macOS Retina: 1.0 / 1.75
        let win_to_mac = graph.ui_pointer_speed_ratio(
            "win1",
            "d-4k",
            OsKind::Windows,
            "mac1",
            "d-mbp",
            OsKind::MacOS,
        );
        assert!((win_to_mac - (1.0 / 1.75)).abs() < 1e-4);

        // macOS Retina -> Windows 175%: 1.75 / 1.0
        let mac_to_win = graph.ui_pointer_speed_ratio(
            "mac1",
            "d-mbp",
            OsKind::MacOS,
            "win1",
            "d-4k",
            OsKind::Windows,
        );
        assert!((mac_to_win - 1.75).abs() < 1e-4);

        // macOS -> macOS: 1.0 (matches Apple Universal Control / native extended displays)
        let mac_to_mac = graph.ui_pointer_speed_ratio(
            "mac1",
            "d-mbp",
            OsKind::MacOS,
            "mac2",
            "d-studio",
            OsKind::MacOS,
        );
        assert!((mac_to_mac - 1.0).abs() < 1e-4);

        // Windows 200% -> Windows 100%: 1.0 / 2.0 = 0.5
        let win_to_win = graph.ui_pointer_speed_ratio(
            "win2",
            "d-4k-200",
            OsKind::Windows,
            "win3",
            "d-1080",
            OsKind::Windows,
        );
        assert!((win_to_win - 0.5).abs() < 1e-4);
    }
}
