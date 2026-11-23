use super::*;

pub(super) struct Rail {
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    anchor: Option<usize>,
    pointed: Option<usize>,
    menu: Option<usize>,
    keyboard: bool,
    on_rail: bool,
    on_menu: bool,
    timer: Option<Task<()>>,
}
impl Rail {
    pub(super) fn new(cx: &mut Context<App>) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            anchor: None,
            pointed: None,
            menu: None,
            keyboard: false,
            on_rail: false,
            on_menu: false,
            timer: None,
        }
    }
    pub(super) fn close(&mut self) {
        self.timer = None;
        self.menu = None;
        self.anchor = None;
        self.pointed = None;
        self.on_menu = false;
        self.on_rail = false;
        self.keyboard = false;
    }
}

#[derive(Clone, Copy)]
struct Bands {
    count: usize,
    messages: usize,
    height: f32,
}
impl Bands {
    fn new(messages: usize, height: f32) -> Self {
        let fit = ((height / 2. + 8.) / 10.).floor().max(1.) as usize;
        Self {
            count: messages.min(fit),
            messages,
            height,
        }
    }
    fn band(self, row: usize) -> usize {
        row.min(self.messages - 1) * self.count / self.messages
    }
    fn offset(self, index: usize, anchor: Option<usize>) -> f32 {
        let center = (self.count - 1) as f32 / 2.;
        match anchor {
            Some(a) => (a as f32 - center) * 5. + (index as f32 - a as f32) * 10.,
            None => (index as f32 - center) * 5.,
        }
    }
    fn rest_at(self, y: f32) -> usize {
        ((y / 5. + (self.count - 1) as f32 / 2.).round() as usize).min(self.count - 1)
    }
    fn row_at(self, y: f32, anchor: usize) -> usize {
        let top = self.offset(0, Some(anchor)) - 5.;
        (((y - top) * self.messages as f32 / (self.count as f32 * 10.)).floor() as usize)
            .min(self.messages - 1)
    }
}

impl App {
    fn choose_outline(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.navigator.entries.get(index) {
            let row = entry.row;
            self.navigator.rail.close();
            if let Some(hit) = self
                .navigator
                .results
                .groups
                .get(index)
                .and_then(|group| group.first_match)
            {
                self.go_to_match(hit, cx);
            } else {
                self.scroller.update(cx, |s, cx| s.scroll_to_item(row, cx));
            }
            cx.notify();
        }
    }

    fn point_outline(&mut self, bands: Bands, y: f32, cx: &mut Context<Self>) {
        let rail = &mut self.navigator.rail;
        if rail.keyboard {
            return;
        }
        let anchor = *rail.anchor.get_or_insert_with(|| bands.rest_at(y));
        let row = bands.row_at(y, anchor);
        if !rail.on_rail {
            rail.on_rail = true;
            rail.timer = None;
            if rail.menu.is_none() {
                let timer = cx.background_executor().timer(Duration::from_millis(150));
                rail.timer = Some(cx.spawn(async move |weak, cx| {
                    timer.await;
                    let _ = weak.update(cx, |app, cx| {
                        let rail = &mut app.navigator.rail;
                        if let Some(row) = rail.pointed.filter(|_| rail.on_rail) {
                            rail.menu = Some(row);
                            rail.scroll
                                .scroll_to_item_strict(row, ScrollStrategy::Center);
                            cx.notify();
                        }
                    });
                }));
            }
        }
        if rail.pointed != Some(row) {
            rail.pointed = Some(row);
            if rail.menu.is_some() {
                rail.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn outline_hover(&mut self, list: bool, inside: bool, cx: &mut Context<Self>) {
        let rail = &mut self.navigator.rail;
        if rail.keyboard {
            return;
        }
        if list {
            rail.on_menu = inside;
        } else if !inside {
            rail.on_rail = false;
        }
        if inside {
            if list {
                rail.timer = None;
            }
        } else if !rail.on_menu && !rail.on_rail {
            let delay = if rail.menu.is_some() { 220 } else { 160 };
            let timer = cx.background_executor().timer(Duration::from_millis(delay));
            rail.timer = Some(cx.spawn(async move |weak, cx| {
                timer.await;
                let _ = weak.update(cx, |app, cx| {
                    let rail = &mut app.navigator.rail;
                    if !rail.on_menu && !rail.on_rail {
                        rail.close();
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn outline_rail(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let nav = &self.navigator;
        let viewport = nav.viewport?;
        // Rows center their text column with a minimum inset on either side.
        let inset =
            ChatColumn::conversation(self.controller.text_size()).inset(viewport.size.width);
        if nav.entries.len() < 2 || inset < px(40.) || viewport.size.height <= px(0.) {
            return None;
        }
        let bands = Bands::new(nav.entries.len(), logical_width(viewport.size.height));
        let rail = &nav.rail;
        let anchor = rail.anchor.map(|a| a.min(bands.count - 1));
        let menu = rail.menu.map(|i| i.min(bands.messages - 1));
        let pointed = rail.pointed.map(|i| bands.band(i));
        let active_group = nav
            .current
            .and_then(|i| nav.results.matches.get(i))
            .and_then(|m| m.group);
        let reading = active_group.unwrap_or(nav.reading).min(bands.messages - 1);
        let found = nav.open && !nav.results.matches.is_empty();
        let mut hits = vec![0; bands.count];
        if found {
            for (i, group) in nav.results.groups.iter().take(bands.messages).enumerate() {
                hits[bands.band(i)] += group.count;
            }
        }
        let radius = if anchor.is_some() { 5. } else { 2.5 };
        let first = bands.offset(0, anchor) - radius;
        let last = bands.offset(bands.count - 1, anchor) + radius;
        let mut strip = div()
            .id("outline-rail")
            .absolute()
            .left_0()
            .top(px(bands.height / 2. + first))
            .w(px(36.))
            .h(px(last - first))
            .tab_index(0)
            .track_focus(&rail.focus)
            .role(gpui_kit::Role::Button)
            .aria_label(format!("会话大纲，{} 条提问", bands.messages))
            .cursor_pointer()
            .occlude()
            .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                let rail = &mut app.navigator.rail;
                if e.keystroke.modifiers.modified() {
                    return;
                }
                let key = e.keystroke.key.as_str();
                if rail.keyboard {
                    let curr = rail.pointed.unwrap_or(reading).min(bands.messages - 1);
                    match key {
                        "up" | "down" | "home" | "end" => {
                            let i = match key {
                                "up" => curr.checked_sub(1).unwrap_or(bands.messages - 1),
                                "down" => (curr + 1) % bands.messages,
                                "home" => 0,
                                _ => bands.messages - 1,
                            };
                            rail.pointed = Some(i);
                            rail.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
                        }
                        "enter" | "space" => app.choose_outline(curr, cx),
                        "escape" => rail.close(),
                        "tab" => {
                            rail.close();
                            cx.notify();
                            return;
                        }
                        _ => return,
                    }
                } else if matches!(key, "enter" | "space" | "down" | "up") {
                    rail.timer = None;
                    rail.keyboard = true;
                    rail.menu = Some(reading);
                    rail.pointed = Some(reading);
                    rail.scroll
                        .scroll_to_item_strict(reading, ScrollStrategy::Center);
                } else {
                    return;
                }
                cx.notify();
                w.prevent_default();
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(move |app, e: &MouseMoveEvent, _, cx| {
                app.point_outline(
                    bands,
                    logical_width(e.position.y - viewport.top()) - bands.height / 2.,
                    cx,
                );
            }))
            .on_hover(cx.listener(|app, inside, _, cx| app.outline_hover(false, *inside, cx)))
            .on_click(cx.listener(move |app, e: &ClickEvent, _, cx| {
                let y = logical_width(e.position().y - viewport.top()) - bands.height / 2.;
                let row = bands.row_at(y, anchor.unwrap_or_else(|| bands.rest_at(y)));
                app.choose_outline(row, cx);
            }));
        for (i, n) in hits.into_iter().enumerate() {
            let at = i == bands.band(reading);
            let dist = pointed.map(|j| j.abs_diff(i));
            let length = if anchor.is_none() && found {
                [5., 10., 14., 20.][n.min(3)]
            } else {
                let normal: f32 = match (anchor, dist) {
                    (None, _) => 8.,
                    (_, Some(0)) => 20.,
                    (_, Some(1)) => 15.,
                    (_, Some(2)) => 12.,
                    _ => 10.,
                };
                if at { normal.max(14.) } else { normal }
            };
            let color = if n > 0 {
                cx.theme()
                    .warning
                    .opacity(if at || dist == Some(0) { 1. } else { 0.60 })
            } else if dist == Some(0) {
                cx.theme().foreground
            } else if at {
                cx.theme().muted_foreground
            } else {
                cx.theme()
                    .muted_foreground
                    .opacity(if found { 0.25 } else { 0.52 })
            };
            strip = strip.child(
                div()
                    .absolute()
                    .left(px(14.))
                    .top(px(bands.offset(i, anchor) - first - 1.))
                    .h(px(2.))
                    .w(px(length))
                    .rounded_full()
                    .bg(color),
            );
        }
        let mut layer = div().absolute().inset_0().child(strip);
        if let Some(index) = menu {
            let height = (bands.messages as f32 * 32. + 10.).min((bands.height * 0.6).round());
            let center = (5. + index as f32 * 32. + 16.).clamp(
                height / 2.,
                (10. + bands.messages as f32 * 32. - height / 2.).max(height / 2.),
            );
            let row_y = (5. + index as f32 * 32. + 16.) - (center - height / 2.);
            let top = (bands.height / 2. + bands.offset(bands.band(index), anchor) - row_y)
                .clamp(0., (bands.height - height).max(0.));
            let owner = cx.weak_entity();
            layer = layer.child(
                div()
                    .id("outline-menu")
                    .absolute()
                    .left(px(36.))
                    .top(px(top))
                    .w(px(280.))
                    .h(px(height))
                    .flex()
                    .flex_col()
                    .p(px(5.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().popover)
                    .shadow_md()
                    .occlude()
                    .on_mouse_down_out(cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                        let local = e.position - viewport.origin;
                        if local.x >= px(0.)
                            && local.x < px(36.)
                            && local.y >= px(bands.height / 2. + first)
                            && local.y <= px(bands.height / 2. + last)
                        {
                            return;
                        }
                        app.navigator.rail.close();
                        cx.notify();
                    }))
                    .on_hover(
                        cx.listener(|app, inside, _, cx| app.outline_hover(true, *inside, cx)),
                    )
                    .child(
                        uniform_list("outline-rows", bands.messages, move |range, _, cx| {
                            owner
                                .update(cx, |app, cx| {
                                    range
                                        .filter_map(|index| {
                                            app.outline_menu_row(index, reading, cx)
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default()
                        })
                        .track_scroll(&rail.scroll)
                        .size_full(),
                    ),
            );
        }
        Some(layer.into_any_element())
    }

    fn outline_menu_row(
        &self,
        index: usize,
        reading: usize,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let nav = &self.navigator;
        let entry = nav.entries.get(index)?;
        let hits = nav.results.groups.get(index).map_or(0, |g| g.count);
        let label = if entry.label.is_empty() {
            "用户消息".to_owned()
        } else {
            entry.label.clone()
        };
        let mut row = div()
            .id(("outline-prompt", index))
            .h(px(32.))
            .w_full()
            .rounded(crate::ui::tokens::RADIUS_SM)
            .px(px(8.))
            .gap(px(7.))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(crate::ui::tokens::TEXT_CAPTION)
            .when(nav.rail.pointed == Some(index), |el| {
                el.bg(cx.theme().accent)
            })
            .hover(|el| el.bg(cx.theme().accent))
            .child(
                div()
                    .size(px(5.))
                    .rounded_full()
                    .when(index == reading, |el| el.bg(cx.theme().foreground)),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
            .on_click(cx.listener(move |app, _, _, cx| app.choose_outline(index, cx)));
        if hits > 0 {
            row = row.child(
                div()
                    .text_size(px(11.))
                    .text_color(cx.theme().muted_foreground)
                    .child(hits.to_string()),
            );
        }
        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::Bands;
    #[test]
    fn compressed_rail_keeps_all_prompts_reachable() {
        let bands = Bands::new(197, 400.);
        assert_eq!(bands.count, 20);
        for anchor in [0, 9, 19] {
            assert_eq!(
                bands.offset(anchor, Some(anchor)),
                bands.offset(anchor, None)
            );
            let top = bands.offset(0, Some(anchor)) - 5.;
            for row in 0..bands.messages {
                let y = top + (row as f32 + 0.5) * 10. * bands.count as f32 / bands.messages as f32;
                assert_eq!(bands.row_at(y, anchor), row);
            }
        }
    }
}
