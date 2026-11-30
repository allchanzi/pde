//! Edge routing for the map: every edge gets its own port rows on its cards and
//! its own vertical lane in the gutter between the two columns, so arrows never
//! share a line. Lanes are reused only when their vertical spans do not overlap.
use ratatui::layout::Rect;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Left,
    Right,
}

/// Line style of a wire: the kind of communication it carries.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Line {
    /// Agent-to-agent messages (double line).
    Double,
    /// MCP calls (light line).
    Light,
    /// Structural relations such as parent → child (dashed).
    Dashed,
}

impl Line {
    fn horizontal(self) -> char {
        match self {
            Line::Double => '═',
            Line::Light => '─',
            Line::Dashed => '┄',
        }
    }
    fn vertical(self) -> char {
        match self {
            Line::Double => '║',
            Line::Light => '│',
            Line::Dashed => '┆',
        }
    }
    fn corner(self, horizontal_west: bool, vertical_down: bool) -> char {
        match (self, horizontal_west, vertical_down) {
            (Line::Double, true, true) => '╗',
            (Line::Double, true, false) => '╝',
            (Line::Double, false, true) => '╔',
            (Line::Double, false, false) => '╚',
            (_, true, true) => '╮',
            (_, true, false) => '╯',
            (_, false, true) => '╭',
            (_, false, false) => '╰',
        }
    }
}

pub(super) struct Req {
    pub line: Line,
    pub from: Rect,
    pub to: Rect,
    pub label_len: u16,
}

pub(super) struct Wire {
    /// Line cells (without arrowheads).
    pub cells: Vec<(u16, u16, char)>,
    /// Arrowhead at the target card and at the source card.
    pub head_target: (u16, u16, char),
    pub head_source: (u16, u16, char),
    /// Where the label starts, if a free spot was found.
    pub label: Option<(u16, u16)>,
    /// Clickable areas.
    pub hits: Vec<Rect>,
}

/// Row offsets inside a 5-row card, middle first; more than three edges use the border rows.
const PORT_ROWS: [u16; 5] = [2, 1, 3, 0, 4];

struct Spots {
    /// (start x, row, room) along the source and target segments.
    segments: [(u16, u16, u16); 2],
    lane: u16,
    top: u16,
    bottom: u16,
}

pub(super) fn route(reqs: &[Req]) -> Vec<Wire> {
    let Some(min_x) = reqs.iter().flat_map(|r| [r.from.x, r.to.x]).min() else {
        return Vec::new();
    };
    let cards = || reqs.iter().flat_map(|r| [r.from, r.to]);
    let left_right = cards()
        .filter(|r| r.x == min_x)
        .map(|r| r.right())
        .max()
        .unwrap_or(min_x);
    let right_left = cards().filter(|r| r.x > min_x).map(|r| r.x).min();
    let lane_lo = left_right + 1;
    let lane_hi = match right_left {
        Some(x) => x.saturating_sub(2).max(lane_lo),
        None => lane_lo + 12,
    };
    let side_of = |card: Rect, other: Rect| -> Side {
        if card.x == other.x {
            if card.x == min_x {
                Side::Right
            } else {
                Side::Left
            }
        } else if card.x < other.x {
            Side::Right
        } else {
            Side::Left
        }
    };
    let mut ports: BTreeMap<(u16, u16, Side), u16> = BTreeMap::new();
    let mut port = |card: Rect, side: Side| -> u16 {
        let used = ports.entry((card.x, card.y, side)).or_insert(0);
        let row = card.y + PORT_ROWS[(*used as usize) % PORT_ROWS.len()];
        *used += 1;
        row.min(card.bottom().saturating_sub(1))
    };
    // Lanes sit on every second column so parallel arrows stay readable.
    let mut lanes: Vec<Vec<(u16, u16)>> = vec![Vec::new(); ((lane_hi - lane_lo) / 2 + 1) as usize];
    let mut wires = Vec::with_capacity(reqs.len());
    let mut label_info: Vec<Spots> = Vec::new();
    for req in reqs {
        let src_side = side_of(req.from, req.to);
        let dst_side = side_of(req.to, req.from);
        let sy = port(req.from, src_side);
        let ey = port(req.to, dst_side);
        let sx = match src_side {
            Side::Right => req.from.right(),
            Side::Left => req.from.x.saturating_sub(1),
        };
        let ex = match dst_side {
            Side::Right => req.to.right(),
            Side::Left => req.to.x.saturating_sub(1),
        };
        let (top, bottom) = (sy.min(ey), sy.max(ey));
        // Lanes nearest the source come first, which keeps crossings short.
        let order: Vec<usize> = if src_side == Side::Right {
            (0..lanes.len()).collect()
        } else {
            (0..lanes.len()).rev().collect()
        };
        let free = |lane: &Vec<(u16, u16)>| lane.iter().all(|&(t, b)| bottom < t || b < top);
        let index = order
            .iter()
            .copied()
            .find(|&i| free(&lanes[i]))
            .unwrap_or(order[0]);
        lanes[index].push((top, bottom));
        let lane = lane_lo + 2 * index as u16;

        let mut cells = Vec::new();
        let span = |a: u16, b: u16| -> Vec<u16> {
            if a < b {
                (a..b).collect()
            } else {
                (b + 1..=a).collect()
            }
        };
        for x in span(sx, lane) {
            cells.push((x, sy, req.line.horizontal()));
        }
        for x in span(ex, lane) {
            cells.push((x, ey, req.line.horizontal()));
        }
        if sy == ey {
            cells.push((lane, sy, req.line.horizontal()));
        } else {
            let down = ey > sy;
            for y in top + 1..bottom {
                cells.push((lane, y, req.line.vertical()));
            }
            cells.push((lane, sy, req.line.corner(sx < lane, down)));
            cells.push((lane, ey, req.line.corner(ex < lane, !down)));
        }
        let head = |side: Side, x: u16, y: u16| (x, y, if side == Side::Left { '▶' } else { '◀' });
        let mut hits = vec![
            Rect::new(sx.min(lane), sy, sx.abs_diff(lane) + 1, 1),
            Rect::new(ex.min(lane), ey, ex.abs_diff(lane) + 1, 1),
        ];
        if sy != ey {
            hits.push(Rect::new(lane.saturating_sub(1), top, 3, bottom - top + 1));
        }
        // Label candidates: along the source segment, then along the target one.
        let src_room = sx.abs_diff(lane).saturating_sub(1);
        let dst_room = ex.abs_diff(lane).saturating_sub(1);
        let src_x = if sx < lane { sx + 1 } else { lane + 1 };
        let dst_x = if ex < lane { ex + 1 } else { lane + 1 };
        label_info.push(Spots {
            segments: [(src_x, sy, src_room), (dst_x, ey, dst_room)],
            lane,
            top,
            bottom,
        });
        wires.push(Wire {
            cells,
            head_target: head(dst_side, ex, ey),
            head_source: head(
                if src_side == Side::Left {
                    Side::Right
                } else {
                    Side::Left
                },
                sx,
                sy,
            ),
            label: None,
            hits,
        });
    }
    // Second pass: labels go on free cells beside a segment, never on a wire.
    let mut occupied: HashSet<(u16, u16)> = wires
        .iter()
        .flat_map(|w| {
            w.cells.iter().map(|&(x, y, _)| (x, y)).chain([
                (w.head_target.0, w.head_target.1),
                (w.head_source.0, w.head_source.1),
            ])
        })
        .collect();
    let gutter_end = lane_hi + 1;
    for ((wire, spots), req) in wires.iter_mut().zip(label_info).zip(reqs) {
        let len = req.label_len;
        let mut candidates: Vec<(u16, u16)> = Vec::new();
        for (x, y, room) in spots.segments {
            if room >= len {
                candidates.push((x, y.saturating_sub(1)));
                candidates.push((x, y + 1));
            }
        }
        // Otherwise the nearest free run inside the gutter beside the vertical run.
        let mut nearby: Vec<(u16, u16)> = Vec::new();
        for y in spots.top.saturating_sub(1)..=spots.bottom + 1 {
            for x in lane_lo..=gutter_end.saturating_sub(len) {
                nearby.push((x, y));
            }
        }
        nearby.sort_by_key(|&(x, y)| {
            let mid = (spots.top + spots.bottom) / 2;
            x.abs_diff(spots.lane) + y.abs_diff(mid) * 2
        });
        candidates.extend(nearby);
        for (x, y) in candidates {
            let cells: Vec<(u16, u16)> = (0..len).map(|i| (x + i, y)).collect();
            if cells.iter().all(|c| !occupied.contains(c)) {
                occupied.extend(cells);
                wire.label = Some((x, y));
                break;
            }
        }
    }
    wires
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane_of(wire: &Wire) -> Option<u16> {
        wire.cells.iter().find(|c| "│║┆".contains(c.2)).map(|c| c.0)
    }

    #[test]
    fn overlapping_edges_get_distinct_lanes_and_ports() {
        let a = Rect::new(0, 0, 20, 5);
        let b = Rect::new(0, 6, 20, 5);
        let c = Rect::new(40, 0, 20, 5);
        let reqs = [
            Req {
                line: Line::Light,
                from: a,
                to: b,
                label_len: 6,
            },
            Req {
                line: Line::Light,
                from: a,
                to: c,
                label_len: 6,
            },
            Req {
                line: Line::Light,
                from: a,
                to: c,
                label_len: 6,
            },
            Req {
                line: Line::Light,
                from: b,
                to: c,
                label_len: 6,
            },
        ];
        let wires = route(&reqs);
        // Edges leaving one card use different rows.
        let rows: HashSet<u16> = wires[..3].iter().map(|w| w.head_source.1).collect();
        assert_eq!(rows.len(), 3);
        // Vertical runs that overlap never share a lane.
        let lanes: Vec<Option<u16>> = wires.iter().map(lane_of).collect();
        for i in 0..wires.len() {
            for j in i + 1..wires.len() {
                if let (Some(x), Some(y)) = (lanes[i], lanes[j])
                    && x == y
                {
                    let span = |w: &Wire| {
                        let ys: Vec<u16> =
                            w.cells.iter().filter(|c| c.0 == x).map(|c| c.1).collect();
                        (*ys.iter().min().unwrap(), *ys.iter().max().unwrap())
                    };
                    let (a, b) = (span(&wires[i]), span(&wires[j]));
                    assert!(a.1 < b.0 || b.1 < a.0, "lane {x} overlaps");
                }
            }
        }
    }

    #[test]
    fn same_column_edge_leaves_and_enters_on_the_gutter_side() {
        let a = Rect::new(0, 0, 20, 5);
        let b = Rect::new(0, 6, 20, 5);
        let c = Rect::new(40, 0, 20, 5);
        let wires = route(&[
            Req {
                line: Line::Light,
                from: a,
                to: b,
                label_len: 6,
            },
            Req {
                line: Line::Light,
                from: a,
                to: c,
                label_len: 6,
            },
        ]);
        // Agent → agent: starts at the right edge of a, arrowhead points into b.
        assert_eq!(wires[0].head_target, (20, wires[0].head_target.1, '◀'));
        assert!(wires[0].head_target.1 > 5);
        assert_eq!(wires[1].head_target.2, '▶');
    }
}
