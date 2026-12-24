use rimless_proto::Edge;
use serde::{Deserialize, Serialize};

use crate::display::DisplayNode;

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
            entry_inset_px: 3,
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

    pub fn displays(&self) -> &[DisplayNode] {
        &self.displays
    }

    pub fn find_display(&self, host_id: &str, x: i32, y: i32) -> Option<&DisplayNode> {
        self.displays
            .iter()
            .find(|d| d.host_id == host_id && d.contains_logical(x, y))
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
        let src = self.find_display(host_id, x, y)?;
        let exit_edge = src.hit_edge(x, y, edge_threshold_px)?;
        let canvas_pt = src.logical_to_canvas_mm(x, y);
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

        Some(CrossingTarget {
            source_display_id: src.display_id.clone(),
            target_host_id: target.host_id.clone(),
            target_display_id: target.display_id.clone(),
            exit_edge,
            entry_edge,
            entry_x,
            entry_y,
            seam_mm: along,
        })
    }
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
        assert_eq!(to_mac.entry_x, 3);
        assert!((to_mac.entry_y - 720).abs() <= 1);

        // Crossing right edge of Mac-Center at midpoint (y=720 -> canvas y=170mm)
        // must land on Win-Right's left edge at logical x=1920+3, y=540!
        let to_win_right = graph.check_crossing("mac", 2559, 720, 0).unwrap();
        assert_eq!(to_win_right.target_host_id, "win");
        assert_eq!(to_win_right.target_display_id, "win-right");
        assert_eq!(to_win_right.entry_x, 1923);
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
}
