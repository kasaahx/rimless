use std::collections::HashMap;

use rimless_proto::{DisplayDescriptor, Edge};
use serde::{Deserialize, Serialize};

use crate::display::{CanvasPointMm, DisplayNode};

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
        let mut graph = Self::new();
        let local_nodes = layout_host_cluster(local_host_id, local_displays);
        let mut remote_nodes = layout_host_cluster(remote_host_id, remote_displays);

        if let (Some(local_anchor), Some(remote_anchor)) = (
            pick_anchor_bounds(&local_nodes, local_displays, remote_side),
            pick_anchor_bounds(&remote_nodes, remote_displays, remote_side.opposite()),
        ) {
            let (lx0, lx1, ly0, ly1) = local_anchor;
            let (rx0, rx1, ry0, ry1) = remote_anchor;
            let l_cx = (lx0 + lx1) * 0.5;
            let l_cy = (ly0 + ly1) * 0.5;
            let r_cx = (rx0 + rx1) * 0.5;
            let r_cy = (ry0 + ry1) * 0.5;

            let (dx, dy) = match remote_side {
                Edge::Right => (lx1 - rx0, l_cy - r_cy),
                Edge::Left => (lx0 - rx1, l_cy - r_cy),
                Edge::Bottom => (l_cx - r_cx, ly1 - ry0),
                Edge::Top => (l_cx - r_cx, ly0 - ry1),
            };
            for node in &mut remote_nodes {
                node.canvas_origin_mm.x += dx;
                node.canvas_origin_mm.y += dy;
            }
        }

        for mut node in local_nodes.into_iter().chain(remote_nodes) {
            if let Some(&override_mm) =
                origin_overrides.get(&(node.host_id.clone(), node.display_id.clone()))
            {
                node.canvas_origin_mm = override_mm;
            }
            graph.add_display(node);
        }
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

    /// Projects a remote host's `Leave` transition back into a logical entry coordinate
    /// on `local_host_id`, or falls back to the center of the local primary display.
    pub fn resolve_return_position(
        &self,
        local_host_id: &str,
        remote_host_id: &str,
        remote_display_id: &str,
        remote_exit_edge: Edge,
        seam_mm: f32,
    ) -> Option<(i32, i32)> {
        let remote = self
            .displays
            .iter()
            .find(|d| d.host_id == remote_host_id && d.display_id == remote_display_id);
        let entry_edge = remote_exit_edge.opposite();

        if let Some(src) = remote {
            let (sx0, sx1, sy0, sy1) = src.bounds_mm();
            let canvas_pt = match remote_exit_edge {
                Edge::Left => CanvasPointMm { x: sx0, y: seam_mm },
                Edge::Right => CanvasPointMm { x: sx1, y: seam_mm },
                Edge::Top => CanvasPointMm { x: seam_mm, y: sy0 },
                Edge::Bottom => CanvasPointMm { x: seam_mm, y: sy1 },
            };

            let mut best: Option<(&DisplayNode, f32)> = None;
            for candidate in &self.displays {
                if candidate.host_id != local_host_id {
                    continue;
                }
                let (cx0, cx1, cy0, cy1) = candidate.bounds_mm();
                let (gap, in_span) = match remote_exit_edge {
                    Edge::Right => ((cx0 - sx1).abs(), canvas_pt.y >= cy0 && canvas_pt.y <= cy1),
                    Edge::Left => ((sx0 - cx1).abs(), canvas_pt.y >= cy0 && canvas_pt.y <= cy1),
                    Edge::Bottom => ((cy0 - sy1).abs(), canvas_pt.x >= cx0 && canvas_pt.x <= cx1),
                    Edge::Top => ((sy0 - cy1).abs(), canvas_pt.x >= cx0 && canvas_pt.x <= cx1),
                };
                if in_span && gap <= self.seam_tolerance_mm {
                    match best {
                        None => best = Some((candidate, gap)),
                        Some((_, g)) if gap < g => best = Some((candidate, gap)),
                        _ => {}
                    }
                }
            }

            if let Some((target, _)) = best {
                return Some(target.project_entry_logical(
                    entry_edge,
                    canvas_pt,
                    self.entry_inset_px,
                ));
            }
        }

        // Fallback: center of the first local display.
        self.displays
            .iter()
            .find(|d| d.host_id == local_host_id)
            .map(|d| {
                (
                    d.logical_rect.x + (d.logical_rect.width as i32) / 2,
                    d.logical_rect.y + (d.logical_rect.height as i32) / 2,
                )
            })
    }
}

fn layout_host_cluster(host_id: &str, displays: &[DisplayDescriptor]) -> Vec<DisplayNode> {
    let Some(primary) = displays.iter().find(|d| d.primary).or_else(|| displays.first()) else {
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
        assert!(cross.entry_x >= 1 && cross.entry_x <= 5);

        // Returning off MacBook's left edge projects cleanly back onto Main 27"'s right edge.
        let ret = graph
            .resolve_return_position("desk", "laptop", "cg-1", Edge::Left, cross.seam_mm)
            .unwrap();
        assert!(ret.0 >= 2550 && ret.0 < 2560);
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
        assert!((to_top.entry_y - 1103).abs() <= 2);

        // Symmetrically on MacBook (`--side bottom`), pushing DOWN at bottom-center (x=855, y=1106)
        // MUST cross directly into Main 27"'s top edge!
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
    }
}
