//! Positions and edge routes. Tables joined by references are laid out in layers, referenced
//! tables to the left; separate groups and lone tables are packed beside one another.

use std::collections::{BTreeMap, BTreeSet};

use crate::catalog::TableId;
use crate::scene::{Edge, HEADER_HEIGHT, ROW_HEIGHT, Scene};

/// Space left between boxes for edges.
const GAP: f32 = 60.0;
/// Passes over the layers to keep joined tables near each other.
const SWEEPS: usize = 4;
/// How far an edge runs out of a box before it turns.
const STUB: f32 = 20.0;
/// Edges that share a channel are spread by this much.
const SPREAD: f32 = 6.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.x + self.w && p.y >= self.y && p.y <= self.y + self.h
    }

    /// The smallest rectangle around all of `rects`.
    pub fn around(rects: &[Rect]) -> Rect {
        let Some(first) = rects.first() else {
            return Rect::default();
        };
        let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
        for r in rects {
            x0 = x0.min(r.x);
            y0 = y0.min(r.y);
            x1 = x1.max(r.x + r.w);
            y1 = y1.max(r.y + r.h);
        }
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

/// A laid-out group of joined boxes, relative to its own top left corner.
struct Group {
    nodes: Vec<(usize, Point)>,
    width: f32,
    height: f32,
}

/// The boxes of `scene` at `positions` (their top left corners).
pub fn rects(scene: &Scene, positions: &[Point]) -> Vec<Rect> {
    scene
        .boxes
        .iter()
        .zip(positions)
        .map(|(b, p)| Rect {
            x: p.x,
            y: p.y,
            w: b.width,
            h: b.height,
        })
        .collect()
}

/// The top left corner of every box, in the order of `scene.boxes`. The same scene always gives
/// the same positions.
pub fn layout(scene: &Scene) -> Vec<Point> {
    let n = scene.boxes.len();
    // Each pair once, and no table to itself.
    let pairs: BTreeSet<(usize, usize)> = scene
        .edges
        .iter()
        .filter(|e| e.from != e.to && e.from < n && e.to < n)
        .map(|e| (e.to, e.from))
        .collect();
    let mut placed: Vec<Group> = components(n, &pairs)
        .iter()
        .map(|group| place(scene, group, &pairs))
        .collect();
    // Largest first; ties keep the order of their first table.
    placed.sort_by(|a, b| {
        let first = |g: &Group| g.nodes.first().map(|n| n.0);
        b.nodes
            .len()
            .cmp(&a.nodes.len())
            .then_with(|| first(a).cmp(&first(b)))
    });

    let gap = GAP;
    let area: f32 = placed
        .iter()
        .map(|g| (g.width + gap) * (g.height + gap))
        .sum();
    let widest = placed.iter().map(|g| g.width).fold(0.0, f32::max);
    let shelf = (area.sqrt() * 1.4).max(widest);
    let mut out = vec![Point::default(); n];
    let (mut x, mut y, mut row_height) = (0.0f32, 0.0f32, 0.0f32);
    for Group {
        nodes,
        width,
        height,
    } in placed
    {
        if x > 0.0 && x + width > shelf {
            x = 0.0;
            y += row_height + gap;
            row_height = 0.0;
        }
        for (node, p) in nodes {
            if let Some(slot) = out.get_mut(node) {
                *slot = Point {
                    x: x + p.x,
                    y: y + p.y,
                };
            }
        }
        x += width + gap;
        row_height = row_height.max(height);
    }
    out
}

/// `auto` with the `saved` position of each table that has one. The other tables keep their
/// places relative to each other and go to the right of the saved ones.
pub fn arranged(scene: &Scene, auto: Vec<Point>, saved: &BTreeMap<TableId, Point>) -> Vec<Point> {
    let kept: Vec<Option<Point>> = scene
        .boxes
        .iter()
        .map(|b| saved.get(&b.id).copied())
        .collect();
    let (mut held, mut rest) = (Vec::new(), Vec::new());
    for (rect, kept) in rects(scene, &auto).into_iter().zip(&kept) {
        match kept {
            Some(p) => held.push(Rect {
                x: p.x,
                y: p.y,
                ..rect
            }),
            None => rest.push(rect),
        }
    }
    if held.is_empty() {
        return auto;
    }
    let (held, rest) = (Rect::around(&held), Rect::around(&rest));
    kept.into_iter()
        .zip(auto)
        .map(|(kept, auto)| {
            kept.unwrap_or(Point {
                x: auto.x - rest.x + held.x + held.w + GAP,
                y: auto.y - rest.y + held.y,
            })
        })
        .collect()
}

/// Weakly connected groups, each sorted.
fn components(n: usize, pairs: &BTreeSet<(usize, usize)>) -> Vec<Vec<usize>> {
    let mut near: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b) in pairs {
        near[a].push(b);
        near[b].push(a);
    }
    let mut seen = vec![false; n];
    let mut out = Vec::new();
    for start in 0..n {
        if std::mem::replace(&mut seen[start], true) {
            continue;
        }
        let mut group = vec![start];
        let mut at = 0;
        while let Some(&node) = group.get(at) {
            at += 1;
            for &next in &near[node] {
                if !std::mem::replace(&mut seen[next], true) {
                    group.push(next);
                }
            }
        }
        group.sort_unstable();
        out.push(group);
    }
    out
}

/// One group's boxes relative to its own top left corner, and its size: columns of tables, each
/// table to the right of those it references. Every step is bounded, whatever the references.
fn place(scene: &Scene, group: &[usize], pairs: &BTreeSet<(usize, usize)>) -> Group {
    let local: BTreeMap<usize, usize> = group.iter().zip(0..).map(|(g, l)| (*g, l)).collect();
    let n = group.len();
    let mut next: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (a, b) in pairs {
        if let (Some(&a), Some(&b)) = (local.get(a), local.get(b)) {
            next[a].push(b);
        }
    }
    let (after, before) = acyclic(&next);
    let layer = layers(&after, &before);
    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); layer.iter().max().map_or(0, |m| m + 1)];
    for (node, &l) in layer.iter().enumerate() {
        columns[l].push(node);
    }
    order(&mut columns, &after, &before);

    let size = |l: usize| {
        let b = &scene.boxes[group[l]];
        (b.width, b.height)
    };
    let mut at = vec![Point::default(); n];
    let mut x = 0.0;
    for column in &columns {
        let mut bottom: Option<f32> = None;
        for &node in column {
            // Level with what it references, but never over the table above.
            let wanted: Vec<f32> = before[node]
                .iter()
                .map(|&p| at[p].y + size(p).1 / 2.0)
                .collect();
            let level = (!wanted.is_empty())
                .then(|| wanted.iter().sum::<f32>() / wanted.len() as f32 - size(node).1 / 2.0);
            let y = match (level, bottom) {
                (Some(level), Some(bottom)) => level.max(bottom + GAP),
                (Some(level), None) => level,
                (None, Some(bottom)) => bottom + GAP,
                (None, None) => 0.0,
            };
            at[node] = Point { x, y };
            bottom = Some(y + size(node).1);
        }
        x += column.iter().map(|&c| size(c).0).fold(0.0, f32::max) + GAP;
    }
    let rects: Vec<Rect> = at
        .iter()
        .enumerate()
        .map(|(l, p)| Rect {
            x: p.x,
            y: p.y,
            w: size(l).0,
            h: size(l).1,
        })
        .collect();
    let bounds = Rect::around(&rects);
    let nodes = group
        .iter()
        .zip(&at)
        .map(|(&g, p)| {
            (
                g,
                Point {
                    x: p.x - bounds.x,
                    y: p.y - bounds.y,
                },
            )
        })
        .collect();
    Group {
        nodes,
        width: bounds.w,
        height: bounds.h,
    }
}

/// The successors and predecessors of every node once each cycle is broken, by turning round the
/// edge that closes it in a depth-first walk.
fn acyclic(next: &[Vec<usize>]) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
    #[derive(Clone, Copy, PartialEq)]
    enum Seen {
        No,
        Open,
        Done,
    }
    let n = next.len();
    let mut seen = vec![Seen::No; n];
    let mut after: Vec<Vec<usize>> = vec![Vec::new(); n];
    for start in 0..n {
        if seen[start] != Seen::No {
            continue;
        }
        seen[start] = Seen::Open;
        // The nodes being walked, each with the next edge to follow.
        let mut walk = vec![(start, 0)];
        while let Some((node, edge)) = walk.pop() {
            let Some(&to) = next[node].get(edge) else {
                seen[node] = Seen::Done;
                continue;
            };
            walk.push((node, edge + 1));
            match seen[to] {
                Seen::Open => after[to].push(node),
                Seen::Done => after[node].push(to),
                Seen::No => {
                    after[node].push(to);
                    seen[to] = Seen::Open;
                    walk.push((to, 0));
                }
            }
        }
    }
    let mut before: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (a, list) in after.iter_mut().enumerate() {
        list.sort_unstable();
        list.dedup();
        for &b in list.iter() {
            before[b].push(a);
        }
    }
    (after, before)
}

/// The column of each node: the longest way to it from a node nothing leads to. Those nodes are
/// then moved next to what they lead to.
fn layers(after: &[Vec<usize>], before: &[Vec<usize>]) -> Vec<usize> {
    let mut waiting: Vec<usize> = before.iter().map(Vec::len).collect();
    let mut ready: Vec<usize> = (0..after.len()).filter(|&i| waiting[i] == 0).collect();
    let mut layer = vec![0; after.len()];
    let mut at = 0;
    while let Some(&node) = ready.get(at) {
        at += 1;
        for &to in &after[node] {
            layer[to] = layer[to].max(layer[node] + 1);
            waiting[to] -= 1;
            if waiting[to] == 0 {
                ready.push(to);
            }
        }
    }
    for node in 0..after.len() {
        if before[node].is_empty()
            && let Some(nearest) = after[node].iter().map(|&to| layer[to]).min()
        {
            layer[node] = nearest - 1;
        }
    }
    layer
}

/// Order each column by where the neighbours of its tables are, to cross fewer edges.
fn order(columns: &mut [Vec<usize>], after: &[Vec<usize>], before: &[Vec<usize>]) {
    let mut row = vec![0.0f32; after.len()];
    let number = |column: &[usize], row: &mut [f32]| {
        for (i, &node) in column.iter().enumerate() {
            row[node] = i as f32 - (column.len() as f32 - 1.0) / 2.0;
        }
    };
    for column in columns.iter() {
        number(column, &mut row);
    }
    for sweep in 0..SWEEPS {
        let forwards = sweep % 2 == 0;
        let near = if forwards { before } else { after };
        let count = columns.len();
        for i in 0..count {
            let column = &mut columns[if forwards { i } else { count - 1 - i }];
            let mut keyed: Vec<(f32, usize)> = column
                .iter()
                .map(|&node| {
                    let list = &near[node];
                    let mean = match list.len() {
                        0 => row[node],
                        len => list.iter().map(|&m| row[m]).sum::<f32>() / len as f32,
                    };
                    (mean, node)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            *column = keyed.into_iter().map(|k| k.1).collect();
            number(column, &mut row);
        }
    }
}

fn anchor(rect: &Rect, row: Option<usize>) -> f32 {
    rect.y
        + match row {
            Some(r) => HEADER_HEIGHT + r as f32 * ROW_HEIGHT + ROW_HEIGHT / 2.0,
            None => HEADER_HEIGHT / 2.0,
        }
}

/// The polyline of every edge, horizontal and vertical segments only, from the referencing box
/// to the referenced one.
pub fn route(scene: &Scene, rects: &[Rect]) -> Vec<Vec<Point>> {
    let mut used: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    scene
        .edges
        .iter()
        .map(|e| {
            let nth = used
                .entry((e.from.min(e.to), e.from.max(e.to)))
                .or_insert(0);
            let offset = *nth as f32 * SPREAD;
            *nth += 1;
            route_one(e, rects, offset)
        })
        .collect()
}

fn route_one(e: &Edge, rects: &[Rect], offset: f32) -> Vec<Point> {
    let (Some(a), Some(b)) = (rects.get(e.from), rects.get(e.to)) else {
        return Vec::new();
    };
    let (ya, mut yb) = (anchor(a, e.from_row), anchor(b, e.to_row));
    if e.from == e.to && (ya - yb).abs() < 1.0 {
        yb += ROW_HEIGHT / 2.0;
    }
    // Leave by the sides that face each other, else go round on the right.
    let (xa, xb, middle) = if e.from != e.to && b.x >= a.x + a.w + STUB {
        (a.x + a.w, b.x, (a.x + a.w + b.x) / 2.0 + offset)
    } else if e.from != e.to && a.x >= b.x + b.w + STUB {
        (a.x, b.x + b.w, (a.x + b.x + b.w) / 2.0 + offset)
    } else {
        let (xa, xb) = (a.x + a.w, b.x + b.w);
        (xa, xb, xa.max(xb) + STUB + offset)
    };
    vec![
        Point { x: xa, y: ya },
        Point { x: middle, y: ya },
        Point { x: middle, y: yb },
        Point { x: xb, y: yb },
    ]
}

/// The crow's-foot marks at both ends of a routed edge, as line segments. The referencing end is
/// "zero or one" or "zero or many"; the referenced end "one", or "zero or one" when the
/// reference may be empty.
pub fn end_marks(edge: &Edge, path: &[Point]) -> Vec<(Point, Point)> {
    let mut out = Vec::new();
    let (Some(&start), Some(&second)) = (path.first(), path.get(1)) else {
        return out;
    };
    let (Some(&end), Some(&before)) = (path.last(), path.iter().rev().nth(1)) else {
        return out;
    };
    // `+1` when the line leaves the box to the right.
    let away = |from: Point, to: Point| if to.x >= from.x { 1.0 } else { -1.0 };
    let segment =
        |a: (f32, f32), b: (f32, f32)| (Point { x: a.0, y: a.1 }, Point { x: b.0, y: b.1 });
    let bar = |p: Point, dir: f32, at: f32| {
        segment((p.x + dir * at, p.y - 5.0), (p.x + dir * at, p.y + 5.0))
    };
    let circle = |p: Point, dir: f32, at: f32, out: &mut Vec<(Point, Point)>| {
        let c = p.x + dir * at;
        let corners = [
            (c - 3.0, p.y),
            (c, p.y - 3.0),
            (c + 3.0, p.y),
            (c, p.y + 3.0),
        ];
        for i in 0..4 {
            out.push(segment(corners[i], corners[(i + 1) % 4]));
        }
    };

    let dir = away(start, second);
    if edge.one_to_one {
        out.push(bar(start, dir, 6.0));
    } else {
        for dy in [-5.0, 5.0] {
            out.push(segment(
                (start.x + dir * 9.0, start.y),
                (start.x, start.y + dy),
            ));
        }
    }
    circle(start, dir, 13.0, &mut out);

    let dir = away(end, before);
    out.push(bar(end, dir, 6.0));
    if edge.optional {
        circle(end, dir, 12.0, &mut out);
    } else {
        out.push(bar(end, dir, 10.0));
    }
    out
}
