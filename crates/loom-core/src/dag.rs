use crate::models::{EdgeType, Session, SessionEdge, SessionStatus};
use anyhow::{Result, bail};
use std::collections::{HashMap, HashSet, VecDeque};

pub const NODE_W: f32 = 272.0;
pub const NODE_H: f32 = 112.0;
const X_GAP: f32 = 44.0;
const Y_GAP: f32 = 64.0;

#[derive(Debug, Clone)]
pub struct PositionedNode {
    pub session: Session,
    pub x: f32,
    pub y: f32,
    pub rank: usize,
    pub waiting_done: usize,
    pub waiting_total: usize,
    pub unblocks_count: usize,
}

#[derive(Debug, Clone)]
pub struct PositionedEdge {
    pub parent_id: String,
    pub child_id: String,
    pub edge_type: EdgeType,
    pub active: bool,
    pub from: [f32; 2],
    pub ctrl1: [f32; 2],
    pub ctrl2: [f32; 2],
    pub to: [f32; 2],
}

#[derive(Debug, Clone, Default)]
pub struct DagLayout {
    pub nodes: Vec<PositionedNode>,
    pub edges: Vec<PositionedEdge>,
    pub width: f32,
    pub height: f32,
}

pub struct DagLayoutEngine;

impl DagLayoutEngine {
    /// Computes a layered topological layout for a set of sessions and edges.
    /// Rejects graphs with cycles.
    pub fn layout(sessions: &[Session], edges: &[SessionEdge]) -> Result<DagLayout> {
        if sessions.is_empty() {
            return Ok(DagLayout::default());
        }

        let by_id: HashMap<&str, &Session> =
            sessions.iter().map(|s| (s.id.as_str(), s)).collect();
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut indegree: HashMap<&str, usize> =
            sessions.iter().map(|s| (s.id.as_str(), 0)).collect();

        for e in edges {
            if !by_id.contains_key(e.parent_id.as_str())
                || !by_id.contains_key(e.child_id.as_str())
            {
                continue;
            }
            children
                .entry(e.parent_id.as_str())
                .or_default()
                .push(e.child_id.as_str());
            parents
                .entry(e.child_id.as_str())
                .or_default()
                .push(e.parent_id.as_str());
            *indegree.entry(e.child_id.as_str()).or_insert(0) += 1;
        }

        // Kahn's topological sort + longest-path rank assignment.
        let mut queue: VecDeque<&str> = indegree
            .iter()
            .filter_map(|(&id, &deg)| if deg == 0 { Some(id) } else { None })
            .collect();
        let mut rank: HashMap<&str, usize> = HashMap::new();
        let mut visited = 0usize;

        while let Some(u) = queue.pop_front() {
            visited += 1;
            let u_rank = *rank.get(u).unwrap_or(&0);
            if let Some(kids) = children.get(u) {
                for &v in kids {
                    let entry = rank.entry(v).or_insert(0);
                    *entry = (*entry).max(u_rank + 1);
                    let deg = indegree.get_mut(v).unwrap();
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(v);
                    }
                }
            }
        }

        if visited != sessions.len() {
            bail!("cycle detected in session DAG");
        }

        let max_rank = rank.values().copied().max().unwrap_or(0);
        let mut layers: Vec<Vec<&Session>> = vec![Vec::new(); max_rank + 1];
        for s in sessions {
            let r = *rank.get(s.id.as_str()).unwrap_or(&0);
            layers[r].push(s);
        }

        // Compute total width so every layer can be horizontally centered.
        let max_cols = layers.iter().map(|l| l.len()).max().unwrap_or(1);
        let total_w = (max_cols as f32 * NODE_W) + ((max_cols.saturating_sub(1)) as f32 * X_GAP);
        let total_h = ((max_rank + 1) as f32 * NODE_H) + (max_rank as f32 * Y_GAP);

        let mut coords: HashMap<&str, [f32; 2]> = HashMap::new();
        let mut positioned_nodes = Vec::with_capacity(sessions.len());

        for (r, layer) in layers.iter().enumerate() {
            let layer_w =
                (layer.len() as f32 * NODE_W) + ((layer.len().saturating_sub(1)) as f32 * X_GAP);
            let start_x = (total_w - layer_w) * 0.5;
            let y = r as f32 * (NODE_H + Y_GAP);

            for (col, s) in layer.iter().enumerate() {
                let x = start_x + col as f32 * (NODE_W + X_GAP);
                coords.insert(s.id.as_str(), [x, y]);

                let p_list = parents.get(s.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
                let waiting_total = p_list.len();
                let waiting_done = p_list
                    .iter()
                    .filter(|&&pid| {
                        by_id
                            .get(pid)
                            .map(|ps| ps.status == SessionStatus::Finished)
                            .unwrap_or(false)
                    })
                    .count();
                let unblocks_count = count_descendants(s.id.as_str(), &children);

                positioned_nodes.push(PositionedNode {
                    session: (*s).clone(),
                    x,
                    y,
                    rank: r,
                    waiting_done,
                    waiting_total,
                    unblocks_count,
                });
            }
        }

        let mut positioned_edges = Vec::with_capacity(edges.len());
        for e in edges {
            let (Some(&p_xy), Some(&c_xy)) = (
                coords.get(e.parent_id.as_str()),
                coords.get(e.child_id.as_str()),
            ) else {
                continue;
            };
            let from = [p_xy[0] + NODE_W * 0.5, p_xy[1] + NODE_H];
            let to = [c_xy[0] + NODE_W * 0.5, c_xy[1]];
            let mid_y = (from[1] + to[1]) * 0.5;
            let ctrl1 = [from[0], mid_y];
            let ctrl2 = [to[0], mid_y];

            let active = by_id
                .get(e.child_id.as_str())
                .map(|cs| {
                    matches!(
                        cs.status,
                        SessionStatus::Ready | SessionStatus::Working | SessionStatus::NeedsYou
                    )
                })
                .unwrap_or(false);

            positioned_edges.push(PositionedEdge {
                parent_id: e.parent_id.clone(),
                child_id: e.child_id.clone(),
                edge_type: e.edge_type,
                active,
                from,
                ctrl1,
                ctrl2,
                to,
            });
        }

        Ok(DagLayout {
            nodes: positioned_nodes,
            edges: positioned_edges,
            width: total_w,
            height: total_h,
        })
    }
}

fn count_descendants(root: &str, children: &HashMap<&str, Vec<&str>>) -> usize {
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    while let Some(u) = stack.pop() {
        if let Some(kids) = children.get(u) {
            for &v in kids {
                if seen.insert(v) {
                    stack.push(v);
                }
            }
        }
    }
    seen.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{HarnessKind, NodeRole, TransportKind};

    fn mk(id: &str, status: SessionStatus) -> Session {
        Session {
            id: id.into(),
            ticket_id: "t1".into(),
            host_id: "local".into(),
            node_role: NodeRole::Thread,
            title: id.into(),
            harness: HarnessKind::Agy,
            transport: TransportKind::Structured,
            model: "gemini-4-neon".into(),
            mode: "discuss".into(),
            status,
            harness_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn computes_ranks_waiting_and_unblocks() {
        let sessions = vec![
            mk("head", SessionStatus::Working),
            mk("c1", SessionStatus::Ready),
            mk("c2", SessionStatus::WaitingOnSibling),
            mk("leaf", SessionStatus::WaitingOnSibling),
        ];
        let edges = vec![
            SessionEdge {
                parent_id: "head".into(),
                child_id: "c1".into(),
                edge_type: EdgeType::Tree,
            },
            SessionEdge {
                parent_id: "head".into(),
                child_id: "c2".into(),
                edge_type: EdgeType::Tree,
            },
            SessionEdge {
                parent_id: "c2".into(),
                child_id: "leaf".into(),
                edge_type: EdgeType::Dependency,
            },
        ];

        let layout = DagLayoutEngine::layout(&sessions, &edges).unwrap();
        let head = layout.nodes.iter().find(|n| n.session.id == "head").unwrap();
        assert_eq!(head.rank, 0);
        assert_eq!(head.unblocks_count, 3);

        let leaf = layout.nodes.iter().find(|n| n.session.id == "leaf").unwrap();
        assert_eq!(leaf.rank, 2);
        assert_eq!(leaf.waiting_total, 1);
        assert_eq!(leaf.waiting_done, 0);
    }

    #[test]
    fn rejects_cycles() {
        let sessions = vec![mk("a", SessionStatus::Ready), mk("b", SessionStatus::Ready)];
        let edges = vec![
            SessionEdge {
                parent_id: "a".into(),
                child_id: "b".into(),
                edge_type: EdgeType::Dependency,
            },
            SessionEdge {
                parent_id: "b".into(),
                child_id: "a".into(),
                edge_type: EdgeType::Dependency,
            },
        ];
        assert!(DagLayoutEngine::layout(&sessions, &edges).is_err());
    }
}
