//! Hub-and-satellite layout: each workstream is a hub with its sessions stacked
//! in a column underneath it. Sessions can be placed freely; ones lined up in a
//! contiguous column are drawn as a stack with a shared trunk connector.
//! Linked workstreams are placed next to each other.

use crate::models::{Session, Workstream, WorkstreamLink, WorkstreamLinkKind};
use std::collections::{HashMap, HashSet, VecDeque};

pub const HUB_W: f32 = 220.0;
pub const HUB_H: f32 = 84.0;
pub const SAT_W: f32 = 180.0;
pub const SAT_H: f32 = 52.0;

/// Vertical gap between stacked session cards.
const SAT_GAP: f32 = 12.0;
/// Distance between the centers of neighbouring cards in a stack.
pub const STACK_STEP: f32 = SAT_H + SAT_GAP;
/// Gap between the hub's bottom edge and the first stacked card.
const STACK_TOP_GAP: f32 = 20.0;
/// How far the default stack's cards are indented from the hub's left edge.
const STACK_INDENT: f32 = 28.0;
/// Horizontal offset of the default stack column's center from the hub center.
pub const STACK_DX: f32 = -HUB_W * 0.5 + STACK_INDENT + SAT_W * 0.5;
/// Distance of a stack's trunk line to the left of its cards.
const TRUNK_INSET: f32 = 14.0;

const CLEARANCE: f32 = 24.0;
const COL_GAP: f32 = 72.0;
const ROW_GAP: f32 = 56.0;
const LINK_BULGE: f32 = 48.0;
const EPS: f32 = 0.5;

#[derive(Debug, Clone)]
pub struct HubNode {
    pub workstream_id: String,
    pub center: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct SatelliteNode {
    pub session_id: String,
    pub workstream_id: String,
    pub center: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct LinkEdge {
    pub from_workstream_id: String,
    pub to_workstream_id: String,
    pub kind: WorkstreamLinkKind,
    pub from: [f32; 2],
    pub to: [f32; 2],
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GraphPositions {
    /// Custom world-space center `[x, y]` for a unit hub.
    pub hubs: HashMap<String, [f32; 2]>,
    /// Custom offset `[dx, dy]` relative to its parent hub's center for a session satellite.
    pub satellites: HashMap<String, [f32; 2]>,
}

impl GraphPositions {
    pub fn is_empty(&self) -> bool {
        self.hubs.is_empty() && self.satellites.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct GraphLayout {
    pub hubs: Vec<HubNode>,
    pub satellites: Vec<SatelliteNode>,
    pub links: Vec<LinkEdge>,
    /// World-space line segments joining each hub to its sessions.
    pub connectors: Vec<[[f32; 2]; 2]>,
    pub width: f32,
    pub height: f32,
}

/// Offset from the hub center of the `k`th slot in the default stack.
pub fn stack_slot(k: usize) -> [f32; 2] {
    [
        STACK_DX,
        HUB_H * 0.5 + STACK_TOP_GAP + SAT_H * 0.5 + k as f32 * STACK_STEP,
    ]
}

fn sats_overlap(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < SAT_W - EPS && (a[1] - b[1]).abs() < SAT_H - EPS
}

fn overlaps_hub(off: [f32; 2]) -> bool {
    off[0].abs() < (HUB_W + SAT_W) * 0.5 && off[1].abs() < (HUB_H + SAT_H) * 0.5
}

/// A sibling session of the one being dragged: its offset from the hub, and
/// whether the user placed it (unplaced ones reflow in the default stack).
#[derive(Debug, Clone, Copy)]
pub struct Sibling {
    pub offset: [f32; 2],
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snap {
    pub offset: [f32; 2],
    /// Top and bottom of the column guide when snapped into a column, as hub offsets.
    pub guide: Option<([f32; 2], [f32; 2])>,
}

/// Snaps a dragged session's raw hub offset into line with its siblings'
/// columns (or the default stack under the hub), then into a free slot
/// directly above or below the column's cards. `threshold` is in world units.
pub fn snap_satellite(raw: [f32; 2], siblings: &[Sibling], threshold: f32) -> Snap {
    let column_x = siblings
        .iter()
        .map(|s| s.offset[0])
        .chain([STACK_DX])
        .map(|x| (x, (raw[0] - x).abs()))
        .filter(|&(_, d)| d <= threshold)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(x, _)| x);
    let Some(cx) = column_x else {
        return Snap { offset: raw, guide: None };
    };

    let members: Vec<&Sibling> = siblings
        .iter()
        .filter(|s| (s.offset[0] - cx).abs() < EPS)
        .collect();
    let mut candidates: Vec<f32> = members
        .iter()
        .flat_map(|m| [m.offset[1] - STACK_STEP, m.offset[1] + STACK_STEP])
        .collect();
    if (cx - STACK_DX).abs() < EPS {
        candidates.extend((0..=siblings.len()).map(|k| stack_slot(k)[1]));
    }
    // Unpinned siblings reflow around the dropped card, so only pinned ones block a slot.
    let free = |y: f32| {
        !overlaps_hub([cx, y])
            && !siblings
                .iter()
                .any(|s| s.pinned && sats_overlap(s.offset, [cx, y]))
    };
    let y = candidates
        .into_iter()
        .filter(|&y| (raw[1] - y).abs() <= STACK_STEP * 0.5 && free(y))
        .min_by(|a, b| (raw[1] - a).abs().total_cmp(&(raw[1] - b).abs()))
        .unwrap_or(raw[1]);

    let (top, bottom) = members
        .iter()
        .map(|m| m.offset[1])
        .chain([y])
        .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let gx = cx - SAT_W * 0.5 - TRUNK_INSET;
    Snap {
        offset: [cx, y],
        guide: Some(([gx, top - SAT_H * 0.5], [gx, bottom + SAT_H * 0.5])),
    }
}

/// Cubic bezier control points `[p0, c1, c2, p3]` for a link between two hubs.
/// Links leave and enter through the hubs' side edges so they stay clear of
/// the session stacks hanging below each hub.
pub fn link_route(from: [f32; 2], to: [f32; 2]) -> [[f32; 2]; 4] {
    let hw = HUB_W * 0.5;
    let dx = to[0] - from[0];
    if dx.abs() < HUB_W {
        let p0 = [from[0] + hw, from[1]];
        let p3 = [to[0] + hw, to[1]];
        let x = p0[0].max(p3[0]) + LINK_BULGE;
        return [p0, [x, p0[1]], [x, p3[1]], p3];
    }
    let s = dx.signum();
    let p0 = [from[0] + s * hw, from[1]];
    let p3 = [to[0] - s * hw, to[1]];
    let k = ((p3[0] - p0[0]).abs() * 0.5).max(40.0);
    [p0, [p0[0] + s * k, p0[1]], [p3[0] - s * k, p3[1]], p3]
}

/// Point where the ray from `center` toward `toward` exits a box of `half` size.
fn box_edge(center: [f32; 2], toward: [f32; 2], half: [f32; 2]) -> [f32; 2] {
    let d = [toward[0] - center[0], toward[1] - center[1]];
    let tx = if d[0].abs() > 1e-6 { half[0] / d[0].abs() } else { f32::INFINITY };
    let ty = if d[1].abs() > 1e-6 { half[1] / d[1].abs() } else { f32::INFINITY };
    let t = tx.min(ty).min(1.0);
    if !t.is_finite() {
        return center;
    }
    [center[0] + d[0] * t, center[1] + d[1] * t]
}

/// Connector segments (hub-relative) for one workstream's sessions. Cards that
/// form a contiguous column hang off a trunk to their left; cards in the
/// default stack position hook the trunk straight up into the hub. Everything
/// else gets a direct line from the hub.
fn connectors_for(offsets: &[[f32; 2]]) -> Vec<[[f32; 2]; 2]> {
    let hub_half = [HUB_W * 0.5, HUB_H * 0.5];
    let sat_half = [SAT_W * 0.5, SAT_H * 0.5];
    let direct = |off: [f32; 2]| {
        [
            box_edge([0.0, 0.0], off, hub_half),
            box_edge(off, [0.0, 0.0], sat_half),
        ]
    };

    let mut columns: Vec<(f32, Vec<f32>)> = Vec::new();
    for &[x, y] in offsets {
        match columns.iter_mut().find(|(cx, _)| (cx - x).abs() < EPS) {
            Some((_, ys)) => ys.push(y),
            None => columns.push((x, vec![y])),
        }
    }

    let mut out = Vec::new();
    for (x, mut ys) in columns {
        ys.sort_by(f32::total_cmp);
        let mut runs: Vec<Vec<f32>> = Vec::new();
        for y in ys {
            match runs.last_mut() {
                Some(run) if y - run[run.len() - 1] <= STACK_STEP + EPS => run.push(y),
                _ => runs.push(vec![y]),
            }
        }
        let trunk_x = x - SAT_W * 0.5 - TRUNK_INSET;
        for run in runs {
            let top = run[0];
            let bottom = run[run.len() - 1];
            let below_hub = top - SAT_H * 0.5 > HUB_H * 0.5;
            let under_hub = below_hub && trunk_x.abs() < HUB_W * 0.5 - 8.0;
            if run.len() == 1 && !((x - STACK_DX).abs() < EPS && below_hub) {
                out.push(direct([x, top]));
                continue;
            }
            if under_hub {
                out.push([[trunk_x, HUB_H * 0.5], [trunk_x, bottom]]);
            } else {
                let nearest = run
                    .iter()
                    .copied()
                    .min_by(|a, b| (x * x + a * a).total_cmp(&(x * x + b * b)))
                    .unwrap_or(top);
                out.push(direct([x, nearest]));
                out.push([[trunk_x, top], [trunk_x, bottom]]);
            }
            for y in run {
                out.push([[trunk_x, y], [x - SAT_W * 0.5, y]]);
            }
        }
    }
    out
}

/// Orders workstreams so that linked workstreams are adjacent: connected components in
/// creation order (`created_at ASC, id ASC`), breadth-first within each component.
/// Sorting by creation order keeps existing workstreams in stable grid slots when
/// new workstreams are added or existing ones are updated.
fn order_workstreams<'a>(workstreams: &'a [Workstream], links: &[WorkstreamLink]) -> Vec<&'a Workstream> {
    let mut sorted: Vec<&'a Workstream> = workstreams.iter().collect();
    sorted.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));

    let index: HashMap<&str, usize> = sorted
        .iter()
        .enumerate()
        .map(|(i, u)| (u.id.as_str(), i))
        .collect();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); sorted.len()];
    for l in links {
        if let (Some(&a), Some(&b)) = (
            index.get(l.from_workstream_id.as_str()),
            index.get(l.to_workstream_id.as_str()),
        ) {
            adj[a].push(b);
            adj[b].push(a);
        }
    }
    for list in &mut adj {
        list.sort_unstable();
    }

    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(sorted.len());
    for start in 0..sorted.len() {
        if !seen.insert(start) {
            continue;
        }
        let mut q = VecDeque::from([start]);
        while let Some(u) = q.pop_front() {
            out.push(sorted[u]);
            for &v in &adj[u] {
                if seen.insert(v) {
                    q.push_back(v);
                }
            }
        }
    }
    out
}

fn boxes_collide(a: [f32; 2], aw: f32, ah: f32, b: [f32; 2], bw: f32, bh: f32) -> bool {
    (a[0] - b[0]).abs() < (aw + bw) * 0.5 + CLEARANCE
        && (a[1] - b[1]).abs() < (ah + bh) * 0.5 + CLEARANCE
}

pub fn layout(
    workstreams: &[Workstream],
    sessions: &[Session],
    links: &[WorkstreamLink],
) -> GraphLayout {
    layout_with_positions(workstreams, sessions, links, &GraphPositions::default())
}

pub fn layout_with_positions(
    workstreams: &[Workstream],
    sessions: &[Session],
    links: &[WorkstreamLink],
    positions: &GraphPositions,
) -> GraphLayout {
    if workstreams.is_empty() {
        return GraphLayout::default();
    }

    let mut by_workstream: HashMap<&str, Vec<&Session>> = HashMap::new();
    for s in sessions {
        by_workstream.entry(s.workstream_id.as_str()).or_default().push(s);
    }
    for list in by_workstream.values_mut() {
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    }

    let ordered = order_workstreams(workstreams, links);

    // Satellite offsets relative to each hub center: user-placed sessions keep
    // their offset, the rest fill the default stack in creation order, skipping
    // slots a placed session already covers.
    let sat_offsets: HashMap<&str, Vec<(&Session, [f32; 2])>> = ordered
        .iter()
        .map(|workstream| {
            let sats = by_workstream
                .get(workstream.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let pinned: Vec<[f32; 2]> = sats
                .iter()
                .filter_map(|s| positions.satellites.get(&s.id).copied())
                .collect();
            let mut slot = 0usize;
            let offsets = sats
                .iter()
                .map(|&s| {
                    let off = positions.satellites.get(&s.id).copied().unwrap_or_else(|| {
                        while pinned.iter().any(|&p| sats_overlap(p, stack_slot(slot))) {
                            slot += 1;
                        }
                        slot += 1;
                        stack_slot(slot - 1)
                    });
                    (s, off)
                })
                .collect();
            (workstream.id.as_str(), offsets)
        })
        .collect();

    // Grid of uniform-width columns; each row is as tall as its tallest stack.
    let cols = (ordered.len() as f32).sqrt().ceil().max(1.0) as usize;
    let rows = ordered.len().div_ceil(cols);
    let cell_w = HUB_W + COL_GAP;
    let cluster_height = |id: &str| -> f32 {
        sat_offsets[id]
            .iter()
            .map(|&(_, off)| off[1] + SAT_H * 0.5)
            .fold(HUB_H * 0.5, f32::max)
            + HUB_H * 0.5
    };
    let mut row_heights = vec![HUB_H; rows];
    for (i, workstream) in ordered.iter().enumerate() {
        let r = i / cols;
        row_heights[r] = row_heights[r].max(cluster_height(workstream.id.as_str()));
    }
    let tallest = row_heights.iter().copied().fold(HUB_H, f32::max);
    let row_top = |row: usize| -> f32 {
        (0..row)
            .map(|r| row_heights.get(r).copied().unwrap_or(tallest) + ROW_GAP)
            .sum()
    };
    let grid_center = |slot: usize| -> [f32; 2] {
        let (row, col) = (slot / cols, slot % cols);
        [
            col as f32 * cell_w + cell_w * 0.5,
            ROW_GAP * 0.5 + row_top(row) + HUB_H * 0.5,
        ]
    };

    let mut default_centers: HashMap<&str, [f32; 2]> = HashMap::with_capacity(ordered.len());
    for (i, workstream) in ordered.iter().enumerate() {
        default_centers.insert(workstream.id.as_str(), grid_center(i));
    }

    // Place pinned hubs first, then keep unpositioned hubs in their natural grid
    // slots whenever clear, and move any blocked unpositioned hubs to the first
    // free grid slot so they never overlap a custom-positioned hub or its sessions.
    let mut placed_boxes: Vec<([f32; 2], f32, f32)> = Vec::new();
    let cluster_collides = |center: [f32; 2],
                            sats: &[(&Session, [f32; 2])],
                            placed: &[([f32; 2], f32, f32)]|
     -> bool {
        placed.iter().any(|&(pc, pw, ph)| {
            if boxes_collide(center, HUB_W, HUB_H, pc, pw, ph) {
                return true;
            }
            sats.iter().any(|&(_, off)| {
                boxes_collide(
                    [center[0] + off[0], center[1] + off[1]],
                    SAT_W,
                    SAT_H,
                    pc,
                    pw,
                    ph,
                )
            })
        })
    };
    let record_cluster = |center: [f32; 2],
                          sats: &[(&Session, [f32; 2])],
                          placed: &mut Vec<([f32; 2], f32, f32)>| {
        placed.push((center, HUB_W, HUB_H));
        for &(_, off) in sats {
            placed.push(([center[0] + off[0], center[1] + off[1]], SAT_W, SAT_H));
        }
    };

    let mut centers: HashMap<&str, [f32; 2]> = HashMap::with_capacity(ordered.len());
    for workstream in &ordered {
        if let Some(&center) = positions.hubs.get(&workstream.id) {
            centers.insert(workstream.id.as_str(), center);
            record_cluster(center, &sat_offsets[workstream.id.as_str()], &mut placed_boxes);
        }
    }

    let mut deferred: Vec<(usize, &Workstream)> = Vec::new();
    for (i, workstream) in ordered.iter().enumerate() {
        if centers.contains_key(workstream.id.as_str()) {
            continue;
        }
        let default_center = default_centers[workstream.id.as_str()];
        let sats = &sat_offsets[workstream.id.as_str()];
        if cluster_collides(default_center, sats, &placed_boxes) {
            deferred.push((i, workstream));
        } else {
            centers.insert(workstream.id.as_str(), default_center);
            record_cluster(default_center, sats, &mut placed_boxes);
        }
    }

    let mut max_slot = ordered.len().saturating_sub(1);
    for (natural_slot, workstream) in deferred {
        let sats = &sat_offsets[workstream.id.as_str()];
        let mut slot = 0usize;
        let center = loop {
            if slot != natural_slot {
                let cand = grid_center(slot);
                if !cluster_collides(cand, sats, &placed_boxes) {
                    max_slot = max_slot.max(slot);
                    break cand;
                }
            }
            slot += 1;
        };
        centers.insert(workstream.id.as_str(), center);
        record_cluster(center, sats, &mut placed_boxes);
    }

    let mut hubs = Vec::with_capacity(ordered.len());
    let mut satellites = Vec::new();
    let mut connectors = Vec::new();
    for workstream in &ordered {
        let center = centers[workstream.id.as_str()];
        hubs.push(HubNode {
            workstream_id: workstream.id.clone(),
            center,
        });
        let sats = &sat_offsets[workstream.id.as_str()];
        for &(s, off) in sats {
            satellites.push(SatelliteNode {
                session_id: s.id.clone(),
                workstream_id: workstream.id.clone(),
                center: [center[0] + off[0], center[1] + off[1]],
            });
        }
        let offsets: Vec<[f32; 2]> = sats.iter().map(|&(_, off)| off).collect();
        connectors.extend(connectors_for(&offsets).into_iter().map(|[a, b]| {
            [
                [center[0] + a[0], center[1] + a[1]],
                [center[0] + b[0], center[1] + b[1]],
            ]
        }));
    }

    let links = links
        .iter()
        .filter_map(|l| {
            let from = *centers.get(l.from_workstream_id.as_str())?;
            let to = *centers.get(l.to_workstream_id.as_str())?;
            Some(LinkEdge {
                from_workstream_id: l.from_workstream_id.clone(),
                to_workstream_id: l.to_workstream_id.clone(),
                kind: l.kind,
                from,
                to,
            })
        })
        .collect();

    let final_rows = (max_slot / cols + 1).max(rows);

    GraphLayout {
        hubs,
        satellites,
        links,
        connectors,
        width: cols as f32 * cell_w,
        height: row_top(final_rows) + ROW_GAP * 0.5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{SessionStatus, WorkstreamStatus};

    fn workstream_at(id: &str, created_at: i64) -> Workstream {
        Workstream {
            id: id.into(),
            title: id.into(),
            ticket_id: None,
            default_host_id: "local".into(),
            default_cwd: "/tmp".into(),
            status: WorkstreamStatus::Active,
            muted: false,
            details: String::new(),
            profile_id: crate::models::DEFAULT_PROFILE_ID.into(),
            created_at,
            updated_at: created_at,
        }
    }

    fn workstream(id: &str) -> Workstream {
        workstream_at(id, 0)
    }

    fn session(id: &str, workstream_id: &str, created_at: i64) -> Session {
        Session {
            id: id.into(),
            workstream_id: workstream_id.into(),
            host_id: "local".into(),
            title: id.into(),
            status: SessionStatus::Ready,
            rex_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            archived_at: None,
            agent_session: None,
            muted: false,
            created_at,
            updated_at: created_at,
        }
    }

    fn overlaps(a: [f32; 2], b: [f32; 2], w: f32, h: f32) -> bool {
        (a[0] - b[0]).abs() < w && (a[1] - b[1]).abs() < h
    }

    #[test]
    fn satellites_do_not_overlap_each_other_or_hub() {
        let workstreams = vec![workstream("a")];
        let sessions: Vec<_> = (0..14).map(|i| session(&format!("s{i}"), "a", i)).collect();
        let g = layout(&workstreams, &sessions, &[]);
        assert_eq!(g.hubs.len(), 1);
        assert_eq!(g.satellites.len(), 14);
        let hub = g.hubs[0].center;
        for (i, a) in g.satellites.iter().enumerate() {
            let hub_w = (HUB_W + SAT_W) * 0.5;
            let hub_h = (HUB_H + SAT_H) * 0.5;
            assert!(!overlaps(a.center, hub, hub_w, hub_h), "satellite {i} overlaps hub");
            for b in &g.satellites[i + 1..] {
                assert!(!overlaps(a.center, b.center, SAT_W, SAT_H));
            }
        }
    }

    #[test]
    fn linked_workstreams_are_adjacent_and_links_resolved() {
        let workstreams = vec![workstream("a"), workstream("b"), workstream("c"), workstream("d")];
        let links = vec![
            WorkstreamLink {
                from_workstream_id: "a".into(),
                to_workstream_id: "d".into(),
                kind: WorkstreamLinkKind::Blocks,
            },
            WorkstreamLink {
                from_workstream_id: "a".into(),
                to_workstream_id: "missing".into(),
                kind: WorkstreamLinkKind::Related,
            },
        ];
        let g = layout(&workstreams, &[], &links);
        let order: Vec<_> = g.hubs.iter().map(|h| h.workstream_id.as_str()).collect();
        assert_eq!(order, ["a", "d", "b", "c"]);
        assert_eq!(g.links.len(), 1);
        assert_eq!(g.links[0].kind, WorkstreamLinkKind::Blocks);
        assert!(g.width > 0.0 && g.height > 0.0);
    }

    #[test]
    fn link_lanes_between_adjacent_hubs_are_clear() {
        let workstreams = vec![workstream("a"), workstream("b")];
        let sessions: Vec<_> = (0..4)
            .map(|i| session(&format!("a{i}"), "a", i))
            .chain((0..4).map(|i| session(&format!("b{i}"), "b", i)))
            .collect();
        let g = layout(&workstreams, &sessions, &[]);
        let y = g.hubs[0].center[1];
        assert_eq!(y, g.hubs[1].center[1], "hubs share a row");
        let (x0, x1) = (g.hubs[0].center[0], g.hubs[1].center[0]);
        for s in &g.satellites {
            let spans_lane = s.center[0] + SAT_W * 0.5 > x0 && s.center[0] - SAT_W * 0.5 < x1;
            let crosses_y = (s.center[1] - y).abs() < SAT_H * 0.5;
            assert!(!(spans_lane && crosses_y), "{} sits on the hub-to-hub line", s.session_id);
        }
    }

    /// Whether segment a-b passes through an axis-aligned box.
    fn segment_hits_box(a: [f32; 2], b: [f32; 2], c: [f32; 2], w: f32, h: f32) -> bool {
        (0..=200).any(|i| {
            let t = i as f32 / 200.0;
            let x = a[0] + (b[0] - a[0]) * t;
            let y = a[1] + (b[1] - a[1]) * t;
            (x - c[0]).abs() < w * 0.5 && (y - c[1]).abs() < h * 0.5
        })
    }

    #[test]
    fn diagonal_links_avoid_satellites() {
        // Three workstreams in a 2x2 grid: "a" links to both others, one of them diagonally.
        let workstreams = vec![
            workstream_at("x", 0),
            workstream_at("a", 1),
            workstream_at("b", 2),
        ];
        let links = vec![
            WorkstreamLink {
                from_workstream_id: "x".into(),
                to_workstream_id: "a".into(),
                kind: WorkstreamLinkKind::Blocks,
            },
            WorkstreamLink {
                from_workstream_id: "a".into(),
                to_workstream_id: "b".into(),
                kind: WorkstreamLinkKind::Related,
            },
        ];
        let sessions: Vec<_> = ["x", "a", "b"]
            .iter()
            .flat_map(|u| (0..4).map(move |i| session(&format!("{u}{i}"), u, i)))
            .collect();
        let g = layout(&workstreams, &sessions, &links);
        for l in &g.links {
            let [p0, c1, c2, p3] = link_route(l.from, l.to);
            let curve: Vec<[f32; 2]> = (0..=40)
                .map(|i| {
                    let t = i as f32 / 40.0;
                    let u = 1.0 - t;
                    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    [
                        w[0] * p0[0] + w[1] * c1[0] + w[2] * c2[0] + w[3] * p3[0],
                        w[0] * p0[1] + w[1] * c1[1] + w[2] * c2[1] + w[3] * p3[1],
                    ]
                })
                .collect();
            for s in &g.satellites {
                assert!(
                    !curve
                        .windows(2)
                        .any(|seg| segment_hits_box(seg[0], seg[1], s.center, SAT_W, SAT_H)),
                    "link {}->{} crosses {}",
                    l.from_workstream_id,
                    l.to_workstream_id,
                    s.session_id
                );
            }
        }
    }

    #[test]
    fn sessions_default_to_a_stack_under_their_hub() {
        let g = layout(
            &[workstream("a")],
            &[session("s0", "a", 0), session("s1", "a", 1), session("s2", "a", 2)],
            &[],
        );
        let hub = g.hubs[0].center;
        for (k, s) in g.satellites.iter().enumerate() {
            let slot = stack_slot(k);
            assert_eq!(s.center, [hub[0] + slot[0], hub[1] + slot[1]]);
        }
        // One trunk from the hub's bottom edge plus a branch per card.
        assert_eq!(g.connectors.len(), 4);
        assert_eq!(g.connectors[0][0][1], hub[1] + HUB_H * 0.5);
        assert_eq!(g.connectors[0][1][1], g.satellites[2].center[1]);
    }

    #[test]
    fn default_stack_skips_slots_taken_by_placed_sessions() {
        let sessions = vec![session("s0", "a", 0), session("s1", "a", 1), session("s2", "a", 2)];
        let mut pos = GraphPositions::default();
        pos.satellites.insert("s2".into(), stack_slot(0));
        let g = layout_with_positions(&[workstream("a")], &sessions, &[], &pos);
        let hub = g.hubs[0].center;
        let off = |id: &str| {
            let c = g.satellites.iter().find(|s| s.session_id == id).unwrap().center;
            [c[0] - hub[0], c[1] - hub[1]]
        };
        assert_eq!(off("s2"), stack_slot(0));
        assert_eq!(off("s0"), stack_slot(1));
        assert_eq!(off("s1"), stack_slot(2));
    }

    #[test]
    fn free_placed_session_gets_a_direct_connector() {
        let mut pos = GraphPositions::default();
        pos.satellites.insert("s0".into(), [300.0, -40.0]);
        let g = layout_with_positions(&[workstream("a")], &[session("s0", "a", 0)], &[], &pos);
        let hub = g.hubs[0].center;
        assert_eq!(g.connectors.len(), 1);
        let [a, b] = g.connectors[0];
        assert!((a[0] - (hub[0] + HUB_W * 0.5)).abs() < 1e-3, "starts on hub's right edge");
        assert!((b[0] - (hub[0] + 300.0 - SAT_W * 0.5)).abs() < 1e-3, "ends on card's left edge");
    }

    #[test]
    fn contiguous_free_column_gets_a_trunk() {
        let mut pos = GraphPositions::default();
        pos.satellites.insert("s0".into(), [400.0, 0.0]);
        pos.satellites.insert("s1".into(), [400.0, STACK_STEP]);
        let g = layout_with_positions(
            &[workstream("a")],
            &[session("s0", "a", 0), session("s1", "a", 1)],
            &[],
            &pos,
        );
        // Direct line to the nearest card, a trunk, and two branches.
        assert_eq!(g.connectors.len(), 4);
    }

    #[test]
    fn snap_aligns_to_sibling_column_and_neighbouring_slot() {
        let siblings = [Sibling { offset: [400.0, 0.0], pinned: true }];
        let snap = snap_satellite([408.0, STACK_STEP + 10.0], &siblings, 12.0);
        assert_eq!(snap.offset, [400.0, STACK_STEP]);
        assert!(snap.guide.is_some());

        // Too far horizontally: left where it was dropped.
        let raw = [440.0, STACK_STEP];
        assert_eq!(snap_satellite(raw, &siblings, 12.0), Snap { offset: raw, guide: None });

        // Aligned but far from the column vertically: x snaps, y stays.
        let snap = snap_satellite([395.0, 500.0], &siblings, 12.0);
        assert_eq!(snap.offset, [400.0, 500.0]);
    }

    #[test]
    fn snap_into_default_stack_ignores_reflowing_siblings() {
        let siblings = [
            Sibling { offset: stack_slot(0), pinned: false },
            Sibling { offset: stack_slot(1), pinned: false },
        ];
        let target = stack_slot(1);
        let snap = snap_satellite([target[0] + 5.0, target[1] - 8.0], &siblings, 12.0);
        assert_eq!(snap.offset, target);

        // A pinned sibling blocks its slot.
        let siblings = [Sibling { offset: stack_slot(1), pinned: true }];
        let snap = snap_satellite([target[0], target[1] - 8.0], &siblings, 12.0);
        assert_ne!(snap.offset[1], target[1]);
    }

    #[test]
    fn sessions_of_unknown_workstreams_are_ignored() {
        let g = layout(&[workstream("a")], &[session("s", "zzz", 0)], &[]);
        assert!(g.satellites.is_empty());
    }

    #[test]
    fn custom_hub_position_moves_cluster_and_updates_links() {
        let workstreams = vec![workstream("a"), workstream("b")];
        let sessions = vec![session("s1", "a", 1), session("s2", "a", 2)];
        let links = vec![WorkstreamLink {
            from_workstream_id: "a".into(),
            to_workstream_id: "b".into(),
            kind: WorkstreamLinkKind::Blocks,
        }];

        let base = layout(&workstreams, &sessions, &links);
        let base_a = base
            .hubs
            .iter()
            .find(|h| h.workstream_id == "a")
            .unwrap()
            .center;
        let base_s1 = base
            .satellites
            .iter()
            .find(|s| s.session_id == "s1")
            .unwrap()
            .center;

        let delta = [150.0, -80.0];
        let mut pos = GraphPositions::default();
        pos.hubs
            .insert("a".into(), [base_a[0] + delta[0], base_a[1] + delta[1]]);

        let moved = layout_with_positions(&workstreams, &sessions, &links, &pos);
        let moved_a = moved
            .hubs
            .iter()
            .find(|h| h.workstream_id == "a")
            .unwrap()
            .center;
        let moved_s1 = moved
            .satellites
            .iter()
            .find(|s| s.session_id == "s1")
            .unwrap()
            .center;

        assert!((moved_a[0] - (base_a[0] + delta[0])).abs() < 1e-3);
        assert!((moved_a[1] - (base_a[1] + delta[1])).abs() < 1e-3);
        // Un-customized satellites translate rigidly with their hub.
        assert!((moved_s1[0] - (base_s1[0] + delta[0])).abs() < 1e-3);
        assert!((moved_s1[1] - (base_s1[1] + delta[1])).abs() < 1e-3);
        // Link endpoint tracks the moved hub.
        assert_eq!(moved.links[0].from, moved_a);
    }

    #[test]
    fn custom_satellite_offset_moves_with_hub() {
        let workstreams = vec![workstream("a")];
        let sessions = vec![session("s1", "a", 1)];
        let mut pos = GraphPositions::default();
        pos.hubs.insert("a".into(), [400.0, 300.0]);
        pos.satellites.insert("s1".into(), [120.0, -60.0]);

        let g = layout_with_positions(&workstreams, &sessions, &[], &pos);
        assert_eq!(g.hubs[0].center, [400.0, 300.0]);
        assert_eq!(g.satellites[0].center, [520.0, 240.0]);
    }

    #[test]
    fn newest_first_input_keeps_existing_workstream_in_slot_zero() {
        // Store returns workstreams ordered by updated_at DESC, so a newly created
        // workstream arrives before older ones. Layout should keep creation order.
        let loom = workstream_at("loom", 100);
        let trinity = workstream_at("trinity", 200);
        let g = layout(&[trinity, loom], &[], &[]);
        let order: Vec<_> = g.hubs.iter().map(|h| h.workstream_id.as_str()).collect();
        assert_eq!(order, ["loom", "trinity"]);
        assert!(g.hubs[0].center[0] < g.hubs[1].center[0]);
    }

    #[test]
    fn unpositioned_hub_avoids_custom_positioned_hub_in_its_natural_slot() {
        // Even when an unpositioned hub's natural slot (0, 0) is occupied by a
        // custom-positioned hub (e.g. dragged slightly from slot 0), it is placed
        // in a free slot instead of overlapping.
        let trinity = workstream_at("trinity", 100);
        let loom = workstream_at("loom", 200);
        let sessions = vec![session("s9", "loom", 1)];
        let base = layout(&[trinity.clone(), loom.clone()], &sessions, &[]);
        let slot0 = base.hubs[0].center;

        let mut pos = GraphPositions::default();
        // Pin "loom" slightly offset from slot 0, directly over trinity's natural slot.
        pos.hubs.insert("loom".into(), [slot0[0] + 40.0, slot0[1] - 30.0]);

        let g = layout_with_positions(&[loom, trinity], &sessions, &[], &pos);
        let t_hub = g.hubs.iter().find(|h| h.workstream_id == "trinity").unwrap();
        let l_hub = g.hubs.iter().find(|h| h.workstream_id == "loom").unwrap();
        assert_eq!(l_hub.center, [slot0[0] + 40.0, slot0[1] - 30.0]);
        assert!(
            !overlaps(t_hub.center, l_hub.center, HUB_W, HUB_H),
            "trinity {:?} overlaps pinned loom {:?}",
            t_hub.center,
            l_hub.center
        );
        for s in &g.satellites {
            assert!(
                !overlaps(t_hub.center, s.center, (HUB_W + SAT_W) * 0.5, (HUB_H + SAT_H) * 0.5),
                "trinity {:?} overlaps satellite {:?}",
                t_hub.center,
                s.center
            );
        }
    }

    #[test]
    fn unpositioned_hub_avoids_custom_positioned_hub_satellite() {
        // Pin "loom" so its hub doesn't touch slot 0, but its satellite lands on slot 0.
        let trinity = workstream_at("trinity", 100);
        let loom = workstream_at("loom", 200);
        let sessions = vec![session("s9", "loom", 1)];
        let base = layout(&[trinity.clone(), loom.clone()], &sessions, &[]);
        let slot0 = base.hubs[0].center;
        let l_base = base.hubs.iter().find(|h| h.workstream_id == "loom").unwrap().center;
        let s_base = base.satellites[0].center;
        let sat_off = [s_base[0] - l_base[0], s_base[1] - l_base[1]];

        let mut pos = GraphPositions::default();
        pos.hubs.insert("loom".into(), [slot0[0] - sat_off[0], slot0[1] - sat_off[1]]);

        let g = layout_with_positions(&[trinity, loom], &sessions, &[], &pos);
        let t_hub = g.hubs.iter().find(|h| h.workstream_id == "trinity").unwrap();
        let sat = &g.satellites[0];
        assert!(
            !overlaps(t_hub.center, sat.center, (HUB_W + SAT_W) * 0.5, (HUB_H + SAT_H) * 0.5),
            "trinity {:?} overlaps loom's satellite {:?}",
            t_hub.center,
            sat.center
        );
    }

    #[test]
    fn blocked_slot_does_not_displace_other_unpositioned_hubs() {
        // "c" is pinned on "a"'s slot (0). "b" should keep its natural slot (1)
        // while "a" moves to the next free slot (2).
        let workstreams = vec![
            workstream_at("a", 1),
            workstream_at("b", 2),
            workstream_at("c", 3),
        ];
        let base = layout(&workstreams, &[], &[]);
        let slot0 = base.hubs[0].center;
        let slot1 = base.hubs[1].center;
        let slot2 = base.hubs[2].center;

        let mut pos = GraphPositions::default();
        pos.hubs.insert("c".into(), slot0);

        let g = layout_with_positions(&workstreams, &[], &[], &pos);
        let pos_of = |id: &str| g.hubs.iter().find(|h| h.workstream_id == id).unwrap().center;
        assert_eq!(pos_of("c"), slot0);
        assert_eq!(pos_of("b"), slot1);
        assert_eq!(pos_of("a"), slot2);
    }
}
