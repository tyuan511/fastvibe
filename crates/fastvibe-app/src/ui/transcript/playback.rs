//! Visible transcript rows own their decoder. The window host arbitrates playback across panes.
use gpui_kit::component::FocusableExt;
#[cfg(any(not(target_os = "macos"), feature = "mpv-playback"))]
mod mpv;
#[cfg(all(target_os = "macos", not(feature = "mpv-playback")))]
mod native;
use super::{resource::Action, *};
use anyhow::Context as _;
use fastvibe_app::presentation::pictures::{PictureSource, PlaybackKind};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
#[cfg(any(not(target_os = "macos"), feature = "mpv-playback"))]
use mpv as native;
use native::Player;
pub(in crate::ui) use native::VideoFrame;
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
struct Sample {
    position: f64,
    duration: f64,
    width: f64,
    height: f64,
    status: i32,
    playing: bool,
    seeking: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui) struct Clip {
    pub(in crate::ui) source: PictureSource,
    pub(in crate::ui) name: String,
    filename: String,
    video: bool,
}

impl Clip {
    pub(super) fn max_width(&self) -> f32 {
        if self.video { 600. } else { 420. }
    }

    pub(in crate::ui) fn available(&self, directory: Option<&Path>) -> bool {
        match &self.source {
            PictureSource::Inline(_) => true,
            PictureSource::File(path) if path.is_absolute() => path.is_file(),
            PictureSource::File(path) => directory.is_some_and(|dir| dir.join(path).is_file()),
        }
    }

    fn prepare(&self, directory: Option<&Path>) -> anyhow::Result<MediaFile> {
        let (path, scratch) = match &self.source {
            PictureSource::File(path) => {
                let path = if path.is_absolute() {
                    path.clone()
                } else {
                    directory.context("无法确定本轮工作目录")?.join(path)
                };
                anyhow::ensure!(path.is_file(), "找不到媒体文件");
                (path, None)
            }
            PictureSource::Inline(data) => {
                let scratch = tempfile::tempdir()?;
                let path = scratch.path().join(&self.filename);
                fastvibe_core::attachment::save_carried_bytes(&path, data)?;
                (path, Some(scratch))
            }
        };
        let bytes = path.metadata()?.len();
        Ok(MediaFile {
            bytes,
            path,
            _scratch: scratch,
        })
    }
}

struct MediaFile {
    path: PathBuf,
    bytes: u64,
    _scratch: Option<tempfile::TempDir>,
}

#[derive(IntoElement)]
pub(super) struct Inline {
    pub clip: Clip,
    pub place: Place,
    pub key: String,
    pub pane: WeakEntity<App>,
}

impl Inline {
    pub(super) fn file(
        key: String,
        path: PathBuf,
        kind: PlaybackKind,
        place: Place,
        pane: WeakEntity<App>,
    ) -> Self {
        Self {
            key,
            place,
            pane,
            clip: Clip::file(path, kind),
        }
    }
}

impl Clip {
    pub(in crate::ui) fn file(path: PathBuf, kind: PlaybackKind) -> Self {
        let filename = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Self {
            source: PictureSource::File(path),
            name: filename.clone(),
            filename,
            video: kind == PlaybackKind::Video,
        }
    }

    pub(in crate::ui) fn video_block(block: &ContentBlock) -> Option<Self> {
        let ContentBlock::File(resource) = block else {
            return None;
        };
        let reference = resource::Reference::from_resource(resource, "附件");
        Inline::for_block(block, resource, &reference.label, reference.action.as_ref())
            .filter(|c| c.video)
    }
}

impl Inline {
    pub(super) fn for_block(
        block: &ContentBlock,
        resource: &Resource,
        name: &str,
        action: Option<&Action>,
    ) -> Option<Clip> {
        let (mime, source) = match action? {
            Action::Reveal(path) => (
                resource.media_type.as_deref().unwrap_or(""),
                PictureSource::File(path.clone()),
            ),
            Action::Save { data, mime } => (mime.as_str(), PictureSource::Inline(data.clone())),
            Action::Visit(_) => return None,
        };
        let mime = mime.split(';').next()?.trim().to_ascii_lowercase();
        let filename = resource::save_name(name, &mime);
        let video = if mime.starts_with("video/") {
            true
        } else if mime.starts_with("audio/") || matches!(block, ContentBlock::Audio(_)) {
            false
        } else if mime.is_empty() || mime == "application/octet-stream" {
            let path = match &source {
                PictureSource::File(path) => path.as_path(),
                PictureSource::Inline(_) => Path::new(&filename),
            };
            PlaybackKind::from_path(path)? == PlaybackKind::Video
        } else {
            return None;
        };
        Some(Clip {
            source,
            name: name.to_owned(),
            filename,
            video,
        })
    }
}

fn controls_below(width: f32, ratio: f32) -> bool {
    width < 240. || width / ratio < 120.
}

pub(in crate::ui) fn expanded_bounds(
    room: Size<Pixels>,
    natural_width: f32,
    ratio: f32,
) -> Bounds<f32> {
    let (rw, rh) = (
        logical_width(room.width),
        logical_width(
            room.height
                - MAIN_HEADER_HEIGHT
                - if cfg!(target_os = "macos") {
                    Pixels::ZERO
                } else {
                    gpui_kit::component::TITLE_BAR_HEIGHT
                },
        ),
    );
    let width = (rw - 96.)
        .min((rh - 96.) * ratio)
        .min(natural_width)
        .max(1.);
    let height = width / ratio;
    let below = if controls_below(width, ratio) {
        38.
    } else {
        0.
    };
    Bounds::new(
        point((rw - width) / 2., (rh - height - below) / 2.),
        size(width, height),
    )
}

impl RenderOnce for Inline {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let held = w.use_keyed_state(SharedString::from(self.key.clone()), cx, |_, cx| {
            MediaView::obtain(&self.pane, &self.place, &self.clip, cx)
        });
        if !held.read(cx).read(cx).matches(&self.place, &self.clip) {
            let next = MediaView::obtain(&self.pane, &self.place, &self.clip, cx);
            held.update(cx, |state, _| *state = next);
        }
        let state = held.read(cx).clone();
        let view = state.read(cx);
        let card = div().min_w_0().w(px(self.clip.max_width())).max_w_full();
        if view.expanded {
            // The viewer owns the actual surface while open. Keep the inline row's height.
            let width = (480. * view.ratio).min(600.);
            let extra = if controls_below(width, view.ratio) {
                38.
            } else {
                0.
            };
            let page = viewer::Item::Video(self.place, self.clip);
            card.child(viewer::Thumbnail::new(
                format!("{}-video-placeholder", self.key),
                self.pane,
                page,
                false,
                div().w_full().max_w(px(width)).aspect_ratio(view.ratio),
            ))
            .pb(px(30. + extra))
        } else {
            card.child(state)
        }
    }
}

struct OpenMedia {
    player: Player,
    _file: Arc<MediaFile>,
}

pub(in crate::ui) struct MediaView {
    place: Place,
    expanded: bool,
    clip: Clip,
    pane: WeakEntity<App>,
    media: Option<OpenMedia>,
    error: Option<String>,
    frame: Option<VideoFrame>,
    first_ready: Option<Instant>,
    ratio: f32,
    muted: bool,
    speed: f32,
    started: bool,
    bytes: Option<u64>,
    slider: Entity<SliderState>,
    _scrub: Subscription,
    _load: Task<()>,
    tick: Option<Task<()>>,
}

impl MediaView {
    pub(in crate::ui) fn motion_frame(&mut self, cx: &mut Context<Self>) -> Option<VideoFrame> {
        if let Some(next) = self.media.as_ref().and_then(|m| m.player.frame())
            && let Some(old) = self.frame.replace(next)
        {
            old.release(cx);
        }
        self.frame.clone()
    }
    pub(in crate::ui) fn frame_ready(&self) -> bool {
        self.frame.is_some()
    }

    pub(in crate::ui) fn facts(&self) -> Option<(u32, u32, u64)> {
        let sample = self.media.as_ref()?.player.sample();
        (sample.width > 0. && sample.height > 0.).then_some((
            sample.width as u32,
            sample.height as u32,
            self.bytes?,
        ))
    }

    pub(in crate::ui) fn save(&self, w: &mut Window, cx: &mut Context<Self>) {
        if let PictureSource::Inline(bytes) = &self.clip.source {
            resource::save(bytes.clone(), &self.clip.filename, w, cx);
            return;
        }
        let Some(source) = self.media.as_ref().map(|m| m._file.path.clone()) else {
            return;
        };
        let directory = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let name = source.file_name().and_then(|n| n.to_str());
        let pick = cx.prompt_for_new_path(&directory, name);
        w.spawn(cx, async move |cx| {
            let result: anyhow::Result<()> = async {
                if let Some(dest) = pick.await?? {
                    cx.background_executor()
                        .spawn(async move {
                            // Choosing the original file, including a hard link, must preserve its bytes.
                            let parent = dest.parent().context("无法确定保存目录")?;
                            let out = tempfile::NamedTempFile::new_in(parent)?;
                            std::fs::copy(source, out.path())?;
                            out.persist(dest)?;
                            anyhow::Ok(())
                        })
                        .await?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = result {
                let _ = cx.update(|w, cx| {
                    w.push_notification(Notification::error(format!("无法保存视频 · {error}")), cx)
                });
            }
        })
        .detach();
    }

    fn matches(&self, place: &Place, clip: &Clip) -> bool {
        self.place == *place && self.clip == *clip
    }

    pub(in crate::ui) fn obtain(
        pane: &WeakEntity<App>,
        place: &Place,
        clip: &Clip,
        cx: &mut gpui_kit::App,
    ) -> Entity<Self> {
        if clip.video
            && let Some(owner) = pane.upgrade()
            && let Some(player) = owner
                .read(cx)
                .video_players
                .iter()
                .filter_map(|p| p.upgrade())
                .find(|p| p.read(cx).matches(place, clip))
        {
            return player;
        }
        let player = cx.new(|cx| Self::load(pane, place, clip, cx));
        if clip.video {
            let _ = pane.update(cx, |pane, _| {
                pane.video_players.retain(|p| p.upgrade().is_some());
                pane.video_players.push(player.downgrade());
            });
        }
        player
    }

    pub(in crate::ui) fn show_in_viewer(
        &mut self,
        expanded: bool,
        pause: bool,
        cx: &mut Context<Self>,
    ) {
        self.expanded = expanded;
        if pause && let Some(media) = &self.media {
            media.player.rate(0.);
        }
        cx.notify();
        gpui_kit::App::notify(cx, self.pane.entity_id());
    }

    fn load(pane: &WeakEntity<App>, place: &Place, clip: &Clip, cx: &mut Context<Self>) -> Self {
        cx.on_release(|view: &mut Self, cx| {
            if let Some(frame) = view.frame.take() {
                frame.release(cx);
            }
        })
        .detach();
        let run = place.run;
        let source = clip.clone();
        let read = cx.background_spawn(async move {
            let directory = if matches!(&source.source, PictureSource::File(path) if path.is_relative()) {
                Repository::open_reader(data_path())?.run_directory(run)?
            } else {
                None
            };
            source.prepare(directory.as_deref())
        });
        let load = cx.spawn(async move |view, cx| {
            let file = read.await;
            let updates = view.update(cx, |view, cx| {
                match file.map(Arc::new).and_then(|file| {
                    Ok(OpenMedia {
                        player: Player::open(file.clone(), view.clip.video)?,
                        _file: file,
                    })
                }) {
                    Ok(media) => {
                        view.bytes = Some(media._file.bytes);
                        view.media = Some(media);
                    }
                    Err(e) => {
                        view.error = Some(e.to_string());
                        let _ = view
                            .pane
                            .update(cx, |pane, cx| pane.remeasure_transcript_run(run, cx));
                    }
                }
                cx.notify();
                view.media.as_ref().and_then(|m| m.player.updates())
            });
            if let Ok(Some(updates)) = updates {
                while updates.recv().await.is_ok() {
                    if view.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }
        });
        let slider = cx.new(|_| SliderState::new().min(0.).max(1000.).step(1.));
        let scrub = cx.subscribe(&slider, |view, _, event, cx| {
            if let SliderEvent::Change(value) = event
                && let Some(media) = &view.media
            {
                let sample = media.player.sample();
                if sample.duration.is_finite() && sample.duration > 0. {
                    media
                        .player
                        .seek(sample.duration * f64::from(value.start()) / 1000.);
                    cx.notify();
                }
            }
        });
        Self {
            place: place.clone(),
            expanded: false,
            clip: clip.clone(),
            pane: pane.clone(),
            media: None,
            error: None,
            frame: None,
            first_ready: None,
            ratio: 16. / 9.,
            muted: clip.video,
            speed: 1.,
            started: false,
            bytes: None,
            slider,
            _scrub: scrub,
            _load: load,
            tick: None,
        }
    }

    fn refresh_after(&mut self, delay: Duration, cx: &mut Context<Self>) {
        if self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |view, cx| {
                cx.background_executor().timer(delay).await;
                let _ = view.update(cx, |view, cx| {
                    view.tick = None;
                    cx.notify();
                });
            }));
        }
    }

    fn remeasure(&self, w: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane.clone();
        let run = self.place.run;
        w.defer(cx, move |_, cx| {
            let _ = pane.update(cx, |pane, cx| pane.remeasure_transcript_run(run, cx));
        });
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        let Some(media) = &self.media else { return };
        let sample = media.player.sample();
        if sample.status != 1 {
            return;
        }
        if sample.playing {
            media.player.rate(0.);
        } else {
            let me = cx.weak_entity();
            let host = self
                .pane
                .upgrade()
                .and_then(|p| p.read(cx).panes.host())
                .unwrap_or_else(|| self.pane.clone());
            let previous = host.update(cx, |host, _| host.active_player.replace(me.clone()));
            if let Ok(Some(other)) = previous
                && other != me
            {
                let _ = other.update(cx, |view, cx| {
                    if let Some(media) = &view.media {
                        media.player.rate(0.);
                    }
                    cx.notify();
                });
            }
            if sample.duration.is_finite() && sample.position >= sample.duration {
                media.player.seek(0.);
            }
            media.player.rate(self.speed);
            self.started = true;
        }
        cx.notify();
    }

    fn play_button(&self, playing: bool, ready: bool, poster: bool, cx: &Context<Self>) -> Button {
        let glyph = if playing {
            "icons/hugeicons/pause.svg"
        } else {
            "icons/hugeicons/play.svg"
        };
        let label = if playing { "暂停" } else { "播放" };
        Button::new(if poster {
            "media-poster-play"
        } else {
            "media-play"
        })
        .focus_ring(false)
        .ghost()
        .compact()
        .p_0()
        .rounded_full()
        .size(px(if poster { 48. } else { 28. }))
        .when(poster, |b| b.bg(cx.theme().background.opacity(0.92)))
        .disabled(!ready)
        .accessibility_label(label)
        .tooltip(label)
        .child(app_icon(glyph).size(px(if poster { 18. } else { 15. })))
        .on_click(cx.listener(|view, _, _, cx| {
            cx.stop_propagation();
            view.toggle(cx);
        }))
    }

    fn caption(&self, duration: f64, cx: &Context<Self>) -> Div {
        let mut facts = Vec::new();
        if duration.is_finite() && duration > 0. {
            facts.push(clock(duration));
        }
        if let Some(bytes) = self.bytes {
            facts.push(attachments::file_size(bytes));
        }
        let (label, glyph) = match self.clip.source {
            PictureSource::File(_) => ("在文件管理器中显示", "icons/hugeicons/folder.svg"),
            PictureSource::Inline(_) => ("保存附件", "icons/hugeicons/download.svg"),
        };
        div()
            .w_full()
            .min_w_0()
            .h(px(24.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(crate::ui::tokens::TEXT_CAPTION)
            .text_color(cx.theme().muted_foreground)
            .child(
                app_icon("icons/hugeicons/file.svg")
                    .size(px(12.))
                    .flex_shrink_0(),
            )
            .child(div().min_w_0().truncate().child(self.clip.name.clone()))
            .child(
                div()
                    .flex_shrink_0()
                    .font_features(tabular_numbers())
                    .child(facts.join(" · ")),
            )
            .child(div().flex_1())
            .child(
                Button::new("media-file-action")
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .p_0()
                    .size(px(22.))
                    .accessibility_label(label)
                    .tooltip(label)
                    .child(app_icon(glyph).size(px(14.)))
                    .on_click(cx.listener(|view, _, w, cx| {
                        cx.stop_propagation();
                        match &view.clip.source {
                            PictureSource::File(path) => {
                                media::reveal(path.clone(), view.place.run, w, cx)
                            }
                            PictureSource::Inline(data) => {
                                resource::save(data.clone(), &view.clip.filename, w, cx)
                            }
                        }
                    })),
            )
    }
}

fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.) as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

impl Render for MediaView {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sample = self
            .media
            .as_ref()
            .map(|m| m.player.sample())
            .unwrap_or_default();
        let ready = sample.status == 1;
        if let Some(media) = &self.media {
            if sample.status < 0 {
                self.error = Some(media.player.error());
            } else if ready && self.clip.video {
                let since = self.first_ready.get_or_insert_with(Instant::now);
                if let Some(frame) = media.player.frame() {
                    if self.frame.is_none() {
                        cx.notify();
                    }
                    if let Some(old) = self.frame.replace(frame) {
                        old.release(cx);
                    }
                }
                if sample.width > 0. && sample.height > 0. {
                    let ratio = (sample.width / sample.height) as f32;
                    if ratio != self.ratio {
                        self.ratio = ratio;
                        self.remeasure(w, cx);
                    }
                } else if since.elapsed() > Duration::from_secs(2) && self.frame.is_none() {
                    self.error = Some("视频没有可显示的画面".into());
                }
            }
        }
        if let Some(error) = &self.error {
            if self.media.take().is_some() {
                if let Some(frame) = self.frame.take() {
                    frame.release(cx);
                }
                self.remeasure(w, cx);
            }
            return div()
                .w_full()
                .flex()
                .flex_col()
                .text_size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(if error.is_empty() {
                    "无法播放此媒体".into()
                } else {
                    format!("无法播放 · {error}")
                })
                .child(self.caption(sample.duration, cx))
                .into_any_element();
        }
        let waiting_for_poster = self.clip.video
            && self.frame.is_none()
            && self
                .first_ready
                .is_some_and(|time| time.elapsed() < Duration::from_secs(2));
        let poll = self
            .media
            .as_ref()
            .is_some_and(|m| m.player.updates().is_none());
        if poll && self.clip.video && (sample.playing || sample.seeking) {
            w.request_animation_frame();
        } else if waiting_for_poster || poll && (!ready || sample.playing || sample.seeking) {
            self.refresh_after(Duration::from_millis(100), cx);
        }
        let timed = sample.duration.is_finite() && sample.duration > 0.;
        let progress = if timed && sample.position.is_finite() {
            (sample.position / sample.duration).clamp(0., 1.)
        } else {
            0.
        };
        let value = (progress * 1000.).round() as f32;
        if !sample.seeking && self.slider.read(cx).value().start() != value {
            self.slider
                .update(cx, |slider, cx| slider.set_value(value, w, cx));
        }
        let mute_label = if self.muted { "取消静音" } else { "静音" };
        let max_width = if self.expanded {
            expanded_bounds(
                w.viewport_size(),
                if sample.width > 0. {
                    sample.width as f32
                } else {
                    600.
                },
                self.ratio,
            )
            .size
            .width
        } else {
            (480. * self.ratio).min(600.)
        };
        let separate_controls = self.clip.video && controls_below(max_width, self.ratio);
        let poster = self.clip.video && !self.started && !self.expanded && !separate_controls;
        let controls = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(if self.clip.video { 8. } else { 12. }))
            .h(px(if self.clip.video { 32. } else { 54. }))
            .rounded_full()
            .bg(if self.clip.video {
                cx.theme().popover.opacity(0.90)
            } else {
                cx.theme().secondary
            })
            .when(!poster, |row| {
                row.child(self.play_button(sample.playing, ready, false, cx))
            })
            .child(
                div()
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .font_features(tabular_numbers())
                    .child(clock(sample.position)),
            )
            .child(
                div().min_w_0().flex_1().child(
                    Slider::new(&self.slider)
                        .disabled(!ready || !timed)
                        .accessibility_label("播放进度"),
                ),
            )
            .when(timed, |bar| {
                bar.child(
                    div()
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .font_features(tabular_numbers())
                        .child(clock(sample.duration)),
                )
            })
            .when(!poster, |bar| {
                bar.child(
                    Button::new("media-volume")
                        .focus_ring(false)
                        .ghost()
                        .compact()
                        .p_0()
                        .size(px(28.))
                        .disabled(!ready)
                        .accessibility_label(mute_label)
                        .tooltip(mute_label)
                        .child(
                            app_icon(if self.muted {
                                "icons/hugeicons/volume-mute.svg"
                            } else {
                                "icons/hugeicons/volume-high.svg"
                            })
                            .size(crate::ui::tokens::ICON_MD),
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            cx.stop_propagation();
                            view.muted = !view.muted;
                            if let Some(media) = &view.media {
                                media.player.mute(view.muted);
                            }
                            cx.notify();
                        })),
                )
            })
            .when(self.clip.video, |bar| {
                bar.child(
                    Button::new("media-speed")
                        .focus_ring(false)
                        .ghost()
                        .compact()
                        .disabled(!ready)
                        .accessibility_label("播放速度")
                        .tooltip("切换播放速度")
                        .label(format!("{}×", self.speed))
                        .on_click(cx.listener(|view, _, _, cx| {
                            cx.stop_propagation();
                            view.speed = if view.speed < 1.5 {
                                1.5
                            } else if view.speed < 2. {
                                2.
                            } else {
                                1.
                            };
                            if let Some(media) = &view.media
                                && media.player.sample().playing
                            {
                                media.player.rate(view.speed);
                            }
                            cx.notify();
                        })),
                )
            });
        let player = if self.clip.video {
            let frame = div()
                .relative()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(8.))
                .bg(cx.theme().secondary)
                .w_full()
                .max_w(px(max_width))
                .aspect_ratio(self.ratio)
                .when_some(self.frame.clone(), |frame, image| {
                    frame.child(div().absolute().inset_0().child(image.element()))
                })
                .when(!self.expanded, |frame| {
                    frame.child(
                        Button::new("media-open-viewer")
                            .focus_ring(false)
                            .ghost()
                            .compact()
                            .absolute()
                            .inset_0()
                            .size_full()
                            .p_0()
                            .accessibility_label("在查看器中打开视频")
                            .tooltip("放大查看视频")
                            .hover(|s| s.bg(transparent_black()))
                            .on_click(cx.listener(|view, _, w, cx| {
                                cx.stop_propagation();
                                viewer::open(
                                    &view.pane,
                                    viewer::Item::Video(view.place.clone(), view.clip.clone()),
                                    w,
                                    cx,
                                );
                            })),
                    )
                })
                .when(poster, |frame| {
                    frame.child(
                        div()
                            .absolute()
                            .left(relative(0.5))
                            .top(relative(0.45))
                            .ml(px(-24.))
                            .mt(px(-24.))
                            .child(self.play_button(false, ready, true, cx)),
                    )
                });
            let tracked = |frame: AnyElement| {
                if self.expanded {
                    frame
                } else {
                    viewer::Thumbnail::new(
                        "inline-video-frame",
                        self.pane.clone(),
                        viewer::Item::Video(self.place.clone(), self.clip.clone()),
                        false,
                        frame,
                    )
                    .into_any_element()
                }
            };
            if separate_controls {
                div()
                    .w_full()
                    .max_w(px(max_width.max(280.)))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .items_center()
                    .child(tracked(frame.into_any_element()))
                    .child(controls)
                    .into_any_element()
            } else {
                tracked(
                    frame
                        .child(
                            div()
                                .absolute()
                                .bottom(px(8.))
                                .left(px(10.))
                                .right(px(10.))
                                .child(controls),
                        )
                        .into_any_element(),
                )
            }
        } else {
            controls.into_any_element()
        };
        if self.expanded {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(player)
                .into_any_element()
        } else {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(player)
                .child(self.caption(sample.duration, cx))
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Clip, ContentBlock, Inline, PictureSource, Resource, ResourceSource, clock,
    };
    use std::{fs, path::Path};

    #[test]
    fn carried_media_has_a_private_file_for_the_decoder_lifetime() {
        let data = std::sync::Arc::from("YXVkaW8");
        let resource = Resource {
            name: Some("../样本".into()),
            media_type: Some("audio/wav".into()),
            inline_text: None,
            source: ResourceSource::Inline {
                data: std::sync::Arc::clone(&data),
                media_type: "audio/wav".into(),
            },
        };
        let action = Action::Save {
            data,
            mime: "audio/wav".into(),
        };
        let clip = Inline::for_block(
            &ContentBlock::Audio(resource.clone()),
            &resource,
            "../样本",
            Some(&action),
        )
        .unwrap();
        assert_eq!(clip.max_width(), 420.);
        let file = clip.prepare(None).unwrap();
        let path = file.path.clone();
        assert_eq!(path.file_name().unwrap(), "样本.wav");
        assert_eq!(file.bytes, 5);
        assert_eq!(fs::read(&path).unwrap(), b"audio");
        drop(file);
        assert!(!path.exists());
        assert!(
            Inline::for_block(
                &ContentBlock::Audio(resource.clone()),
                &resource,
                "远程",
                Some(&Action::Visit("https://example.org/a.wav".into()))
            )
            .is_none()
        );
    }

    #[test]
    fn named_media_resolves_against_its_turn_and_keeps_the_original_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("片段.MP4");
        fs::write(&path, b"video").unwrap();
        let clip = Clip {
            source: PictureSource::File("片段.MP4".into()),
            name: "片段".into(),
            filename: "片段.MP4".into(),
            video: true,
        };
        assert_eq!(clip.max_width(), 600.);
        assert!(clip.prepare(None).is_err());
        let file = clip.prepare(Some(root.path())).unwrap();
        assert_eq!(file.path, path);
        drop(file);
        assert!(Path::new(&path).exists());
        assert_eq!(clock(3659.99), "1:00:59");
    }
}
