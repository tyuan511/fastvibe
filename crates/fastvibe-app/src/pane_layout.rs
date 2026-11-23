//! A window's persistent split arrangement. Slot IDs identify independently owned
//! session views. Computing a narrower viewport never removes a slot from the tree.
use serde::{Deserialize, Deserializer, Serialize, de};
use std::collections::HashSet;
use uuid::Uuid;

pub const MAX_PANES: usize = 9;
pub const MIN_PANE_WIDTH: f32 = 360.;
pub const MIN_PANE_HEIGHT: f32 = 240.;
pub const DIVIDER_WIDTH: f32 = 8.;
const ROUNDING: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitAxis {
    /// Panes are arranged left to right.
    Horizontal,
    /// Panes are arranged top to bottom.
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitSide {
    Left,
    Right,
    Above,
    Below,
}

impl SplitSide {
    fn axis(self) -> SplitAxis {
        match self {
            Self::Left | Self::Right => SplitAxis::Horizontal,
            Self::Above | Self::Below => SplitAxis::Vertical,
        }
    }

    fn before(self) -> bool {
        matches!(self, Self::Left | Self::Above)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragTarget {
    Center(Uuid),
    Edge { pane: Uuid, side: SplitSide },
    Outer(SplitSide),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropHit {
    pub target: DragTarget,
    /// Preview in the same coordinate system as PaneGeometry::panes.
    pub rect: PaneRect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitError {
    UnknownPane,
    DuplicateId,
    InvalidDrop,
    PaneLimit,
    NoRoom,
}

impl std::fmt::Display for SplitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnknownPane => "窗格已关闭",
            Self::DuplicateId => "窗格标识已存在",
            Self::InvalidDrop => "无法移动到此位置",
            Self::PaneLimit => "最多可打开 9 个窗格",
            Self::NoRoom => "窗口空间不足",
        })
    }
}
impl std::error::Error for SplitError {}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PaneRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl PaneRect {
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    fn edge_band(self, x: f32, y: f32) -> Option<SplitSide> {
        if x < self.x + 24. {
            Some(SplitSide::Left)
        } else if x >= self.x + self.width - 24. {
            Some(SplitSide::Right)
        } else if y < self.y + 24. {
            Some(SplitSide::Above)
        } else if y >= self.y + self.height - 24. {
            Some(SplitSide::Below)
        } else {
            None
        }
    }

    fn edge_region(self, side: SplitSide, fraction: f32) -> Self {
        let axis = side.axis();
        let total = self.length(axis);
        let size = total * fraction;
        self.slice(axis, if side.before() { 0. } else { total - size }, size)
    }

    fn length(self, axis: SplitAxis) -> f32 {
        match axis {
            SplitAxis::Horizontal => self.width,
            SplitAxis::Vertical => self.height,
        }
    }

    fn slice(self, axis: SplitAxis, offset: f32, length: f32) -> Self {
        match axis {
            SplitAxis::Horizontal => Self {
                x: self.x + offset,
                width: length,
                ..self
            },
            SplitAxis::Vertical => Self {
                y: self.y + offset,
                height: length,
                ..self
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    pub split: Uuid,
    /// Immediate neighbors in the projected split. Either can be a child split.
    pub before: Uuid,
    pub after: Uuid,
    pub axis: SplitAxis,
    pub rect: PaneRect,
}

#[derive(Clone, Debug, Default)]
pub struct PaneGeometry {
    pub panes: Vec<(Uuid, PaneRect)>,
    pub dividers: Vec<Divider>,
    groups: Vec<SizedGroup>,
}

#[derive(Clone, Debug)]
struct SizedGroup {
    split: Uuid,
    axis: SplitAxis,
    children: Vec<SizedChild>,
}

#[derive(Clone, Copy, Debug)]
struct SizedChild {
    id: Uuid,
    minimum: f32,
    length: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Node {
    id: Uuid,
    share: f32,
    #[serde(flatten)]
    kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Kind {
    Pane,
    Split {
        axis: SplitAxis,
        children: Vec<Node>,
    },
}

impl Node {
    fn pane(id: Uuid) -> Self {
        Self {
            id,
            share: 1.,
            kind: Kind::Pane,
        }
    }

    fn slots(&self, out: &mut Vec<Uuid>) {
        match &self.kind {
            Kind::Pane => out.push(self.id),
            Kind::Split { children, .. } => {
                for child in children {
                    child.slots(out);
                }
            }
        }
    }

    fn find_mut(&mut self, id: Uuid) -> Option<&mut Self> {
        if self.id == id {
            return Some(self);
        }
        match &mut self.kind {
            Kind::Pane => None,
            Kind::Split { children, .. } => children.iter_mut().find_map(|c| c.find_mut(id)),
        }
    }

    fn contains(&self, id: Uuid) -> bool {
        self.id == id
            || match &self.kind {
                Kind::Pane => false,
                Kind::Split { children, .. } => children.iter().any(|child| child.contains(id)),
            }
    }

    fn validate(&self, depth: usize, ids: &mut HashSet<Uuid>) -> Result<(), &'static str> {
        if depth > MAX_PANES || !self.share.is_finite() || self.share <= 0. || !ids.insert(self.id)
        {
            return Err("Invalid pane layout node");
        }
        if let Kind::Split { children, .. } = &self.kind {
            if children.is_empty() || children.len() > MAX_PANES {
                return Err("Invalid split children");
            }
            for child in children {
                child.validate(depth + 1, ids)?;
            }
        }
        Ok(())
    }

    // Unary branches disappear after a close. Combining adjacent branches on
    // the same axis retains each descendant's original fraction of the parent.
    fn normalize(mut self) -> Self {
        if let Kind::Split { axis, children } = self.kind {
            let mut children = children
                .into_iter()
                .map(Node::normalize)
                .collect::<Vec<_>>();
            normalize_shares(&mut children);
            let mut flat = Vec::new();
            for child in children {
                match child.kind {
                    Kind::Split {
                        axis: inner,
                        children,
                    } if axis == inner => {
                        flat.extend(children.into_iter().map(|mut c| {
                            c.share = (c.share * child.share).max(f32::MIN_POSITIVE);
                            c
                        }));
                    }
                    _ => flat.push(child),
                }
            }
            if flat.len() == 1 {
                let mut only = flat.remove(0);
                only.share = self.share;
                return only;
            }
            self.kind = Kind::Split {
                axis,
                children: flat,
            };
        }
        self
    }

    fn aligned_path(&self, pane: Uuid, direction: SplitAxis) -> Option<bool> {
        match &self.kind {
            Kind::Pane => (self.id == pane).then_some(true),
            Kind::Split { axis, children } => children
                .iter()
                .find_map(|c| c.aligned_path(pane, direction))
                .map(|aligned| aligned && *axis == direction),
        }
    }

    fn swap_slots(&mut self, a: Uuid, b: Uuid) {
        match &mut self.kind {
            Kind::Pane if self.id == a => self.id = b,
            Kind::Pane if self.id == b => self.id = a,
            Kind::Pane => {}
            Kind::Split { children, .. } => {
                for child in children {
                    child.swap_slots(a, b);
                }
            }
        }
    }

    fn split_leaf(&mut self, id: Uuid, slot: Uuid, side: SplitSide) -> bool {
        let direction = side.axis();
        match &mut self.kind {
            Kind::Pane if self.id == id => {
                let mut existing = Node::pane(id);
                existing.share = 0.5;
                let mut new = Node::pane(slot);
                new.share = 0.5;
                self.id = Uuid::new_v4();
                let children = if side.before() {
                    vec![new, existing]
                } else {
                    vec![existing, new]
                };
                self.kind = Kind::Split {
                    axis: direction,
                    children,
                };
                true
            }
            Kind::Pane => false,
            Kind::Split { axis, children } => {
                if *axis == direction
                    && let Some(index) = children
                        .iter()
                        .position(|c| c.id == id && matches!(c.kind, Kind::Pane))
                {
                    children[index].share = (children[index].share * 0.5).max(f32::MIN_POSITIVE);
                    let mut new = Node::pane(slot);
                    new.share = children[index].share;
                    children.insert(index + usize::from(!side.before()), new);
                    true
                } else {
                    children.iter_mut().any(|c| c.split_leaf(id, slot, side))
                }
            }
        }
    }

    fn projected(&self, keep: &impl Fn(Uuid) -> bool) -> Option<Self> {
        let kind = match &self.kind {
            Kind::Pane if keep(self.id) => Kind::Pane,
            Kind::Pane => return None,
            Kind::Split { axis, children } => {
                let children: Vec<_> = children.iter().filter_map(|c| c.projected(keep)).collect();
                if children.is_empty() {
                    return None;
                }
                Kind::Split {
                    axis: *axis,
                    children,
                }
            }
        };
        Some(Self {
            id: self.id,
            share: self.share,
            kind,
        })
    }

    fn minimum(&self, leaf: &impl Fn(Uuid) -> Option<Minimum>) -> Option<Minimum> {
        match &self.kind {
            Kind::Pane => leaf(self.id),
            Kind::Split { axis, children } => children
                .iter()
                .filter_map(|c| c.minimum(leaf))
                .reduce(|a, b| a.join(b, *axis)),
        }
    }

    fn centers(&self, rect: PaneRect, out: &mut Vec<(f32, f32)>) {
        match &self.kind {
            Kind::Pane => out.push((rect.x + rect.width / 2., rect.y + rect.height / 2.)),
            Kind::Split { axis, children } => {
                let mut offset = 0.;
                for child in children {
                    let length = rect.length(*axis) * child.share;
                    child.centers(rect.slice(*axis, offset, length), out);
                    offset += length;
                }
            }
        }
    }

    fn arrange(&self, rect: PaneRect, out: &mut PaneGeometry) {
        let Kind::Split { axis, children } = &self.kind else {
            out.panes.push((self.id, rect));
            return;
        };
        if children.len() == 1 {
            children[0].arrange(rect, out);
            return;
        }
        let available = (rect.length(*axis) - DIVIDER_WIDTH * (children.len() - 1) as f32).max(0.);
        let minima: Vec<_> = children
            .iter()
            .map(|c| c.minimum(&|_| Some(Minimum::PANE)).unwrap().length(*axis))
            .collect();
        let lengths = allocate(available, children, &minima);
        let mut offset = 0.;
        let mut sized = Vec::with_capacity(children.len());
        for (index, child) in children.iter().enumerate() {
            let length = lengths[index];
            child.arrange(rect.slice(*axis, offset, length), out);
            sized.push(SizedChild {
                id: child.id,
                minimum: minima[index],
                length,
            });
            offset += length;
            if let Some(next) = children.get(index + 1) {
                out.dividers.push(Divider {
                    split: self.id,
                    before: child.id,
                    after: next.id,
                    axis: *axis,
                    rect: rect.slice(*axis, offset, DIVIDER_WIDTH),
                });
                offset += DIVIDER_WIDTH;
            }
        }
        out.groups.push(SizedGroup {
            split: self.id,
            axis: *axis,
            children: sized,
        });
    }
}

fn normalize_shares(children: &mut [Node]) {
    let sum: f64 = children.iter().map(|c| f64::from(c.share)).sum();
    for child in children {
        child.share = ((f64::from(child.share) / sum) as f32).max(f32::MIN_POSITIVE);
    }
}

#[derive(Clone, Copy, Debug)]
struct Minimum {
    width: f32,
    height: f32,
}
impl Minimum {
    const PANE: Self = Self {
        width: MIN_PANE_WIDTH,
        height: MIN_PANE_HEIGHT,
    };
    fn join(self, b: Self, axis: SplitAxis) -> Self {
        match axis {
            SplitAxis::Horizontal => Self {
                width: self.width + b.width + DIVIDER_WIDTH,
                height: self.height.max(b.height),
            },
            SplitAxis::Vertical => Self {
                width: self.width.max(b.width),
                height: self.height + b.height + DIVIDER_WIDTH,
            },
        }
    }
    fn length(self, axis: SplitAxis) -> f32 {
        match axis {
            SplitAxis::Horizontal => self.width,
            SplitAxis::Vertical => self.height,
        }
    }
    fn fits(self, width: f32, height: f32) -> bool {
        width.is_finite()
            && height.is_finite()
            && self.width <= width + ROUNDING
            && self.height <= height + ROUNDING
    }
}

// Once a child reaches its minimum, distribute the remaining available length
// across its flexible siblings in the original proportions.
fn allocate(available: f32, children: &[Node], minima: &[f32]) -> Vec<f32> {
    let minimum: f32 = minima.iter().sum();
    if available <= minimum {
        return minima.iter().map(|m| m * available / minimum).collect();
    }
    let mut lengths = vec![0.; children.len()];
    let mut remaining = available;
    loop {
        let weight: f64 = children
            .iter()
            .zip(&lengths)
            .filter(|(_, n)| **n == 0.)
            .map(|(c, _)| f64::from(c.share))
            .sum();
        if weight == 0. {
            break;
        }
        let before = remaining;
        for (i, c) in children.iter().enumerate() {
            if lengths[i] == 0.
                && f64::from(before) * f64::from(c.share) / weight < f64::from(minima[i])
            {
                lengths[i] = minima[i];
                remaining -= minima[i];
            }
        }
        if before == remaining {
            for (i, c) in children.iter().enumerate() {
                if lengths[i] == 0. {
                    lengths[i] = (f64::from(remaining) * f64::from(c.share) / weight) as f32;
                }
            }
            break;
        }
    }
    lengths
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PaneLayout {
    root: Node,
    focused: Uuid,
}

impl Default for PaneLayout {
    fn default() -> Self {
        Self {
            root: Node::pane(Uuid::nil()),
            focused: Uuid::nil(),
        }
    }
}

impl<'de> Deserialize<'de> for PaneLayout {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Saved {
            root: Node,
            #[serde(default)]
            focused: Option<Uuid>,
        }
        let saved = Saved::deserialize(deserializer)?;
        saved
            .root
            .validate(0, &mut HashSet::new())
            .map_err(de::Error::custom)?;
        let mut root = saved.root.normalize();
        root.share = 1.;
        let mut slots = Vec::new();
        root.slots(&mut slots);
        if slots.len() > MAX_PANES {
            return Err(de::Error::custom("Too many panes"));
        }
        let focused = saved
            .focused
            .filter(|id| slots.contains(id))
            .unwrap_or(slots[0]);
        Ok(Self { root, focused })
    }
}

impl PaneLayout {
    pub fn focused(&self) -> Uuid {
        self.focused
    }
    /// Returns true when the slot exists, including when it already had focus.
    pub fn focus(&mut self, id: Uuid) -> bool {
        if self.slots().contains(&id) {
            self.focused = id;
            true
        } else {
            false
        }
    }
    /// Depth-first display order, including panes temporarily hidden for lack of room.
    pub fn slots(&self) -> Vec<Uuid> {
        let mut ids = Vec::new();
        self.root.slots(&mut ids);
        ids
    }

    pub fn can_split(
        &self,
        target: Uuid,
        side: SplitSide,
        width: f32,
        height: f32,
    ) -> Result<(), SplitError> {
        let ids = self.slots();
        if !ids.contains(&target) {
            return Err(SplitError::UnknownPane);
        }
        if ids.len() >= MAX_PANES {
            return Err(SplitError::PaneLimit);
        }
        let needed = self
            .root
            .minimum(&|id| {
                Some(if id == target {
                    Minimum::PANE.join(Minimum::PANE, side.axis())
                } else {
                    Minimum::PANE
                })
            })
            .unwrap();
        needed
            .fits(width, height)
            .then_some(())
            .ok_or(SplitError::NoRoom)
    }

    pub fn split(
        &mut self,
        target: Uuid,
        new_slot: Uuid,
        side: SplitSide,
        width: f32,
        height: f32,
    ) -> Result<(), SplitError> {
        self.can_split(target, side, width, height)?;
        if self.root.contains(new_slot) {
            return Err(SplitError::DuplicateId);
        }
        self.root.split_leaf(target, new_slot, side);
        self.focused = new_slot;
        Ok(())
    }

    /// A single remaining pane stays open. Every other pane, including the
    /// initial nil slot, can be removed. Running sessions are owned by the caller.
    pub fn close(&mut self, slot: Uuid) -> bool {
        let ids = self.slots();
        let Some(i) = ids.iter().position(|id| *id == slot) else {
            return false;
        };
        if ids.len() == 1 {
            return false;
        }
        if slot == self.focused {
            self.focused = ids[if i > 0 { i - 1 } else { 1 }];
        }
        self.root = self.root.projected(&|id| id != slot).unwrap().normalize();
        self.root.share = 1.;
        true
    }

    /// Project the layout into a logical-pixel viewport rooted at (0, 0). If the
    /// space is too small, keep the focus, then maximize the number of panes,
    /// retaining previously visible neighbors and preferring nearer panes.
    pub fn geometry(&self, width: f32, height: f32, previously_visible: &[Uuid]) -> PaneGeometry {
        let width = if width.is_finite() { width.max(0.) } else { 0. };
        let height = if height.is_finite() {
            height.max(0.)
        } else {
            0.
        };
        let rect = PaneRect {
            x: 0.,
            y: 0.,
            width,
            height,
        };
        let mut geometry = PaneGeometry::default();
        if self
            .root
            .minimum(&|_| Some(Minimum::PANE))
            .unwrap()
            .fits(width, height)
            || matches!(self.root.kind, Kind::Pane)
        {
            self.root.arrange(rect, &mut geometry);
            return geometry;
        }
        let ids = self.slots();
        let mut centers = Vec::new();
        self.root.centers(rect, &mut centers);
        let focus = ids.iter().position(|id| *id == self.focused).unwrap();
        let distance: Vec<_> = centers
            .iter()
            .map(|(x, y)| (x - centers[focus].0).hypot(y - centers[focus].1))
            .collect();
        let keep_bit = 1usize << focus;
        let old = ids.iter().enumerate().fold(0usize, |bits, (i, id)| {
            if previously_visible.contains(id) {
                bits | 1 << i
            } else {
                bits
            }
        });
        let mut best = keep_bit;
        let mut best_score = (1, (keep_bit & old).count_ones(), 0.);
        for mask in 1..1usize << ids.len() {
            if mask & keep_bit == 0 {
                continue;
            }
            let count = mask.count_ones();
            let retained = (mask & old).count_ones();
            if (count, retained) < (best_score.0, best_score.1) {
                continue;
            }
            let proximity: f32 = distance
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, d)| d)
                .sum();
            if (count, retained) == (best_score.0, best_score.1) && proximity >= best_score.2 {
                continue;
            }
            let needed = self
                .root
                .minimum(&|id| {
                    (mask & (1 << ids.iter().position(|p| *p == id).unwrap()) != 0)
                        .then_some(Minimum::PANE)
                })
                .unwrap();
            if needed.fits(width, height) {
                best = mask;
                best_score = (count, retained, proximity);
            }
        }
        let root = self
            .root
            .projected(&|id| best & (1 << ids.iter().position(|p| *p == id).unwrap()) != 0)
            .unwrap();
        root.arrange(rect, &mut geometry);
        geometry
    }

    /// Resize the adjacent pair by an incremental displacement in logical pixels.
    /// Siblings outside the current visible projection keep their saved shares.
    pub fn resize(
        &mut self,
        divider: &Divider,
        delta: f32,
        width: f32,
        height: f32,
        previously_visible: &[Uuid],
    ) -> bool {
        if !delta.is_finite() || delta == 0. {
            return false;
        }
        let geometry = self.geometry(width, height, previously_visible);
        let Some(mut group) = geometry
            .groups
            .into_iter()
            .find(|g| g.split == divider.split && g.axis == divider.axis)
        else {
            return false;
        };
        let Some(index) = group
            .children
            .windows(2)
            .position(|pair| pair[0].id == divider.before && pair[1].id == divider.after)
        else {
            return false;
        };
        let a = group.children[index];
        let b = group.children[index + 1];
        let delta = delta.clamp(
            -(a.length - a.minimum).max(0.),
            (b.length - b.minimum).max(0.),
        );
        if delta.abs() < f32::EPSILON {
            return false;
        }
        group.children[index].length += delta;
        group.children[index + 1].length -= delta;
        let total: f32 = group.children.iter().map(|c| c.length).sum();
        let Some(Node {
            kind: Kind::Split { children, .. },
            ..
        }) = self.root.find_mut(divider.split)
        else {
            return false;
        };
        let share: f32 = children
            .iter()
            .filter(|c| group.children.iter().any(|g| g.id == c.id))
            .map(|c| c.share)
            .sum();
        for c in children {
            if let Some(g) = group.children.iter().find(|g| g.id == c.id) {
                c.share = share * g.length / total;
            }
        }
        true
    }
}

impl PaneLayout {
    fn can_insert_outer(&self, side: SplitSide, width: f32, height: f32) -> Result<(), SplitError> {
        if self.slots().len() >= MAX_PANES {
            return Err(SplitError::PaneLimit);
        }
        let min = self.root.minimum(&|_| Some(Minimum::PANE)).unwrap();
        min.join(Minimum::PANE, side.axis())
            .fits(width, height)
            .then_some(())
            .ok_or(SplitError::NoRoom)
    }

    fn outer_share(&self, side: SplitSide) -> f32 {
        match &self.root.kind {
            Kind::Split { axis, children } if *axis == side.axis() => {
                1. / (children.len() + 1) as f32
            }
            _ => 0.5,
        }
    }

    /// Hit-test the panes that were actually visible when the pointer moved.
    /// A sidebar session already open in a pane uses that pane as its source.
    pub fn drop_hit(
        &self,
        source: Option<Uuid>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        previously_visible: &[Uuid],
    ) -> Option<DropHit> {
        use std::borrow::Cow;
        let geometry = self.geometry(width, height, previously_visible);
        let &(pane, rect) = geometry
            .panes
            .iter()
            .find(|(_, rect)| rect.contains(x, y))?;
        let base = if let Some(source) = source {
            if !self.slots().contains(&source) {
                return None;
            }
            let mut stripped = self.clone();
            stripped.close(source);
            Cow::Owned(stripped)
        } else {
            Cow::Borrowed(self)
        };

        // An outer edge wraps the whole layout when it would yield a different
        // split from a local edge. Test the original ancestry over the source,
        // since that leaf is absent from the speculative removal.
        let work_area = PaneRect {
            x: 0.,
            y: 0.,
            width,
            height,
        };
        let ancestry = if Some(pane) == source { self } else { &base };
        if let Some(side) = work_area.edge_band(x, y)
            && ancestry.root.aligned_path(pane, side.axis()) == Some(false)
            && base.can_insert_outer(side, width, height).is_ok()
        {
            return Some(DropHit {
                target: DragTarget::Outer(side),
                rect: work_area.edge_region(side, base.outer_share(side)),
            });
        }
        if Some(pane) == source {
            return None;
        }
        let regions = [
            (x < rect.x + rect.width / 3., SplitSide::Left),
            (x >= rect.x + 2. * rect.width / 3., SplitSide::Right),
            (y < rect.y + rect.height / 4., SplitSide::Above),
            (y >= rect.y + 3. * rect.height / 4., SplitSide::Below),
        ];
        for (inside, side) in regions {
            if inside && base.can_split(pane, side, width, height).is_ok() {
                return Some(DropHit {
                    target: DragTarget::Edge { pane, side },
                    rect: rect.edge_region(side, 0.5),
                });
            }
        }
        Some(DropHit {
            target: DragTarget::Center(pane),
            rect,
        })
    }

    /// Move a live slot without changing its identity. A center drop swaps the
    /// two positions; each running view remains attached to its original ID.
    pub fn move_pane(
        &mut self,
        source: Uuid,
        target: DragTarget,
        width: f32,
        height: f32,
    ) -> Result<(), SplitError> {
        let ids = self.slots();
        if !ids.contains(&source) {
            return Err(SplitError::UnknownPane);
        }
        if let DragTarget::Center(other) = target {
            if source == other {
                return Err(SplitError::InvalidDrop);
            }
            if !ids.contains(&other) {
                return Err(SplitError::UnknownPane);
            }
            self.root.swap_slots(source, other);
            self.focused = source;
            return Ok(());
        }
        if matches!(target,DragTarget::Edge{pane,..} if pane==source) || ids.len() == 1 {
            return Err(SplitError::InvalidDrop);
        }
        // Keep the original tree (including precise shares and focus) intact if
        // the new topology cannot fit, or if a target closed during the drag.
        let mut next = self.clone();
        next.close(source);
        next.insert_drop(source, target, width, height)?;
        *self = next;
        Ok(())
    }

    /// Place a new sidebar session. A center drop reuses the target view and
    /// returns its ID; edge drops return the newly inserted slot.
    pub fn insert_drop(
        &mut self,
        new_slot: Uuid,
        target: DragTarget,
        width: f32,
        height: f32,
    ) -> Result<Uuid, SplitError> {
        match target {
            DragTarget::Center(pane) => {
                if !self.focus(pane) {
                    return Err(SplitError::UnknownPane);
                }
                Ok(pane)
            }
            DragTarget::Edge { pane, side } => {
                self.split(pane, new_slot, side, width, height)?;
                Ok(new_slot)
            }
            DragTarget::Outer(side) => {
                self.can_insert_outer(side, width, height)?;
                if self.root.contains(new_slot) {
                    return Err(SplitError::DuplicateId);
                }
                let axis = side.axis();
                let share = self.outer_share(side);
                let mut pane = Node::pane(new_slot);
                pane.share = share;
                if let Kind::Split {
                    axis: old_axis,
                    children,
                } = &mut self.root.kind
                    && *old_axis == axis
                {
                    for child in children.iter_mut() {
                        child.share *= 1. - share;
                    }
                    if side.before() {
                        children.insert(0, pane);
                    } else {
                        children.push(pane);
                    }
                } else {
                    let mut old = std::mem::replace(&mut self.root, Node::pane(Uuid::new_v4()));
                    old.share = 1. - share;
                    let children = if side.before() {
                        vec![pane, old]
                    } else {
                        vec![old, pane]
                    };
                    self.root.kind = Kind::Split { axis, children };
                }
                self.focused = new_slot;
                Ok(new_slot)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(id: u128) -> Uuid {
        Uuid::from_u128(id)
    }
    fn ids(g: &PaneGeometry) -> Vec<Uuid> {
        g.panes.iter().map(|(id, _)| *id).collect()
    }
    fn near(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 0.01, "{actual} != {expected}");
    }

    #[test]
    fn fit_checks_both_dimensions_and_never_mutates_a_rejected_split() {
        let mut layout = PaneLayout::default();
        let initial = layout.clone();
        assert_eq!(
            layout.split(slot(0), slot(1), SplitSide::Right, 727.4, 500.),
            Err(SplitError::NoRoom)
        );
        assert_eq!(
            layout.split(slot(0), slot(1), SplitSide::Below, 360., 487.4),
            Err(SplitError::NoRoom)
        );
        assert_eq!(
            layout.split(slot(0), slot(1), SplitSide::Above, 300., 900.),
            Err(SplitError::NoRoom)
        );
        assert_eq!(
            layout.can_split(slot(0), SplitSide::Left, 728., f32::NAN),
            Err(SplitError::NoRoom)
        );
        assert_eq!(
            layout.split(slot(0), slot(0), SplitSide::Left, 1200., 800.),
            Err(SplitError::DuplicateId)
        );
        assert_eq!(
            layout.split(slot(2), slot(1), SplitSide::Left, 1200., 800.),
            Err(SplitError::UnknownPane)
        );
        assert_eq!(layout, initial);
        assert!(
            layout
                .can_split(slot(0), SplitSide::Left, 727.5, 239.5)
                .is_ok()
        );
    }

    #[test]
    fn same_axis_shares_only_the_target_fraction_and_alternating_axes_nest() {
        let mut layout = PaneLayout::default();
        layout
            .split(slot(0), slot(1), SplitSide::Right, 1600., 800.)
            .unwrap();
        layout
            .split(slot(1), slot(2), SplitSide::Left, 1600., 800.)
            .unwrap();
        layout
            .split(slot(2), slot(3), SplitSide::Above, 1600., 800.)
            .unwrap();
        assert_eq!(layout.slots(), vec![slot(0), slot(3), slot(2), slot(1)]);
        assert_eq!(layout.focused(), slot(3));
        let g = layout.geometry(1600., 800., &[]);
        let rect = |id| g.panes.iter().find(|(k, _)| *k == slot(id)).unwrap().1;
        assert_eq!(
            rect(0),
            PaneRect {
                x: 0.,
                y: 0.,
                width: 792.,
                height: 800.
            }
        );
        assert_eq!(
            rect(3),
            PaneRect {
                x: 800.,
                y: 0.,
                width: 396.,
                height: 396.
            }
        );
        assert_eq!(
            rect(2),
            PaneRect {
                x: 800.,
                y: 404.,
                width: 396.,
                height: 396.
            }
        );
        assert_eq!(
            rect(1),
            PaneRect {
                x: 1204.,
                y: 0.,
                width: 396.,
                height: 800.
            }
        );
        assert_eq!(g.dividers.len(), 3);
        let horizontal: Vec<_> = g
            .dividers
            .iter()
            .filter(|d| d.axis == SplitAxis::Horizontal)
            .collect();
        assert_eq!(horizontal.len(), 2);
        assert_eq!(horizontal[0].split, horizontal[1].split);
    }

    #[test]
    fn closing_nil_or_a_focused_leaf_promotes_siblings_and_keeps_a_focusable_last_pane() {
        let mut layout = PaneLayout::default();
        layout
            .split(slot(0), slot(1), SplitSide::Right, 1500., 900.)
            .unwrap();
        layout
            .split(slot(1), slot(2), SplitSide::Below, 1500., 900.)
            .unwrap();
        assert!(layout.close(slot(1)));
        assert_eq!(layout.focused(), slot(2));
        let g = layout.geometry(1500., 900., &[]);
        assert_eq!(g.dividers.len(), 1);
        assert_eq!(g.panes[1].1.height, 900.);
        assert!(layout.focus(slot(0)));
        assert!(layout.close(slot(0)));
        assert_eq!(layout.focused(), slot(2));
        assert_eq!(layout.slots(), vec![slot(2)]);
        assert!(!layout.close(slot(2)));
        assert!(!layout.focus(slot(0)));
        let saved = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<PaneLayout>(&saved).unwrap(), layout);
    }

    #[test]
    fn a_narrow_projection_keeps_focus_and_previous_neighbors_then_restores_every_slot() {
        let mut layout = PaneLayout::default();
        for index in 1..4 {
            layout
                .split(slot(index - 1), slot(index), SplitSide::Right, 2200., 700.)
                .unwrap();
        }
        layout.focus(slot(2));
        let before = layout.clone();
        let nearest = layout.geometry(760., 600., &[]);
        assert_eq!(ids(&nearest), vec![slot(2), slot(3)]);
        let kept = layout.geometry(760., 600., &[slot(0), slot(2)]);
        assert_eq!(ids(&kept), vec![slot(0), slot(2)]);
        assert_eq!(
            ids(&layout.geometry(350., 200., &ids(&kept))),
            vec![slot(2)]
        );
        assert_eq!(ids(&layout.geometry(2200., 700., &[])), layout.slots());
        assert_eq!(before, layout);
        let mut loaded: PaneLayout =
            serde_json::from_str(&serde_json::to_string(&before).unwrap()).unwrap();
        assert!(loaded.close(slot(2)));
        assert_eq!(loaded.focused(), slot(1));
    }

    #[test]
    fn adjacent_resize_respects_minima_and_preserves_hidden_sibling_shares() {
        let mut layout = PaneLayout::default();
        layout
            .split(slot(0), slot(1), SplitSide::Right, 1700., 800.)
            .unwrap();
        layout
            .split(slot(1), slot(2), SplitSide::Right, 1700., 800.)
            .unwrap();
        let keep = [slot(0), slot(2)];
        let full = layout.geometry(1700., 800., &[]);
        let before = full.panes[1].1.width;
        let g = layout.geometry(960., 700., &keep);
        assert_eq!(ids(&g), keep);
        assert!(layout.resize(&g.dividers[0], -2000., 960., 700., &keep));
        let resized = layout.geometry(960., 700., &keep);
        near(resized.panes[0].1.width, MIN_PANE_WIDTH);
        near(resized.panes[1].1.width, 592.);
        assert!(!layout.resize(&g.dividers[0], -10., 960., 700., &keep));
        let full = layout.geometry(1700., 800., &[]);
        near(full.panes[1].1.width, before);
        let loaded: PaneLayout =
            serde_json::from_str(&serde_json::to_string(&layout).unwrap()).unwrap();
        assert_eq!(loaded.geometry(1700., 800., &[]).panes, full.panes);
        layout.close(slot(0));
        assert!(!layout.resize(&g.dividers[0], 80., 960., 700., &keep));
    }

    #[test]
    fn nine_pane_limit_is_shared_by_visible_and_hidden_slots() {
        let mut layout = PaneLayout::default();
        for n in 1..MAX_PANES as u128 {
            layout
                .split(slot(n - 1), slot(n), SplitSide::Right, 5000., 900.)
                .unwrap();
        }
        assert_eq!(ids(&layout.geometry(450., 500., &[])).len(), 1);
        assert_eq!(
            layout.can_split(slot(0), SplitSide::Below, 5000., 900.),
            Err(SplitError::PaneLimit)
        );
        assert!(layout.close(slot(0)));
        assert!(
            layout
                .split(slot(1), slot(0), SplitSide::Below, 5000., 900.)
                .is_ok()
        );
    }

    #[test]
    fn restores_valid_focus_and_rejects_ambiguous_or_nonpositive_layout_data() {
        let mut layout = PaneLayout::default();
        layout
            .split(slot(0), slot(1), SplitSide::Below, 800., 700.)
            .unwrap();
        let mut wire = serde_json::to_value(layout).unwrap();
        wire["focused"] = serde_json::json!(slot(90));
        let loaded: PaneLayout = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(loaded.focused(), slot(0));
        let mut duplicate = wire.clone();
        duplicate["root"]["children"][1]["id"] = serde_json::json!(slot(0));
        assert!(serde_json::from_value::<PaneLayout>(duplicate).is_err());
        wire["root"]["children"][0]["share"] = serde_json::json!(0.);
        assert!(serde_json::from_value::<PaneLayout>(wire).is_err());
    }
    #[test]
    fn moving_to_the_center_swaps_live_slot_ids_and_preserves_sizes() {
        let mut layout = PaneLayout::default();
        layout
            .split(slot(0), slot(1), SplitSide::Right, 1600., 900.)
            .unwrap();
        let initial = layout.geometry(1600., 900., &[]);
        let d = initial.dividers[0];
        layout.resize(&d, 100., 1600., 900., &[]);
        let before = layout.geometry(1600., 900., &[]).panes;
        let hit = layout
            .drop_hit(Some(slot(1)), 400., 450., 1600., 900., &[])
            .unwrap();
        assert_eq!(
            hit,
            DropHit {
                target: DragTarget::Center(slot(0)),
                rect: before[0].1
            }
        );
        layout.move_pane(slot(1), hit.target, 1600., 900.).unwrap();
        assert_eq!(
            layout.geometry(1600., 900., &[]).panes,
            vec![(slot(1), before[0].1), (slot(0), before[1].1)]
        );
        assert_eq!(layout.focused(), slot(1));
        let saved = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<PaneLayout>(&saved).unwrap(), layout);
    }

    #[test]
    fn dragging_to_a_local_edge_uses_the_current_pane_for_preview() {
        let mut layout = PaneLayout::default();
        layout
            .split(slot(0), slot(1), SplitSide::Right, 1600., 900.)
            .unwrap();
        layout
            .split(slot(1), slot(2), SplitSide::Right, 1600., 900.)
            .unwrap();
        let source = slot(2);
        let before = layout.clone();
        let hit = layout
            .drop_hit(Some(source), 395., 90., 1600., 900., &[])
            .unwrap();
        assert_eq!(
            hit.target,
            DragTarget::Edge {
                pane: slot(0),
                side: SplitSide::Above
            }
        );
        assert_eq!(
            hit.rect,
            PaneRect {
                x: 0.,
                y: 0.,
                width: 792.,
                height: 450.
            }
        );
        assert_eq!(layout, before);
        layout.move_pane(source, hit.target, 1600., 900.).unwrap();
        assert_eq!(layout.slots(), vec![source, slot(0), slot(1)]);
        let g = layout.geometry(1600., 900., &[]);
        assert_eq!(g.panes[0].1.width, g.panes[1].1.width);
        assert!(g.panes[0].1.y < g.panes[1].1.y && g.panes[2].1.x > g.panes[0].1.x);
        assert_eq!(layout.focused(), source);
    }

    #[test]
    fn outer_drops_span_the_work_area_and_keep_existing_relative_shares() {
        let mut layout = PaneLayout::default();
        layout
            .split(slot(0), slot(1), SplitSide::Right, 1600., 1000.)
            .unwrap();
        layout
            .split(slot(1), slot(2), SplitSide::Below, 1600., 1000.)
            .unwrap();
        let hit = layout
            .drop_hit(None, 1598., 750., 1600., 1000., &[])
            .unwrap();
        assert_eq!(hit.target, DragTarget::Outer(SplitSide::Right));
        near(hit.rect.width, 1600. / 3.);
        near(hit.rect.x, 1600. * 2. / 3.);
        near(hit.rect.height, 1000.);
        // Only the original ancestry can identify an outer drop over its own moving pane.
        let own = layout
            .drop_hit(Some(slot(2)), 1598., 750., 1600., 1000., &[])
            .unwrap();
        assert_eq!(own.target, hit.target);
        let top = layout.drop_hit(None, 400., 2., 1600., 1000., &[]).unwrap();
        assert_eq!(top.target, DragTarget::Outer(SplitSide::Above));
        assert_eq!(
            top.rect,
            PaneRect {
                x: 0.,
                y: 0.,
                width: 1600.,
                height: 500.
            }
        );
        assert_eq!(
            layout.insert_drop(slot(3), hit.target, 1600., 1000.),
            Ok(slot(3))
        );
        let g = layout.geometry(1600., 1000., &[]);
        near(g.panes[0].1.width, 528.);
        near(g.panes[1].1.width, 528.);
        near(g.panes[3].1.width, 528.);
        assert_eq!(
            layout.insert_drop(slot(4), top.target, 1600., 1000.),
            Ok(slot(4))
        );
        assert_eq!(
            layout.geometry(1600., 1000., &[]).panes[0].1,
            PaneRect {
                x: 0.,
                y: 0.,
                width: 1600.,
                height: 496.
            }
        );
    }

    #[test]
    fn empty_sidebar_session_reuses_center_and_only_highlights_feasible_edges() {
        let mut layout = PaneLayout::default();
        let center = layout.drop_hit(None, 1., 200., 700., 400., &[]).unwrap();
        assert_eq!(center.target, DragTarget::Center(slot(0)));
        assert_eq!(
            layout.insert_drop(slot(1), center.target, 700., 400.),
            Ok(slot(0))
        );
        assert_eq!(layout.slots(), vec![slot(0)]);
        // A corner tries the horizontal edge first, then falls back to the vertical edge.
        let corner = layout.drop_hit(None, 1., 1., 700., 720., &[]).unwrap();
        assert_eq!(
            corner.target,
            DragTarget::Edge {
                pane: slot(0),
                side: SplitSide::Above
            }
        );
        layout
            .insert_drop(slot(1), corner.target, 700., 720.)
            .unwrap();
        assert!(layout.drop_hit(None, 200., 360., 700., 720., &[]).is_none());
        assert!(layout.drop_hit(None, 700., 360., 700., 720., &[]).is_none());
        assert!(
            layout
                .drop_hit(Some(slot(9)), 300., 200., 700., 720., &[])
                .is_none()
        );
        assert!(
            layout
                .drop_hit(Some(slot(1)), 300., 200., 700., 720., &[])
                .is_none()
        );
    }

    #[test]
    fn failed_or_stale_drops_leave_the_tree_and_focus_untouched() {
        let mut layout = PaneLayout::default();
        layout
            .split(slot(0), slot(1), SplitSide::Right, 1200., 700.)
            .unwrap();
        let before = layout.clone();
        let target = DragTarget::Edge {
            pane: slot(0),
            side: SplitSide::Below,
        };
        assert_eq!(
            layout.move_pane(slot(1), target, 730., 400.),
            Err(SplitError::NoRoom)
        );
        assert_eq!(
            layout.move_pane(slot(1), DragTarget::Outer(SplitSide::Above), 730., 400.),
            Err(SplitError::NoRoom)
        );
        assert_eq!(
            layout.move_pane(slot(1), DragTarget::Center(slot(7)), 1200., 700.),
            Err(SplitError::UnknownPane)
        );
        assert_eq!(
            layout.move_pane(slot(1), DragTarget::Center(slot(1)), 1200., 700.),
            Err(SplitError::InvalidDrop)
        );
        assert_eq!(
            layout.insert_drop(slot(0), DragTarget::Outer(SplitSide::Right), 1600., 700.),
            Err(SplitError::DuplicateId)
        );
        assert_eq!(before, layout);
    }

    #[test]
    fn moving_in_a_nine_pane_window_reuses_capacity_instead_of_rejecting_the_drag() {
        let mut layout = PaneLayout::default();
        for i in 1..9 {
            layout
                .split(slot(i - 1), slot(i), SplitSide::Right, 5200., 900.)
                .unwrap();
        }
        let target = DragTarget::Edge {
            pane: slot(0),
            side: SplitSide::Below,
        };
        assert_eq!(
            layout.insert_drop(slot(10), target, 5200., 900.),
            Err(SplitError::PaneLimit)
        );
        layout.move_pane(slot(8), target, 5200., 900.).unwrap();
        assert_eq!(layout.slots().len(), 9);
        assert_eq!(layout.focused(), slot(8));
    }
}
