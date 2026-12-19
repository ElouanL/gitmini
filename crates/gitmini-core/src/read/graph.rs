//! Attribution of the lans: pure function. Ownership of the lanes
//!
//! No gix or residency dependents: the only input is a sequence of `(key, parents)` lines in the order
//! The key identifies a commit (node index in the index, or tag in the tests).
//!
//! Deviations from pseudo-code of (see report):
//! - **column 0 reserved for HEAD**: `LaneState::new(Some(head))` expects commit from HEAD in column 0 without y
//!   draw a line until it appears ("the line of HEAD occupies column 0" even when another
//!   branch has a more recent commit);
//! - **Left priority**: when the first parent is already expected in a column to the right of the node, it is
//!   the other lane that flows into the column of the node (the trunk of HEAD does not drift to the right);
//! - **continuity of lines**: an already active column that receives a low edge (parent expected in a column)
//!   existing) also keeps its vertical segment low;
//! - **pointed by the lane**: the link stash → base remains dotted on all intermediate lines.

/// Identity of a commit for the algorithm (node index in `GraphIndex`).
pub type Key = u32;
/// Free column / no key.
pub const NONE: Key = u32::MAX;
/// Number of rotating colors.
pub const COLOR_COUNT: u8 = 8;
/// A checkpoint of `LaneState` every 512 lines.
pub const CHECKPOINT_INTERVAL: usize = 512;

/// `GraphRow.edges`: bit 0 = low half.
pub const FLAG_BOTTOM: u32 = 1;
/// `GraphRow.edges`: bit 1 = dotted.
pub const FLAG_DASHED: u32 = 2;

/// Attribution status: `lanes[i]` is the key to the commit **expected** in column `i` (`NONE` = free).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaneState {
    lanes: Vec<Key>,
    colors: Vec<u8>,
    /// The column is drawn in dotted (link stash → base).
    dashed: Vec<bool>,
    next_color: u8,
    /// Column 0 is waiting for HEAD but no lines are drawn.
    head_pending: bool,
}

impl LaneState {
    /// Initial condition. With `head`, column 0 is reserved for it (color 0).
    pub fn new(head: Option<Key>) -> Self {
        match head {
            Some(h) => Self {
                lanes: vec![h],
                colors: vec![0],
                dashed: vec![false],
                next_color: 1,
                head_pending: true,
            },
            None => Self::default(),
        }
    }

    /// Number of columns currently occupied or intercalated (after compaction).
    pub fn width(&self) -> usize {
        self.lanes.len()
    }

    /// Expected keys per column (`NONE` = free).
    pub fn lanes(&self) -> &[Key] {
        &self.lanes
    }

    /// Approximate memory of a checkpoint (for measurements).
    pub fn heap_bytes(&self) -> usize {
        self.lanes.capacity() * 4 + self.colors.capacity() + self.dashed.capacity()
    }

    fn alloc_color(&mut self) -> u8 {
        let c = self.next_color;
        self.next_color = (c + 1) % COLOR_COUNT;
        c
    }

    fn first_free(&mut self) -> usize {
        match self.lanes.iter().position(|&k| k == NONE) {
            Some(i) => i,
            None => self.push_column(),
        }
    }

    fn first_free_right_of(&mut self, lane: usize) -> usize {
        match self.lanes.iter().skip(lane + 1).position(|&k| k == NONE) {
            Some(i) => lane + 1 + i,
            None => self.push_column(),
        }
    }

    fn push_column(&mut self) -> usize {
        self.lanes.push(NONE);
        self.colors.push(0);
        self.dashed.push(false);
        self.lanes.len() - 1
    }
}

/// Segment drawn in a line (half high or low).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub from: u16,
    pub to: u16,
    pub color: u8,
    /// Half bass (if not half high).
    pub bottom: bool,
    pub dashed: bool,
}

impl Edge {
    /// A half-low segment from column `from` to column `to`.
    fn low(from: usize, to: usize, color: u8, dashed: bool) -> Self {
        Self {
            from: from as u16,
            to: to as u16,
            color,
            bottom: true,
            dashed,
        }
    }

    pub fn flags(&self) -> u32 {
        (if self.bottom { FLAG_BOTTOM } else { 0 }) | (if self.dashed { FLAG_DASHED } else { 0 })
    }

    /// Add `[fromLane, toLane, color, flags]` to a flattened list (`GraphRow.edges`).
    pub fn push_flat(&self, out: &mut Vec<u32>) {
        out.extend_from_slice(&[
            self.from as u32,
            self.to as u32,
            self.color as u32,
            self.flags(),
        ]);
    }
}

/// Result of `advance` (without edges).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub lane: u16,
    pub color: u8,
    /// Number of columns affected by the line (node, edges, lans that cross).
    pub width: u16,
}

/// A calculated line, with its edges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowLayout {
    pub lane: u16,
    pub color: u8,
    pub width: u16,
    pub edges: Vec<Edge>,
    pub is_merge: bool,
}

impl RowLayout {
    pub fn flat_edges(&self) -> Vec<u32> {
        let mut v = Vec::with_capacity(self.edges.len() * 4);
        for e in &self.edges {
            e.push_flat(&mut v);
        }
        v
    }
}

/// What `advance` settles about the row it places, shared by its steps.
struct Placement {
    key: Key,
    lane: usize,
    color: u8,
    /// Columns there were before the row: a column pushed for a new tip is not an incoming one.
    entry_len: usize,
    was_pending: bool,
    dashed: bool,
}

/// Where the segments of a row go: nowhere when only the lane and the color are wanted (index construction).
struct Sink<'a>(Option<&'a mut Vec<Edge>>);

impl Sink<'_> {
    fn push(&mut self, edge: Edge) {
        if let Some(out) = self.0.as_deref_mut() {
            out.push(edge);
        }
    }

    fn out(&mut self) -> Option<&mut Vec<Edge>> {
        self.0.as_deref_mut()
    }
}

/// A short list of columns: the first eight inline, the rest on the heap (only an octopus merge gets there).
struct Allocated {
    inline: [usize; 8],
    len: usize,
    extra: Vec<usize>,
}

impl Allocated {
    fn new() -> Self {
        Self {
            inline: [usize::MAX; 8],
            len: 0,
            extra: Vec::new(),
        }
    }

    fn note(&mut self, column: usize) {
        if self.len < self.inline.len() {
            self.inline[self.len] = column;
            self.len += 1;
        } else {
            self.extra.push(column);
        }
    }

    fn contains(&self, column: usize) -> bool {
        self.inline[..self.len].contains(&column) || self.extra.contains(&column)
    }
}

/// The columns a row has been connected to by its parents.
struct Linked {
    /// Columns reached by a low segment from the node.
    bottom_to: Vec<usize>,
    /// Columns given to parents that no column awaited: not drawn again as crossing lanes.
    allocated: Allocated,
}

impl LaneState {
    /// Step 1, the column of the commit: the leftmost column that awaits it, if not the first free column (new tip).
    /// Also tells whether a column awaited it.
    fn place(&mut self, key: Key) -> (usize, bool) {
        if let Some(i) = self.lanes.iter().position(|&k| k == key) {
            return (i, true);
        }
        let i = self.first_free();
        let c = self.alloc_color();
        self.colors[i] = c;
        self.dashed[i] = false;
        (i, false)
    }

    /// Step 2, incoming edges (half high). Column 0 "on hold" has no line above it yet.
    fn push_incoming(&self, row: &Placement, out: &mut Vec<Edge>) {
        for i in 0..row.entry_len {
            if self.lanes[i] == NONE || (row.was_pending && i == 0) {
                continue;
            }
            let target = if self.lanes[i] == row.key {
                row.lane
            } else {
                i
            };
            out.push(Edge {
                from: i as u16,
                to: target as u16,
                color: self.colors[i],
                bottom: false,
                dashed: self.dashed[i],
            });
        }
    }

    /// The other columns that were waiting for this commit are released (one key is in practice only one column).
    fn release_duplicates(&mut self, row: &Placement) {
        for i in row.lane + 1..row.entry_len {
            if self.lanes[i] == row.key {
                self.lanes[i] = NONE;
            }
        }
    }

    /// The column is free and drawn plain again.
    fn release(&mut self, column: usize) {
        self.lanes[column] = NONE;
        self.dashed[column] = false;
    }

    /// Step 3, the parents (half low).
    fn link_parents(&mut self, row: &Placement, parents: &[Key], sink: &mut Sink<'_>) -> Linked {
        let mut linked = Linked {
            bottom_to: Vec::new(),
            allocated: Allocated::new(),
        };
        let Some((&first, others)) = parents.split_first() else {
            self.release(row.lane);
            return linked;
        };
        let column = self.link_first_parent(row, first, sink);
        linked.bottom_to.push(column);
        for &p in others {
            self.link_other_parent(row, p, &mut linked, sink);
        }
        linked
    }

    /// The first parent, and the column its segment reaches.
    fn link_first_parent(&mut self, row: &Placement, p0: Key, sink: &mut Sink<'_>) -> usize {
        let lane = row.lane;
        match self.lanes.iter().position(|&k| k == p0) {
            // already expected in a column to the left: the node lane flows there (priority left)
            Some(j) if j < lane => {
                self.release(lane);
                sink.push(Edge::low(lane, j, self.colors[j], row.dashed));
                if row.was_pending && j == 0 {
                    self.head_pending = false;
                }
                j
            }
            // already expected in a column to the right: the node keeps it and the other lane flows into it
            Some(j) if j > lane => {
                self.lanes[lane] = p0;
                self.dashed[lane] = row.dashed;
                sink.push(Edge::low(lane, lane, row.color, row.dashed));
                sink.push(Edge::low(j, lane, self.colors[j], self.dashed[j]));
                self.release(j);
                lane
            }
            _ => {
                self.lanes[lane] = p0;
                self.dashed[lane] = row.dashed;
                sink.push(Edge::low(lane, lane, row.color, row.dashed));
                lane
            }
        }
    }

    /// A parent after the first: connected to the column that already awaits it, else to a new column right of the
    /// node.
    fn link_other_parent(
        &mut self,
        row: &Placement,
        p: Key,
        linked: &mut Linked,
        sink: &mut Sink<'_>,
    ) {
        if let Some(j) = self.lanes.iter().position(|&k| k == p) {
            if !linked.bottom_to.contains(&j) {
                sink.push(Edge::low(row.lane, j, self.colors[j], row.dashed));
                linked.bottom_to.push(j);
                if row.was_pending && j == 0 {
                    self.head_pending = false;
                }
            }
            return;
        }
        let j = self.first_free_right_of(row.lane);
        self.lanes[j] = p;
        let c = self.alloc_color();
        self.colors[j] = c;
        self.dashed[j] = row.dashed;
        linked.allocated.note(j);
        sink.push(Edge::low(row.lane, j, c, row.dashed));
        linked.bottom_to.push(j);
    }

    /// Step 4, the lanes that cross the row (half low): active and drawn before the row, with no node or merge here.
    fn push_crossing(&self, row: &Placement, allocated: &Allocated, out: &mut Vec<Edge>) {
        for i in 0..row.entry_len {
            let skipped = i == row.lane
                || (row.was_pending && i == 0)
                || self.lanes[i] == NONE
                || self.lanes[i] == row.key
                || allocated.contains(i);
            if !skipped {
                out.push(Edge::low(i, i, self.colors[i], self.dashed[i]));
            }
        }
    }

    /// Step 5, compaction: only the free columns are removed, from the end.
    fn compact(&mut self) {
        while self.lanes.last() == Some(&NONE) {
            self.lanes.pop();
            self.colors.pop();
            self.dashed.pop();
        }
    }
}

/// Place a commit and move the state of a line forward.
///
/// `parents`: parents' keys in git order (1st parent first). `dashed`: the links to parents are in
/// Dotted ( pseudo-commit of the stash ). `edges` : receives the segments of the line ( `None` to calculate only
/// lane / color: this is the case with the construction of the index).
pub fn advance(
    state: &mut LaneState,
    key: Key,
    parents: &[Key],
    dashed: bool,
    edges: Option<&mut Vec<Edge>>,
) -> Placed {
    let entry_len = state.lanes.len();
    let was_pending = state.head_pending;
    let (lane, awaited) = state.place(key);
    let row = Placement {
        key,
        lane,
        color: state.colors[lane],
        entry_len,
        was_pending,
        dashed,
    };
    let mut sink = Sink(edges);
    if let Some(out) = sink.out() {
        state.push_incoming(&row, out);
    }
    if awaited {
        state.release_duplicates(&row);
    }
    let linked = state.link_parents(&row, parents, &mut sink);
    // commit HEAD appeared in column 0: the reservation is consumed
    if was_pending && lane == 0 {
        state.head_pending = false;
    }
    if let Some(out) = sink.out() {
        state.push_crossing(&row, &linked.allocated, out);
    }
    let width = state.lanes.len().max(lane + 1);
    state.compact();
    Placed {
        lane: lane as u16,
        color: row.color,
        width: width.min(u16::MAX as usize) as u16,
    }
}

/// `advance` with edges.
pub fn layout_row(state: &mut LaneState, key: Key, parents: &[Key], dashed: bool) -> RowLayout {
    let mut edges = Vec::with_capacity(4 + parents.len());
    let p = advance(state, key, parents, dashed, Some(&mut edges));
    RowLayout {
        lane: p.lane,
        color: p.color,
        width: p.width,
        edges,
        is_merge: parents.len() >= 2,
    }
}

/// Full calculation input line (tests, benches).
#[derive(Debug, Clone)]
pub struct RowSpec {
    pub key: Key,
    pub parents: Vec<Key>,
    pub dashed: bool,
}

/// Calculates all lines from line 0; also returns checkpoints (one every 512 lines, the
/// First being the initial state).
pub fn layout_all(rows: &[RowSpec], head: Option<Key>) -> (Vec<RowLayout>, Vec<LaneState>) {
    let mut state = LaneState::new(head);
    let mut out = Vec::with_capacity(rows.len());
    let mut checkpoints = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if i.is_multiple_of(CHECKPOINT_INTERVAL) {
            checkpoints.push(state.clone());
        }
        out.push(layout_row(&mut state, r.key, &r.parents, r.dashed));
    }
    (out, checkpoints)
}

/// Calculates the lines `start..start + len` by leaving the checkpoint that precedes `start` (not more than 511 lines)
/// replayed without storing anything).
pub fn layout_from_checkpoint(
    rows: &[RowSpec],
    checkpoints: &[LaneState],
    start: usize,
    len: usize,
) -> Vec<RowLayout> {
    let cp = start / CHECKPOINT_INTERVAL;
    let mut state = checkpoints[cp].clone();
    let mut out = Vec::with_capacity(len);
    let end = (start + len).min(rows.len());
    for (i, r) in rows
        .iter()
        .enumerate()
        .take(end)
        .skip(cp * CHECKPOINT_INTERVAL)
    {
        let l = layout_row(&mut state, r.key, &r.parents, r.dashed);
        if i >= start {
            out.push(l);
        }
    }
    out
}

/// Text serialization of a line for goldens:
/// `a1b2c3d lane=2 color=3 edges=[↑2→2 c3, ↓2→0 c1 ~]` (`↑` half high, `↓` half low, `~` dotted).
pub fn format_row(label: &str, row: &RowLayout) -> String {
    let edges: Vec<String> = row
        .edges
        .iter()
        .map(|e| {
            format!(
                "{}{}→{} c{}{}",
                if e.bottom { "↓" } else { "↑" },
                e.from,
                e.to,
                e.color,
                if e.dashed { " ~" } else { "" }
            )
        })
        .collect();
    format!(
        "{label} lane={} color={} edges=[{}]",
        row.lane,
        row.color,
        edges.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs(rows: &[(Key, &[Key])]) -> Vec<RowSpec> {
        rows.iter()
            .map(|(k, p)| RowSpec {
                key: *k,
                parents: p.to_vec(),
                dashed: false,
            })
            .collect()
    }

    #[test]
    fn linear_stays_in_column_zero() {
        let rows = specs(&[(1, &[2]), (2, &[3]), (3, &[])]);
        let (l, _) = layout_all(&rows, Some(1));
        assert!(l.iter().all(|r| r.lane == 0 && r.color == 0));
        assert_eq!(
            l[0].edges,
            vec![Edge {
                from: 0,
                to: 0,
                color: 0,
                bottom: true,
                dashed: false
            }]
        );
        assert_eq!(
            l[2].edges,
            vec![Edge {
                from: 0,
                to: 0,
                color: 0,
                bottom: false,
                dashed: false
            }]
        );
    }

    #[test]
    fn head_lane_is_reserved_even_when_another_tip_is_newer() {
        // 10 (feature, more recent) → 3 ; 2 (HEAD) → 3
        let rows = specs(&[(10, &[3]), (2, &[3]), (3, &[])]);
        let (l, _) = layout_all(&rows, Some(2));
        assert_eq!(l[0].lane, 1, "the most recent tip does not take column 0");
        assert_eq!(l[1].lane, 0, "HEAD is in column 0");
        // no line drawn in column 0 above of HEAD
        assert!(l[0].edges.iter().all(|e| e.bottom || e.from != 0));
        assert!(l[1].edges.iter().all(|e| e.bottom || e.from != 0));
    }

    #[test]
    fn dashed_flag_is_carried_on_the_lane() {
        // stash 9 → base 5, with a commit 7 between the two in the HEAD lane
        let mut rows = specs(&[(1, &[7]), (9, &[5]), (7, &[5]), (5, &[])]);
        rows[1].dashed = true;
        let (l, _) = layout_all(&rows, Some(1));
        // the link of the stash to its base remains dotted on its lane, then when it flows into column 0
        assert!(
            l[1].edges
                .iter()
                .any(|e| e.bottom && e.dashed && e.from == 1 && e.to == 1)
        );
        assert!(
            l[2].edges
                .iter()
                .any(|e| e.bottom && e.dashed && e.from == 1 && e.to == 0)
        );
        assert!(
            l[2].edges
                .iter()
                .any(|e| e.bottom && !e.dashed && e.from == 0 && e.to == 0)
        );
    }
}
