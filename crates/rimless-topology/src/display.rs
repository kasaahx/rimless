use rimless_proto::{DisplayDescriptor, Edge, LogicalRect, OsKind, PhysicalSizeMm};
use serde::{Deserialize, Serialize};

/// Position on the unified multi-host physical desk canvas (millimeters).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CanvasPointMm {
    pub x: f32,
    pub y: f32,
}

/// A single physical display positioned on the unified Rimless canvas.
///
/// Unlike per-computer bounding boxes, multiple displays from the same host are
/// modeled independently so they can be interleaved with displays from other hosts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayNode {
    pub host_id: String,
    pub display_id: String,
    pub name: String,
    pub logical_rect: LogicalRect,
    pub dpi_scale: f32,
    pub physical_mm: PhysicalSizeMm,
    /// Top-left origin of this physical monitor on the unified desk canvas (mm).
    pub canvas_origin_mm: CanvasPointMm,
    /// `false` when this tile is a remembered offline screen kept for layout restore.
    #[serde(default = "default_display_online")]
    pub online: bool,
}

fn default_display_online() -> bool {
    true
}

impl DisplayNode {
    pub fn from_descriptor(
        host_id: impl Into<String>,
        desc: DisplayDescriptor,
        canvas_origin_mm: CanvasPointMm,
    ) -> Self {
        Self {
            host_id: host_id.into(),
            display_id: desc.display_id,
            name: desc.name,
            logical_rect: desc.logical_rect,
            dpi_scale: desc.dpi_scale,
            physical_mm: desc.physical_mm,
            canvas_origin_mm,
            online: true,
        }
    }

    pub fn contains_logical(&self, x: i32, y: i32) -> bool {
        let r = self.logical_rect;
        x >= r.x && x < r.x + r.width as i32 && y >= r.y && y < r.y + r.height as i32
    }

    /// Logical pixels per physical millimeter for this display.
    pub fn px_per_mm(&self) -> f32 {
        if self.physical_mm.width_mm > 1.0 && self.logical_rect.width > 0 {
            self.logical_rect.width as f32 / self.physical_mm.width_mm
        } else {
            4.0
        }
    }

    /// Coordinate units per UI logical point (DIP / pt) for this display's OS coordinate space.
    ///
    /// - Windows (`Per-Monitor-Aware V2`): `logical_rect` and pointer deltas are in physical
    ///   pixels, so one UI logical pixel (DIP) spans `dpi_scale` coordinate units (e.g. `1.75`).
    /// - macOS: CoreGraphics `logical_rect` and pointer deltas are already in UI logical points,
    ///   so one UI logical point spans `1.0` coordinate unit regardless of Retina `dpi_scale`.
    pub fn coord_units_per_ui_point(&self, os: OsKind) -> f32 {
        match os {
            OsKind::Windows => self.dpi_scale.clamp(1.0, 4.0),
            OsKind::MacOS => 1.0,
        }
    }

    /// Physical millimeter extents `(min_x, max_x, min_y, max_y)` on the canvas.
    pub fn bounds_mm(&self) -> (f32, f32, f32, f32) {
        let x0 = self.canvas_origin_mm.x;
        let y0 = self.canvas_origin_mm.y;
        (
            x0,
            x0 + self.physical_mm.width_mm,
            y0,
            y0 + self.physical_mm.height_mm,
        )
    }

    /// Converts a logical coordinate inside this display into a canvas millimeter point.
    pub fn logical_to_canvas_mm(&self, x: i32, y: i32) -> CanvasPointMm {
        let r = self.logical_rect;
        let rx = if r.width > 1 {
            ((x - r.x) as f32 / (r.width - 1) as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ry = if r.height > 1 {
            ((y - r.y) as f32 / (r.height - 1) as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        CanvasPointMm {
            x: self.canvas_origin_mm.x + rx * self.physical_mm.width_mm,
            y: self.canvas_origin_mm.y + ry * self.physical_mm.height_mm,
        }
    }

    /// Projects a canvas millimeter point onto a logical entry coordinate inside
    /// this display along `entry_edge`, inset by `inset_px` to avoid instant bounce-back.
    pub fn project_entry_logical(
        &self,
        entry_edge: Edge,
        canvas_mm: CanvasPointMm,
        inset_px: i32,
    ) -> (i32, i32) {
        let r = self.logical_rect;
        let rx = if self.physical_mm.width_mm > 0.0 {
            ((canvas_mm.x - self.canvas_origin_mm.x) / self.physical_mm.width_mm).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let ry = if self.physical_mm.height_mm > 0.0 {
            ((canvas_mm.y - self.canvas_origin_mm.y) / self.physical_mm.height_mm).clamp(0.0, 1.0)
        } else {
            0.5
        };

        let max_x = r.x + (r.width as i32 - 1).max(0);
        let max_y = r.y + (r.height as i32 - 1).max(0);
        let mapped_x =
            (r.x + (rx * (r.width.saturating_sub(1)) as f32).round() as i32).clamp(r.x, max_x);
        let mapped_y =
            (r.y + (ry * (r.height.saturating_sub(1)) as f32).round() as i32).clamp(r.y, max_y);

        match entry_edge {
            Edge::Left => ((r.x + inset_px).min(max_x), mapped_y),
            Edge::Right => ((max_x - inset_px).max(r.x), mapped_y),
            Edge::Top => (mapped_x, (r.y + inset_px).min(max_y)),
            Edge::Bottom => (mapped_x, (max_y - inset_px).max(r.y)),
        }
    }

    /// Checks whether logical point `(x, y)` sits on one of this display's edges.
    pub fn hit_edge(&self, x: i32, y: i32, threshold_px: i32) -> Option<Edge> {
        let r = self.logical_rect;
        let max_x = r.x + r.width as i32 - 1;
        let max_y = r.y + r.height as i32 - 1;

        if x <= r.x + threshold_px {
            Some(Edge::Left)
        } else if x >= max_x - threshold_px {
            Some(Edge::Right)
        } else if y <= r.y + threshold_px {
            Some(Edge::Top)
        } else if y >= max_y - threshold_px {
            Some(Edge::Bottom)
        } else {
            None
        }
    }
}
