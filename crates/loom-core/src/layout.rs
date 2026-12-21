//! Hub-and-satellite layout: each workstream is a hub with its sessions arranged
//! in a ring around it. Linked workstreams are placed next to each other.

use crate::models::{Session, Workstream, WorkstreamLink, WorkstreamLinkKind};
use std::collections::{HashMap, HashSet, VecDeque};
use std::f32::consts::{PI, TAU};

pub const HUB_W: f32 = 220.0;
pub const HUB_H: f32 = 84.0;
pub const SAT_W: f32 = 180.0;
pub const SAT_H: f32 = 52.0;

const SAT_GAP: f32 = 16.0;
const CLEARANCE: f32 = 24.0;
const CELL_MARGIN: f32 = 40.0;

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
    pub width: f32,
    pub height: f32,
}

/// Minimum ring radius that keeps satellites clear of the hub, and wide
/// enough that neighbouring satellites never overlap.
fn ring_radius(n: usize) -> f32 {
    let min_r = HUB_W * 0.5 + SAT_W * 0.5 + CLEARANCE;
    if n < 2 {
        return min_r;
    }
    let chord = SAT_W + SAT_GAP;
    min_r.max(chord / (2.0 * (PI / n as f32).sin()))
}

fn angular_distance(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(TAU);
    d.min(TAU - d)
}

/// Rotation for a ring of `n` satellites that keeps them as far as possible
/// from the directions of the hub's workstream links, so link lines don't run
/// through session cards. With no links, satellites sit on the diagonals,
/// leaving the lanes to grid neighbours clear.
fn ring_offset(n: usize, link_dirs: &[f32]) -> f32 {
    let base = PI * 0.25;
    if n == 0 || link_dirs.is_empty() {
        return base;
    }
    let step = TAU / n as f32;
    const SAMPLES: usize = 48;
    let mut best = (base, f32::MIN);
    for i in 0..SAMPLES {
        let off = base + step * i as f32 / SAMPLES as f32;
        let score = (0..n)
            .flat_map(|k| {
                let a = off + step * k as f32;
                link_dirs.iter().map(move |&d| angular_distance(a, d))
            })
            .fold(f32::MAX, f32::min);
        if score > best.1 + 1e-4 {
            best = (off, score);
        }
    }
    best.0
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

    let max_radius = workstreams
        .iter()
        .map(|u| ring_radius(by_workstream.get(u.id.as_str()).map_or(0, Vec::len)))
        .fold(0.0_f32, f32::max);
    let cell = 2.0 * (max_radius + SAT_W * 0.5) + CELL_MARGIN;

    let ordered = order_workstreams(workstreams, links);
    let cols = (ordered.len() as f32).sqrt().ceil().max(1.0) as usize;
    let rows = ordered.len().div_ceil(cols);
    let grid_center = |slot: usize| -> [f32; 2] {
        let (row, col) = (slot / cols, slot % cols);
        [
            col as f32 * cell + cell * 0.5,
            row as f32 * cell + cell * 0.5,
        ]
    };

    let mut default_centers: HashMap<&str, [f32; 2]> = HashMap::with_capacity(ordered.len());
    for (i, workstream) in ordered.iter().enumerate() {
        default_centers.insert(workstream.id.as_str(), grid_center(i));
    }

    // Compute each workstream's satellite offsets relative to its hub center first,
    // using default grid centers for ring rotation so dragging a linked hub moves
    // its satellite cluster rigidly instead of spinning it mid-drag.
    let sat_offsets: HashMap<&str, Vec<(&Session, [f32; 2])>> = ordered
        .iter()
        .map(|workstream| {
            let default_center = default_centers[workstream.id.as_str()];
            let link_dirs: Vec<f32> = links
                .iter()
                .filter_map(|l| {
                    let other = if l.from_workstream_id == workstream.id {
                        &l.to_workstream_id
                    } else if l.to_workstream_id == workstream.id {
                        &l.from_workstream_id
                    } else {
                        return None;
                    };
                    let o = default_centers.get(other.as_str())?;
                    Some((o[1] - default_center[1]).atan2(o[0] - default_center[0]))
                })
                .collect();

            let sats = by_workstream
                .get(workstream.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let n = sats.len();
            let r = ring_radius(n);
            let offset = ring_offset(n, &link_dirs);
            let offsets = sats
                .iter()
                .enumerate()
                .map(|(k, &s)| {
                    let off = positions
                        .satellites
                        .get(&s.id)
                        .copied()
                        .unwrap_or_else(|| {
                            let angle = offset + TAU * k as f32 / n as f32;
                            [r * angle.cos(), r * angle.sin()]
                        });
                    (s, off)
                })
                .collect();
            (workstream.id.as_str(), offsets)
        })
        .collect();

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
    for workstream in &ordered {
        let center = centers[workstream.id.as_str()];
        hubs.push(HubNode {
            workstream_id: workstream.id.clone(),
            center,
        });
        for &(s, off) in &sat_offsets[workstream.id.as_str()] {
            satellites.push(SatelliteNode {
                session_id: s.id.clone(),
                workstream_id: workstream.id.clone(),
                center: [center[0] + off[0], center[1] + off[1]],
            });
        }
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
        width: cols as f32 * cell,
        height: final_rows as f32 * cell,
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
            for s in &g.satellites {
                assert!(
                    !segment_hits_box(l.from, l.to, s.center, SAT_W, SAT_H),
                    "link {}->{} crosses {}",
                    l.from_workstream_id,
                    l.to_workstream_id,
                    s.session_id
                );
            }
        }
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
