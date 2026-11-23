use super::*;
use fastvibe_core::worktree::github::read_avatar;

const CAPACITY: usize = 200;

#[derive(Default)]
pub(super) struct Avatars {
    entries: HashMap<String, Avatar>,
    pending: HashMap<String, Task<()>>,
}

struct Avatar {
    image: Option<Arc<Image>>,
    read_at: Instant,
}

impl PullRequests {
    pub(in crate::ui) fn avatar(&self, login: &str) -> Option<Arc<Image>> {
        self.avatars
            .entries
            .get(&login.to_ascii_lowercase())?
            .image
            .clone()
    }

    pub(in crate::ui) fn load_avatar(&mut self, login: &str, cx: &mut Context<Self>) {
        let login = login.to_ascii_lowercase();
        if self.avatars.pending.contains_key(&login)
            || self.avatars.entries.get(&login).is_some_and(|entry| {
                entry.image.is_some() || entry.read_at.elapsed() < Duration::from_secs(60)
            })
        {
            return;
        }
        let request = login.clone();
        let task = cx.spawn(async move |store, cx| {
            let image = read_avatar(request.clone())
                .recv()
                .await
                .ok()
                .flatten()
                .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
            let _ = store.update(cx, |store, cx| {
                let avatars = &mut store.avatars;
                avatars.pending.remove(&request);
                if avatars.entries.len() >= CAPACITY
                    && !avatars.entries.contains_key(&request)
                    && let Some(oldest) = avatars
                        .entries
                        .iter()
                        .min_by_key(|(_, avatar)| avatar.read_at)
                        .map(|(key, _)| key.clone())
                    && let Some(previous) = avatars
                        .entries
                        .remove(&oldest)
                        .and_then(|avatar| avatar.image)
                {
                    previous.remove_asset(cx);
                }
                let found = image.is_some();
                avatars.entries.insert(
                    request,
                    Avatar {
                        image,
                        read_at: Instant::now(),
                    },
                );
                if found {
                    cx.notify();
                }
            });
        });
        self.avatars.pending.insert(login, task);
    }

    pub(in crate::ui) fn release_avatars(&mut self, cx: &mut gpui_kit::App) {
        for avatar in self
            .avatars
            .entries
            .drain()
            .filter_map(|(_, avatar)| avatar.image)
        {
            avatar.remove_asset(cx);
        }
    }
}
