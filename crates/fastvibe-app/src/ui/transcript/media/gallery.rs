//! A Markdown gallery keeps every picture in reading order, including those past the third tile.
use super::*;
use gpui_kit::component::FocusableExt;

const GRID_COLUMNS: usize = 3;

fn tiles(indices: &[usize]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let shown = indices.len().min(GRID_COLUMNS);
    indices[..shown]
        .iter()
        .enumerate()
        .map(move |(position, &index)| {
            let extra = if position + 1 == shown {
                indices.len() - shown
            } else {
                0
            };
            (index, extra)
        })
}

#[derive(IntoElement)]
pub(in crate::ui::transcript) struct PictureGrid {
    pub key: String,
    pub place: Place,
    pub pictures: Arc<[Picture]>,
    pub indices: Vec<usize>,
    pub owner: WeakEntity<App>,
}
impl RenderOnce for PictureGrid {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let run = self.place.run;
        let mut grid = div()
            .grid()
            .grid_cols(GRID_COLUMNS as u16)
            .w_full()
            .max_w(px(600.))
            .gap(px(6.));
        for (index, more) in tiles(&self.indices) {
            let picture = &self.pictures[index];
            let key = format!("{}-tile-{index}", self.key);
            let state = preview(&key, picture, run, 384, &self.owner, w, cx);
            let loaded = state.read(cx).result.clone();
            let page = viewer::Item::Reply(self.place.markdown(index, picture), picture.clone());
            let label = picture.name.clone();
            let tile = Button::new(SharedString::from(format!("{key}-open")))
                .focus_ring(false)
                .ghost()
                .compact()
                .p_0()
                .w_full()
                .h(px(96.))
                .min_w_0()
                .rounded(px(8.))
                .overflow_hidden()
                .relative()
                .bg(cx.theme().secondary)
                .border(px(0.5))
                .border_color(cx.theme().border)
                .tooltip(label.clone());
            let tile = match loaded {
                Some(Ok(p)) => {
                    let owner = self.owner.clone();
                    let clicked = page.clone();
                    let description = if more > 0 {
                        format!("打开图片 · {label}，另有 {more} 张")
                    } else {
                        format!("打开图片 · {label}")
                    };
                    tile.accessibility_label(description)
                        .child(img(p.image).size_full().object_fit(ObjectFit::Cover))
                        .when(more > 0, |tile| {
                            tile.child(
                                div()
                                    .absolute()
                                    .right(px(6.))
                                    .bottom(px(6.))
                                    .px(px(6.))
                                    .h(px(20.))
                                    .rounded(crate::ui::tokens::RADIUS_SM)
                                    .flex()
                                    .items_center()
                                    .bg(palette::tint(cx.theme().overlay, 0.65))
                                    .text_color(crate::ui::viewer::foreground(cx))
                                    .text_size(px(11.))
                                    .font_features(tabular_numbers())
                                    .child(format!("+{more}")),
                            )
                        })
                        .on_click(move |_, w, cx| {
                            cx.stop_propagation();
                            viewer::open(&owner, clicked.clone(), w, cx);
                        })
                }
                Some(Err(error)) => {
                    let source = picture.source.clone();
                    let owner = self.owner.clone();
                    tile.accessibility_label(format!("重试 · {label}"))
                        .tooltip(error)
                        .child(
                            div()
                                .w_full()
                                .px(px(8.))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(4.))
                                .child(app_icon("icons/hugeicons/refresh.svg").size(px(16.)))
                                .child(
                                    div()
                                        .max_w_full()
                                        .truncate()
                                        .text_size(px(11.))
                                        .child(label),
                                ),
                        )
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            state.update(cx, |loading, cx| {
                                *loading =
                                    Loading::start(run, source.clone(), 384, owner.clone(), cx);
                                cx.notify();
                            });
                        })
                }
                None => tile
                    .disabled(true)
                    .accessibility_label(format!("正在载入 · {label}")),
            };
            grid = grid.child(viewer::Thumbnail::new(
                format!("{key}-anchor"),
                self.owner.clone(),
                page,
                true,
                tile,
            ));
        }
        grid
    }
}

#[cfg(test)]
mod tests {
    use super::tiles;
    #[test]
    fn only_the_last_visible_tile_counts_the_remaining_pictures() {
        assert_eq!(tiles(&[]).count(), 0);
        assert_eq!(tiles(&[4, 2]).collect::<Vec<_>>(), [(4, 0), (2, 0)]);
        assert_eq!(
            tiles(&[1, 3, 0, 5, 4]).collect::<Vec<_>>(),
            [(1, 0), (3, 0), (0, 2)]
        );
    }
}
