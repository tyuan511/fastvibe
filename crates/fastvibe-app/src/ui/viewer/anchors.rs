//! A thumbnail keeps its landing place only while GPUI keeps that element in the window.
use super::*;
use std::cell::Cell;

pub(in crate::ui) struct Anchor {
    item: Item,
    bounds: Cell<Option<motion::Origin>>,
    hidden: bool,
}

#[derive(Default)]
pub(in crate::ui) struct Anchors(Vec<WeakEntity<Anchor>>);

impl Anchors {
    pub(super) fn find(
        &self,
        item: &Item,
        pointer: Option<Point<Pixels>>,
        cx: &gpui_kit::App,
    ) -> Option<Entity<Anchor>> {
        self.0
            .iter()
            .filter_map(WeakEntity::upgrade)
            .filter(|a| {
                let a = a.read(cx);
                a.item.same_page(item) && a.bounds.get().is_some_and(|b| b.visible)
            })
            .max_by_key(|a| {
                pointer.is_some_and(|p| a.read(cx).bounds.get().is_some_and(|o| o.rect.contains(p)))
            })
    }
}

impl Anchor {
    pub(super) fn origin(&self, item: &Item) -> Option<motion::Origin> {
        self.bounds
            .get()
            .filter(|o| self.item.same_page(item) && o.visible)
    }
    pub(super) fn hide(anchor: &WeakEntity<Self>, hidden: bool, cx: &mut gpui_kit::App) {
        let _ = anchor.update(cx, |s, cx| {
            if s.hidden != hidden {
                s.hidden = hidden;
                cx.notify();
            }
        });
    }
}

/// Forward the child's layout unchanged, including a grid tile's stretch and an image's
/// intrinsic sizing. The content mask includes ancestor scrollers and pane boundaries.
pub(in crate::ui) struct Thumbnail {
    owner: WeakEntity<App>,
    item: Item,
    key: SharedString,
    covers: bool,
    child: AnyElement,
}

impl Thumbnail {
    pub(in crate::ui) fn new(
        key: impl Into<SharedString>,
        owner: WeakEntity<App>,
        item: Item,
        covers: bool,
        child: impl IntoElement,
    ) -> Self {
        Self {
            key: key.into(),
            owner,
            item,
            covers,
            child: child.into_any_element(),
        }
    }
}

impl IntoElement for Thumbnail {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Thumbnail {
    type RequestLayoutState = Entity<Anchor>;
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        Some(self.key.clone().into())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> (LayoutId, Entity<Anchor>) {
        let anchor = w.use_keyed_state("viewer-anchor", cx, |_, cx| {
            let weak = cx.weak_entity();
            let _ = self.owner.update(cx, |s, _| {
                s.media_anchors.0.retain(|a| a.upgrade().is_some());
                s.media_anchors.0.push(weak);
            });
            Anchor {
                item: self.item.clone(),
                bounds: Cell::default(),
                hidden: false,
            }
        });
        if !anchor.read(cx).item.same_page(&self.item) {
            anchor.update(cx, |s, _| {
                s.item = self.item.clone();
                s.hidden = false;
                s.bounds.set(None);
            });
        }
        (self.child.request_layout(w, cx), anchor)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        anchor: &mut Entity<Anchor>,
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        let rect = motion::Rect::from_bounds(bounds);
        let mask = motion::Rect::from_bounds(w.content_mask().bounds);
        anchor.read(cx).bounds.set(Some(motion::Origin {
            rect,
            covers: self.covers,
            visible: rect.half_visible(mask),
        }));
        self.child.prepaint(w, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        anchor: &mut Entity<Anchor>,
        _: &mut (),
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        if !anchor.read(cx).hidden {
            self.child.paint(w, cx);
        }
    }
}
