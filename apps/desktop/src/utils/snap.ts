import type { DisplayNode } from "../types";

export interface SnapGuide {
  orientation: "vertical" | "horizontal";
  posMm: number;
  startMm: number;
  endMm: number;
}

export interface SnapResult {
  x: number;
  y: number;
  guides: SnapGuide[];
}

export interface GroupSnapResult {
  dx: number;
  dy: number;
  guides: SnapGuide[];
}

export interface SeamSegment {
  id: string;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  orientation: "vertical" | "horizontal";
}

/**
 * Magnetically snaps a rigid group of displays belonging to the same host (preserving their
 * native OS relative layout) to any other host's displays on the desk canvas.
 */
export function snapDisplayGroup(
  group: DisplayNode[],
  proposedDx: number,
  proposedDy: number,
  otherHostDisplays: DisplayNode[],
  thresholdMm = 18
): GroupSnapResult {
  let bestDx = proposedDx;
  let bestDistX = thresholdMm + 1;
  let xGuide: SnapGuide | null = null;

  let bestDy = proposedDy;
  let bestDistY = thresholdMm + 1;
  let yGuide: SnapGuide | null = null;

  for (const node of group) {
    const baseX = node.canvas_origin_mm.x;
    const baseY = node.canvas_origin_mm.y;
    const w = node.physical_mm.width_mm;
    const h = node.physical_mm.height_mm;
    const propX = baseX + proposedDx;
    const propY = baseY + proposedDy;

    for (const other of otherHostDisplays) {
      const ox0 = other.canvas_origin_mm.x;
      const oy0 = other.canvas_origin_mm.y;
      const ow = other.physical_mm.width_mm;
      const oh = other.physical_mm.height_mm;
      const ox1 = ox0 + ow;
      const oy1 = oy0 + oh;

      const minY = Math.min(propY, oy0) - 20;
      const maxY = Math.max(propY + h, oy1) + 20;
      const minX = Math.min(propX, ox0) - 20;
      const maxX = Math.max(propX + w, ox1) + 20;

      const xCandidates: Array<{ targetX: number; guidePos: number }> = [
        { targetX: ox1, guidePos: ox1 },
        { targetX: ox0 - w, guidePos: ox0 },
        { targetX: ox0, guidePos: ox0 },
        { targetX: ox1 - w, guidePos: ox1 },
        { targetX: ox0 + (ow - w) / 2, guidePos: ox0 + ow / 2 },
      ];
      for (const c of xCandidates) {
        const dist = Math.abs(propX - c.targetX);
        if (dist < bestDistX) {
          bestDistX = dist;
          bestDx = c.targetX - baseX;
          xGuide = { orientation: "vertical", posMm: c.guidePos, startMm: minY, endMm: maxY };
        }
      }

      const yCandidates: Array<{ targetY: number; guidePos: number }> = [
        { targetY: oy1, guidePos: oy1 },
        { targetY: oy0 - h, guidePos: oy0 },
        { targetY: oy0, guidePos: oy0 },
        { targetY: oy1 - h, guidePos: oy1 },
        { targetY: oy0 + (oh - h) / 2, guidePos: oy0 + oh / 2 },
      ];
      for (const c of yCandidates) {
        const dist = Math.abs(propY - c.targetY);
        if (dist < bestDistY) {
          bestDistY = dist;
          bestDy = c.targetY - baseY;
          yGuide = { orientation: "horizontal", posMm: c.guidePos, startMm: minX, endMm: maxX };
        }
      }
    }
  }

  const guides: SnapGuide[] = [];
  if (xGuide) guides.push(xGuide);
  if (yGuide) guides.push(yGuide);

  return {
    dx: Math.round(bestDx * 10) / 10,
    dy: Math.round(bestDy * 10) / 10,
    guides,
  };
}

/**
 * Magnetically snaps a single dragged display to any other display on the desk canvas.
 */
export function snapDisplayPosition(
  dragging: DisplayNode,
  proposedX: number,
  proposedY: number,
  others: DisplayNode[],
  thresholdMm = 18
): SnapResult {
  const res = snapDisplayGroup(
    [dragging],
    proposedX - dragging.canvas_origin_mm.x,
    proposedY - dragging.canvas_origin_mm.y,
    others,
    thresholdMm
  );
  return {
    x: Math.round((dragging.canvas_origin_mm.x + res.dx) * 10) / 10,
    y: Math.round((dragging.canvas_origin_mm.y + res.dy) * 10) / 10,
    guides: res.guides,
  };
}

/**
 * Finds all active cross-host physical seams (within 12 mm tolerance) so the canvas
 * can highlight exact cursor crossing corridors in real time.
 */
export function findCrossHostSeams(displays: DisplayNode[], toleranceMm = 12): SeamSegment[] {
  const seams: SeamSegment[] = [];
  for (let i = 0; i < displays.length; i++) {
    for (let j = i + 1; j < displays.length; j++) {
      const a = displays[i];
      const b = displays[j];
      if (a.host_id === b.host_id) continue;
      if (a.online === false || b.online === false) continue;

      const ax0 = a.canvas_origin_mm.x;
      const ay0 = a.canvas_origin_mm.y;
      const ax1 = ax0 + a.physical_mm.width_mm;
      const ay1 = ay0 + a.physical_mm.height_mm;

      const bx0 = b.canvas_origin_mm.x;
      const by0 = b.canvas_origin_mm.y;
      const bx1 = bx0 + b.physical_mm.width_mm;
      const by1 = by0 + b.physical_mm.height_mm;

      // Vertical seam (a.right ~= b.left or b.right ~= a.left)
      const yStart = Math.max(ay0, by0);
      const yEnd = Math.min(ay1, by1);
      if (yEnd - yStart > 20) {
        if (Math.abs(ax1 - bx0) <= toleranceMm) {
          const x = (ax1 + bx0) / 2;
          seams.push({
            id: `${a.host_id}:${a.display_id}-${b.host_id}:${b.display_id}-vr`,
            x1: x,
            y1: yStart,
            x2: x,
            y2: yEnd,
            orientation: "vertical",
          });
        } else if (Math.abs(bx1 - ax0) <= toleranceMm) {
          const x = (bx1 + ax0) / 2;
          seams.push({
            id: `${a.host_id}:${a.display_id}-${b.host_id}:${b.display_id}-vl`,
            x1: x,
            y1: yStart,
            x2: x,
            y2: yEnd,
            orientation: "vertical",
          });
        }
      }

      // Horizontal seam (a.bottom ~= b.top or b.bottom ~= a.top)
      const xStart = Math.max(ax0, bx0);
      const xEnd = Math.min(ax1, bx1);
      if (xEnd - xStart > 20) {
        if (Math.abs(ay1 - by0) <= toleranceMm) {
          const y = (ay1 + by0) / 2;
          seams.push({
            id: `${a.host_id}:${a.display_id}-${b.host_id}:${b.display_id}-hb`,
            x1: xStart,
            y1: y,
            x2: xEnd,
            y2: y,
            orientation: "horizontal",
          });
        } else if (Math.abs(by1 - ay0) <= toleranceMm) {
          const y = (by1 + ay0) / 2;
          seams.push({
            id: `${a.host_id}:${a.display_id}-${b.host_id}:${b.display_id}-ht`,
            x1: xStart,
            y1: y,
            x2: xEnd,
            y2: y,
            orientation: "horizontal",
          });
        }
      }
    }
  }
  return seams;
}
