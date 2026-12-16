//! Hub-and-satellite layout: each unit is a hub with its sessions arranged
//! in a ring around it. Linked units are placed next to each other.

use crate::models::{Session, Unit, UnitLink, UnitLinkKind};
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
    pub unit_id: String,
    pub center: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct SatelliteNode {
    pub session_id: String,
    pub unit_id: String,
    pub center: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct LinkEdge {
    pub from_unit_id: String,
    pub to_unit_id: String,
    pub kind: UnitLinkKind,
    pub from: [f32; 2],
    pub to: [f32; 2],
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

/// Orders units so that linked units are adjacent: connected components in
/// input order, breadth-first within each component.
fn order_units<'a>(units: &'a [Unit], links: &[UnitLink]) -> Vec<&'a Unit> {
    let index: HashMap<&str, usize> = units
        .iter()
        .enumerate()
        .map(|(i, u)| (u.id.as_str(), i))
        .collect();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); units.len()];
    for l in links {
        if let (Some(&a), Some(&b)) = (
            index.get(l.from_unit_id.as_str()),
            index.get(l.to_unit_id.as_str()),
        ) {
            adj[a].push(b);
            adj[b].push(a);
        }
    }
    for list in &mut adj {
        list.sort_unstable();
    }

    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(units.len());
    for start in 0..units.len() {
        if !seen.insert(start) {
            continue;
        }
        let mut q = VecDeque::from([start]);
        while let Some(u) = q.pop_front() {
            out.push(&units[u]);
            for &v in &adj[u] {
                if seen.insert(v) {
                    q.push_back(v);
                }
            }
        }
    }
    out
}

pub fn layout(units: &[Unit], sessions: &[Session], links: &[UnitLink]) -> GraphLayout {
    if units.is_empty() {
        return GraphLayout::default();
    }

    let mut by_unit: HashMap<&str, Vec<&Session>> = HashMap::new();
    for s in sessions {
        by_unit.entry(s.unit_id.as_str()).or_default().push(s);
    }
    for list in by_unit.values_mut() {
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    }

    let max_radius = units
        .iter()
        .map(|u| ring_radius(by_unit.get(u.id.as_str()).map_or(0, Vec::len)))
        .fold(0.0_f32, f32::max);
    let cell = 2.0 * (max_radius + SAT_W * 0.5) + CELL_MARGIN;

    let ordered = order_units(units, links);
    let cols = (ordered.len() as f32).sqrt().ceil().max(1.0) as usize;
    let rows = ordered.len().div_ceil(cols);

    let mut hubs = Vec::with_capacity(ordered.len());
    let mut satellites = Vec::new();
    let mut centers: HashMap<&str, [f32; 2]> = HashMap::new();

    for (i, unit) in ordered.iter().enumerate() {
        let (row, col) = (i / cols, i % cols);
        let center = [
            col as f32 * cell + cell * 0.5,
            row as f32 * cell + cell * 0.5,
        ];
        centers.insert(unit.id.as_str(), center);
        hubs.push(HubNode {
            unit_id: unit.id.clone(),
            center,
        });

        let sats = by_unit.get(unit.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
        let n = sats.len();
        let r = ring_radius(n);
        for (k, s) in sats.iter().enumerate() {
            // Start below the hub and go clockwise, so a single session sits
            // directly underneath its unit.
            let angle = PI * 0.5 + TAU * k as f32 / n as f32;
            satellites.push(SatelliteNode {
                session_id: s.id.clone(),
                unit_id: unit.id.clone(),
                center: [center[0] + r * angle.cos(), center[1] + r * angle.sin()],
            });
        }
    }

    let links = links
        .iter()
        .filter_map(|l| {
            let from = *centers.get(l.from_unit_id.as_str())?;
            let to = *centers.get(l.to_unit_id.as_str())?;
            Some(LinkEdge {
                from_unit_id: l.from_unit_id.clone(),
                to_unit_id: l.to_unit_id.clone(),
                kind: l.kind,
                from,
                to,
            })
        })
        .collect();

    GraphLayout {
        hubs,
        satellites,
        links,
        width: cols as f32 * cell,
        height: rows as f32 * cell,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{HarnessKind, SessionStatus, TransportKind, UnitStatus};

    fn unit(id: &str) -> Unit {
        Unit {
            id: id.into(),
            title: id.into(),
            ticket_id: None,
            default_host_id: "local".into(),
            default_cwd: "/tmp".into(),
            status: UnitStatus::Active,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn session(id: &str, unit_id: &str, created_at: i64) -> Session {
        Session {
            id: id.into(),
            unit_id: unit_id.into(),
            host_id: "local".into(),
            title: id.into(),
            harness: HarnessKind::Claude,
            transport: TransportKind::Structured,
            model: "m".into(),
            mode: "auto".into(),
            status: SessionStatus::Ready,
            harness_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            created_at,
            updated_at: created_at,
        }
    }

    fn overlaps(a: [f32; 2], b: [f32; 2], w: f32, h: f32) -> bool {
        (a[0] - b[0]).abs() < w && (a[1] - b[1]).abs() < h
    }

    #[test]
    fn satellites_do_not_overlap_each_other_or_hub() {
        let units = vec![unit("a")];
        let sessions: Vec<_> = (0..14).map(|i| session(&format!("s{i}"), "a", i)).collect();
        let g = layout(&units, &sessions, &[]);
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
    fn linked_units_are_adjacent_and_links_resolved() {
        let units = vec![unit("a"), unit("b"), unit("c"), unit("d")];
        let links = vec![
            UnitLink {
                from_unit_id: "a".into(),
                to_unit_id: "d".into(),
                kind: UnitLinkKind::Blocks,
            },
            UnitLink {
                from_unit_id: "a".into(),
                to_unit_id: "missing".into(),
                kind: UnitLinkKind::Related,
            },
        ];
        let g = layout(&units, &[], &links);
        let order: Vec<_> = g.hubs.iter().map(|h| h.unit_id.as_str()).collect();
        assert_eq!(order, ["a", "d", "b", "c"]);
        assert_eq!(g.links.len(), 1);
        assert_eq!(g.links[0].kind, UnitLinkKind::Blocks);
        assert!(g.width > 0.0 && g.height > 0.0);
    }

    #[test]
    fn sessions_of_unknown_units_are_ignored() {
        let g = layout(&[unit("a")], &[session("s", "zzz", 0)], &[]);
        assert!(g.satellites.is_empty());
    }
}
