//! Deterministic grid layout: boxes sit in the cells of their diagram, columns and
//! rows take the size of their largest box, each box side grows with the lines
//! attached to it, and lines run orthogonally through the gaps between cells.

mod solve;

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::rc::Rc;
use std::sync::Arc;

use crate::geom::{Pos, Rect};
use crate::look::{Look, LookId, LookMode};
use crate::model::{BlockId, BlockKind, DiagramId, End, LineStyle, Project, RelationId, Rgb, Side};
use crate::text;
use crate::view::{DiagramView, OPEN_PARTNER, ViewEnd, ViewLine};

pub const GAP: f32 = 110.0;
pub const PORT_SPACING: f32 = 40.0;
/// How far a group's frame lies outside its cells, and how much further for every
/// group inside it.
const GROUP_INSET: f32 = 22.0;
const GROUP_STEP: f32 = 24.0;
/// Height of a cross-cutting band, and the space between two of them.
pub const BAND_H: f32 = 56.0;
const BAND_GAP: f32 = 12.0;
pub const MIN_W: f32 = 150.0;
pub const MIN_H: f32 = 80.0;
pub const PAD: f32 = 18.0;
/// Height of a look shown as an icon above the name.
pub const ICON_H: f32 = 32.0;
/// Between a look and the name next to it.
pub const LOOK_GAP: f32 = 6.0;
/// Height of a look that is the shape, with the name below it.
pub const LOOK_H: f32 = MIN_H;
pub const NAME_SIZE: f32 = 15.0;
pub const KIND_SIZE: f32 = 11.0;
pub const LABEL_SIZE: f32 = 12.0;
/// Clearance between a partner name at the frame and a line or another name.
const NAME_GAP: f32 = 4.0;
/// Rows of partner names next to a frame side a name may go to before it turns
/// into its legend number.
const NAME_ROWS: usize = 4;
/// The least width a partner name wraps to.
const NAME_MIN: f32 = 24.0;
pub const STUB_LEN: f32 = 40.0;
/// Between lines that share a gap: as far apart as ports, so a line can leave a box
/// and take its lane without a step.
pub const LANE: f32 = PORT_SPACING;
const EMPTY_W: f32 = 520.0;
const EMPTY_H: f32 = 360.0;
const BEND: i64 = 60;
/// Cost of crossing another line: worth a detour of about one cell, no more.
const CROSS: i64 = ((MIN_H + GAP) * 10.0) as i64;
/// Cost of running along a gap beside another line, per line already there: a free
/// gap nearby wins over a slightly shorter route.
const SHARE: i64 = (LANE * 10.0) as i64;
/// How close the legs of an elbow may come to a box they do not end at.
const ELBOW_CLEARANCE: f32 = 12.0;
/// How far from its port a line runs before it goes into a mousehole.
pub const HOLE_IN: f32 = 26.0;
/// A straight line from end to end over more boxes than this goes through
/// mouseholes (unless told otherwise).
pub const HOLE_OVER: usize = 2;
/// What the readability measures cost each other in the drawing's price (see
/// [`solve`]): a line goes under only where that saves three crossings or more,
/// and running along another line is worse than crossing it.
const CROSSING_COST: i64 = 10;
const OVERLAP_COST: i64 = 20;
const HOLE_COST: i64 = 29;
/// A drawn segment through the whitebox title or a cross-cutting band.
const THROUGH_COST: i64 = 29;
/// A branch of a fanned-out relation on a frame point of its own, in the looks part
/// of the price: worth a few bends, never a crossing, so a fan-out keeps its one
/// frame point unless that tangles the picture.
const OWN_FRAME_POINT_COST: i64 = 100;

pub const DEFAULT_FILL: Rgb = Rgb(0xff, 0xff, 0xff);
pub const NEIGHBOUR_FILL: Rgb = Rgb(0xe6, 0xe6, 0xe6);

#[derive(Debug, Clone, PartialEq)]
pub struct BlockGeom {
    pub id: BlockId,
    pub rect: Rect,
    pub name: String,
    pub kind: BlockKind,
    pub fill: Rgb,
    pub has_content: bool,
    /// A cross-cutting band across the bottom; it has no lines.
    pub band: bool,
    /// A custom look the box wears.
    pub look: Option<Look>,
    /// With the name below the picture: the picture, which lines from the left,
    /// right and top reach.
    pub picture: Option<Rect>,
    /// With the name below the picture: the frame around the name under it, which
    /// lines from below reach.
    pub caption: Option<Rect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// Between two ports (boxes or the frame).
    Routed,
    /// From a box to an open end on this level.
    Stub,
    /// From the frame to an inherited end with no box yet.
    Dangling,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LineGeom {
    pub relation: RelationId,
    pub kind: LineKind,
    /// From end `a` to end `b`.
    pub points: Vec<Pos>,
    pub arrow_start: bool,
    pub arrow_end: bool,
    pub text: String,
    pub label_at: Pos,
    /// Whether `label_at` sits on a horizontal segment (text goes above it) or a
    /// vertical one (text goes right of it).
    pub label_horizontal: bool,
    /// The text on the other side of the line (below a horizontal segment, left of
    /// a vertical one), where that keeps it off a box or another line.
    pub label_flipped: bool,
    /// The open end of a stub or the loose end of a dangling line.
    pub tip: Option<Pos>,
    /// Direction from the port toward `tip`.
    pub tip_dir: Option<Side>,
    /// Where the line crosses the whitebox frame, with the partner outside.
    pub frame_port: Option<(Pos, Side, String)>,
    /// For a frame end on top or bottom: whether the partner name sits before the
    /// end (left of it), in which row of names (0: next to the frame), and the width
    /// it wraps to.
    pub frame_name: (bool, usize, f32),
    /// Whether the partner name is written at this line's frame end: of the branches
    /// of a fanned-out relation, which share one frame port, only the first has it.
    pub frame_named: bool,
    /// Set when the line goes through mouseholes: only the pieces from the ports to
    /// the holes are drawn; `points` still holds the whole route, shown faintly on
    /// hover.
    pub mousehole: Option<Mousehole>,
    pub style: LineStyle,
    /// The relation's full text; `text` is what the line shows.
    pub full_text: String,
    /// For a line from the frame: the box inside it lands on. A relation can land on
    /// several boxes; each landing is a line of its own from the same frame port.
    pub landing: Option<BlockId>,
    /// Further relations drawn as this line, which then stands for all of them.
    pub bundle: Vec<RelationId>,
    pub pattern: crate::model::LinePattern,
    /// The relation's own colour (`None`: the default).
    pub color: Option<Rgb>,
    /// The line look the relation wears, resolved and tinted for drawing.
    pub look: Option<DrawnLook>,
}

/// A line look as drawn: the project's copy, its end pictures already in the line's
/// colour. A picture the project lacks is left out, and the end is plain.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawnLook {
    pub id: LookId,
    pub width: f32,
    pub dash: crate::model::LinePattern,
    pub head: Option<EndPicture>,
    pub tail: Option<EndPicture>,
}

/// A picture at the end of a line.
#[derive(Debug, Clone, PartialEq)]
pub struct EndPicture {
    pub svg: Arc<str>,
    pub size: (f32, f32),
}

/// The project's portals for `line`, at hole a and hole b: the line goes in near its
/// tail and comes out near its head; without a head it goes in at end A.
fn portals(project: &Project, line: &ViewLine) -> (Option<EndPicture>, Option<EndPicture>) {
    let color = line.color.unwrap_or(crate::scene::LINE);
    let picture = |p: &Option<LookId>| {
        let picture = project.pictures.get(p.as_ref()?)?;
        Some(EndPicture {
            svg: crate::look::tinted(picture.svg(), color).into(),
            size: picture.size(),
        })
    };
    let (into, out) = (picture(&project.portal_in), picture(&project.portal_out));
    let heads_to_a = line.direction.arrow_at_a() && !line.direction.arrow_at_b();
    if heads_to_a { (out, into) } else { (into, out) }
}

/// The line look of `line` as the project keeps it, tinted in the line's colour.
fn drawn_look(project: &Project, line: &ViewLine) -> Option<DrawnLook> {
    look_in_color(
        project,
        line.look.as_ref()?,
        line.color.unwrap_or(crate::scene::LINE),
    )
}

/// A line look as the project keeps it, its pictures tinted in `color`.
fn look_in_color(project: &Project, id: &LookId, color: Rgb) -> Option<DrawnLook> {
    let look = project.line_looks.get(id)?;
    let picture = |p: Option<&LookId>| {
        let picture = project.pictures.get(p?)?;
        Some(EndPicture {
            svg: crate::look::tinted(picture.svg(), color).into(),
            size: picture.size(),
        })
    };
    Some(DrawnLook {
        id: id.clone(),
        width: look.width(),
        dash: look.dash(),
        head: picture(look.head()),
        tail: picture(look.tail()),
    })
}

/// A line through mouseholes: the hole near each end, the pieces drawn from the
/// ports to the holes, and the legend number(s) the holes carry.
#[derive(Debug, Clone, PartialEq)]
pub struct Mousehole {
    pub a: Pos,
    pub b: Pos,
    pub piece_a: Vec<Pos>,
    pub piece_b: Vec<Pos>,
    /// `2`, or `2,5` for a bundle.
    pub label: String,
    /// The portals drawn instead of the arches, where the project has them: at hole
    /// `a` and at hole `b`, already in the line's colour.
    pub portal_a: Option<EndPicture>,
    pub portal_b: Option<EndPicture>,
}

impl LineGeom {
    /// What is drawn of the line: the whole route, or the pieces to the mouseholes.
    pub fn drawn(&self) -> Vec<&[Pos]> {
        match &self.mousehole {
            Some(m) => vec![&m.piece_a, &m.piece_b],
            None => vec![&self.points],
        }
    }

    /// How far `p` is from what is drawn of the line (a mousehole counts as drawn).
    pub fn hit_dist(&self, p: Pos) -> f32 {
        let pieces = self
            .drawn()
            .into_iter()
            .map(|piece| crate::geom::polyline_dist(p, piece));
        let holes = self
            .mousehole
            .iter()
            .flat_map(|m| [m.a, m.b])
            .map(|hole| (hole.dist(p) - crate::scene::HOLE_R).max(0.0));
        pieces.chain(holes).fold(f32::MAX, f32::min)
    }

    /// A line that leaves this whitebox toward an open end can be connected here.
    pub fn leaves_open(&self) -> bool {
        self.frame_port
            .as_ref()
            .is_some_and(|(_, _, partner)| partner == OPEN_PARTNER)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub diagram: DiagramId,
    pub blocks: Vec<BlockGeom>,
    pub lines: Vec<LineGeom>,
    pub frame: Option<Rect>,
    pub title: Option<String>,
    /// The look the whitebox's own box wears, drawn as the frame.
    pub frame_look: Option<FrameLook>,
    /// With a look whose name sits below the picture: the frame around the title
    /// under the frame.
    pub frame_caption: Option<Rect>,
    pub bounds: Rect,
    /// The grid: cell -> rect, for drag-and-drop targets.
    pub cells: Vec<(crate::model::Cell, Rect)>,
    /// Shortened relation texts: key on the line (`[2]` or a short label) and the
    /// full text, already wrapped into lines.
    pub legend: Vec<LegendEntry>,
    /// The line looks used, by name, below the legend's entries.
    pub legend_looks: Vec<LookSample>,
    /// Where the legend is drawn (below the diagram), if there is one.
    pub legend_at: Option<Pos>,
    /// Whether boxes show their type («component») under the name.
    pub captions: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LegendEntry {
    pub key: String,
    pub lines: Vec<String>,
}

/// A look drawn as a whitebox frame: stretched as a nine-slice whose corners keep
/// `corner` (their size when the picture is drawn at a box's height).
#[derive(Debug, Clone, PartialEq)]
pub struct FrameLook {
    pub look: Look,
    pub corner: (f32, f32),
    /// The nine slices of the picture, row by row: corners, edges and the middle, cut
    /// at a quarter of the picture on each side.
    pub slices: Vec<Arc<str>>,
}

/// Height of the caption under a frame drawn from a look with the name below.
pub const FRAME_CAPTION_H: f32 = NAME_SIZE + 2.0 * 6.0;

/// A line look used on the diagram, shown in the legend as a sample with its name.
#[derive(Debug, Clone, PartialEq)]
pub struct LookSample {
    pub name: String,
    pub look: DrawnLook,
}

pub const LEGEND_LINE: f32 = 17.0;

/// Where the legend's texts start: after the widest key, wide enough for the keys in
/// a wider fallback font too (an SVG read without the embedded font).
pub fn legend_indent<'a>(keys: impl Iterator<Item = &'a str>) -> f32 {
    keys.map(|key| text::width(key, LABEL_SIZE))
        .fold(0.0, f32::max)
        * text::FALLBACK_WIDTH
        + 12.0
}

const LEGEND_GAP: f32 = 18.0;
const LEGEND_MIN_WIDTH: f32 = 420.0;

impl Layout {
    pub fn block(&self, id: BlockId) -> Option<&BlockGeom> {
        self.blocks.iter().find(|b| b.id == id)
    }
}

/// Where two lines of different relations cross.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crossing {
    /// Index into `Layout::lines` of the line running horizontally there.
    pub horizontal: usize,
    /// Index into `Layout::lines` of the line running vertically there.
    pub vertical: usize,
    pub at: Pos,
}

/// Every point where a horizontal segment of one relation crosses a vertical
/// segment of another, away from both segments' ends.
pub fn crossings(layout: &Layout) -> Vec<Crossing> {
    line_crossings(&layout.lines)
}

fn line_crossings(lines: &[LineGeom]) -> Vec<Crossing> {
    let mut out = Vec::new();
    for (hl, h) in lines.iter().enumerate() {
        for (vl, v) in lines.iter().enumerate() {
            if h.relation == v.relation {
                continue;
            }
            for (hp, vp) in h
                .drawn()
                .into_iter()
                .flat_map(|hp| v.drawn().into_iter().map(move |vp| (hp, vp)))
            {
                for at in cross_points(hp, vp) {
                    out.push(Crossing {
                        horizontal: hl,
                        vertical: vl,
                        at,
                    });
                }
            }
        }
    }
    out
}

/// Where a horizontal segment of `h` crosses a vertical segment of `v`, away from
/// both segments' ends.
fn cross_points(h: &[Pos], v: &[Pos]) -> Vec<Pos> {
    let inside = |c: f32, a: f32, b: f32| c > a.min(b) + 0.5 && c < a.max(b) - 0.5;
    let mut out = Vec::new();
    for hw in h.windows(2) {
        let &[hp, hq] = hw else {
            continue;
        };
        if (hp.y - hq.y).abs() >= 0.01 {
            continue;
        }
        for vw in v.windows(2) {
            let &[vp, vq] = vw else {
                continue;
            };
            if (vp.x - vq.x).abs() >= 0.01 {
                continue;
            }
            if inside(vp.x, hp.x, hq.x) && inside(hp.y, vp.y, vq.y) {
                out.push(Pos::new(vp.x, hp.y));
            }
        }
    }
    out
}

/// Where two lines of different relations run along each other: a stretch two
/// collinear segments share.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Overlap {
    /// Indices into `Layout::lines`, the lower first.
    pub a: usize,
    pub b: usize,
    pub from: Pos,
    pub to: Pos,
}

/// Every stretch where a segment of one relation lies on a segment of another. Worse
/// than a crossing: the reader cannot tell which line goes on where.
pub fn overlaps(layout: &Layout) -> Vec<Overlap> {
    line_overlaps(&layout.lines)
}

fn line_overlaps(lines: &[LineGeom]) -> Vec<Overlap> {
    let mut out = Vec::new();
    for (a, p) in lines.iter().enumerate() {
        for (b, q) in lines.iter().enumerate().skip(a.saturating_add(1)) {
            if p.relation == q.relation {
                continue;
            }
            for pp in p.drawn() {
                for qp in q.drawn() {
                    for (from, to) in overlap_stretches(pp, qp) {
                        out.push(Overlap { a, b, from, to });
                    }
                }
            }
        }
    }
    out
}

/// The stretches where a segment of `p` and a segment of `q` lie on one line and
/// share more than a point.
fn overlap_stretches(p: &[Pos], q: &[Pos]) -> Vec<(Pos, Pos)> {
    let horizontal = |a: Pos, b: Pos| (a.y - b.y).abs() < 0.01;
    let vertical = |a: Pos, b: Pos| (a.x - b.x).abs() < 0.01;
    let shared = |a0: f32, a1: f32, b0: f32, b1: f32| {
        let lo = a0.min(a1).max(b0.min(b1));
        let hi = a0.max(a1).min(b0.max(b1));
        (hi > lo + 0.5).then_some((lo, hi))
    };
    let mut out = Vec::new();
    for pw in p.windows(2) {
        let &[p0, p1] = pw else {
            continue;
        };
        for qw in q.windows(2) {
            let &[q0, q1] = qw else {
                continue;
            };
            if horizontal(p0, p1) && horizontal(q0, q1) && (p0.y - q0.y).abs() < 0.5 {
                if let Some((lo, hi)) = shared(p0.x, p1.x, q0.x, q1.x) {
                    out.push((Pos::new(lo, p0.y), Pos::new(hi, p0.y)));
                }
            } else if vertical(p0, p1)
                && vertical(q0, q1)
                && (p0.x - q0.x).abs() < 0.5
                && let Some((lo, hi)) = shared(p0.y, p1.y, q0.y, q1.y)
            {
                out.push((Pos::new(p0.x, lo), Pos::new(p0.x, hi)));
            }
        }
    }
    out
}

/// What two polylines cost each other: a crossing counts once, a stretch they share
/// twice.
fn tangles(p: &[Pos], q: &[Pos]) -> usize {
    cross_points(p, q)
        .len()
        .saturating_add(cross_points(q, p).len())
        .saturating_add(overlap_stretches(p, q).len().saturating_mul(2))
}

/// Where a relation wants its port on a side, the line ends that share it, and
/// whether further ends of the relation may join it (a branch that goes under
/// keeps a slot to itself).
type PortSlot = (f32, RelationId, Vec<(usize, End)>, bool);

/// The order of the port slots along each side: a slot named by its line end, the
/// shared slot of a fanned-out relation by the relation (`usize::MAX` less its id).
pub(crate) type SideOrder = BTreeMap<(Owner, Side), Vec<(usize, End)>>;

/// The coordinate of every port along its side, and the slot order of every side.
type Placed = (BTreeMap<(usize, End), f32>, SideOrder);

/// Where a box was put: its rect, and the grid columns and rows it covers.
type BoxPlace = (Rect, (usize, usize), (usize, usize));

/// A group on the page: its id, its box and its rectangle of cells.
type GroupRef<'a> = (
    BlockId,
    &'a crate::model::Block,
    (crate::model::Cell, crate::model::Cell),
);

/// A port on a side: sort key, relation, line index and which end.
type PortRef = (i64, RelationId, usize, End);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Owner {
    Block(BlockId),
    Frame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Chan {
    V(usize),
    H(usize),
}

struct Grid {
    cols: BTreeMap<i32, usize>,
    rows: BTreeMap<i32, usize>,
    vx: Vec<f32>,
    hy: Vec<f32>,
    /// Horizontal extent of every vertical gap.
    vspan: Vec<(f32, f32)>,
    /// Vertical extent of every horizontal gap.
    hspan: Vec<(f32, f32)>,
    col_x: Vec<f32>,
    row_y: Vec<f32>,
    col_w: Vec<f32>,
    row_h: Vec<f32>,
    width: f32,
    height: f32,
}

impl Grid {
    /// The left edge and the width of column `c`.
    fn col(&self, c: usize) -> Option<(f32, f32)> {
        Some((*self.col_x.get(c)?, *self.col_w.get(c)?))
    }

    /// The top edge and the height of row `r`.
    fn row(&self, r: usize) -> Option<(f32, f32)> {
        Some((*self.row_y.get(r)?, *self.row_h.get(r)?))
    }
}

pub fn layout(project: &Project, view: &DiagramView) -> Layout {
    let bundled;
    let view = if project.bundle {
        bundled = crate::view::bundle(view);
        &bundled
    } else {
        view
    };
    // The first pass finds out how wide the gaps have to be; only the later ones
    // turn labels with no room into numbers (never with shortening turned off).
    // Wider gaps change the routes, which can call for other widths again: built
    // once more while that happens, a few times at most.
    let (first, grid) = build(project, view, &[], &[], false);
    let (mut vgaps, mut hgaps) = widened_gaps(&first, &grid);
    let number = project.label_limit.is_some();
    let mut done = build(project, view, &vgaps, &hgaps, number);
    for _ in 0..2 {
        let (v, h) = widened_gaps(&done.0, &done.1);
        if v == vgaps && h == hgaps {
            break;
        }
        (vgaps, hgaps) = (v, h);
        done = build(project, view, &vgaps, &hgaps, number);
    }
    done.0
}

/// Gaps wide enough for the labels that sit in them and for the lines that run
/// along them, `LANE` apart: vertical gaps, then horizontal ones.
fn widened_gaps(layout: &Layout, grid: &Grid) -> (Vec<f32>, Vec<f32>) {
    let mut gaps: Vec<f32> = grid.vspan.iter().map(|(a, b)| b - a).collect();
    let mut hgaps: Vec<f32> = grid.hspan.iter().map(|(a, b)| b - a).collect();
    let within =
        |spans: &[(f32, f32)], c: f32| spans.iter().position(|(a, b)| c > *a + 0.5 && c < *b - 0.5);
    let mut along_v: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); grid.vspan.len()];
    let mut along_h: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); grid.hspan.len()];
    for (li, line) in layout.lines.iter().enumerate() {
        if line.mousehole.is_some() {
            continue;
        }
        for w in line.points.windows(2) {
            let &[p, q] = w else {
                continue;
            };
            if (p.x - q.x).abs() < 0.01 {
                if let Some(along) = within(&grid.vspan, p.x).and_then(|v| along_v.get_mut(v)) {
                    along.insert(li);
                }
            } else if (p.y - q.y).abs() < 0.01
                && let Some(along) = within(&grid.hspan, p.y).and_then(|h| along_h.get_mut(h))
            {
                along.insert(li);
            }
        }
    }
    for (gap, lines) in gaps.iter_mut().zip(&along_v) {
        *gap = gap.max((lines.len() as f32 + 1.0) * LANE);
    }
    for (gap, lines) in hgaps.iter_mut().zip(&along_h) {
        *gap = gap.max((lines.len() as f32 + 1.0) * LANE);
    }
    let mut need = |x: f32, width: f32| {
        if let Some(gap) = grid
            .vspan
            .iter()
            .position(|(a, b)| x >= *a - 0.5 && x <= *b + 0.5)
            .and_then(|v| gaps.get_mut(v))
        {
            *gap = gap.max(width);
        }
    };
    for line in &layout.lines {
        let w = text::width(&line.text, LABEL_SIZE);
        match (line.kind, line.tip, line.tip_dir) {
            (LineKind::Routed, _, _) => {
                if line.label_horizontal && w > 0.0 {
                    need(line.label_at.x, w + 56.0);
                }
            }
            (_, Some(tip), Some(dir)) if dir.is_horizontal() => {
                need(tip.x, STUB_LEN + w + 40.0);
            }
            _ => {}
        }
        if let Some((p, side, partner)) = &line.frame_port
            && side.is_horizontal()
        {
            need(p.x, text::width(partner, LABEL_SIZE) + 24.0);
        }
    }
    (gaps, hgaps)
}

fn build(
    project: &Project,
    view: &DiagramView,
    vgaps: &[f32],
    hgaps: &[f32],
    number_labels: bool,
) -> (Layout, Grid) {
    // Ports per box side and per frame side.
    let mut ports: BTreeMap<(Owner, Side), Vec<PortRef>> = BTreeMap::new();
    let cell_of = |id: BlockId| project.blocks.get(&id).map(|b| b.cell);
    for (li, line) in view.lines.iter().enumerate() {
        for end in [End::A, End::B] {
            let (owner, side) = match line.end(end) {
                ViewEnd::Block { block, side } => (Owner::Block(*block), *side),
                ViewEnd::Frame { side, .. } => (Owner::Frame, *side),
                _ => continue,
            };
            let key = sort_key(line.end(end.other()), side, &cell_of);
            ports
                .entry((owner, side))
                .or_default()
                .push((key, line.relation, li, end));
        }
    }
    for list in ports.values_mut() {
        list.sort();
    }
    let count = |owner: Owner, side: Side| ports.get(&(owner, side)).map_or(0, Vec::len) as f32;

    // Box sizes; for a box with its name below its picture also the picture's and
    // the name frame's sizes.
    let mut sizes = BTreeMap::new();
    let mut look_parts: BTreeMap<BlockId, BelowParts> = BTreeMap::new();
    for id in &view.blocks {
        let Some(b) = project.blocks.get(id).filter(|b| !b.gridless()) else {
            continue;
        };
        let o = Owner::Block(*id);
        // The text: the name and its type caption, or a doodle shape's lines.
        let (text_w, text_h) = if project.is_doodle() {
            let w = b
                .name
                .lines()
                .map(|l| text::width(l, NAME_SIZE))
                .fold(0.0, f32::max);
            let n = b.name.lines().count().max(1) as f32;
            (w, n * crate::scene::NAME_LINE)
        } else {
            let w =
                text::width(&b.name, NAME_SIZE).max(text::width(&kind_caption(b.kind), KIND_SIZE));
            (w, 0.0)
        };
        // Round and pointed shapes need room around the text.
        let (fw, fh) = match b.kind {
            BlockKind::Diamond => (1.9, 2.0),
            BlockKind::Circle | BlockKind::Cloud => (1.45, 1.6),
            _ => (1.0, 1.0),
        };
        // Room for the lines on each side.
        let ports_w = (count(o, Side::Top).max(count(o, Side::Bottom)) + 1.0) * PORT_SPACING;
        let ports_h = (count(o, Side::Left).max(count(o, Side::Right)) + 1.0) * PORT_SPACING;
        let w = MIN_W.max((text_w + 2.0 * PAD) * fw).max(ports_w);
        let h = MIN_H.max((text_h + 2.0 * PAD) * fh).max(ports_h);
        let (w, h) = match b.look.as_ref().and_then(|l| project.looks.get(l)) {
            Some(look) => {
                let counts =
                    [Side::Top, Side::Right, Side::Bottom, Side::Left].map(|s| count(o, s));
                let (w, h, parts) =
                    look_box(look, (w, h), (text_w, text_block(project, b)), counts);
                if let Some(parts) = parts {
                    look_parts.insert(*id, parts);
                }
                (w, h)
            }
            None => (w, h),
        };
        sizes.insert(*id, (b.cell, w, h));
    }
    // A group's corners are columns and rows of the grid, even with no shape there.
    let mut groups: Vec<GroupRef> = view
        .blocks
        .iter()
        .filter_map(|id| {
            let b = project.blocks.get(id)?;
            Some((*id, b, b.group_cells()?))
        })
        .collect();
    // Outer groups first, so the inner ones are drawn on top of them.
    groups.sort_by_key(|(_, _, (near, far))| {
        let cols = far.col.saturating_sub(near.col).saturating_add(1);
        let rows = far.row.saturating_sub(near.row).saturating_add(1);
        std::cmp::Reverse(cols.saturating_mul(rows))
    });
    let mut grid_cells = sizes.clone();
    for (k, (_, _, (near, far))) in groups.iter().enumerate() {
        for (j, corner) in [near, far].into_iter().enumerate() {
            let index = k.saturating_mul(2).saturating_add(j) as u64;
            let phantom = BlockId(u64::MAX.saturating_sub(index));
            grid_cells.insert(phantom, (*corner, 0.0, 0.0));
        }
    }
    let grid = grid(&grid_cells, vgaps, hgaps);

    // Box rects, with the columns and rows each covers.
    let mut blocks = Vec::new();
    let mut rects: BTreeMap<BlockId, BoxPlace> = BTreeMap::new();
    // Group frames first, so they lie behind the shapes. A frame sits in the gaps
    // around its cells, further out the more groups it holds.
    for (id, b, (near, far)) in &groups {
        let (Some(&c0), Some(&c1), Some(&r0), Some(&r1)) = (
            grid.cols.get(&near.col),
            grid.cols.get(&far.col),
            grid.rows.get(&near.row),
            grid.rows.get(&far.row),
        ) else {
            continue;
        };
        let (Some((x0, _)), Some((x1, w1)), Some((y0, _)), Some((y1, h1))) =
            (grid.col(c0), grid.col(c1), grid.row(r0), grid.row(r1))
        else {
            continue;
        };
        let holds = groups
            .iter()
            .filter(|(o, _, cells)| {
                o != id
                    && crate::model::inside_cells(cells.0, (*near, *far))
                    && crate::model::inside_cells(cells.1, (*near, *far))
            })
            .count() as f32;
        let inset = (GROUP_INSET + holds * GROUP_STEP).min(GAP / 2.0 - 6.0);
        let rect = Rect {
            min: Pos::new(x0 - inset, y0 - inset),
            max: Pos::new(x1 + w1 + inset, y1 + h1 + inset),
        };
        rects.insert(*id, (rect, (c0, c1), (r0, r1)));
        blocks.push(BlockGeom {
            id: *id,
            rect,
            name: b.name.clone(),
            kind: b.kind,
            fill: b.color.unwrap_or(DEFAULT_FILL),
            has_content: false,
            band: false,
            look: None,
            picture: None,
            caption: None,
        });
    }
    // Where lines reach a box whose name sits below its picture: the picture, and
    // from below the name's frame.
    let mut look_rects: BTreeMap<BlockId, (Rect, Rect)> = BTreeMap::new();
    for id in &view.blocks {
        let (Some(b), Some((cell, w, h))) = (project.blocks.get(id), sizes.get(id)) else {
            continue;
        };
        let (Some(&ci), Some(&ri)) = (grid.cols.get(&cell.col), grid.rows.get(&cell.row)) else {
            continue;
        };
        let (Some((x, w_col)), Some((y, h_row))) = (grid.col(ci), grid.row(ri)) else {
            continue;
        };
        let center = Pos::new(x + w_col / 2.0, y + h_row / 2.0);
        let rect = Rect::from_center(center, *w, *h);
        rects.insert(*id, (rect, (ci, ci), (ri, ri)));
        let (picture, caption) = match look_parts.get(id) {
            Some(&BelowParts {
                picture: (pw, ph),
                frame: (fw, fh),
            }) => {
                let picture =
                    Rect::from_min_size(Pos::new(center.x - pw / 2.0, rect.min.y), pw, ph);
                let caption =
                    Rect::from_min_size(Pos::new(center.x - fw / 2.0, rect.max.y - fh), fw, fh);
                look_rects.insert(*id, (picture, caption));
                (Some(picture), Some(caption))
            }
            None => (None, None),
        };
        let fill = b.color.unwrap_or_else(|| {
            b.tag
                .and_then(|t| project.tags.get(&t))
                .map(|t| t.color)
                .unwrap_or(if b.kind.is_neighbour() && !project.is_doodle() {
                    NEIGHBOUR_FILL
                } else {
                    DEFAULT_FILL
                })
        });
        blocks.push(BlockGeom {
            id: *id,
            rect,
            name: b.name.clone(),
            kind: b.kind,
            fill,
            has_content: project.has_content(*id),
            band: false,
            look: b.look.as_ref().and_then(|l| project.looks.get(l)).cloned(),
            picture,
            caption,
        });
    }

    // Cross-cutting bands: one below the other under the grid, as wide as the picture.
    let bands: Vec<(BlockId, &crate::model::Block)> = view
        .blocks
        .iter()
        .filter_map(|id| project.blocks.get(id).filter(|b| b.band).map(|b| (*id, b)))
        .collect();
    let mut width = grid.width;
    for (_, b) in &bands {
        let text_w = text::width(&b.name, NAME_SIZE)
            .max(text::width(&kind_caption(b.kind), KIND_SIZE))
            + 2.0 * PAD;
        width = width.max(text_w + GAP);
    }
    let mut y = grid.height;
    for (id, b) in &bands {
        let rect = Rect::from_min_size(Pos::new(GAP / 2.0, y), width - GAP, BAND_H);
        y += BAND_H + BAND_GAP;
        blocks.push(BlockGeom {
            id: *id,
            rect,
            name: b.name.clone(),
            kind: b.kind,
            fill: b
                .tag
                .and_then(|t| project.tags.get(&t))
                .map_or(DEFAULT_FILL, |t| t.color),
            has_content: project.has_content(*id),
            band: true,
            look: None,
            picture: None,
            caption: None,
        });
    }
    // Below the bands a full gap, so ends entering through the bottom of a whitebox
    // frame have room before they reach the bands.
    let height = if bands.is_empty() {
        grid.height
    } else {
        y - BAND_GAP + GAP
    };
    let bounds = Rect::from_min_size(Pos::new(0.0, 0.0), width, height);
    // A doodle page is no whitebox: no frame around it.
    let frame = view
        .diagram
        .filter(|_| !project.is_doodle())
        .map(|_| bounds);
    // The whitebox's own look is its frame; its corners keep the size they have on
    // the box drawn at the plain box height.
    let own = view.diagram.and_then(|d| project.blocks.get(&d));
    let frame_look = frame.and_then(|_| {
        let look = project.looks.get(own?.look.as_ref()?)?.clone();
        let (pw, ph) = look.size();
        let scale = MIN_H / ph;
        let parts: [f32; 4] = [0.0, 0.25, 0.75, 1.0];
        // Start and size of each of the three slices along a side.
        let spans: Vec<(f32, f32)> = parts
            .windows(2)
            .filter_map(|w| match *w {
                [a, b] => Some((a, b - a)),
                _ => None,
            })
            .collect();
        let spans = &spans;
        let slices = spans
            .iter()
            .flat_map(|&(y, h)| spans.iter().map(move |&(x, w)| (x, y, w, h)))
            .map(|part| crate::look::slice(look.svg(), part).into())
            .collect();
        Some(FrameLook {
            corner: (pw * scale / 4.0, ph * scale / 4.0),
            slices,
            look,
        })
    });
    // With the name below the picture, the title goes into a caption under the
    // frame, and the picture grows by it.
    let caption_h = frame_look
        .as_ref()
        .filter(|fl| fl.look.mode() == LookMode::Below)
        .map(|_| FRAME_CAPTION_H + GAP / 4.0);
    let frame_caption = caption_h.zip(frame).map(|(_, f)| {
        let title = format!("{} (whitebox)", own.map_or("", |b| &b.name));
        let w = text::width(&title, NAME_SIZE) + 2.0 * PAD;
        Rect::from_min_size(
            Pos::new(f.center().x - w / 2.0, f.max.y + GAP / 8.0),
            w,
            FRAME_CAPTION_H,
        )
    });
    let bounds = match caption_h {
        Some(h) => Rect::from_min_size(bounds.min, bounds.width(), bounds.height() + h),
        None => bounds,
    };

    // Port positions: (line index, end) -> (point, channel entry). A port sits where
    // its partner is, so facing boxes get straight lines; ports on one side then keep
    // a minimum distance from each other.
    // What a port sits on: the box, or of a box with its name below its picture the
    // picture (from below: the name's frame).
    // The title is written inside the top left corner of the frame; frame points on
    // the top side start right of it.
    let title_end = match (frame, frame_caption, own) {
        (Some(f), None, Some(b)) => {
            let title = format!("{} (whitebox)", b.name);
            f.min.x + 16.0 + text::width(&title, NAME_SIZE) + 40.0
        }
        _ => f32::MIN,
    };
    let port_rect = |owner: Owner, side: Side| match owner {
        Owner::Block(id) => match look_rects.get(&id) {
            Some((picture, caption)) => Some(if side == Side::Bottom {
                *caption
            } else {
                *picture
            }),
            None => rects.get(&id).map(|(r, _, _)| *r),
        },
        Owner::Frame => Some(bounds),
    };
    let range = |rect: Rect, side: Side| {
        if side.is_horizontal() {
            (rect.min.y, rect.max.y)
        } else {
            (rect.min.x, rect.max.x)
        }
    };
    let mut ends: BTreeMap<(usize, End), (Owner, Side)> = BTreeMap::new();
    for ((owner, side), list) in &ports {
        for (_, _, li, end) in list {
            ends.insert((*li, *end), (*owner, *side));
        }
    }
    // Where a port wants to be: in line with a facing partner, so the line runs
    // straight; otherwise in the middle of its side (a frame end around a corner
    // from its box: over that box).
    let ideal = |li: usize, end: End, owner: Owner, side: Side| -> Option<f32> {
        let own = range(port_rect(owner, side)?, side);
        let middle = (own.0 + own.1) / 2.0;
        let Some(&(o2, s2)) = ends.get(&(li, end.other())) else {
            return Some(middle);
        };
        let other_rect = port_rect(o2, s2)?;
        if side.is_horizontal() == s2.is_horizontal() {
            let other = range(other_rect, s2);
            let (lo, hi) = (own.0.max(other.0), own.1.min(other.1));
            Some(if lo <= hi { (lo + hi) / 2.0 } else { middle })
        } else if owner == Owner::Frame {
            let c = other_rect.center();
            let along = if side.is_horizontal() { c.y } else { c.x };
            Some(along.clamp(own.0, own.1))
        } else {
            Some(middle)
        }
    };
    // Places every side's ports for given wishes: the slots of a side in the order
    // `order` has them, slots it does not know where their wish puts them; then a
    // port's `shift` moves it half a lane off that. Returns the coordinate along
    // the side and the slot order of every side as placed.
    let place = |wish: &BTreeMap<(usize, End), f32>,
                 order: &SideOrder,
                 shift: &BTreeMap<(usize, End), f32>,
                 unshared: &BTreeSet<(usize, End)>|
     -> Placed {
        let mut out = BTreeMap::new();
        let mut orders = SideOrder::new();
        for ((owner, side), list) in &ports {
            let Some(rect) = port_rect(*owner, *side) else {
                continue;
            };
            let (lo, hi) = range(rect, *side);
            let lo = if (*owner, *side) == (Owner::Frame, Side::Top) {
                lo.max(title_end - PORT_SPACING / 2.0).min(hi)
            } else {
                lo
            };
            // A relation that fans out to several boxes of a whitebox enters through
            // one frame port: its ends there share a slot, at the mean of their wishes.
            // Except the branches that go under (`unshared`): each needs a hole pair
            // of its own, so each gets its own frame point.
            let mut wanted: Vec<PortSlot> = Vec::new();
            for (_, rel, li, end) in list {
                let at = wish.get(&(*li, *end)).copied().unwrap_or((lo + hi) / 2.0);
                let shared = *owner == Owner::Frame && !unshared.contains(&(*li, *end));
                match wanted.iter_mut().find(|w| shared && w.3 && w.1 == *rel) {
                    Some(w) => {
                        let n = w.2.len() as f32;
                        w.0 = (w.0 * n + at) / (n + 1.0);
                        w.2.push((*li, *end));
                    }
                    None => wanted.push((at, *rel, vec![(*li, *end)], shared)),
                }
            }
            wanted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            // A slot is named by its line end; the shared slot of a relation by the
            // relation, so that a branch leaving it is new to the order.
            let names: Vec<(usize, End)> = wanted
                .iter()
                .map(|w| match w.2.as_slice() {
                    [one] => *one,
                    _ => (usize::MAX.saturating_sub(w.1.0 as usize), End::A),
                })
                .collect();
            // Slots the order knows take the ranks they hold among the wishes, in
            // the order's sequence; a slot it does not know keeps its wish rank.
            let known: Vec<usize> = order
                .get(&(*owner, *side))
                .into_iter()
                .flatten()
                .filter_map(|name| names.iter().position(|n| n == name))
                .collect();
            let mut sequence: Vec<usize> = (0..wanted.len()).collect();
            let mut ranks: Vec<usize> = (0..wanted.len()).filter(|i| known.contains(i)).collect();
            ranks.sort_unstable();
            for (rank, i) in ranks.into_iter().zip(known) {
                if let Some(slot) = sequence.get_mut(rank) {
                    *slot = i;
                }
            }
            let at: Vec<f32> = sequence
                .iter()
                .filter_map(|i| wanted.get(*i))
                .map(|w| w.0)
                .collect();
            let gaps = vec![PORT_SPACING; wanted.len()];
            let (min, max) = (lo + PORT_SPACING / 2.0, hi - PORT_SPACING / 2.0);
            let placed = spread_by(&at, min, max, &gaps);
            for (i, v) in sequence.iter().zip(placed) {
                let Some(slot) = wanted.get(*i) else {
                    continue;
                };
                for member in &slot.2 {
                    let shifted = v + shift.get(member).copied().unwrap_or(0.0);
                    out.insert(*member, shifted.clamp(min.min(max), max));
                }
            }
            orders.insert(
                (*owner, *side),
                sequence
                    .iter()
                    .filter_map(|i| names.get(*i).copied())
                    .collect(),
            );
        }
        (out, orders)
    };
    let busy = |owner: Owner, side: Side| ports.get(&(owner, side)).map_or(0, Vec::len);
    // Places every port: where it wants to be, then facing ends agree so the line
    // runs straight: a frame end follows its box, and of two boxes the one on the
    // busier side keeps its place. Where the spacing on the frame then pushed a
    // frame end a little off its box, the box end follows it back, so no line ends
    // in a step of a few pixels.
    let settle = |order: &SideOrder,
                  shift: &BTreeMap<(usize, End), f32>,
                  unshared: &BTreeSet<(usize, End)>|
     -> Placed {
        let no_shift = BTreeMap::new();
        let first_wish: BTreeMap<(usize, End), f32> = ends
            .iter()
            .filter_map(|(&(li, end), &(owner, side))| {
                ideal(li, end, owner, side).map(|v| ((li, end), v))
            })
            .collect();
        let (first, _) = place(&first_wish, order, &no_shift, unshared);
        // A port that follows its partner is placed where the partner is, not
        // where the side's order would put it: the order names the other ports.
        let mut followers: BTreeSet<(usize, End)> = BTreeSet::new();
        let second_wish: BTreeMap<(usize, End), f32> = first
            .iter()
            .map(|(&(li, end), &v)| {
                let own = ends.get(&(li, end));
                let other = ends.get(&(li, end.other()));
                let follow = match (own, other, first.get(&(li, end.other()))) {
                    (Some(&(o1, s1)), Some(&(o2, s2)), Some(&w))
                        if s1.is_horizontal() == s2.is_horizontal()
                            && (o1 == Owner::Frame
                                || (o2 != Owner::Frame && busy(o2, s2) > busy(o1, s1))) =>
                    {
                        followers.insert((li, end));
                        Some(w)
                    }
                    _ => None,
                };
                ((li, end), follow.unwrap_or(v))
            })
            .collect();
        let order: SideOrder = order
            .iter()
            .map(|(side, names)| {
                let kept = names
                    .iter()
                    .copied()
                    .filter(|name| !followers.contains(name))
                    .collect();
                (*side, kept)
            })
            .collect();
        let order = &order;
        let (second, _) = place(&second_wish, order, &no_shift, unshared);
        let third_wish: BTreeMap<(usize, End), f32> = second
            .iter()
            .map(|(&(li, end), &v)| {
                let own = ends.get(&(li, end));
                let other = ends.get(&(li, end.other()));
                let follow = match (own, other, second.get(&(li, end.other()))) {
                    (Some(&(o1 @ Owner::Block(_), s1)), Some(&(Owner::Frame, s2)), Some(&w))
                        if s1.is_horizontal() == s2.is_horizontal()
                            && (w - v).abs() > 0.01
                            && (w - v).abs() < PORT_SPACING =>
                    {
                        // Never past a neighbour on the side: the order of the ports
                        // there is what keeps their lines from crossing on the way in.
                        let keeps_order = ports
                            .get(&(o1, s1))
                            .into_iter()
                            .flatten()
                            .filter(|(_, _, l, e)| (*l, *e) != (li, end))
                            .filter_map(|(_, _, l, e)| second.get(&(*l, *e)))
                            .all(|q| (w - q).signum() == (v - q).signum());
                        keeps_order.then_some(w)
                    }
                    _ => None,
                };
                ((li, end), follow.unwrap_or(v))
            })
            .collect();
        place(&third_wish, order, shift, unshared)
    };
    // The ports as points on their sides, with the channel each line leaves into.
    let ports_at = |along: &BTreeMap<(usize, End), f32>| -> PortAt {
        let mut port_at = PortAt::new();
        for ((owner, side), list) in &ports {
            let (rect, chan) = match owner {
                Owner::Block(id) => {
                    let Some((rect, (c0, c1), (r0, r1))) = rects.get(id) else {
                        continue;
                    };
                    let chan = match side {
                        Side::Right => Chan::V(c1.saturating_add(1)),
                        Side::Left => Chan::V(*c0),
                        Side::Top => Chan::H(*r0),
                        Side::Bottom => Chan::H(r1.saturating_add(1)),
                    };
                    (port_rect(*owner, *side).unwrap_or(*rect), chan)
                }
                Owner::Frame => {
                    let chan = match side {
                        Side::Left => Chan::V(0),
                        Side::Right => Chan::V(grid.vx.len().saturating_sub(1)),
                        Side::Top => Chan::H(0),
                        Side::Bottom => Chan::H(grid.hy.len().saturating_sub(1)),
                    };
                    (bounds, chan)
                }
            };
            for (_, _, li, end) in list {
                let Some(&v) = along.get(&(*li, *end)) else {
                    continue;
                };
                let p = match side {
                    Side::Top => Pos::new(v, rect.min.y),
                    Side::Bottom => Pos::new(v, rect.max.y),
                    Side::Left => Pos::new(rect.min.x, v),
                    Side::Right => Pos::new(rect.max.x, v),
                };
                port_at.insert((*li, *end), (p, *side, chan));
            }
        }
        port_at
    };

    // The direction a line leaves an end in: away from a box, into the frame.
    let heading = |li: usize, end: End, side: Side| match ends.get(&(li, end)) {
        Some((Owner::Frame, _)) => side.opposite(),
        _ => side,
    };
    // Lines cross group frames freely.
    let boxes: Vec<Rect> = blocks
        .iter()
        .filter(|b| b.kind != BlockKind::Group)
        .map(|b| b.rect)
        .collect();
    // Route every line that has two ports, each against all the others. Then the
    // ports of a side take the order their lines arrive in, so no line crosses
    // another on its way in, and the lines are routed again from there.
    let mut port_at = ports_at(&settle(&SideOrder::new(), &BTreeMap::new(), &BTreeSet::new()).0);
    // Lines through mouseholes: as told, or when a straight line from end to end
    // would run over more than HOLE_OVER boxes. Their route is not drawn, so the
    // other lines neither avoid it nor leave it a lane.
    let mut hidden: BTreeSet<usize> = view
        .lines
        .iter()
        .enumerate()
        .filter(|(li, line)| {
            let (Some(a), Some(b)) = (port_at.get(&(*li, End::A)), port_at.get(&(*li, End::B)))
            else {
                return false;
            };
            match line.mousehole {
                crate::model::MouseholeMode::Always => true,
                crate::model::MouseholeMode::Never => false,
                crate::model::MouseholeMode::Automatic => {
                    crossed_boxes(a.0, b.0, &boxes) > HOLE_OVER
                }
            }
        })
        .map(|(li, _)| li)
        .collect();
    let n = view.lines.len();
    // Settled: lines told to go under, and lines whose straight line runs over too
    // many boxes. Everything else the routing still decides is judged by one cost
    // over the drawing (see `solve`): which of a few candidate routes a line takes,
    // the order of the lanes in a channel, which automatic lines go under, and which
    // branches of a fanned-out relation leave the shared frame point for one of
    // their own, in line with their box.
    let forced = hidden.clone();
    let automatic: BTreeSet<usize> = view
        .lines
        .iter()
        .enumerate()
        .filter(|(li, line)| {
            !forced.contains(li)
                && line.mousehole == crate::model::MouseholeMode::Automatic
                && port_at.contains_key(&(*li, End::A))
                && port_at.contains_key(&(*li, End::B))
        })
        .map(|(li, _)| li)
        .collect();
    // The frame end of a branch that still shares its frame point with another
    // branch of its relation.
    let shared_end = |li: usize, unshared: &BTreeSet<(usize, End)>| -> Option<(usize, End)> {
        let (l, end) = ends
            .iter()
            .find(|((l, _), (owner, _))| *l == li && *owner == Owner::Frame)
            .map(|(key, _)| *key)?;
        let line = view.lines.get(li)?;
        let ViewEnd::Frame { side, .. } = line.end(end) else {
            return None;
        };
        let rel = line.relation;
        let shares = !unshared.contains(&(l, end))
            && ends.iter().any(|((lj, ej), (owner, sj))| {
                *lj != li
                    && *owner == Owner::Frame
                    && sj == side
                    && view.lines.get(*lj).is_some_and(|l| l.relation == rel)
                    && !unshared.contains(&(*lj, *ej))
            });
        shares.then_some((l, end))
    };
    // What no line should run through: the title and the bands.
    let mut keep_off: Vec<Rect> = blocks.iter().filter(|b| b.band).map(|b| b.rect).collect();
    if let Some(f) = frame
        && title_end > f32::MIN
    {
        keep_off.push(Rect::from_min_size(f.min, title_end - f.min.x, 28.0));
    }
    // Ports and candidate routes for one set of frame ends on a frame point of their
    // own (a branch that goes under needs one for its holes); worked out once per
    // set, with every line routed, so that a route keeps its meaning whichever
    // lines go under.
    let mut prepared: PreparedFor = BTreeMap::new();
    let none: BTreeSet<usize> = BTreeSet::new();
    let mut prepare = |hidden: &BTreeSet<usize>, unshared: &BTreeSet<(usize, End)>| {
        let mut apart = unshared.clone();
        for ((li, end), (owner, _)) in &ends {
            if *owner == Owner::Frame && hidden.contains(li) {
                apart.insert((*li, *end));
            }
        }
        let key: Vec<(usize, End)> = apart.iter().copied().collect();
        if let Some(p) = prepared.get(&key) {
            return p.clone();
        }
        let hidden = &none;
        let port_at = ports_at(&settle(&SideOrder::new(), &BTreeMap::new(), &apart).0);
        let mut routes: BTreeMap<usize, Route> = BTreeMap::new();
        let mut segments: Segments = BTreeMap::new();
        route_lines(
            &grid,
            &boxes,
            &port_at,
            &heading,
            n,
            2,
            hidden,
            &mut routes,
            &mut segments,
        );
        let candidates: Vec<Vec<Route>> = (0..n)
            .map(|li| alternatives(&grid, &boxes, &heading, &port_at, li, &segments))
            .collect();
        let p = Rc::new(Prepared { candidates });
        prepared.insert(key, p.clone());
        p
    };
    // A candidate route for the ports as they stand now: a straight line or an
    // elbow only while the ports still allow it, else the channel run.
    let resolve = |li: usize, route: &Route, port_at: &PortAt, fallback: &[Route]| -> Route {
        let (Some(a), Some(b)) = (port_at.get(&(li, End::A)), port_at.get(&(li, End::B))) else {
            return route.clone();
        };
        let fa = (a.0, heading(li, End::A, a.1));
        let fb = (b.0, heading(li, End::B, b.1));
        let chans = || {
            fallback
                .iter()
                .find(|r| matches!(r, Route::Chans(_)))
                .cloned()
                .unwrap_or_else(|| route.clone())
        };
        match route {
            Route::Straight if straight(fa, fb, &boxes) => Route::Straight,
            Route::Straight => chans(),
            Route::Elbow(_) => elbow(fa, fb, &boxes).map_or_else(chans, Route::Elbow),
            Route::Chans(_) => route.clone(),
        }
    };
    let mut ports_cache: PortsCache = BTreeMap::new();
    let mut evaluate = |choice: &solve::Choice| -> (solve::Cost, Drawing) {
        let prepared = prepare(&choice.hidden, &choice.unshared);
        let mut apart = choice.unshared.clone();
        for ((li, end), (owner, _)) in &ends {
            if *owner == Owner::Frame && choice.hidden.contains(li) {
                apart.insert((*li, *end));
            }
        }
        // Ports change only with the order, the shifts or the frame points; a
        // route or lane move reuses them.
        let ports_key = (
            choice.order.clone(),
            choice
                .shift
                .iter()
                .map(|(k, v)| (*k, (*v * 10.0) as i64))
                .collect::<Vec<_>>(),
            apart.iter().copied().collect::<Vec<_>>(),
        );
        let (port_at, order) = match ports_cache.get(&ports_key) {
            Some(p) => p.clone(),
            None => {
                let (along, order) = settle(&choice.order, &choice.shift, &apart);
                let placed = (ports_at(&along), order);
                ports_cache.insert(ports_key, placed.clone());
                placed
            }
        };
        let routes: BTreeMap<usize, Route> = prepared
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.is_empty())
            .filter_map(|(li, c)| {
                let wanted = choice.route.get(li).and_then(|r| r.as_ref());
                let pick = wanted
                    .and_then(|r| c.iter().find(|k| *k == r))
                    .or_else(|| c.first())?;
                Some((li, resolve(li, pick, &port_at, c)))
            })
            .collect();
        let lanes = solve::reconcile(
            &choice.lanes,
            &lane_order(&grid, &routes, &port_at, &choice.hidden),
        );
        let offsets = lane_offsets(&lanes, &grid);
        let points = points_of(&grid, &offsets, &port_at, &routes);
        // What is drawn: whole lines, and of a line under only the pieces to its
        // holes, which can still cross something.
        let mut drawn: Vec<(usize, RelationId, Vec<Pos>)> = Vec::new();
        for (li, p) in &points {
            let Some(rel) = view.lines.get(*li).map(|l| l.relation) else {
                continue;
            };
            if choice.hidden.contains(li) {
                let hole = mousehole_of(p, String::new());
                drawn.push((*li, rel, hole.piece_a));
                drawn.push((*li, rel, hole.piece_b));
            } else {
                drawn.push((*li, rel, p.clone()));
            }
        }
        let whole: Vec<&[Pos]> = points.values().map(Vec::as_slice).collect();
        let (mut cost, troubled, overlapping) =
            drawing_cost(&drawn, &whole, choice.hidden.len(), &keep_off);
        cost.cosmetic = cost
            .cosmetic
            .saturating_add((choice.unshared.len() as i64).saturating_mul(OWN_FRAME_POINT_COST));
        (
            cost,
            Drawing {
                routes,
                lanes,
                offsets,
                port_at,
                order,
                troubled,
                overlapping,
                prepared,
            },
        )
    };
    // The neighbours of a choice, cheapest remedies first: a branch on a frame point
    // of its own, another route, another lane, another order of the ports on a
    // side, a port half a lane along its side, and last a line under or back up.
    let moves = |choice: &solve::Choice, drawing: &Drawing| -> Vec<solve::Choice> {
        let base = solve::Choice {
            lanes: drawing.lanes.clone(),
            order: drawing.order.clone(),
            ..choice.clone()
        };
        let mut out = Vec::new();
        let troubled = &drawing.troubled;
        for li in troubled {
            if !base.hidden.contains(li)
                && let Some(end) = shared_end(*li, &base.unshared)
            {
                let mut c = base.clone();
                c.unshared.insert(end);
                out.push(c);
            }
        }
        for (li, candidates) in drawing.prepared.candidates.iter().enumerate() {
            if base.hidden.contains(&li) {
                continue;
            }
            let now = drawing.routes.get(&li);
            for candidate in candidates {
                if Some(candidate) != now {
                    let mut c = base.clone();
                    if let Some(route) = c.route.get_mut(li) {
                        *route = Some(candidate.clone());
                        out.push(c);
                    }
                }
            }
        }
        // Lanes, side orders and port shifts only where a line is in trouble:
        // elsewhere they could only change looks for the worse.
        let lanes_in_trouble: Lanes = drawing
            .lanes
            .iter()
            .filter(|(_, users)| users.iter().any(|u| troubled.contains(u)))
            .map(|(c, u)| (*c, u.clone()))
            .collect();
        for (chan, order) in solve::lane_moves(&lanes_in_trouble) {
            let mut c = base.clone();
            c.lanes.insert(chan, order);
            out.push(c);
        }
        for (side, slots) in &drawing.order {
            if !slots.iter().any(|(li, _)| troubled.contains(li)) {
                continue;
            }
            for order in solve::insertion_moves(slots) {
                let mut c = base.clone();
                c.order.insert(*side, order);
                out.push(c);
            }
        }
        for (&(li, end), &(owner, _)) in &ends {
            if owner == Owner::Frame
                || base.hidden.contains(&li)
                || !(drawing.overlapping.contains(&li) || base.shift.contains_key(&(li, end)))
            {
                continue;
            }
            let shifts: Vec<f32> = match base.shift.get(&(li, end)) {
                Some(_) => vec![0.0],
                None => vec![-PORT_SPACING / 2.0, PORT_SPACING / 2.0],
            };
            for by in shifts {
                let mut c = base.clone();
                if by == 0.0 {
                    c.shift.remove(&(li, end));
                } else {
                    c.shift.insert((li, end), by);
                }
                out.push(c);
            }
        }
        for li in &automatic {
            if !base.hidden.contains(li) && !troubled.contains(li) {
                continue;
            }
            let mut c = base.clone();
            if !c.hidden.remove(li) {
                c.hidden.insert(*li);
            }
            out.push(c);
        }
        out
    };
    let start = solve::Choice {
        route: vec![None; n],
        lanes: Lanes::new(),
        order: SideOrder::new(),
        shift: BTreeMap::new(),
        hidden: hidden.clone(),
        unshared: BTreeSet::new(),
    };
    let (choice, drawing) = solve::local_search(start, &mut evaluate, &moves, solve::BUDGET);
    hidden = choice.hidden;
    port_at = drawing.port_at;
    let routes = drawing.routes;
    let offsets = drawing.offsets;
    let mut lines = Vec::new();
    // The view line each drawn line comes from: a line with no port is not drawn,
    // so positions in `lines` and in `view.lines` part ways after it.
    let mut drawn_from: Vec<usize> = Vec::new();
    // A relation with more than one frame point on a side is multiplied: the same
    // text at every point would leave the reader guessing whether it is one thing
    // or several, so its points are numbered along the side (k of m) and the
    // legend names it once.
    let mut multiplied: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    let mut groups: BTreeMap<(RelationId, Side), Vec<(usize, i64)>> = BTreeMap::new();
    for (&(li, end), &(owner, side)) in &ends {
        let Some((p, _, _)) = port_at.get(&(li, end)) else {
            continue;
        };
        if owner == Owner::Frame
            && let Some(line) = view.lines.get(li)
        {
            let along = if side.is_horizontal() { p.y } else { p.x };
            groups
                .entry((line.relation, side))
                .or_default()
                .push((li, (along * 10.0).round() as i64));
        }
    }
    for members in groups.values() {
        let mut spots: Vec<i64> = members.iter().map(|(_, a)| *a).collect();
        spots.sort_unstable();
        spots.dedup();
        if spots.len() < 2 {
            continue;
        }
        for (li, along) in members {
            let k = spots
                .iter()
                .position(|s| s == along)
                .unwrap_or(0)
                .saturating_add(1);
            multiplied.insert(*li, (k, spots.len()));
        }
    }
    let (shown, mut legend_keys, hole_labels, tags) =
        shown_labels(project, view, project.label_limit, &hidden, &multiplied);
    // Lines with a tag at the frame name no partner there.
    let tagged: BTreeSet<usize> = tags.keys().copied().collect();
    let partners = short_partners(view, project.label_limit, &tagged, &mut legend_keys);
    for (li, line) in view.lines.iter().enumerate() {
        let look = drawn_look(project, line);
        let pa = port_at.get(&(li, End::A)).copied();
        let pb = port_at.get(&(li, End::B)).copied();
        let geom = match (pa, pb) {
            (Some(a), Some(b)) => {
                let route = routes.get(&li).cloned().unwrap_or(Route::Straight);
                let mut points = route_points(&grid, &offsets, li, a.0, b.0, &route);
                // Round and pointed shapes: the line reaches their outline.
                let outline = |end: &ViewEnd, port: (Pos, Side, Chan)| match end {
                    ViewEnd::Block { block, .. } => {
                        let kind = project.blocks.get(block).map(|b| b.kind);
                        let rect = rects.get(block).map(|r| r.0);
                        match (kind, rect) {
                            (Some(k), Some(r)) => on_outline(k, r, port.1, port.0),
                            _ => port.0,
                        }
                    }
                    _ => port.0,
                };
                if let Some(first) = points.first_mut() {
                    *first = outline(&line.a, a);
                }
                if let Some(last) = points.last_mut() {
                    *last = outline(&line.b, b);
                }
                let mut geom = build_line(line, LineKind::Routed, points, None, None, look);
                if hidden.contains(&li) {
                    let label = hole_labels.get(li).cloned().unwrap_or_default();
                    let mut hole = mousehole_of(&geom.points, label);
                    (hole.portal_a, hole.portal_b) = portals(project, line);
                    geom.mousehole = Some(hole);
                    geom.label_at = geom.mousehole.as_ref().map_or(geom.label_at, |m| m.a);
                }
                geom
            }
            (Some(a), None) | (None, Some(a)) => {
                let inward = line_is_frame_inward(line);
                let dir = if inward { a.1.opposite() } else { a.1 };
                let tip = step_out(a.0, dir, STUB_LEN);
                let kind = if line.a == ViewEnd::Dangling || line.b == ViewEnd::Dangling {
                    LineKind::Dangling
                } else {
                    LineKind::Stub
                };
                let points = if pa.is_some() {
                    vec![a.0, tip]
                } else {
                    vec![tip, a.0]
                };
                build_line(line, kind, points, Some(tip), Some(dir), look)
            }
            (None, None) => continue,
        };
        let frame_port = [(End::A, pa), (End::B, pb)]
            .into_iter()
            .find_map(|(end, port)| match (line.end(end), port) {
                (ViewEnd::Frame { partner, side }, Some(p)) => Some((
                    p.0,
                    *side,
                    tags.get(&li).cloned().unwrap_or_else(|| {
                        partners
                            .get(partner)
                            .cloned()
                            .unwrap_or_else(|| partner.clone())
                    }),
                )),
                _ => None,
            });
        lines.push(LineGeom { frame_port, ..geom });
        drawn_from.push(li);
    }
    // A line that still enters through the bottom, set so by hand, would cross the
    // cross-cutting bands on its way: it goes under them instead, a hole before it
    // meets the first band and one after it leaves the last, numbered per relation
    // (the branches of a fanned-out relation share the stem there, so they share
    // the number).
    let band_span = blocks
        .iter()
        .filter(|b| b.band)
        .map(|b| b.rect)
        .reduce(|a, b| a.union(b));
    if let Some(span) = band_span {
        let mut band_numbers: BTreeMap<RelationId, String> = BTreeMap::new();
        for (geom, &li) in lines.iter_mut().zip(&drawn_from) {
            if geom.mousehole.is_some() || geom.tip.is_some() {
                continue;
            }
            let Some(view_line) = view.lines.get(li) else {
                continue;
            };
            let (mut along, mut entry, mut exit) = (0.0, None, None);
            for w in geom.points.windows(2) {
                let &[p, q] = w else {
                    continue;
                };
                let len = p.dist(q);
                if let Some((t0, t1)) = clip_params(p, q, &span) {
                    entry.get_or_insert(along + t0 * len);
                    exit = Some(along + t1 * len);
                }
                along += len;
            }
            let (Some(entry), Some(exit)) = (entry, exit) else {
                continue;
            };
            if exit - entry < 1.0 {
                continue;
            }
            // The holes sit just before and just after the bands, their arches
            // outside them.
            let (piece_a, _) = cut_at(&geom.points, entry - 2.0 * crate::scene::HOLE_R);
            let (_, piece_b) = cut_at(&geom.points, exit + 2.0 * crate::scene::HOLE_R);
            let numbered = legend_keys
                .iter()
                .filter(|(k, _)| k.starts_with('['))
                .count();
            let full = geom.full_text.trim().to_owned();
            let short = view_line.short.clone();
            let key = band_numbers
                .entry(geom.relation)
                .or_insert_with(|| {
                    let key = format!("[{}]", numbered.saturating_add(1));
                    // A short label's entry explains the number from now on.
                    let under_short = legend_keys
                        .iter_mut()
                        .find(|(k, text)| !short.is_empty() && *k == short && *text == full);
                    match under_short {
                        Some(entry) => entry.0 = key.clone(),
                        None => {
                            let entry = if full.is_empty() {
                                ends_of(project, view_line)
                            } else {
                                full
                            };
                            legend_keys.push((key.clone(), entry));
                        }
                    }
                    key
                })
                .clone();
            let mut hole = Mousehole {
                a: piece_a.last().copied().unwrap_or_default(),
                b: piece_b.first().copied().unwrap_or_default(),
                piece_a,
                piece_b,
                label: key.trim_matches(['[', ']']).to_owned(),
                portal_a: None,
                portal_b: None,
            };
            (hole.portal_a, hole.portal_b) = portals(project, view_line);
            geom.label_at = hole.a;
            geom.text = view_line.short.clone();
            geom.mousehole = Some(hole);
        }
    }
    // A fanned-out relation on one frame point names its partner there once; a
    // multiplied one carries its tag at every point, written by the first branch
    // at each.
    let mut by_side: BTreeMap<(RelationId, Side), Vec<(usize, f32)>> = BTreeMap::new();
    for (li, g) in lines.iter_mut().enumerate() {
        if let Some((p, side, _)) = &g.frame_port {
            let along = if side.is_horizontal() { p.y } else { p.x };
            by_side
                .entry((g.relation, *side))
                .or_default()
                .push((li, along));
            g.frame_named = false;
        }
    }
    for members in by_side.values() {
        let mut spots: Vec<i64> = members
            .iter()
            .map(|(_, v)| (v * 10.0).round() as i64)
            .collect();
        spots.sort_unstable();
        spots.dedup();
        for spot in spots {
            let first = members
                .iter()
                .filter(|(_, v)| (v * 10.0).round() as i64 == spot)
                .map(|(li, _)| *li)
                .min();
            if let Some(g) = first.and_then(|li| lines.get_mut(li)) {
                g.frame_named = true;
            }
        }
    }
    // The partner names beside the frame ends on top and bottom: in the first row
    // of names where a line, another name, the title or the frame's edge leaves
    // room, left of the end when the whole name fits there, else right, else
    // wrapped into the wider of the two. A name that fits in no row near the frame
    // becomes its legend number (never with shortening turned off); a number that
    // fits nowhere either, or any name with shortening off, goes beside its end
    // regardless of the lines.
    let mut segments: Vec<(usize, Pos, Pos)> = lines
        .iter()
        .enumerate()
        .flat_map(|(li, g)| {
            g.drawn()
                .into_iter()
                .flat_map(|piece| {
                    piece.windows(2).filter_map(move |w| match *w {
                        [a, b] => Some((li, a, b)),
                        _ => None,
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect();
    // The pictures at the ends of lines with a look take room like a line would
    // (a name's own line, picture included, is no wall to it: the name sits beside
    // its end).
    segments.extend(lines.iter().enumerate().flat_map(|(li, g)| {
        crate::scene::end_picture_rects(g)
            .into_iter()
            .map(move |r| (li, r.min, r.max))
    }));
    for side in [Side::Top, Side::Bottom] {
        let mut on_side: Vec<(Pos, usize, String)> = lines
            .iter()
            .enumerate()
            .filter_map(|(li, g)| {
                let (p, s, name) = g.frame_port.as_ref()?;
                (*s == side && g.frame_named).then(|| (*p, li, name.clone()))
            })
            .collect();
        on_side.sort_by(|a, b| a.0.x.total_cmp(&b.0.x).then(a.1.cmp(&b.1)));
        let (lo, hi) = (bounds.min.x + PAD, bounds.max.x - PAD);
        let mut rows: Vec<Vec<(f32, f32)>> = Vec::new();
        // The title sits in the first row at the top left; names keep off it.
        if side == Side::Top && title_end > f32::MIN {
            rows.push(vec![(bounds.min.x, title_end)]);
        }
        for (p, li, mut name) in on_side {
            let x = p.x;
            // The room beside the end in rows `row..row + n`, left and right of
            // it, up to the nearest name (and line, with `walls`) or the frame's
            // edge.
            let room = |rows: &Vec<Vec<(f32, f32)>>, row: usize, n: usize, walls: bool| {
                let band = crate::scene::name_rows_rect(p, side, row, n, lo, hi);
                let mut blocked: Vec<(f32, f32)> = rows
                    .iter()
                    .skip(row)
                    .take(n)
                    .flatten()
                    .map(|(a, b)| (a - NAME_GAP, b + NAME_GAP))
                    .collect();
                if walls {
                    blocked.extend(
                        segments
                            .iter()
                            .filter(|(lj, a, b)| {
                                *lj != li
                                    && a.y.min(b.y) <= band.max.y
                                    && a.y.max(b.y) >= band.min.y
                            })
                            .map(|(_, a, b)| (a.x.min(b.x) - NAME_GAP, a.x.max(b.x) + NAME_GAP)),
                    );
                }
                let (l, r) = (x - 8.0, x + 8.0);
                let left_wall = blocked
                    .iter()
                    .filter(|(a, _)| *a < l)
                    .map(|(_, b)| b.min(l))
                    .fold(lo, f32::max);
                let right_wall = blocked
                    .iter()
                    .filter(|(_, b)| *b > r)
                    .map(|(a, _)| a.max(r))
                    .fold(hi, f32::min);
                (l - left_wall, right_wall - r)
            };
            // Where `name` goes: before or after the end, the row, the width it
            // wraps to and its lines; `None` when no row up to `limit` has room.
            let fit = |rows: &Vec<Vec<(f32, f32)>>, name: &str, limit: usize, walls: bool| {
                let w = text::width(name, LABEL_SIZE);
                (0..limit).find_map(|row| {
                    let (rl, rr) = room(rows, row, 1, walls);
                    if w <= rl {
                        return Some((true, row, f32::MAX, vec![name.to_owned()]));
                    }
                    if w <= rr {
                        return Some((false, row, f32::MAX, vec![name.to_owned()]));
                    }
                    let (left, width) = if rl >= rr { (true, rl) } else { (false, rr) };
                    let width = width.max(NAME_MIN);
                    let shown = wrap(name, width, LABEL_SIZE);
                    let shown_w = shown
                        .iter()
                        .map(|l| text::width(l, LABEL_SIZE))
                        .fold(0.0, f32::max);
                    let (rl, rr) = room(rows, row, shown.len(), walls);
                    (shown_w <= if left { rl } else { rr }).then_some((left, row, width, shown))
                })
            };
            let mut found = fit(&rows, &name, NAME_ROWS, true);
            let view_li = drawn_from.get(li).copied();
            if found.is_none() && number_labels && !view_li.is_some_and(|v| tagged.contains(&v)) {
                // The legend number of the partner: the one it has, else a new one.
                let partner = view_li
                    .and_then(|v| view.lines.get(v))
                    .into_iter()
                    .flat_map(|l| [&l.a, &l.b])
                    .find_map(|end| match end {
                        ViewEnd::Frame { partner, .. } => Some(partner.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| name.clone());
                let key = match legend_keys
                    .iter()
                    .find(|(k, text)| k.starts_with('[') && *text == partner)
                {
                    Some((k, _)) => k.clone(),
                    None => {
                        let numbered = legend_keys
                            .iter()
                            .filter(|(k, _)| k.starts_with('['))
                            .count();
                        let key = format!("[{}]", numbered.saturating_add(1));
                        legend_keys.push((key.clone(), partner));
                        key
                    }
                };
                name = key;
                found = fit(&rows, &name, NAME_ROWS, true);
            }
            let (left, row, width, shown) = found.unwrap_or_else(|| {
                fit(&rows, &name, usize::MAX, false).unwrap_or((
                    true,
                    0,
                    f32::MAX,
                    vec![name.clone()],
                ))
            });
            let shown_w = shown
                .iter()
                .map(|l| text::width(l, LABEL_SIZE))
                .fold(0.0, f32::max);
            let extent = if left {
                (x - 8.0 - shown_w, x - 8.0)
            } else {
                (x + 8.0, x + 8.0 + shown_w)
            };
            let rows_needed = row.saturating_add(shown.len());
            if rows.len() < rows_needed {
                rows.resize_with(rows_needed, Vec::new);
            }
            for r in rows.iter_mut().skip(row).take(shown.len()) {
                r.push(extent);
            }
            if let Some(g) = lines.get_mut(li) {
                g.frame_name = (left, row, width);
                if let Some(port) = g.frame_port.as_mut() {
                    port.2 = name;
                }
            }
        }
    }

    let mut cells = Vec::new();
    for (col, ci) in &grid.cols {
        for (row, ri) in &grid.rows {
            let (Some((x, w)), Some((y, h))) = (grid.col(*ci), grid.row(*ri)) else {
                continue;
            };
            cells.push((
                crate::model::Cell::new(*col, *row),
                Rect::from_min_size(Pos::new(x, y), w, h),
            ));
        }
    }

    // A relation that lands on several boxes is labelled once per frame point:
    // branches that share one share the label, a branch with a frame point of
    // its own is a line of its own to the eye and carries the text too.
    let mut labelled = BTreeSet::new();
    for (geom, &li) in lines.iter_mut().zip(&drawn_from) {
        if let Some(text) = shown.get(li) {
            let at = geom
                .frame_port
                .as_ref()
                .map(|(p, _, _)| ((p.x * 10.0).round() as i64, (p.y * 10.0).round() as i64));
            geom.text = if labelled.insert((geom.relation, at)) {
                text.clone()
            } else {
                String::new()
            };
        }
    }
    let area = frame.unwrap_or(bounds).expand(-8.0);
    place_labels(
        &mut lines,
        &boxes,
        &keep_off,
        area,
        number_labels,
        &mut legend_keys,
    );
    // The legend goes below everything, as wide as the diagram (or a readable
    // minimum), with long texts wrapped.
    let legend_width = bounds.width().max(LEGEND_MIN_WIDTH) - 2.0 * PAD;
    let indent = legend_indent(legend_keys.iter().map(|(key, _)| key.as_str()));
    let legend: Vec<LegendEntry> = legend_keys
        .into_iter()
        .map(|(key, full)| LegendEntry {
            lines: wrap(&full, (legend_width - indent).max(120.0), LABEL_SIZE),
            key,
        })
        .collect();
    // Every line look in use, once, by name, drawn in the plain line colour.
    let mut legend_looks: Vec<LookSample> = Vec::new();
    for line in &lines {
        if let Some(look) = &line.look
            && !legend_looks.iter().any(|s| s.look.id == look.id)
            && let Some(kept) = project.line_looks.get(&look.id)
        {
            legend_looks.push(LookSample {
                name: kept.name().to_owned(),
                look: look_in_color(project, &look.id, crate::scene::LINE)
                    .unwrap_or_else(|| look.clone()),
            });
        }
    }
    legend_looks.sort_by_key(|s| s.name.to_lowercase());
    let (bounds, legend_at) = if legend.is_empty() && legend_looks.is_empty() {
        (bounds, None)
    } else {
        let rows: usize = legend
            .iter()
            .map(|e| e.lines.len().max(1))
            .sum::<usize>()
            .saturating_add(legend_looks.len());
        let at = Pos::new(PAD, bounds.max.y + LEGEND_GAP);
        let height = LEGEND_GAP + LEGEND_LINE * (rows as f32 + 1.0) + LEGEND_GAP;
        (
            Rect::from_min_size(
                bounds.min,
                bounds.width().max(LEGEND_MIN_WIDTH),
                bounds.height() + height,
            ),
            Some(at),
        )
    };
    let layout = Layout {
        diagram: view.diagram,
        blocks,
        lines,
        frame,
        title: view
            .diagram
            .filter(|_| !project.is_doodle())
            .and_then(|d| project.blocks.get(&d))
            .map(|b| b.name.clone()),
        captions: !project.is_doodle(),
        bounds,
        cells,
        legend,
        legend_looks,
        legend_at,
        frame_look,
        frame_caption,
    };
    (layout, grid)
}

/// What each line of the view shows, and the legend for whatever was shortened:
/// a short label if the relation has one, the full text up to `limit` characters,
/// otherwise a number `[n]` (numbered in relation order).
/// Partner names at frame ends that reach deep (`B › b1, b2`) and are longer than the
/// label limit: shown as `B › [n]`, with the full name added to the legend.
fn short_partners(
    view: &DiagramView,
    limit: Option<u32>,
    skip: &BTreeSet<usize>,
    legend: &mut Vec<(String, String)>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(limit) = limit else { return out };
    let sep = " \u{203a} ";
    for (li, line) in view.lines.iter().enumerate() {
        if skip.contains(&li) {
            continue;
        }
        for end in [&line.a, &line.b] {
            let ViewEnd::Frame { partner, .. } = end else {
                continue;
            };
            if out.contains_key(partner) || partner.chars().count() <= limit as usize {
                continue;
            }
            let Some((root, _)) = partner.split_once(sep) else {
                continue;
            };
            let numbered = legend.iter().filter(|(k, _)| k.starts_with('[')).count();
            let key = format!("[{}]", numbered.saturating_add(1));
            legend.push((key.clone(), partner.clone()));
            out.insert(partner.clone(), format!("{root}{sep}{key}"));
        }
    }
    out
}

/// What every line shows, the legend, the numbers at mouseholes, and the tags of
/// multiplied relations. Besides the labels: for every line through mouseholes
/// (`hidden`) the number(s) its holes carry; such a line always goes to the
/// legend, one entry per relation of a bundle, a relation without text listed by
/// its two ends. A multiplied relation (`multiplied`: line to its point k of m) is
/// one legend entry, its text and its partner; every point shows `[n] k/m`, a
/// hole `n k/m`, and the branches carry no text of their own.
type Shown = (
    Vec<String>,
    Vec<(String, String)>,
    Vec<String>,
    BTreeMap<usize, String>,
);

fn shown_labels(
    project: &Project,
    view: &DiagramView,
    limit: Option<u32>,
    hidden: &BTreeSet<usize>,
    multiplied: &BTreeMap<usize, (usize, usize)>,
) -> Shown {
    let mut shown = Vec::new();
    let mut holes = Vec::new();
    let mut tags = BTreeMap::new();
    let mut legend: Vec<(String, String)> = Vec::new();
    let mut numbers: BTreeMap<RelationId, String> = BTreeMap::new();
    let mut issued = 0usize;
    let mut seen = BTreeSet::new();
    let text_of = |rel: RelationId| {
        project
            .relations
            .get(&rel)
            .map(|r| r.text.trim().to_owned())
            .unwrap_or_default()
    };
    let partner_of = |line: &ViewLine| match (&line.a, &line.b) {
        (ViewEnd::Frame { partner, .. }, _) | (_, ViewEnd::Frame { partner, .. }) => {
            partner.clone()
        }
        _ => String::new(),
    };
    for (li, line) in view.lines.iter().enumerate() {
        if let Some((k, m)) = multiplied.get(&li) {
            let key = numbers
                .entry(line.relation)
                .or_insert_with(|| {
                    issued = issued.saturating_add(1);
                    format!("[{issued}]")
                })
                .clone();
            if seen.insert(line.relation) {
                let text = text_of(line.relation);
                let text = if text.is_empty() {
                    ends_of(project, line)
                } else {
                    text
                };
                legend.push((key.clone(), format!("{text} \u{2014} {}", partner_of(line))));
            }
            let number = key.trim_matches(['[', ']']).to_owned();
            tags.insert(li, format!("{key} {k}/{m}"));
            shown.push(String::new());
            holes.push(if hidden.contains(&li) {
                format!("{number} {k}/{m}")
            } else {
                String::new()
            });
            continue;
        }
        if hidden.contains(&li) {
            let mut keys = Vec::new();
            for rel in std::iter::once(line.relation).chain(line.bundle.iter().copied()) {
                let text = text_of(rel);
                let key = numbers
                    .entry(rel)
                    .or_insert_with(|| {
                        issued = issued.saturating_add(1);
                        format!("[{issued}]")
                    })
                    .clone();
                if seen.insert(rel) {
                    let entry = if text.is_empty() {
                        ends_of(project, line)
                    } else {
                        text
                    };
                    legend.push((key.clone(), entry));
                }
                keys.push(key.trim_matches(['[', ']']).to_owned());
            }
            shown.push(line.short.clone());
            holes.push(keys.join(","));
            continue;
        }
        holes.push(String::new());
        let full = line.text.trim();
        let too_long = |n: u32| !full.is_empty() && full.chars().count() > n as usize;
        let label = if !line.short.is_empty() {
            if !full.is_empty() && full != line.short && seen.insert(line.relation) {
                legend.push((line.short.clone(), full.to_owned()));
            }
            line.short.clone()
        } else if limit.is_some_and(too_long) {
            let key = numbers
                .entry(line.relation)
                .or_insert_with(|| {
                    issued = issued.saturating_add(1);
                    format!("[{issued}]")
                })
                .clone();
            if seen.insert(line.relation) {
                legend.push((key.clone(), full.to_owned()));
            }
            key
        } else {
            full.to_owned()
        };
        shown.push(label);
    }
    (shown, legend, holes, tags)
}

/// The two ends of a line, with its direction between them: `A → B`.
fn ends_of(project: &Project, line: &ViewLine) -> String {
    let name = |e: &ViewEnd| match e {
        ViewEnd::Block { block, .. } => project
            .blocks
            .get(block)
            .map_or_else(|| "?".to_owned(), |b| b.name.replace('\n', " ")),
        ViewEnd::Frame { partner, .. } => partner.clone(),
        ViewEnd::Open => "open end".to_owned(),
        ViewEnd::Dangling => "not attached".to_owned(),
    };
    let arrow = match (line.direction.arrow_at_a(), line.direction.arrow_at_b()) {
        (true, true) => "\u{2194}",
        (false, true) => "\u{2192}",
        (true, false) => "\u{2190}",
        (false, false) => "\u{2013}",
    };
    format!("{} {arrow} {}", name(&line.a), name(&line.b))
}

/// Where a line through mouseholes goes under: the hole `HOLE_IN` from each port
/// (closer on a short line), with the drawn pieces up to them.
fn mousehole_of(points: &[Pos], label: String) -> Mousehole {
    let length: f32 = pairs(points).map(|(p, q)| p.dist(q)).sum();
    let in_by = HOLE_IN.min(length / 3.0);
    let (piece_a, rest) = cut_at(points, in_by);
    let rest_len: f32 = pairs(&rest).map(|(p, q)| p.dist(q)).sum();
    let (_, piece_b) = cut_at(&rest, rest_len - in_by);
    Mousehole {
        a: piece_a.last().copied().unwrap_or_default(),
        b: piece_b.first().copied().unwrap_or_default(),
        piece_a,
        piece_b,
        label,
        portal_a: None,
        portal_b: None,
    }
}

/// The segments of a polyline, as pairs of consecutive points.
fn pairs(points: &[Pos]) -> impl Iterator<Item = (Pos, Pos)> + '_ {
    points.windows(2).filter_map(|w| match *w {
        [p, q] => Some((p, q)),
        _ => None,
    })
}

/// Cuts a polyline `at` from its start: the part before the cut, ending at the cut
/// point, and the part after it, starting there.
fn cut_at(points: &[Pos], at: f32) -> (Vec<Pos>, Vec<Pos>) {
    let mut before = Vec::new();
    let mut left = at.max(0.0);
    for (i, (p, q)) in pairs(points).enumerate() {
        let len = p.dist(q);
        before.push(p);
        if len >= left {
            let t = if len > 0.0 { left / len } else { 0.0 };
            let cut = Pos::new(p.x + (q.x - p.x) * t, p.y + (q.y - p.y) * t);
            before.push(cut);
            let mut after = vec![cut];
            after.extend(points.iter().skip(i.saturating_add(1)));
            return (before, after);
        }
        left -= len;
    }
    let end = points.last().copied().unwrap_or_default();
    before.push(end);
    (before, vec![end])
}

/// How many boxes a straight line from `a` to `b` runs over, not counting the ones
/// it starts or ends on.
fn crossed_boxes(a: Pos, b: Pos, boxes: &[Rect]) -> usize {
    let on_border = |r: &Rect, p: Pos| {
        p.x >= r.min.x - 0.5 && p.x <= r.max.x + 0.5 && p.y >= r.min.y - 0.5 && p.y <= r.max.y + 0.5
    };
    boxes
        .iter()
        .filter(|r| !on_border(r, a) && !on_border(r, b) && segment_meets(a, b, &r.expand(-0.5)))
        .count()
}

/// Whether the segment `a`-`b` passes through `r` (Liang-Barsky).
pub fn segment_meets(a: Pos, b: Pos, r: &Rect) -> bool {
    clip_params(a, b, r).is_some()
}

/// Where the segment `a`-`b` enters and leaves `r`, as fractions of its length
/// (Liang-Barsky); `None` when it misses `r`.
fn clip_params(a: Pos, b: Pos, r: &Rect) -> Option<(f32, f32)> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [
        (-dx, a.x - r.min.x),
        (dx, r.max.x - a.x),
        (-dy, a.y - r.min.y),
        (dy, r.max.y - a.y),
    ] {
        if p.abs() < f32::EPSILON {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let t = q / p;
        if p < 0.0 {
            t0 = t0.max(t);
        } else {
            t1 = t1.min(t);
        }
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, t1))
}

/// Splits `text` into lines no wider than `width` at `size`, at spaces where possible.
pub fn wrap(text: &str, width: f32, size: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if !line.is_empty() && text::width(&candidate, size) > width {
                lines.push(std::mem::take(&mut line));
                line = word.to_owned();
            } else {
                line = candidate;
            }
        }
        lines.push(line);
    }
    lines
}

/// The caption under a box name, e.g. `«database»`.
/// Where a line that reaches a box at `port` on `side` meets the box's outline: the
/// port itself for boxes, further in along the line for round and pointed shapes.
fn on_outline(kind: BlockKind, r: Rect, side: Side, port: Pos) -> Pos {
    let c = r.center();
    let (a, b) = (r.width() / 2.0, r.height() / 2.0);
    // How far across the side the port lies, 0 at its middle and 1 at its corner.
    let across = if side.is_horizontal() {
        ((port.y - c.y) / b).abs().min(1.0)
    } else {
        ((port.x - c.x) / a).abs().min(1.0)
    };
    // How far in from the side the outline is, as a share of the half size.
    let inset = match kind {
        BlockKind::Circle | BlockKind::Cloud => 1.0 - (1.0 - across * across).sqrt(),
        BlockKind::Diamond => across,
        _ => return port,
    };
    match side {
        Side::Top => Pos::new(port.x, r.min.y + inset * b),
        Side::Bottom => Pos::new(port.x, r.max.y - inset * b),
        Side::Left => Pos::new(r.min.x + inset * a, port.y),
        Side::Right => Pos::new(r.max.x - inset * a, port.y),
    }
}

/// Height of a box's text: a doodle shape's lines, or the name and its type caption.
pub fn text_block(project: &Project, b: &crate::model::Block) -> f32 {
    if project.is_doodle() {
        b.name.lines().count().max(1) as f32 * crate::scene::NAME_LINE
    } else {
        CAPTIONED_H
    }
}

/// Height of a name with its type caption below.
pub const CAPTIONED_H: f32 = 34.0;

/// With the name below the picture: the picture's and the name frame's sizes.
#[derive(Debug, Clone, Copy)]
struct BelowParts {
    picture: (f32, f32),
    frame: (f32, f32),
}

/// The size of a box wearing a look: the box it would be, grown so the picture keeps
/// its proportions. `counts` are the lines on its top, right, bottom and left. With
/// the name below the picture, also the picture's and the name frame's sizes: the
/// picture grows as a whole for the lines on its sides, the frame for those from
/// below and for a long name.
fn look_box(
    look: &Look,
    (w, h): (f32, f32),
    (text_w, text_h): (f32, f32),
    counts: [f32; 4],
) -> (f32, f32, Option<BelowParts>) {
    let (pw, ph) = look.size();
    let aspect = pw / ph;
    let need = |n: f32| (n + 1.0) * PORT_SPACING;
    let [top, right, bottom, left] = counts;
    match look.mode() {
        LookMode::Inside => {
            if w / h < aspect {
                (h * aspect, h, None)
            } else {
                (w, w / aspect, None)
            }
        }
        LookMode::Below => {
            let (pw, ph) = (LOOK_H * aspect, LOOK_H);
            let scale = (need(top) / pw).max(need(left.max(right)) / ph).max(1.0);
            let (pw, ph) = (pw * scale, ph * scale);
            let (fw, fh) = ((text_w + PAD).max(need(bottom)), text_h + PAD);
            (
                pw.max(fw),
                ph + LOOK_GAP + fh,
                Some(BelowParts {
                    picture: (pw, ph),
                    frame: (fw, fh),
                }),
            )
        }
        LookMode::Icon => (
            w.max(ICON_H * aspect + 2.0 * PAD),
            h + ICON_H + LOOK_GAP,
            None,
        ),
    }
}

pub fn kind_caption(kind: BlockKind) -> String {
    format!("\u{ab}{}\u{bb}", kind.label())
}

fn line_is_frame_inward(line: &ViewLine) -> bool {
    matches!(line.a, ViewEnd::Frame { .. }) || matches!(line.b, ViewEnd::Frame { .. })
}

/// Point `len` away from `p` in direction `side`.
fn step_out(p: Pos, side: Side, len: f32) -> Pos {
    match side {
        Side::Top => Pos::new(p.x, p.y - len),
        Side::Bottom => Pos::new(p.x, p.y + len),
        Side::Left => Pos::new(p.x - len, p.y),
        Side::Right => Pos::new(p.x + len, p.y),
    }
}

/// Places items in their given order as close to where they want to be as possible,
/// within [lo, hi], with at least `gaps[i]` between item `i - 1` and item `i`. Items
/// that would overlap are pushed apart evenly around where they wanted to be; when
/// they do not fit at all, they are spread evenly.
fn spread_by(wanted: &[f32], lo: f32, hi: f32, gaps: &[f32]) -> Vec<f32> {
    let n = wanted.len();
    if n == 0 {
        return Vec::new();
    }
    let gap = |i: usize| gaps.get(i).copied().unwrap_or(0.0);
    let needed: f32 = (1..n).map(gap).sum();
    if hi < lo || needed > hi - lo {
        let mid = (lo + hi) / 2.0;
        let step = if n > 1 {
            (hi - lo).max(0.0) / (n as f32 - 1.0)
        } else {
            0.0
        };
        let start = if n > 1 { lo.min(mid) } else { mid };
        return (0..n).map(|i| start + step * i as f32).collect();
    }
    // Clusters of items that touch: (first item, count, where the first one goes).
    // Each item's place relative to its cluster's first item is the sum of the gaps.
    let rel = |i: usize, first: usize| (first.saturating_add(1)..=i).map(gap).sum::<f32>();
    let mut clusters: Vec<(usize, usize, f32)> = Vec::new();
    for (i, w) in wanted.iter().enumerate() {
        clusters.push((i, 1, w.clamp(lo, hi)));
        // Merge with the cluster before while they overlap: the merged cluster sits
        // at the mean of its members' wishes, kept inside the range.
        while let [.., (f0, n0, start0), (f1, n1, start1)] = clusters[..] {
            let last0 = start0 + rel(f0.saturating_add(n0).saturating_sub(1), f0);
            if start1 >= last0 + gap(f1) - 0.01 {
                break;
            }
            let count = n0.saturating_add(n1);
            let mean = wanted
                .iter()
                .enumerate()
                .skip(f0)
                .take(count)
                .map(|(j, w)| w.clamp(lo, hi) - rel(j, f0))
                .sum::<f32>()
                / count as f32;
            let width = rel(f0.saturating_add(count).saturating_sub(1), f0);
            let start = mean.clamp(lo, hi - width);
            clusters.truncate(clusters.len().saturating_sub(2));
            clusters.push((f0, count, start));
        }
    }
    let mut out = vec![0.0; n];
    for (first, count, start) in clusters {
        for (j, slot) in out.iter_mut().enumerate().skip(first).take(count) {
            *slot = start + rel(j, first);
        }
    }
    out
}

/// Orders ports along a side by where their partner is, to avoid crossings.
fn sort_key(
    partner: &ViewEnd,
    side: Side,
    cell_of: &impl Fn(BlockId) -> Option<crate::model::Cell>,
) -> i64 {
    const FAR: i64 = 1_000_000;
    let along = |c: crate::model::Cell| {
        i64::from(if side.is_horizontal() { c.row } else { c.col }).saturating_mul(1000)
    };
    match partner {
        ViewEnd::Block { block, .. } => cell_of(*block).map_or(0, along),
        ViewEnd::Frame { side: fs, .. } => match (side.is_horizontal(), fs) {
            (true, Side::Top) | (false, Side::Left) => -FAR,
            (true, Side::Bottom) | (false, Side::Right) => FAR,
            _ => 0,
        },
        ViewEnd::Open | ViewEnd::Dangling => 0,
    }
}

fn grid(
    sizes: &BTreeMap<BlockId, (crate::model::Cell, f32, f32)>,
    vgaps: &[f32],
    hgaps: &[f32],
) -> Grid {
    let cols: BTreeSet<i32> = sizes.values().map(|(c, _, _)| c.col).collect();
    let rows: BTreeSet<i32> = sizes.values().map(|(c, _, _)| c.row).collect();
    let cols: BTreeMap<i32, usize> = cols.into_iter().enumerate().map(|(i, c)| (c, i)).collect();
    let rows: BTreeMap<i32, usize> = rows.into_iter().enumerate().map(|(i, r)| (r, i)).collect();
    let mut col_w = vec![0.0f32; cols.len()];
    let mut row_h = vec![0.0f32; rows.len()];
    for (cell, w, h) in sizes.values() {
        if let Some(cw) = cols.get(&cell.col).and_then(|ci| col_w.get_mut(*ci)) {
            *cw = cw.max(*w);
        }
        if let Some(rh) = rows.get(&cell.row).and_then(|ri| row_h.get_mut(*ri)) {
            *rh = rh.max(*h);
        }
    }
    let (col_x, vspan, width) = axis(&col_w, vgaps, EMPTY_W);
    let (row_y, hspan, height) = axis(&row_h, hgaps, EMPTY_H);
    let center = |(a, b): &(f32, f32)| (a + b) / 2.0;
    Grid {
        cols,
        rows,
        vx: vspan.iter().map(center).collect(),
        hy: hspan.iter().map(center).collect(),
        vspan,
        hspan,
        col_x,
        row_y,
        col_w,
        row_h,
        width,
        height,
    }
}

/// Starts of the cells, extents of the gaps around them, and the total length.
/// `gaps` overrides the default gap width per gap where given.
fn axis(sizes: &[f32], gaps: &[f32], empty: f32) -> (Vec<f32>, Vec<(f32, f32)>, f32) {
    let gap = |i: usize| gaps.get(i).copied().unwrap_or(GAP).max(GAP);
    if sizes.is_empty() {
        let w = empty.max(gap(0));
        return (Vec::new(), vec![(0.0, w)], w);
    }
    let mut starts = Vec::new();
    let mut spans = vec![(0.0, gap(0))];
    let mut x = gap(0);
    for (i, s) in sizes.iter().enumerate() {
        starts.push(x);
        x += s;
        let g = gap(i.saturating_add(1));
        spans.push((x, x + g));
        x += g;
    }
    (starts, spans, x)
}

/// Whether two ends, each with the direction it leaves in, face each other on one
/// line with no box in between, so the line can run straight from one to the other.
fn straight(a: (Pos, Side), b: (Pos, Side), boxes: &[Rect]) -> bool {
    let (pa, pb) = (a.0, b.0);
    let ahead = match a.1 {
        Side::Right => pb.x > pa.x,
        Side::Left => pb.x < pa.x,
        Side::Bottom => pb.y > pa.y,
        Side::Top => pb.y < pa.y,
    };
    let aligned = if a.1.is_horizontal() {
        (pa.y - pb.y).abs() < 0.5
    } else {
        (pa.x - pb.x).abs() < 0.5
    };
    if a.1 != b.1.opposite() || !ahead || !aligned {
        return false;
    }
    // Ends lie on box borders; only a box the segment passes through blocks it.
    let lo = Pos::new(pa.x.min(pb.x), pa.y.min(pb.y));
    let hi = Pos::new(pa.x.max(pb.x), pa.y.max(pb.y));
    !boxes.iter().any(|r| {
        lo.x < r.max.x - 0.5 && hi.x > r.min.x + 0.5 && lo.y < r.max.y - 0.5 && hi.y > r.min.y + 0.5
    })
}

/// Straight segments of routed lines, by line index.
type Segments = BTreeMap<usize, Vec<(Pos, Pos)>>;

/// What a route should not cross: for every vertical channel the y of the
/// horizontal segments spanning it, and for every horizontal channel the x of the
/// vertical ones.
struct Obstacles {
    on_v: Vec<Vec<f32>>,
    on_h: Vec<Vec<f32>>,
    /// The stretches other lines run along each channel: lanes already taken.
    along_v: Vec<Vec<(f32, f32)>>,
    along_h: Vec<Vec<(f32, f32)>>,
}

/// The segments of every line except `skip`, as obstacles per channel.
fn obstacles(grid: &Grid, segments: &Segments, skip: usize) -> Obstacles {
    let mut out = Obstacles {
        on_v: vec![Vec::new(); grid.vx.len()],
        on_h: vec![Vec::new(); grid.hy.len()],
        along_v: vec![Vec::new(); grid.vx.len()],
        along_h: vec![Vec::new(); grid.hy.len()],
    };
    let spans = |c: f32, a: f32, b: f32| c > a.min(b) + 0.01 && c < a.max(b) - 0.01;
    let stretch = |a: f32, b: f32| (a.min(b), a.max(b));
    for (li, list) in segments {
        if *li == skip {
            continue;
        }
        for (p, q) in list {
            if (p.y - q.y).abs() < 0.01 {
                for (x, on) in grid.vx.iter().zip(out.on_v.iter_mut()) {
                    if spans(*x, p.x, q.x) {
                        on.push(p.y);
                    }
                }
                if let Some(along) = grid
                    .hy
                    .iter()
                    .position(|y| (y - p.y).abs() < 0.5)
                    .and_then(|h| out.along_h.get_mut(h))
                {
                    along.push(stretch(p.x, q.x));
                }
            } else if (p.x - q.x).abs() < 0.01 {
                for (y, on) in grid.hy.iter().zip(out.on_h.iter_mut()) {
                    if spans(*y, p.y, q.y) {
                        on.push(p.x);
                    }
                }
                if let Some(along) = grid
                    .vx
                    .iter()
                    .position(|x| (x - p.x).abs() < 0.5)
                    .and_then(|v| out.along_v.get_mut(v))
                {
                    along.push(stretch(p.y, q.y));
                }
            }
        }
    }
    out
}

/// Whether two ends can be joined by one bend: the corner where their headings meet,
/// when it lies ahead of both and neither leg runs through or close to a box other
/// than the ones the ends sit on.
fn elbow(a: (Pos, Side), b: (Pos, Side), boxes: &[Rect]) -> Option<Pos> {
    let ((pa, ha), (pb, hb)) = (a, b);
    if ha.is_horizontal() == hb.is_horizontal() {
        return None;
    }
    let corner = if ha.is_horizontal() {
        Pos::new(pb.x, pa.y)
    } else {
        Pos::new(pa.x, pb.y)
    };
    let ahead = |p: Pos, h: Side, q: Pos| match h {
        Side::Right => q.x > p.x + 1.0,
        Side::Left => q.x < p.x - 1.0,
        Side::Bottom => q.y > p.y + 1.0,
        Side::Top => q.y < p.y - 1.0,
    };
    if !ahead(pa, ha, corner) || !ahead(pb, hb, corner) {
        return None;
    }
    let on_border = |r: &Rect, p: Pos| {
        p.x >= r.min.x - 0.5 && p.x <= r.max.x + 0.5 && p.y >= r.min.y - 0.5 && p.y <= r.max.y + 0.5
    };
    let clear = |p: Pos, q: Pos| {
        let lo = Pos::new(p.x.min(q.x), p.y.min(q.y));
        let hi = Pos::new(p.x.max(q.x), p.y.max(q.y));
        !boxes.iter().any(|r| {
            if on_border(r, pa) || on_border(r, pb) {
                return false;
            }
            let r = r.expand(ELBOW_CLEARANCE);
            lo.x < r.max.x && hi.x > r.min.x && lo.y < r.max.y && hi.y > r.min.y
        })
    };
    (clear(pa, corner) && clear(corner, pb)).then_some(corner)
}

/// How often `segs` cross the segments of every line but `skip`.
fn crossings_with(segs: &[(Pos, Pos)], segments: &Segments, skip: usize) -> usize {
    let mut n = 0usize;
    for (li, list) in segments {
        if *li == skip {
            continue;
        }
        for (p, q) in segs {
            for (r, s) in list {
                n = n.saturating_add(tangles(&[*p, *q], &[*r, *s]));
            }
        }
    }
    n
}

/// The candidate routes of every line for one set of branches on their own frame
/// point.
struct Prepared {
    candidates: Vec<Vec<Route>>,
}

/// What was prepared for each set of frame ends on a frame point of their own.
type PreparedFor = BTreeMap<Vec<(usize, End)>, Rc<Prepared>>;

/// A choice as drawn: the routes taken, the lanes and their offsets, the ports and
/// the slot order of every side, with what they were prepared from.
struct Drawing {
    routes: BTreeMap<usize, Route>,
    lanes: Lanes,
    offsets: BTreeMap<(usize, Chan), f32>,
    port_at: PortAt,
    order: SideOrder,
    /// The lines in a crossing, an overlap, a run through title or band, or a
    /// step: the ones a move may still help.
    troubled: BTreeSet<usize>,
    /// The lines running along another one: what a port moved half a lane cures.
    overlapping: BTreeSet<usize>,
    prepared: Rc<Prepared>,
}

/// Ports and side orders by what they depend on: the side orders, the shifts and
/// the frame ends on a point of their own.
type PortsCache =
    BTreeMap<(SideOrder, Vec<((usize, End), i64)>, Vec<(usize, End)>), (PortAt, SideOrder)>;

/// Every routed line's points for the given routes and lane offsets.
fn points_of(
    grid: &Grid,
    offsets: &BTreeMap<(usize, Chan), f32>,
    port_at: &PortAt,
    routes: &BTreeMap<usize, Route>,
) -> BTreeMap<usize, Vec<Pos>> {
    routes
        .iter()
        .filter_map(|(li, route)| {
            let a = port_at.get(&(*li, End::A))?.0;
            let b = port_at.get(&(*li, End::B))?.0;
            Some((*li, route_points(grid, offsets, *li, a, b, route)))
        })
        .collect()
}

/// How many candidate routes a line gets at most.
const ROUTE_CHOICES: usize = 4;

/// The routes a line may take: straight across empty cells when it can, else one
/// bend where its headings meet, the cheapest run through the channels, and runs
/// that each avoid one channel of that.
fn alternatives(
    grid: &Grid,
    boxes: &[Rect],
    heading: &dyn Fn(usize, End, Side) -> Side,
    port_at: &PortAt,
    li: usize,
    segments: &Segments,
) -> Vec<Route> {
    let (Some(a), Some(b)) = (
        port_at.get(&(li, End::A)).copied(),
        port_at.get(&(li, End::B)).copied(),
    ) else {
        return Vec::new();
    };
    let fa = (a.0, heading(li, End::A, a.1));
    let fb = (b.0, heading(li, End::B, b.1));
    let others = obstacles(grid, segments, li);
    let best = route(grid, (a.0, a.2), (b.0, b.2), &others, None);
    // Facing ports: the straight line, and the channel run for when the ports
    // move apart.
    if straight(fa, fb, boxes) {
        return vec![Route::Straight, Route::Chans(best)];
    }
    let mut out = Vec::new();
    if let Some(corner) = elbow(fa, fb, boxes) {
        out.push(Route::Elbow(corner));
    }
    out.push(Route::Chans(best.clone()));
    // Not the channels at the ports: without them there is no way out.
    let inner = best.len().saturating_sub(1);
    for chan in best.iter().copied().take(inner).skip(1) {
        if out.len() >= ROUTE_CHOICES {
            break;
        }
        let alt = Route::Chans(route(grid, (a.0, a.2), (b.0, b.2), &others, Some(chan)));
        if !out.contains(&alt) {
            out.push(alt);
        }
    }
    out
}

/// The price of a drawing: the lines as drawn (with their relations, since the
/// branches of one relation may touch), every line's whole route, how many go
/// under, and what they must keep off. Crossings, overlaps, holes and runs through
/// title or band make the first part; bends, steps shorter than half a lane and
/// length the second, counted on the whole routes, so that going under earns a
/// line nothing on looks.
fn drawing_cost(
    drawn: &[(usize, RelationId, Vec<Pos>)],
    whole: &[&[Pos]],
    holes: usize,
    keep_off: &[Rect],
) -> (solve::Cost, BTreeSet<usize>, BTreeSet<usize>) {
    let mut tangle = (holes as i64).saturating_mul(HOLE_COST);
    let mut cosmetic = 0i64;
    let mut troubled = BTreeSet::new();
    let mut overlapping = BTreeSet::new();
    for p in whole {
        cosmetic = cosmetic.saturating_add((p.len().saturating_sub(2) as i64).saturating_mul(10));
        let length: f32 = pairs(p).map(|(a, b)| a.dist(b)).sum();
        cosmetic = cosmetic.saturating_add((length / 20.0) as i64);
        let steps = pairs(p)
            .enumerate()
            .filter(|(i, (a, b))| {
                *i > 0 && i.saturating_add(2) < p.len() && a.dist(*b) < LANE / 2.0
            })
            .count();
        cosmetic = cosmetic.saturating_add((steps as i64).saturating_mul(50));
    }
    for (i, (la, ra, p)) in drawn.iter().enumerate() {
        for (lb, rb, q) in drawn.iter().skip(i.saturating_add(1)) {
            if ra == rb {
                continue;
            }
            let crossings = cross_points(p, q)
                .len()
                .saturating_add(cross_points(q, p).len());
            let overlaps = overlap_stretches(p, q).len();
            if crossings > 0 || overlaps > 0 {
                troubled.insert(*la);
                troubled.insert(*lb);
            }
            if overlaps > 0 {
                overlapping.insert(*la);
                overlapping.insert(*lb);
            }
            tangle = tangle.saturating_add((crossings as i64).saturating_mul(CROSSING_COST));
            tangle = tangle.saturating_add((overlaps as i64).saturating_mul(OVERLAP_COST));
        }
        let through = pairs(p)
            .filter(|(a, b)| {
                keep_off
                    .iter()
                    .any(|r| segment_meets(*a, *b, &r.expand(-0.5)))
            })
            .count();
        if through > 0 {
            troubled.insert(*la);
        }
        tangle = tangle.saturating_add((through as i64).saturating_mul(THROUGH_COST));
    }
    (solve::Cost { tangle, cosmetic }, troubled, overlapping)
}

/// Routes every line with two ports, `passes` times over all of them: a line starts
/// with only its stems known, so the later passes let every line see the others.
#[expect(clippy::too_many_arguments, reason = "one pass over the routing state")]
fn route_lines(
    grid: &Grid,
    boxes: &[Rect],
    port_at: &PortAt,
    heading: &dyn Fn(usize, End, Side) -> Side,
    n: usize,
    passes: usize,
    hidden: &BTreeSet<usize>,
    routes: &mut BTreeMap<usize, Route>,
    segments: &mut Segments,
) {
    let both = |li: usize| Some((*port_at.get(&(li, End::A))?, *port_at.get(&(li, End::B))?));
    let stem = |(p, _, chan): (Pos, Side, Chan)| match chan {
        Chan::V(v) => Some((p, Pos::new(*grid.vx.get(v)?, p.y))),
        Chan::H(h) => Some((p, Pos::new(p.x, *grid.hy.get(h)?))),
    };
    segments.clear();
    for li in (0..n).filter(|li| !hidden.contains(li)) {
        if let Some((a, b)) = both(li)
            && let (Some(sa), Some(sb)) = (stem(a), stem(b))
        {
            segments.insert(li, vec![sa, sb]);
        }
    }
    for _ in 0..passes {
        for li in 0..n {
            let Some((a, b)) = both(li) else { continue };
            let fa = (a.0, heading(li, End::A, a.1));
            let fb = (b.0, heading(li, End::B, b.1));
            // Ends that face each other across empty cells: one straight line. Ends
            // around a corner: one bend, unless the channels cross fewer lines.
            let route = if straight(fa, fb, boxes) {
                Route::Straight
            } else {
                let others = obstacles(grid, segments, li);
                let chans = Route::Chans(route(grid, (a.0, a.2), (b.0, b.2), &others, None));
                match elbow(fa, fb, boxes) {
                    Some(corner) => {
                        let bent = crossings_with(&[(a.0, corner), (corner, b.0)], segments, li);
                        let routed = route_points(grid, &BTreeMap::new(), li, a.0, b.0, &chans);
                        let routed: Vec<(Pos, Pos)> = pairs(&routed).collect();
                        if bent <= crossings_with(&routed, segments, li) {
                            Route::Elbow(corner)
                        } else {
                            chans
                        }
                    }
                    None => chans,
                }
            };
            let points = route_points(grid, &BTreeMap::new(), li, a.0, b.0, &route);
            if !hidden.contains(&li) {
                segments.insert(li, pairs(&points).collect());
            }
            routes.insert(li, route);
        }
    }
}

/// Shortest path with few bends and few crossings over the lattice of gap channels.
fn route(
    grid: &Grid,
    a: (Pos, Chan),
    b: (Pos, Chan),
    others: &Obstacles,
    banned: Option<Chan>,
) -> Vec<Chan> {
    let nv = grid.vx.len();
    let nh = grid.hy.len();
    let s = nv.saturating_mul(nh);
    let t = s.saturating_add(1);
    let node_count = s.saturating_add(2);
    // The node at vertical channel `v` and horizontal channel `h`.
    let node_at = |v: usize, h: usize| v.saturating_mul(nh).saturating_add(h);
    let coord = |chan: Chan, p: Pos| match chan {
        Chan::V(_) => p.y,
        Chan::H(_) => p.x,
    };
    let cost = |d: f32| (d.abs() * 10.0).round() as i64;
    // Crossings when running along `chan` from `from` to `to`: other lines met past
    // `from`, up to and including `to`.
    let crossed = |chan: Chan, from: f32, to: f32| -> i64 {
        let list = match chan {
            Chan::V(v) => others.on_v.get(v),
            Chan::H(h) => others.on_h.get(h),
        }
        .map(Vec::as_slice)
        .unwrap_or_default();
        let met = |c: &&f32| {
            if to >= from {
                **c > from + 0.01 && **c <= to + 0.01
            } else {
                **c < from - 0.01 && **c >= to - 0.01
            }
        };
        (list.iter().filter(met).count() as i64).saturating_mul(CROSS)
    };
    // Other lines already running along `chan` between `from` and `to`.
    let shared = |chan: Chan, from: f32, to: f32| -> i64 {
        let list = match chan {
            Chan::V(v) => others.along_v.get(v),
            Chan::H(h) => others.along_h.get(h),
        }
        .map(Vec::as_slice)
        .unwrap_or_default();
        let (lo, hi) = (from.min(to), from.max(to));
        (list
            .iter()
            .filter(|(a, b)| *a < hi - 0.5 && *b > lo + 0.5)
            .count() as i64)
            .saturating_mul(SHARE)
    };
    let penalty = |chan: Chan, from: f32, to: f32| {
        crossed(chan, from, to).saturating_add(shared(chan, from, to))
    };

    // state = node * 2 + axis (0: moved along H, 1: moved along V)
    let state_of = |node: usize, axis: usize| node.saturating_mul(2).saturating_add(axis);
    let mut dist = vec![i64::MAX; node_count.saturating_mul(2)];
    let mut prev: Vec<Option<(usize, Chan)>> = vec![None; node_count.saturating_mul(2)];
    let mut heap = BinaryHeap::new();
    let start_axis = match a.1 {
        Chan::V(_) => 0,
        Chan::H(_) => 1,
    };
    let start = state_of(s, start_axis);
    if let Some(d) = dist.get_mut(start) {
        *d = 0;
    }
    heap.push(Reverse((0i64, start)));

    let mut target_state = None;
    while let Some(Reverse((d, state))) = heap.pop() {
        if dist.get(state).is_none_or(|best| d > *best) {
            continue;
        }
        let (node, axis) = (state / 2, state % 2);
        if node == t {
            target_state = Some(state);
            break;
        }
        // (next node, channel, length, crossing cost)
        let mut edges: Vec<(usize, Chan, f32, i64)> = Vec::new();
        let here = if node == s {
            None
        } else {
            let (Some(v), Some(h)) = (node.checked_div(nh), node.checked_rem(nh)) else {
                continue;
            };
            Some((v, h))
        };
        match here {
            None => {
                let along = coord(a.1, a.0);
                match a.1 {
                    Chan::V(v) => {
                        for (h, hy) in grid.hy.iter().enumerate() {
                            let x = penalty(a.1, along, *hy);
                            edges.push((node_at(v, h), a.1, hy - along, x));
                        }
                    }
                    Chan::H(h) => {
                        for (v, vx) in grid.vx.iter().enumerate() {
                            let x = penalty(a.1, along, *vx);
                            edges.push((node_at(v, h), a.1, vx - along, x));
                        }
                    }
                }
                if a.1 == b.1 {
                    let to = coord(b.1, b.0);
                    edges.push((t, a.1, to - along, penalty(a.1, along, to)));
                }
            }
            Some((v, h)) => {
                let (Some(&y), Some(&x)) = (grid.hy.get(h), grid.vx.get(v)) else {
                    continue;
                };
                let (next_h, next_v) = (h.saturating_add(1), v.saturating_add(1));
                if let Some(&to) = grid.hy.get(next_h) {
                    let c = penalty(Chan::V(v), y, to);
                    edges.push((node_at(v, next_h), Chan::V(v), to - y, c));
                }
                if let Some(prev_h) = h.checked_sub(1)
                    && let Some(&to) = grid.hy.get(prev_h)
                {
                    let c = penalty(Chan::V(v), y, to);
                    edges.push((node_at(v, prev_h), Chan::V(v), y - to, c));
                }
                if let Some(&to) = grid.vx.get(next_v) {
                    let c = penalty(Chan::H(h), x, to);
                    edges.push((node_at(next_v, h), Chan::H(h), to - x, c));
                }
                if let Some(prev_v) = v.checked_sub(1)
                    && let Some(&to) = grid.vx.get(prev_v)
                {
                    let c = penalty(Chan::H(h), x, to);
                    edges.push((node_at(prev_v, h), Chan::H(h), x - to, c));
                }
                match b.1 {
                    Chan::V(bv) if bv == v => {
                        let c = penalty(b.1, y, b.0.y);
                        edges.push((t, b.1, b.0.y - y, c));
                    }
                    Chan::H(bh) if bh == h => {
                        let c = penalty(b.1, x, b.0.x);
                        edges.push((t, b.1, b.0.x - x, c));
                    }
                    _ => {}
                }
            }
        }
        for (next, chan, len, cross) in edges {
            if Some(chan) == banned {
                continue;
            }
            let next_axis = match chan {
                Chan::V(_) => 1,
                Chan::H(_) => 0,
            };
            let bend = if next_axis == axis { 0 } else { BEND };
            let nd = d
                .saturating_add(cost(len))
                .saturating_add(bend)
                .saturating_add(cross);
            let ns = state_of(next, next_axis);
            let Some(best) = dist.get_mut(ns) else {
                continue;
            };
            if nd < *best {
                *best = nd;
                if let Some(p) = prev.get_mut(ns) {
                    *p = Some((state, chan));
                }
                heap.push(Reverse((nd, ns)));
            }
        }
    }

    let Some(mut state) = target_state else {
        return vec![a.1];
    };
    let mut chans = Vec::new();
    while let Some(&Some((p, chan))) = prev.get(state) {
        chans.push(chan);
        state = p;
    }
    chans.reverse();
    chans.dedup();
    chans
}

/// Lines that share a channel, in the order of their lanes across it.
pub(crate) type Lanes = BTreeMap<Chan, Vec<usize>>;

/// Only a line that runs a stretch along a channel takes a lane there: one that
/// merely turns in it, from its stem straight into the next channel, does not.
fn lane_order(
    grid: &Grid,
    routes: &BTreeMap<usize, Route>,
    port_at: &PortAt,
    hidden: &BTreeSet<usize>,
) -> Lanes {
    let mut users: Lanes = BTreeMap::new();
    let no_offsets = BTreeMap::new();
    for (li, route) in routes {
        let Route::Chans(chans) = route else { continue };
        if hidden.contains(li) {
            continue;
        }
        let (Some(a), Some(b)) = (port_at.get(&(*li, End::A)), port_at.get(&(*li, End::B))) else {
            continue;
        };
        let points = route_points(grid, &no_offsets, *li, a.0, b.0, route);
        let runs_along = |chan: Chan| {
            pairs(&points).any(|(p, q)| match chan {
                Chan::H(h) => grid.hy.get(h).is_some_and(|&y| {
                    (p.y - y).abs() < 0.5 && (q.y - y).abs() < 0.5 && (p.x - q.x).abs() > 0.5
                }),
                Chan::V(v) => grid.vx.get(v).is_some_and(|&x| {
                    (p.x - x).abs() < 0.5 && (q.x - x).abs() < 0.5 && (p.y - q.y).abs() > 0.5
                }),
            })
        };
        for chan in chans {
            if !runs_along(*chan) {
                continue;
            }
            let list = users.entry(*chan).or_default();
            if !list.contains(li) {
                list.push(*li);
            }
        }
    }
    users
}

/// Spreads lines that share a channel side by side, `LANE` apart, in their lane
/// order, as far as the gap allows.
fn lane_offsets(lanes: &Lanes, grid: &Grid) -> BTreeMap<(usize, Chan), f32> {
    let mut out = BTreeMap::new();
    for (chan, list) in lanes {
        let Some(&(lo, hi)) = (match chan {
            Chan::V(v) => grid.vspan.get(*v),
            Chan::H(h) => grid.hspan.get(*h),
        }) else {
            continue;
        };
        let limit = ((hi - lo) / 2.0 - LANE / 2.0).max(0.0);
        let n = list.len() as f32;
        for (k, li) in list.iter().copied().enumerate() {
            let off = ((k as f32 - (n - 1.0) / 2.0) * LANE).clamp(-limit, limit);
            out.insert((li, *chan), off);
        }
    }
    out
}

/// Where a line runs between its two ports.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Route {
    /// One segment: the ports face each other.
    Straight,
    /// One bend at this corner, through free cells.
    Elbow(Pos),
    /// Along these gap channels.
    Chans(Vec<Chan>),
}

/// The ports of every line: point, side and the channel the line leaves into.
type PortAt = BTreeMap<(usize, End), (Pos, Side, Chan)>;

fn route_points(
    grid: &Grid,
    offsets: &BTreeMap<(usize, Chan), f32>,
    li: usize,
    pa: Pos,
    pb: Pos,
    route: &Route,
) -> Vec<Pos> {
    let off = |c: Chan| offsets.get(&(li, c)).copied().unwrap_or(0.0);
    let x = |v: usize| Some(grid.vx.get(v)? + off(Chan::V(v)));
    let y = |h: usize| Some(grid.hy.get(h)? + off(Chan::H(h)));
    let mut pts = vec![pa];
    let chans = match route {
        Route::Straight => &Vec::new(),
        Route::Elbow(corner) => {
            pts.push(*corner);
            pts.push(pb);
            return simplify(pts);
        }
        Route::Chans(chans) => chans,
    };
    // The corners along the channels; none for a channel the grid does not have.
    let run = || -> Option<Vec<Pos>> {
        let (first, last) = (chans.first()?, chans.last()?);
        let mut corners = vec![match *first {
            Chan::V(v) => Pos::new(x(v)?, pa.y),
            Chan::H(h) => Pos::new(pa.x, y(h)?),
        }];
        for w in chans.windows(2) {
            match *w {
                [Chan::V(v), Chan::H(h)] | [Chan::H(h), Chan::V(v)] => {
                    corners.push(Pos::new(x(v)?, y(h)?));
                }
                _ => {}
            }
        }
        corners.push(match *last {
            Chan::V(v) => Pos::new(x(v)?, pb.y),
            Chan::H(h) => Pos::new(pb.x, y(h)?),
        });
        Some(corners)
    };
    let Some(run) = run() else {
        pts.push(pb);
        return pts;
    };
    pts.extend(run);
    pts.push(pb);
    simplify(unjog(pts))
}

/// A step across shorter than this, right after a line leaves its port and before
/// it runs on along the same axis, reads as a bow in the line, not as a turn.
const JOG: f32 = LANE / 2.0;

/// Takes the jog out of a line's ends: where the line leaves its port, steps aside
/// by less than `JOG` and goes on in the port's direction, the run keeps the port's
/// coordinate instead (the frame port of a fanned-out relation sits at the mean of
/// its branches, a few pixels off the lane of the branch that goes straight).
fn unjog(mut pts: Vec<Pos>) -> Vec<Pos> {
    if pts.len() < 5 {
        return pts;
    }
    let vertical = |a: Pos, b: Pos| (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() >= 0.01;
    let horizontal = |a: Pos, b: Pos| (a.y - b.y).abs() < 0.01 && (a.x - b.x).abs() >= 0.01;
    // From one end: the port, the turn, the step and the next corner.
    let unjog_end = |[q0, q1, q2, q3]: [&mut Pos; 4]| {
        let (p0, p1, p2, p3) = (*q0, *q1, *q2, *q3);
        if vertical(p0, p1) && horizontal(p1, p2) && (p1.x - p2.x).abs() < JOG && vertical(p2, p3) {
            for q in [q1, q2, q3] {
                q.x = p0.x;
            }
        } else if horizontal(p0, p1)
            && vertical(p1, p2)
            && (p1.y - p2.y).abs() < JOG
            && horizontal(p2, p3)
        {
            for q in [q1, q2, q3] {
                q.y = p0.y;
            }
        }
    };
    if let [q0, q1, q2, q3, ..] = pts.as_mut_slice() {
        unjog_end([q0, q1, q2, q3]);
    }
    if let [.., q3, q2, q1, q0] = pts.as_mut_slice() {
        unjog_end([q0, q1, q2, q3]);
    }
    pts
}

/// Drops repeated points and points in the middle of a straight run.
fn simplify(points: Vec<Pos>) -> Vec<Pos> {
    let mut out: Vec<Pos> = Vec::with_capacity(points.len());
    for p in points {
        if out.last().is_some_and(|q| q.dist(p) < 0.01) {
            continue;
        }
        if let &[.., a, b] = out.as_slice() {
            let straight = ((a.x - b.x).abs() < 0.01 && (b.x - p.x).abs() < 0.01)
                || ((a.y - b.y).abs() < 0.01 && (b.y - p.y).abs() < 0.01);
            if straight {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

fn build_line(
    line: &ViewLine,
    kind: LineKind,
    points: Vec<Pos>,
    tip: Option<Pos>,
    tip_dir: Option<Side>,
    look: Option<DrawnLook>,
) -> LineGeom {
    let (label_at, label_horizontal) = label_position(&points);
    LineGeom {
        look,
        relation: line.relation,
        kind,
        arrow_start: line.direction.arrow_at_a(),
        arrow_end: line.direction.arrow_at_b(),
        text: line.text.clone(),
        label_at,
        label_horizontal,
        label_flipped: false,
        points,
        tip,
        tip_dir,
        frame_port: None,
        frame_name: (true, 0, f32::MAX),
        frame_named: true,
        mousehole: None,
        style: line.style,
        full_text: line.text.clone(),
        bundle: line.bundle.clone(),
        pattern: line.pattern,
        color: line.color,
        landing: match (&line.a, &line.b) {
            (ViewEnd::Block { block, .. }, ViewEnd::Frame { .. })
            | (ViewEnd::Frame { .. }, ViewEnd::Block { block, .. }) => Some(*block),
            _ => None,
        },
    }
}

/// A place for a label: on a stretch of its line between two crossings (or the
/// segment's ends), and how good it is there.
struct LabelSpot {
    at: Pos,
    horizontal: bool,
    /// On the other side of the line: below it, or left of it.
    flipped: bool,
    /// Inside the frame (or the picture).
    inside: bool,
    /// Clear of every box and of every other relation's line.
    clear: bool,
    /// The stretch is long enough for the text.
    fits: bool,
    /// In the middle of the stretch, not slid toward one end.
    centered: bool,
    length: f32,
}

/// Puts every label of a routed line where it fits: on a stretch of the line
/// between crossings, inside `area`, that holds the text clear of boxes, of the
/// title and the bands (`keep_off`), of other lines, of the pictures at line ends,
/// of the labels at mouseholes and of the labels placed before it; a stretch with room before one
/// without, a horizontal one before a vertical one, the middle of the stretch
/// before a spot slid toward one end, the usual side of the line before the other,
/// the longest first. When `number`, a label with no clear place takes a legend
/// number instead, and its text goes to the legend; when even the number fits
/// nowhere, it goes to the best place there is.
fn place_labels(
    lines: &mut [LineGeom],
    boxes: &[Rect],
    keep_off: &[Rect],
    area: Rect,
    number: bool,
    legend: &mut Vec<(String, String)>,
) {
    let crossings = line_crossings(lines);
    let others: Vec<(RelationId, Vec<(Pos, Pos)>)> = lines
        .iter()
        .map(|g| {
            let segs = g.drawn().into_iter().flat_map(pairs).collect();
            (g.relation, segs)
        })
        .collect();
    // The title and the bands, the pictures at the ends of lines with a look and
    // the labels at mouseholes take room like boxes do.
    let mut placed: Vec<Rect> = keep_off.to_vec();
    placed.extend(lines.iter().flat_map(|g| {
        let mut taken = crate::scene::end_picture_rects(g);
        taken.extend(crate::scene::hole_label_rects(g));
        taken
    }));
    for (li, geom) in lines.iter_mut().enumerate() {
        if geom.tip.is_some() || geom.mousehole.is_some() || geom.text.is_empty() {
            continue;
        }
        let marks: Vec<Pos> = crossings
            .iter()
            .filter(|c| c.horizontal == li || c.vertical == li)
            .map(|c| c.at)
            .collect();
        let spots = |text: &str| -> Vec<LabelSpot> {
            let mut out = Vec::new();
            for (w0, w1) in pairs(&geom.points) {
                let horizontal = (w0.y - w1.y).abs() < 0.01;
                let along = |p: Pos| if horizontal { p.x } else { p.y };
                let (lo, hi) = (along(w0).min(along(w1)), along(w0).max(along(w1)));
                let mut cuts = vec![lo];
                cuts.extend(
                    marks
                        .iter()
                        .filter(|m| {
                            (if horizontal { m.y - w0.y } else { m.x - w0.x }).abs() < 0.01
                                && along(**m) > lo
                                && along(**m) < hi
                        })
                        .map(|m| along(*m)),
                );
                cuts.push(hi);
                cuts.sort_by(f32::total_cmp);
                let stretches = cuts.windows(2).filter_map(|c| match *c {
                    [c0, c1] => Some((c0, c1)),
                    _ => None,
                });
                for ((c0, c1), flipped) in stretches.flat_map(|c| [(c, false), (c, true)]) {
                    let mid = (c0 + c1) / 2.0;
                    let spot_at = |v: f32| {
                        if horizontal {
                            Pos::new(v, w0.y)
                        } else {
                            Pos::new(w0.x, v)
                        }
                    };
                    let rect = crate::scene::label_rect(spot_at(mid), horizontal, flipped, text);
                    let need = if horizontal {
                        rect.width()
                    } else {
                        rect.height()
                    };
                    // The middle of the stretch, then spots slid toward either end
                    // by half the label at a time, as long as the label stays on it.
                    let room = ((c1 - c0 - need) / 2.0).max(0.0);
                    let steps = (room / (need / 2.0)).floor().min(8.0) as i32;
                    let mut slid: Vec<(f32, bool)> = vec![(mid, true)];
                    for k in 1..=steps {
                        let d = (k as f32) * need / 2.0;
                        slid.push((mid - d, false));
                        slid.push((mid + d, false));
                    }
                    for (v, centered) in slid {
                        let at = spot_at(v);
                        let rect = crate::scene::label_rect(at, horizontal, flipped, text);
                        // Clear means with a little air around the paper.
                        let near = rect.expand(4.0);
                        let clear = !boxes.iter().any(|b| b.overlaps(&near))
                            && !placed.iter().any(|r| r.overlaps(&near))
                            && !others.iter().any(|(rel, segs)| {
                                *rel != geom.relation
                                    && segs.iter().any(|(a, b)| segment_meets(*a, *b, &near))
                            });
                        out.push(LabelSpot {
                            at,
                            horizontal,
                            flipped,
                            inside: area.holds(&rect),
                            clear,
                            fits: c1 - c0 >= need,
                            centered,
                            length: c1 - c0,
                        });
                    }
                }
            }
            out
        };
        let best = |spots: Vec<LabelSpot>| {
            spots.into_iter().max_by(|p, q| {
                (
                    p.inside,
                    p.clear,
                    p.fits,
                    p.horizontal,
                    p.centered,
                    !p.flipped,
                )
                    .cmp(&(
                        q.inside,
                        q.clear,
                        q.fits,
                        q.horizontal,
                        q.centered,
                        !q.flipped,
                    ))
                    .then(p.length.total_cmp(&q.length))
            })
        };
        let mut text = geom.text.clone();
        let mut spot = best(spots(&text));
        if number && spot.as_ref().is_some_and(|s| !s.clear) && !text.starts_with('[') {
            // Nowhere clear: the number instead, the text under it in the legend
            // (in place of the entry its short label had, if any).
            let full = if geom.full_text.trim().is_empty() {
                text.clone()
            } else {
                geom.full_text.trim().to_owned()
            };
            let numbered = legend.iter().filter(|(k, _)| k.starts_with('[')).count();
            let key = format!("[{}]", numbered.saturating_add(1));
            match legend.iter_mut().find(|(k, _)| *k == text) {
                Some(entry) => entry.0 = key.clone(),
                None => legend.push((key.clone(), full)),
            }
            text = key;
            spot = best(spots(&text));
        }
        if let Some(s) = spot {
            placed.push(crate::scene::label_rect(
                s.at,
                s.horizontal,
                s.flipped,
                &text,
            ));
            geom.text = text;
            geom.label_at = s.at;
            geom.label_horizontal = s.horizontal;
            geom.label_flipped = s.flipped;
        }
    }
}

/// Middle of the longest horizontal segment, else of the longest vertical one.
fn label_position(points: &[Pos]) -> (Pos, bool) {
    let longest = |horizontal: bool| {
        pairs(points)
            .filter(|(a, b)| ((a.y - b.y).abs() < 0.01) == horizontal)
            .max_by(|(p0, p1), (q0, q1)| {
                p0.dist(*p1)
                    .partial_cmp(&q0.dist(*q1))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(a, b)| Pos::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0))
    };
    match longest(true) {
        Some(p) => (p, true),
        None => (longest(false).unwrap_or_default(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Direction, LinePattern, MouseholeMode};

    /// A vertical line of `text` between two boxes that leave no room beside it.
    fn boxed_in(text: &str) -> (Vec<LineGeom>, Vec<Rect>) {
        let view = ViewLine {
            relation: RelationId(1),
            a: ViewEnd::Open,
            b: ViewEnd::Open,
            direction: Direction::Out,
            text: text.to_owned(),
            style: LineStyle::Round12,
            short: String::new(),
            bundle: Vec::new(),
            pattern: LinePattern::Solid,
            color: None,
            mousehole: MouseholeMode::Automatic,
            look: None,
        };
        let points = vec![Pos::new(100.0, 0.0), Pos::new(100.0, 60.0)];
        let line = build_line(&view, LineKind::Routed, points, None, None, None);
        let boxes = vec![
            Rect::from_min_size(Pos::new(0.0, -50.0), 89.0, 160.0),
            Rect::from_min_size(Pos::new(111.0, -50.0), 89.0, 160.0),
        ];
        (vec![line], boxes)
    }

    #[test]
    fn a_label_with_no_clear_place_becomes_a_number() {
        let (mut lines, boxes) = boxed_in("dashboard");
        let area = Rect::from_min_size(Pos::new(-100.0, -100.0), 400.0, 400.0);
        let mut legend = Vec::new();
        place_labels(&mut lines, &boxes, &[], area, true, &mut legend);
        assert_eq!(lines[0].text, "[1]");
        assert_eq!(legend, vec![("[1]".to_owned(), "dashboard".to_owned())]);
        // With shortening off the text stays, at the best place there is.
        let (mut lines, boxes) = boxed_in("dashboard");
        let mut legend = Vec::new();
        place_labels(&mut lines, &boxes, &[], area, false, &mut legend);
        assert_eq!(lines[0].text, "dashboard");
        assert!(legend.is_empty());
        // A label that already has a legend entry under its short text keeps the
        // entry, now under the number.
        let (mut lines, boxes) = boxed_in("dash");
        lines[0].full_text = "dashboard of everything".to_owned();
        let mut legend = vec![("dash".to_owned(), "dashboard of everything".to_owned())];
        place_labels(&mut lines, &boxes, &[], area, true, &mut legend);
        assert_eq!(lines[0].text, "[1]");
        assert_eq!(
            legend,
            vec![("[1]".to_owned(), "dashboard of everything".to_owned())]
        );
    }
}
