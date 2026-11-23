//! The window owns one media viewer, including when an item opens from another pane.
use super::*;
use anyhow::Context as _;
use fastvibe_app::presentation::pictures::{Picture, PictureSource};
use fastvibe_core::attachment::Attachment;
use gpui_kit::component::FocusTrapElement;
use std::{sync::Arc, time::Instant};
mod anchors;
mod bar;
mod motion;
use anchors::Anchor;
pub(super) use anchors::{Anchors, Thumbnail};
use motion::{Phase, Pose, Rect};
mod camera;
mod stage;
mod thread;
mod transition;
use camera::{Camera, Stage};
pub(super) use thread::{Entry, Place, step_pictures};
use transcript::playback::{Clip, MediaView};

#[derive(Clone, Debug)]
pub(in crate::ui) enum Item {
    Reply(Place, Picture),
    Video(Place, Clip),
    Attachment(Option<Place>, Attachment),
}
impl Item {
    fn same_page(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Video(a, p), Self::Video(b, q)) => a == b && p.source == q.source,
            (Self::Reply(a, p), Self::Reply(b, q)) => a == b && p.source == q.source,
            (Self::Attachment(a, p), Self::Attachment(b, q)) => a == b && p.id == q.id,
            _ => false,
        }
    }
    fn name(&self) -> &str {
        match self {
            Self::Reply(_, p) => &p.name,
            Self::Video(_, c) => &c.name,
            Self::Attachment(_, a) => &a.name,
        }
    }
    fn picture_bytes(&self) -> anyhow::Result<Vec<u8>> {
        match self {
            Self::Video(..) => anyhow::bail!("视频由播放器读取"),
            Self::Reply(place, p) => transcript::read_picture(place.run, &p.source),
            Self::Attachment(_, a) => Repository::open_reader(data_path())?.attachment_bytes(a.id),
        }
    }
    fn attachment_id(&self) -> Option<Uuid> {
        match self {
            Self::Attachment(_, a) => Some(a.id),
            _ => None,
        }
    }
    fn file(&self) -> Option<(&Path, Option<Uuid>)> {
        match self {
            Self::Reply(
                place,
                Picture {
                    source: PictureSource::File(p),
                    ..
                },
            ) => Some((p, Some(place.run))),
            Self::Video(
                place,
                Clip {
                    source: PictureSource::File(p),
                    ..
                },
            ) => Some((p, Some(place.run))),
            Self::Attachment(_, a) => Some((a.reference_path()?, None)),
            _ => None,
        }
    }
}

pub(super) fn foreground(cx: &gpui_kit::App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().foreground
    } else {
        cx.theme().background
    }
}

pub(super) fn open(owner: &WeakEntity<App>, item: Item, w: &mut Window, cx: &mut gpui_kit::App) {
    let owner = owner.clone();
    w.defer(cx, move |w, cx| {
        let Some(pane) = owner.upgrade() else {
            return;
        };
        let host = pane.read(cx).panes.host().unwrap_or_else(|| owner.clone());
        let session = pane.read(cx).controller.snapshot.active_session;
        let anchor = pane
            .read(cx)
            .media_anchors
            .find(
                &item,
                (!w.last_input_was_keyboard()).then(|| w.mouse_position()),
                cx,
            )
            .map(|a| a.downgrade());
        let restore = w.focused(cx).map(|f| f.downgrade());
        let view = cx.new(|cx| {
            cx.on_release(|s: &mut PictureViewer, cx| {
                s.hand_back(false, cx);
                s.clear_motion(cx, None);
                s.clear(cx);
            })
            .detach();
            let mut view = PictureViewer {
                host: host.clone(),
                restore,
                focus: cx.focus_handle(),
                items: vec![item.clone()],
                index: 0,
                pane: owner.clone(),
                session,
                thread: Default::default(),
                index_job: None,
                failed_index: None,
                _changes: cx.observe(&pane, |s: &mut PictureViewer, pane, cx| {
                    s.refresh_pages(&pane, cx)
                }),

                item,
                phase: Phase::Waiting,
                opened: Instant::now(),
                opening_anchor: anchor,
                hidden_anchor: None,
                outgoing: None,
                last_pose: None,
                revealed: None,
                fade_frame: None,
                nearby: HashMap::new(),
                loaded: None,
                player: None,
                player_watch: None,
                job: None,
                camera: Camera::default(),
                dragging: None,
                scrim_press: Default::default(),
                copied: None,
            };
            view.load(cx);
            view.refresh_from_pane(cx);
            view
        });
        let focus = view.read(cx).focus.clone();
        let _ = host.update(cx, |app, cx| {
            app.picture_viewer = Some(view);
            focus.focus(w, cx);
            cx.notify();
        });
    });
}

struct Loaded {
    image: Arc<Image>,
    original: Option<Arc<Vec<u8>>>,
    extension: &'static str,
    length: usize,
    dimensions: imagesize::ImageSize,
}
impl Loaded {
    fn from_bytes(bytes: Vec<u8>) -> anyhow::Result<Self> {
        let length = bytes.len();
        let view = transcript::display_image(bytes)?;
        let dimensions = imagesize::blob_size(&view.bytes)?;
        let format = ImageFormat::from_mime_type(view.mime).context("无法识别图片格式")?;
        Ok(Self {
            image: Arc::new(Image::from_bytes(format, view.bytes)),
            original: view.original.map(Arc::new),
            extension: view.original_extension,
            length,
            dimensions,
        })
    }
}

fn adjacent_attachments(pages: &[Item], index: usize) -> impl Iterator<Item = Uuid> + '_ {
    [index.checked_sub(1), index.checked_add(1)]
        .into_iter()
        .flatten()
        .filter_map(|i| pages.get(i)?.attachment_id())
}

pub(super) struct PictureViewer {
    host: WeakEntity<App>,
    restore: Option<WeakFocusHandle>,
    focus: FocusHandle,
    items: Vec<Item>,
    pane: WeakEntity<App>,
    session: Option<Uuid>,
    thread: thread::ThreadIndex,
    index_job: Option<Task<()>>,
    failed_index: Option<(fastvibe_core::repository::ViewCursor, String)>,
    _changes: Subscription,
    index: usize,
    item: Item,
    phase: Phase,
    opened: Instant,
    opening_anchor: Option<WeakEntity<Anchor>>,
    hidden_anchor: Option<WeakEntity<Anchor>>,
    outgoing: Option<(Pose, transition::Still)>,
    last_pose: Option<Pose>,
    revealed: Option<Instant>,
    fade_frame: Option<transition::FadeFrame>,
    nearby: HashMap<Uuid, Task<anyhow::Result<Vec<u8>>>>,
    loaded: Option<Result<Loaded, String>>,
    player: Option<Entity<MediaView>>,
    player_watch: Option<Subscription>,
    job: Option<Task<()>>,
    camera: Camera,
    dragging: Option<Point<Pixels>>,
    scrim_press: motion::BackdropPress,
    copied: Option<Task<()>>,
}
impl PictureViewer {
    fn refresh_from_pane(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = self.pane.upgrade() {
            self.refresh_pages(&pane, cx);
        }
    }
    fn refresh_pages(&mut self, source: &Entity<App>, cx: &mut Context<Self>) {
        let pane = source.read(cx);
        let Some(session) = self.session else {
            return;
        };
        if self.index_job.is_some()
            || pane.controller.view.as_ref().map(|v| v.cursor) != pane.display_cursor
            || self
                .failed_index
                .as_ref()
                .is_some_and(|(c, _)| Some(*c) == pane.display_cursor)
        {
            return;
        }
        let Some(update) = self
            .thread
            .changes(&pane.controller, &pane.display_rows, session)
        else {
            return;
        };
        let cursor = pane.display_cursor;
        let job =
            cx.background_spawn(
                async move { update.resolve(&Repository::open_reader(data_path())?) },
            );
        self.index_job = Some(cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |s, cx| {
                s.index_job = None;
                match result {
                    Ok(update) => {
                        (s.items, s.index) = s.thread.apply(update, &s.item);
                        s.prefetch_neighbors(cx);
                        s.failed_index = None;
                    }
                    Err(error) => {
                        s.failed_index =
                            cursor.map(|c| (c, format!("无法读取会话媒体 · {error:#}")));
                    }
                }
                cx.notify();
                s.refresh_from_pane(cx);
            });
        }));
    }
    fn clear(&mut self, cx: &mut gpui_kit::App) {
        if let Some(Ok(picture)) = self.loaded.take() {
            picture.image.remove_asset(cx);
        }
    }
    /// Stored attachments have bounded imported bytes. Keep only those immediately next to the
    /// selection ready to read. File contents and decoded assets still load on demand.
    fn prefetch_neighbors(&mut self, cx: &Context<Self>) {
        let wanted: Vec<_> = adjacent_attachments(&self.items, self.index).collect();
        self.nearby.retain(|id, _| wanted.contains(id));
        for id in wanted {
            self.nearby.entry(id).or_insert_with(|| {
                cx.background_spawn(async move {
                    Repository::open_reader(data_path())?.attachment_bytes(id)
                })
            });
        }
    }
    fn hand_back(&mut self, pause: bool, cx: &mut gpui_kit::App) {
        if let Some(player) = self.player.take() {
            self.player_watch = None;
            player.update(cx, |view, cx| view.show_in_viewer(false, pause, cx));
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.clear(cx);
        self.camera = Camera::default();
        self.dragging = None;
        self.copied = None;
        self.job = None;
        self.hand_back(true, cx);
        if let Item::Video(place, clip) = &self.item {
            let player = MediaView::obtain(&self.pane, place, clip, cx);
            player.update(cx, |view, cx| view.show_in_viewer(true, false, cx));
            let mut last = (player.read(cx).facts(), player.read(cx).frame_ready());
            self.player_watch = Some(cx.observe(&player, move |_, player, cx| {
                let facts = (player.read(cx).facts(), player.read(cx).frame_ready());
                if facts != last {
                    last = facts;
                    cx.notify();
                }
            }));
            self.player = Some(player);
            self.prefetch_neighbors(cx);
            cx.notify();
            return;
        }
        let source = self.item.clone();
        let page = self.item.clone();
        let cached = source
            .attachment_id()
            .and_then(|id| self.nearby.remove(&id));
        self.prefetch_neighbors(cx);
        let job = cx.background_spawn(async move {
            let bytes = match cached {
                Some(job) => job.await,
                None => source.picture_bytes(),
            };
            bytes
                .and_then(Loaded::from_bytes)
                .map_err(|e| format!("{e:#}"))
        });
        self.job = Some(cx.spawn(async move |view, cx| {
            let loaded = job.await;
            let _ = view.update(cx, |view, cx| {
                if view.item.same_page(&page) {
                    view.loaded = Some(loaded);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
    fn finish_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.clear_motion(cx, Some(w));
        let viewer = cx.entity_id();
        self.hand_back(false, cx);
        let focus = self.restore.as_ref().and_then(|weak| weak.upgrade());
        let _ = self.host.update(cx, |app, cx| {
            if !app
                .picture_viewer
                .as_ref()
                .is_some_and(|s| s.entity_id() == viewer)
            {
                return;
            }
            app.picture_viewer = None;
            focus.unwrap_or_else(|| app.pane_focus.clone()).focus(w, cx);
            cx.notify();
        });
    }
    fn select(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Closing { .. })
            && index != self.index
            && let Some(item) = self.items.get(index).cloned()
        {
            self.begin_step(index, w, cx);
            self.index = index;
            self.item = item;
            self.load(cx);
        }
    }
    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(Ok(loaded)) = &self.loaded {
            cx.write_to_clipboard(ClipboardItem::new_image(&loaded.image));
            self.copied = Some(cx.spawn(async |view, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let _ = view.update(cx, |view, cx| {
                    view.copied = None;
                    cx.notify();
                });
            }));
            cx.notify();
        }
    }
    fn save(&self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(player) = &self.player {
            player.update(cx, |player, cx| player.save(w, cx));
            return;
        }
        let Some(Ok(loaded)) = &self.loaded else {
            return;
        };
        let image = loaded.image.clone();
        let original = loaded.original.clone();
        let mut name = PathBuf::from(self.item.name())
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_else(|| "图片".into());
        if name.extension().is_none() {
            name.set_extension(loaded.extension);
        }
        let directory = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let path = cx.prompt_for_new_path(&directory, name.to_str());
        w.spawn(cx, async move |cx| {
            let saved: anyhow::Result<()> = async {
                if let Some(path) = path.await?? {
                    cx.background_executor()
                        .spawn(async move {
                            std::fs::write(
                                path,
                                original
                                    .as_deref()
                                    .map(Vec::as_slice)
                                    .unwrap_or_else(|| image.bytes()),
                            )
                        })
                        .await?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = saved {
                let _ = cx.update(|w, cx| {
                    w.push_notification(Notification::error(format!("无法保存图片 · {error}")), cx)
                });
            }
        })
        .detach();
    }
    fn stage(&self, w: &Window) -> Option<Stage> {
        let loaded = self.loaded.as_ref()?.as_ref().ok()?;
        let v = w.viewport_size();
        let title = if cfg!(target_os = "macos") {
            px(0.)
        } else {
            gpui_kit::component::TITLE_BAR_HEIGHT
        };
        Some(Stage {
            image: size(
                loaded.dimensions.width as f32,
                loaded.dimensions.height as f32,
            ),
            room: size(
                logical_width(v.width),
                logical_width(v.height - title - MAIN_HEADER_HEIGHT),
            ),
        })
    }
    fn anchor(position: Point<Pixels>, stage: Stage, w: &Window) -> Point<f32> {
        point(
            logical_width(position.x) - stage.room.width / 2.,
            logical_width(position.y - w.viewport_size().height) + stage.room.height / 2.,
        )
    }
    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Closing { .. }) {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        let k = &event.keystroke;
        let primary = if cfg!(target_os = "macos") {
            k.modifiers.platform
        } else {
            k.modifiers.control
        };
        if primary && !k.modifiers.alt && !k.modifiers.shift && k.key == "c" {
            if !matches!(self.loaded, Some(Ok(_))) {
                return;
            }
            self.copy(cx);
        } else if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return;
        } else {
            match k.key.as_str() {
                "escape" => self.close(cx),
                "left" => self.select(self.index.saturating_sub(1), w, cx),
                "right" => self.select(self.index + 1, w, cx),
                "home" => self.select(0, w, cx),
                "end" => self.select(self.items.len() - 1, w, cx),
                key => {
                    let Some(stage) = self.stage(w) else {
                        return;
                    };
                    let z = self.camera.scale(stage);
                    let target = match key {
                        "+" | "=" => z * 1.25,
                        "-" => z / 1.25,
                        "!" | "1" if k.modifiers.shift => stage.fit(),
                        ")" | "0" if k.modifiers.shift => 1.,
                        _ => return,
                    };
                    self.camera.zoom_to(target, point(0., 0.), stage);
                    cx.notify();
                }
            }
        }
        w.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for PictureViewer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let layers = self.motion_layers(now, w, cx);
        let chrome = self.chrome_opacity(now);
        let closing = matches!(self.phase, Phase::Closing { .. });
        div()
            .id("picture-viewer")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .bg(palette::tint(cx.theme().overlay, 0.92 * chrome))
            .text_color(foreground(cx))
            .track_focus(&self.focus)
            .tab_index(0)
            .focus_trap("picture-viewer-focus", &self.focus)
            .when(closing, |root| {
                root.capture_key_down(|_, w, cx| {
                    w.prevent_default();
                    cx.stop_propagation();
                })
            })
            .on_key_down(cx.listener(Self::key))
            .child(div().flex_shrink_0().opacity(chrome).child(self.bar(w, cx)))
            .child(self.stage_element(w, cx, layers, chrome))
            .when(closing, |root| {
                root.child(div().absolute().inset_0().occlude())
            })
    }
}
