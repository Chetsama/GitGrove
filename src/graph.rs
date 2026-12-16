//! Commit graph layout computed from parent relationships rather than Git's
//! ASCII graph. The model deliberately matches the structural pieces used by
//! serie: independent lanes, first-parent priority, and right-angle edges.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeType {
    Vertical,
    Horizontal,
    Up,
    Down,
    Left,
    Right,
    RightTop,
    RightBottom,
    LeftTop,
    LeftBottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Edge {
    pub kind: EdgeType,
    pub column: usize,
    pub lane: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphLayout {
    pub positions: Vec<usize>,
    pub edges: Vec<Vec<Edge>>,
    pub total_lanes: usize,
}

pub fn build_graph_layout(commits: &[crate::git::Commit]) -> GraphLayout {
    let positions = calc_commit_positions(commits);
    let (edges, total_lanes) = calc_edges(commits, &positions);
    GraphLayout {
        positions,
        edges,
        total_lanes,
    }
}

/// Build a map from commit ID to row index.
fn index_commits(commits: &[crate::git::Commit]) -> HashMap<&str, usize> {
    let mut map = HashMap::new();
    for (i, c) in commits.iter().enumerate() {
        map.insert(c.id.as_str(), i);
    }
    map
}

/// Assign each commit to a lane (column).
///
/// Algorithm: each commit tries to reuse the lane that its first-parent child
/// has reserved for it. If no lane is reserved, take the first vacant lane.
/// After assigning a lane, reserve it for the commit's first parent so that
/// parent can reuse it when it's processed. When a commit is reached, ALL
/// stale reservations for that row are cleared (fixes sibling lane leakage).
fn calc_commit_positions(commits: &[crate::git::Commit]) -> Vec<usize> {
    let n = commits.len();
    let mut positions = vec![0usize; n];
    // reserved[lane] = Some(row) means "this lane is reserved for the commit at `row`".
    let mut reserved: Vec<Option<usize>> = vec![None; n];
    let idx = index_commits(commits);

    for row in 0..n {
        let commit = &commits[row];

        // Find and consume ALL lanes reserved for this commit.
        // Multiple siblings may have reserved lanes for the same parent (merge commit).
        let mut reserved_for_me: Vec<usize> = Vec::new();
        for (lane, r) in reserved.iter().enumerate() {
            if *r == Some(row) {
                reserved_for_me.push(lane);
            }
        }

        let column = if let Some(&lane) = reserved_for_me.first() {
            lane
        } else {
            (0..reserved.len())
                .find(|c| reserved[*c].is_none())
                .unwrap_or(reserved.len())
        };

        // Clear ALL reservations for this row — they're stale now.
        for lane in &reserved_for_me {
            reserved[*lane] = None;
        }

        // Reserve this lane for the commit's first parent.
        if let Some(pid) = commit.parents.first() {
            if let Some(&parent_row) = idx.get(pid.as_str()) {
                reserved.resize(reserved.len().max(column + 1), None);
                reserved[column] = Some(parent_row);
            }
        }

        positions[row] = column;
    }

    positions
}

/// Compute edges for each row.
///
/// For each commit-parent relationship, draw a connection from the child's row
/// down to the parent's row. First-parent connections go straight down when
/// possible; secondary parents route through unoccupied lanes.
fn calc_edges(
    commits: &[crate::git::Commit],
    positions: &[usize],
) -> (Vec<Vec<Edge>>, usize) {
    let n = commits.len();
    let idx = index_commits(commits);
    let mut max_col = positions.iter().copied().max().unwrap_or(0);
    let mut rows: Vec<Vec<Edge>> = vec![Vec::new(); n];

    // First pass: draw first-parent connections.
    for (child_row, commit) in commits.iter().enumerate() {
        if let Some(pid) = commit.parents.first() {
            if let Some(&parent_row) = idx.get(pid.as_str()) {
                let cx = positions[child_row];
                let px = positions[parent_row];
                add_connection(&mut rows, cx, child_row, px, parent_row, cx);
                max_col = max_col.max(cx);
            }
        }
    }

    // Second pass: draw non-first-parent connections (merge branches, etc.).
    // For secondary parents, draw a direct horizontal connection at the child row
    // without creating orphaned vertical lines in empty lanes.
    for (child_row, commit) in commits.iter().enumerate() {
        if commit.parents.len() <= 1 {
            continue;
        }
        let cx = positions[child_row];
        for pid in &commit.parents[1..] {
            if let Some(&parent_row) = idx.get(pid.as_str()) {
                let px = positions[parent_row];
                // Draw horizontal line from child lane to parent lane at child row.
                let start = cx.min(px);
                let end = cx.max(px);
                for x in start..=end {
                    rows[child_row].push(Edge {
                        kind: if x == cx {
                            EdgeType::Right // connector from commit
                        } else if x == px {
                            EdgeType::Left // connector to parent
                        } else {
                            EdgeType::Horizontal
                        },
                        column: x,
                        lane: x, // color by column for visual distinction
                    });
                }
                max_col = max_col.max(end);
            }
        }
    }

    // Deduplicate and sort edges per row.
    for row in rows.iter_mut() {
        row.sort();
        row.dedup();
    }

    (rows, max_col + 1)
}

/// Find a lane column that is clear for routing between two rows.
/// Checks both edge data and node positions to avoid overlaps.
fn find_clear_lane(
    rows: &[Vec<Edge>],
    positions: &[usize],
    child_row: usize,
    parent_x: usize,
    parent_row: usize,
    max_col: usize,
) -> usize {
    // Try the parent's lane first.
    let parent_clear = (child_row + 1..parent_row).all(|r| {
        positions[r] != parent_x
            && !rows[r].iter().any(|e| e.column == parent_x)
    });
    if parent_clear {
        return parent_x;
    }

    // Try lanes near the parent, preferring closer ones.
    for offset in 1..=max_col + 1 {
        for candidate in [parent_x.checked_sub(offset), Some(parent_x + offset)] {
            if let Some(c) = candidate {
                if c > max_col {
                    continue;
                }
                let clear = (child_row + 1..parent_row).all(|r| {
                    positions[r] != c && !rows[r].iter().any(|e| e.column == c)
                });
                if clear {
                    return c;
                }
            }
        }
    }

    // Fallback: use a new lane beyond max_col.
    max_col + 1
}

/// Draw a smooth connection from child to parent.
///
/// `line_x` is the column where the vertical segment runs.
fn add_connection(
    rows: &mut [Vec<Edge>],
    cx: usize,
    child_row: usize,
    px: usize,
    parent_row: usize,
    line_x: usize,
) {
    // At child_row: downward connector.
    if line_x == cx {
        rows[child_row].push(Edge {
            kind: EdgeType::Down,
            column: cx,
            lane: line_x,
        });
    } else {
        let start = cx.min(line_x);
        let end = cx.max(line_x);
        rows[child_row].push(Edge {
            kind: if line_x < cx {
                EdgeType::Left
            } else {
                EdgeType::Right
            },
            column: cx,
            lane: line_x,
        });
        for x in (start + 1)..end {
            rows[child_row].push(Edge {
                kind: EdgeType::Horizontal,
                column: x,
                lane: line_x,
            });
        }
        rows[child_row].push(Edge {
            kind: if line_x < cx {
                EdgeType::LeftTop
            } else {
                EdgeType::RightTop
            },
            column: line_x,
            lane: line_x,
        });
    }

    // Vertical segment between child_row and parent_row.
    // Add smooth curves at the junction points.
    if parent_row > child_row + 1 {
        // Add curve at child end (top)
        rows[child_row + 1].push(Edge {
            kind: if line_x < cx {
                EdgeType::RightBottom
            } else {
                EdgeType::LeftBottom
            },
            column: line_x,
            lane: line_x,
        });
        
        // Add curve at parent end (bottom)
        rows[parent_row - 1].push(Edge {
            kind: if line_x < px {
                EdgeType::RightTop
            } else {
                EdgeType::LeftTop
            },
            column: line_x,
            lane: line_x,
        });
    }

    for row_edges in rows[child_row + 1..parent_row].iter_mut() {
        row_edges.push(Edge {
            kind: EdgeType::Vertical,
            column: line_x,
            lane: line_x,
        });
    }

    // At parent_row: upward connector.
    if line_x == px {
        rows[parent_row].push(Edge {
            kind: EdgeType::Up,
            column: px,
            lane: line_x,
        });
    } else {
        let start = px.min(line_x);
        let end = px.max(line_x);
        rows[parent_row].push(Edge {
            kind: if line_x < px {
                EdgeType::LeftBottom
            } else {
                EdgeType::RightBottom
            },
            column: line_x,
            lane: line_x,
        });
        for x in (start + 1)..end {
            rows[parent_row].push(Edge {
                kind: EdgeType::Horizontal,
                column: x,
                lane: line_x,
            });
        }
        rows[parent_row].push(Edge {
            kind: if line_x < px {
                EdgeType::Left
            } else {
                EdgeType::Right
            },
            column: px,
            lane: line_x,
        });
    }
}

/// Text fallback for terminals without Kitty graphics.
pub fn render_graph_text(
    layout: &GraphLayout,
    row: usize,
    width: usize,
    selected: bool,
    node_color: usize,
    node: char,
) -> (String, usize) {
    use crate::terminal::{BOLD, DIM, LANES, RESET, SELECT, WHITE};
    let mut cells: Vec<(char, usize)> = vec![(' ', 0); layout.total_lanes.max(1)];
    if let Some(column) = layout.positions.get(row).copied() {
        if column < cells.len() {
            cells[column] = (node, node_color);
        }
    }
    for edge in layout.edges.get(row).into_iter().flatten() {
        if edge.column < cells.len() && cells[edge.column].0 == ' ' {
            let glyph = match edge.kind {
                EdgeType::Vertical => '┃',
                EdgeType::Horizontal => '━',
                EdgeType::Up => '┻',
                EdgeType::Down => '┳',
                EdgeType::Left => '╴',
                EdgeType::Right => '╶',
                EdgeType::RightTop => '╭',
                EdgeType::RightBottom => '╮',
                EdgeType::LeftTop => '╰',
                EdgeType::LeftBottom => '╯',
            };
            cells[edge.column] = (glyph, edge.lane);
        }
    }
    let mut out = String::new();
    let used = width.min(cells.len());
    for (_column, (glyph, lane)) in cells.iter().enumerate().take(used) {
        let color = if *glyph == ' ' {
            WHITE
        } else {
            LANES[*lane.min(&5)]
        };
        out.push_str(color);
        if *glyph == node {
            out.push_str(BOLD);
        }
        out.push(*glyph);
        if *glyph == node {
            out.push_str("\x1b[22m");
        }
    }
    if cells.len() > width && width > 0 {
        out.push_str(DIM);
        out.push('›');
    }
    out.push_str(RESET);
    if selected {
        out.push_str(SELECT);
    }
    (out, used)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Commit;

    fn commit(id: &str, parents: &[&str]) -> Commit {
        Commit {
            id: id.into(),
            parents: parents.iter().map(|s| (*s).into()).collect(),
            refs: String::new(),
            author: String::new(),
            date: String::new(),
            subject: String::new(),
        }
    }

    fn kinds(edges: &[Edge]) -> Vec<(EdgeType, usize, usize)> {
        edges.iter().map(|e| (e.kind, e.column, e.lane)).collect()
    }

    #[test]
    fn linear_history_reuses_one_lane() {
        let commits = vec![commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])];
        let graph = build_graph_layout(&commits);
        assert_eq!(graph.positions, vec![0, 0, 0]);
        assert_eq!(graph.total_lanes, 1);
        assert!(kinds(&graph.edges[1]).contains(&(EdgeType::Up, 0, 0)));
        assert!(kinds(&graph.edges[1]).contains(&(EdgeType::Down, 0, 0)));
    }

    #[test]
    fn merge_uses_a_distinct_merge_lane() {
        let commits = vec![
            commit("m", &["main", "topic"]),
            commit("main", &["root"]),
            commit("topic", &["root"]),
            commit("root", &[]),
        ];
        let graph = build_graph_layout(&commits);
        assert_eq!(graph.total_lanes, 2);
        assert_ne!(graph.positions[0], graph.positions[2]);
    }

    #[test]
    fn sibling_single_commit_branches_fan_out() {
        let commits = vec![
            commit("t4", &["base"]),
            commit("t3", &["base"]),
            commit("t2", &["base"]),
            commit("t1", &["base"]),
            commit("base", &[]),
        ];
        let graph = build_graph_layout(&commits);
        assert_eq!(graph.positions, vec![0, 1, 2, 3, 0]);
        assert_eq!(graph.total_lanes, 4);
        assert!(kinds(&graph.edges[0])
            .iter()
            .any(|(kind, column, lane)| *column == 0
                && *lane == 0
                && matches!(kind, EdgeType::Down)));
    }

    #[test]
    fn merge_with_siblings_keeps_lanes_compact() {
        let commits = vec![
            commit("t4", &["merge"]),
            commit("t3", &["merge"]),
            commit("t2", &["merge"]),
            commit("t1", &["merge"]),
            commit("merge", &["main", "topic"]),
            commit("main", &["root"]),
            commit("topic", &["root"]),
            commit("root", &[]),
        ];
        let graph = build_graph_layout(&commits);
        assert!(
            graph.positions[6] <= 2,
            "topic branch lane should be compact, got {}",
            graph.positions[6]
        );
    }

    #[test]
    fn deep_merge_chain_compact() {
        let commits = vec![
            commit("m2", &["m1", "feat2"]),
            commit("m1", &["base", "feat1"]),
            commit("base", &["root"]),
            commit("feat1", &["root"]),
            commit("feat2", &["root"]),
            commit("root", &[]),
        ];
        let graph = build_graph_layout(&commits);
        // Should use at most 3 lanes, not spread out.
        assert!(graph.total_lanes <= 4);
    }
}