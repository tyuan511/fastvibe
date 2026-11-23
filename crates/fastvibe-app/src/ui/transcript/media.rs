//! Visible rows own their preview jobs. Opening a picture does not toggle its tool row.
use super::*;
use anyhow::Context as _;
use fastvibe_app::presentation::pictures::{Picture, PictureSource};
use fastvibe_core::attachment::{ViewerImage, raster_preview, viewer_raster};
use gpui_kit::component::FocusableExt;
mod gallery;
pub(in crate::ui::transcript) use gallery::PictureGrid;

impl Place {
    fn picture_bounds(&self, picture: &Picture) -> Size<f32> {
        if matches!(self.entry, PictureEntry::Prompt(_)) {
            size(240., 160.)
        } else if !self.is_prose() {
            size(600., 160.)
        } else if matches!(picture.source, PictureSource::File(_)) {
            size(600., 400.)
        } else {
            // Carried images can fill the text column up to their intrinsic width.
            size(f32::INFINITY, 288.)
        }
    }
}

fn fit_image(width: u32, height: u32, bounds: Size<f32>) -> Size<f32> {
    let original = size(width.max(1) as f32, height.max(1) as f32);
    let scale = (bounds.width / original.width)
        .min(bounds.height / original.height)
        .min(1.);
    size(original.width * scale, original.height * scale)
}

pub(super) fn named_player(
    key: String,
    path: PathBuf,
    kind: fastvibe_app::presentation::pictures::PlaybackKind,
    place: Place,
    pane: WeakEntity<App>,
) -> AnyElement {
    playback::Inline::file(key, path, kind, place, pane).into_any_element()
}

pub(in crate::ui) fn read_picture(run: Uuid, source: &PictureSource) -> anyhow::Result<Vec<u8>> {
    let directory = if matches!(source, PictureSource::File(p) if p.is_relative()) {
        Repository::open_reader(data_path())?.run_directory(run)?
    } else {
        None
    };
    source.bytes(directory.as_deref())
}

pub(in crate::ui) fn file_thumbnail(path: &Path, edge: u32) -> anyhow::Result<Arc<Image>> {
    let bytes = PictureSource::File(path.to_owned()).bytes(None)?;
    let (png, _, _) = thumbnail(&bytes, edge)?;
    Ok(Arc::new(Image::from_bytes(ImageFormat::Png, png)))
}

fn is_xml(bytes: &[u8]) -> bool {
    bytes
        .strip_prefix(&[0xef, 0xbb, 0xbf])
        .unwrap_or(bytes)
        .iter()
        .find(|c| !c.is_ascii_whitespace())
        == Some(&b'<')
}

fn thumbnail(bytes: &[u8], edge: u32) -> anyhow::Result<(Vec<u8>, u32, u32)> {
    if is_xml(bytes) {
        let image = super::diagram_engine::image(bytes, Some(edge))?;
        Ok((
            image.png,
            image.width.ceil() as u32,
            image.height.ceil() as u32,
        ))
    } else {
        raster_preview(bytes, edge)
    }
}

pub(in crate::ui) fn reveal(path: PathBuf, run: Uuid, w: &mut Window, cx: &mut gpui_kit::App) {
    let resolved = cx.background_spawn(async move {
        let path = if path.is_absolute() {
            path
        } else {
            Repository::open_reader(data_path())?
                .run_directory(run)?
                .context("无法确定这次操作的工作目录")?
                .join(path)
        };
        anyhow::Ok(path.canonicalize()?)
    });
    w.spawn(cx, async move |cx| {
        let result = resolved.await;
        let _ = cx.update(|w, cx| match result {
            Ok(path) => cx.reveal_path(&path),
            Err(e) => w.push_notification(Notification::error(e.to_string()), cx),
        });
    })
    .detach();
}

#[derive(Clone)]
struct Preview {
    image: Arc<Image>,
    width: u32,
    height: u32,
}

type Loaded = Result<Preview, SharedString>;
struct Loading {
    run: Uuid,
    source: PictureSource,
    result: Option<Loaded>,
    _task: Task<()>,
}
impl App {
    pub(in crate::ui) fn remeasure_transcript_run(&self, run: Uuid, cx: &mut Context<Self>) {
        if let (Some(first), Some(last)) = (
            self.display_rows.iter().position(|r| r.run_id() == run),
            self.display_rows.iter().rposition(|r| r.run_id() == run),
        ) {
            self.scroller
                .update(cx, |s, cx| s.remeasure_items(first..last + 1, cx));
        }
    }
}
impl Loading {
    fn release(&mut self, cx: &mut gpui_kit::App) {
        if let Some(Ok(picture)) = self.result.take() {
            picture.image.remove_asset(cx);
        }
    }

    fn start(
        run: Uuid,
        source: PictureSource,
        edge: u32,
        owner: WeakEntity<App>,
        cx: &Context<Self>,
    ) -> Self {
        let input = source.clone();
        let decode = cx.background_spawn(async move {
            let (png, width, height) = thumbnail(&read_picture(run, &input)?, edge)?;
            anyhow::Ok(Preview {
                image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
                width,
                height,
            })
        });
        let task = cx.spawn(async move |weak, cx| {
            let result = decode
                .await
                .map_err(|e| SharedString::from(format!("{e:#}")));
            if weak
                .update(cx, |s, cx| {
                    s.result = Some(result);
                    cx.notify();
                })
                .is_ok()
                && edge > THUMBNAIL_EDGE
            {
                let _ = owner.update(cx, |app, cx| {
                    app.remeasure_transcript_run(run, cx);
                });
            }
        });
        Self {
            run,
            source,
            result: None,
            _task: task,
        }
    }
}

fn preview(
    key: &str,
    picture: &Picture,
    run: Uuid,
    edge: u32,
    owner: &WeakEntity<App>,
    w: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<Loading> {
    let state = w.use_keyed_state(SharedString::from(key.to_owned()), cx, |_, cx| {
        cx.on_release(|s: &mut Loading, cx| s.release(cx)).detach();
        Loading::start(run, picture.source.clone(), edge, owner.clone(), cx)
    });
    if state.read(cx).run != run || state.read(cx).source != picture.source {
        state.update(cx, |s, cx| {
            s.release(cx);
            *s = Loading::start(run, picture.source.clone(), edge, owner.clone(), cx);
        });
    }
    state
}

pub(in crate::ui) fn display_image(bytes: Vec<u8>) -> anyhow::Result<ViewerImage> {
    if is_xml(&bytes) {
        Ok(ViewerImage {
            mime: "image/png",
            bytes: super::diagram_engine::image(&bytes, None)?.png,
            original_extension: "svg",
            original: Some(bytes),
        })
    } else {
        viewer_raster(bytes)
    }
}

impl PictureCard {
    fn frame(self, preview: Preview, limit: Option<Size<f32>>, cx: &gpui_kit::App) -> AnyElement {
        let Self {
            key,
            picture,
            place,
            owner,
            alt,
        } = self;
        let run = place.run;
        let (width, height, fit) = match limit {
            None => (38., 26., ObjectFit::Cover),
            Some(limit) => {
                let fitted = fit_image(preview.width, preview.height, limit);
                (fitted.width, fitted.height, ObjectFit::Contain)
            }
        };
        let path = match &picture.source {
            PictureSource::File(path) => Some(path.clone()),
            _ => None,
        };
        let name = alt.unwrap_or_else(|| picture.name.clone());
        let caption =
            (path.is_some() && limit.is_some() && !matches!(place.entry, PictureEntry::Prompt(_)))
                .then(|| format!("{name} · {} × {}", preview.width, preview.height));
        let origin_key = format!("{key}-anchor");
        let tracked_owner = owner.clone();
        let page = viewer::Item::Reply(place.clone(), picture.clone());
        let button = Button::new(SharedString::from(key))
            .focus_ring(false)
            .ghost()
            .compact()
            .p_0()
            .w(px(width))
            .max_w_full()
            .when(limit.is_some(), |b| {
                b.h_auto().aspect_ratio(width / height).max_h(px(height))
            })
            .when(limit.is_none(), |b| b.h(px(height)).flex_shrink_0())
            .rounded(crate::ui::tokens::RADIUS_LG)
            .border(px(0.5))
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .shadow(vec![
                BoxShadow::new(px(0.), px(1.), cx.theme().foreground.opacity(0.05))
                    .blur_radius(px(1.)),
            ])
            .overflow_hidden()
            .accessibility_label(format!("打开图片 · {name}"))
            .tooltip(name)
            .child(img(preview.image).w_full().h_full().object_fit(fit))
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                viewer::open(
                    &owner,
                    viewer::Item::Reply(place.clone(), picture.clone()),
                    w,
                    cx,
                );
            });
        let button = if let Some(path) = path {
            button
                .context_menu(move |menu, _, _| {
                    let file = path.clone();
                    let copy = path.to_string_lossy().into_owned();
                    menu.item(
                        PopupMenuItem::new("在文件管理器中显示")
                            .on_click(move |_, w, cx| reveal(file.clone(), run, w, cx)),
                    )
                    .item(
                        PopupMenuItem::new("复制文件路径").on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        }),
                    )
                })
                .into_any_element()
        } else {
            button.into_any_element()
        };
        let button =
            viewer::Thumbnail::new(origin_key, tracked_owner, page, limit.is_none(), button)
                .into_any_element();
        if let Some(caption) = caption {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(6.))
                .w(px(width))
                .max_w_full()
                .child(button)
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(cx.theme().muted_foreground)
                        .child(caption),
                )
                .into_any_element()
        } else {
            button
        }
    }
}

#[derive(IntoElement)]
pub(super) struct PictureCard {
    pub key: String,
    pub place: Place,
    pub picture: Picture,
    pub owner: WeakEntity<App>,
    pub alt: Option<String>,
}
impl RenderOnce for PictureCard {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let run = self.place.run;
        let state = preview(
            &format!("{}-preview", self.key),
            &self.picture,
            run,
            960,
            &self.owner,
            w,
            cx,
        );
        let result = state.read(cx).result.clone();
        match result {
            Some(Ok(image)) => {
                let bounds = self.place.picture_bounds(&self.picture);
                self.frame(image, Some(bounds), cx)
            }
            None => div()
                .w(px(
                    if matches!(self.picture.source, PictureSource::File(_))
                        && !matches!(self.place.entry, PictureEntry::Prompt(_))
                    {
                        160.
                    } else {
                        96.
                    },
                ))
                .max_w_full()
                .h(px(96.))
                .rounded(crate::ui::tokens::RADIUS_LG)
                .bg(cx.theme().secondary)
                .into_any_element(),
            Some(Err(error)) => {
                let source = self.picture.source;
                let owner = self.owner;
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} · {error}", self.picture.name))
                    .when_some(
                        match &source {
                            PictureSource::File(p) => Some(p.clone()),
                            _ => None,
                        },
                        |row, path| {
                            row.child(
                                Button::new(SharedString::from(format!("{}-reveal", self.key)))
                                    .focus_ring(false)
                                    .small()
                                    .ghost()
                                    .label("在文件管理器中显示")
                                    .on_click(move |_, w, cx| reveal(path.clone(), run, w, cx)),
                            )
                        },
                    )
                    .child(
                        Button::new(SharedString::from(format!("{}-retry", self.key)))
                            .focus_ring(false)
                            .small()
                            .ghost()
                            .label("重试")
                            .on_click(move |_, _, cx| {
                                state.update(cx, |s, cx| {
                                    *s =
                                        Loading::start(run, source.clone(), 960, owner.clone(), cx);
                                    cx.notify();
                                })
                            }),
                    )
                    .into_any_element()
            }
        }
    }
}

#[derive(IntoElement)]
pub(super) struct PictureStrip {
    pub key: String,
    pub pictures: Vec<(Place, Picture)>,
    pub owner: WeakEntity<App>,
}
const THUMBNAIL_EDGE: u32 = 96;
impl RenderOnce for PictureStrip {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let (frames, more) = recent_thumbnails(self.pictures, |index, (place, picture)| {
            let key = format!("{}-thumb-{index}", self.key);
            let state = preview(
                &key,
                &picture,
                place.run,
                THUMBNAIL_EDGE,
                &self.owner,
                w,
                cx,
            );
            let element = match state.read(cx).result.clone() {
                Some(Ok(image)) => PictureCard {
                    key: format!("{key}-open"),
                    picture,
                    place,
                    owner: self.owner.clone(),
                    alt: None,
                }
                .frame(image, None, cx),
                Some(Err(_)) => return None,
                None => div()
                    .w(px(38.))
                    .h(px(26.))
                    .rounded(crate::ui::tokens::RADIUS_LG)
                    .bg(cx.theme().secondary)
                    .into_any_element(),
            };
            Some(element)
        });
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(4.))
            .children(frames)
            .when(more > 0, |d| {
                d.child(
                    div()
                        .ml(px(2.))
                        .text_size(px(11.))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("+{more}")),
                )
            })
    }
}

fn recent_thumbnails<P, T>(
    pictures: Vec<P>,
    mut frame: impl FnMut(usize, P) -> Option<T>,
) -> (Vec<T>, usize) {
    let mut frames = Vec::with_capacity(3);
    let mut more = 0;
    for (index, picture) in pictures.into_iter().enumerate().rev() {
        if let Some(element) = frame(index, picture) {
            frames.push(element);
            if frames.len() == 3 {
                more = index;
                break;
            }
        }
    }
    frames.reverse();
    (frames, more)
}

#[cfg(test)]
mod tests {
    use super::{
        Picture, PictureEntry, PictureSource, Place, Uuid, fit_image, recent_thumbnails, size,
    };
    use fastvibe_app::presentation::MessagePart;

    #[test]
    fn prompt_images_stay_compact_and_a_wide_reply_can_fill_its_column() {
        let part = MessagePart {
            message: 0,
            block: 0,
        };
        let inline = Picture {
            name: "image".into(),
            source: PictureSource::Inline("data".into()),
        };
        let local = Picture {
            name: "map".into(),
            source: PictureSource::File("map.png".into()),
        };
        let prompt = Place::new(Uuid::nil(), PictureEntry::Prompt(part));
        let reply = Place::new(Uuid::nil(), PictureEntry::Message(part));
        assert_eq!(
            fit_image(960, 192, prompt.picture_bounds(&inline)),
            size(240., 48.)
        );
        assert_eq!(
            fit_image(128, 640, prompt.picture_bounds(&local)),
            size(32., 160.)
        );
        assert_eq!(
            fit_image(1000, 200, reply.picture_bounds(&inline)),
            size(1000., 200.)
        );
        assert_eq!(
            fit_image(1200, 240, reply.picture_bounds(&local)),
            size(600., 120.)
        );
        assert_eq!(
            fit_image(64, 48, prompt.picture_bounds(&inline)),
            size(64., 48.)
        );
    }

    #[test]
    fn a_folded_row_opens_only_its_latest_three_usable_pictures_in_thread_order() {
        let mut attempted = Vec::new();
        let (shown, more) = recent_thumbnails(vec![0, 1, 2, 3, 4, 5], |index, picture| {
            attempted.push(index);
            (picture != 4).then_some(picture)
        });
        assert_eq!(attempted, [5, 4, 3, 2]);
        assert_eq!(shown, [2, 3, 5]);
        assert_eq!(more, 2);
        assert_eq!(
            recent_thumbnails(vec![1, 2], |_, _| None::<usize>),
            (vec![], 0)
        );
    }
}
