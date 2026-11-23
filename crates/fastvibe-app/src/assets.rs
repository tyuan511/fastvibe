use gpui_kit::{AssetSource, Result, SharedString};
use std::{
    borrow::Cow,
    sync::{Arc, LazyLock},
};

/// Font database shared by the application's offscreen vector renderers.
pub(crate) static VECTOR_FONTS: LazyLock<Arc<resvg::usvg::fontdb::Database>> =
    LazyLock::new(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_font_data(include_bytes!("../assets/fonts/inter/Inter[opsz,wght].ttf").to_vec());
        db.load_system_fonts();
        db.set_sans_serif_family("Inter");
        Arc::new(db)
    });

// Listing and loading use the same manifest. The compiler checks every path.
macro_rules! bundle {
    ($($path:literal),+ $(,)?) => {
        const APP_ASSETS: &[&str] = &[$($path),+];
        fn bundled(path: &str)->Option<&'static [u8]> {
            match path { $($path => Some(include_bytes!(concat!("../assets/", $path))),)+ _=>None }
        }
    };
}
bundle! {
    "brand/app-icon-dark.png",
    "brand/app-icon-light.png",
    "icons/harnesses/claude-color.svg",
    "icons/harnesses/claude.svg",
    "icons/harnesses/codex-color.svg",
    "icons/harnesses/codex.svg",
    "icons/harnesses/gemini-color.svg",
    "icons/harnesses/gemini.svg",
    "icons/harnesses/opencode.svg",
    "icons/hugeicons/text-wrap.svg",
    "icons/hugeicons/download.svg",
    "icons/hugeicons/refresh.svg",
    "icons/hugeicons/git-commit.svg",
    "icons/hugeicons/attachment.svg",
    "icons/hugeicons/folder-add.svg",
    "icons/hugeicons/at.svg",
    "icons/hugeicons/command-line.svg",
    "icons/hugeicons/bubble-chat-question.svg",
    "icons/hugeicons/add.svg",
    "icons/hugeicons/alert.svg",
    "icons/hugeicons/alert-circle.svg",
    "icons/hugeicons/alert-diamond.svg",
    "icons/hugeicons/alert-square.svg",
    "icons/hugeicons/idea.svg",
    "icons/hugeicons/archive.svg",
    "icons/hugeicons/arrow-down.svg",
    "icons/hugeicons/arrow-left.svg",
    "icons/hugeicons/arrow-right.svg",
    "icons/hugeicons/steer.svg",
    "icons/hugeicons/arrow-up.svg",
    "icons/hugeicons/caret-down.svg",
    "icons/hugeicons/caret-up.svg",
    "icons/hugeicons/return.svg",
    "icons/hugeicons/bolt.svg",
    "icons/hugeicons/browser.svg",
    "icons/hugeicons/chart.svg",
    "icons/hugeicons/check.svg",
    "icons/hugeicons/clock.svg",
    "icons/hugeicons/timer-02.svg",
    "icons/hugeicons/close.svg",
    "icons/hugeicons/command.svg",
    "icons/hugeicons/copy.svg",
    "icons/hugeicons/dashboard.svg",
    "icons/hugeicons/dashboard-speed.svg",
    "icons/hugeicons/double-check.svg",
    "icons/hugeicons/file-code.svg",
    "icons/hugeicons/file.svg",
    "icons/hugeicons/delete.svg",
    "icons/hugeicons/move.svg",
    "icons/hugeicons/repeat.svg",
    "icons/hugeicons/play.svg",
    "icons/hugeicons/pause.svg",
    "icons/hugeicons/volume-high.svg",
    "icons/hugeicons/volume-mute.svg",
    "icons/hugeicons/computer-terminal.svg",
    "icons/hugeicons/keyboard.svg",
    "icons/hugeicons/link-square.svg",
    "icons/hugeicons/lock-password.svg",
    "icons/hugeicons/stop-circle.svg",
    "icons/hugeicons/wallet.svg",
    "icons/hugeicons/file-edit.svg",
    "icons/hugeicons/folder-open.svg",
    "icons/hugeicons/folder.svg",
    "icons/hugeicons/git-branch.svg",
    "icons/hugeicons/git-fork.svg",
    "icons/hugeicons/cloud.svg",
    "icons/hugeicons/cloud-upload.svg",
    "icons/hugeicons/folder-links.svg",
    "icons/hugeicons/globe.svg",
    "icons/hugeicons/plug.svg",
    "icons/hugeicons/image.svg",
    "icons/hugeicons/information-circle.svg",
    "icons/hugeicons/laptop.svg",
    "icons/hugeicons/layers.svg",
    "icons/hugeicons/message-square-plus.svg",
    "icons/hugeicons/more-horizontal.svg",
    "icons/hugeicons/panel-left-close.svg",
    "icons/hugeicons/panel-left-open.svg",
    "icons/hugeicons/panel-left.svg",
    "icons/hugeicons/panel-right-close.svg",
    "icons/hugeicons/panel-right-open.svg",
    "icons/hugeicons/pencil-edit-01.svg",
    "icons/hugeicons/pencil-edit.svg",
    "icons/hugeicons/pin.svg",
    "icons/hugeicons/view.svg",
    "icons/hugeicons/inbox.svg",
    "icons/hugeicons/workflow.svg",
    "icons/hugeicons/calendar.svg",
    "icons/hugeicons/pin-off.svg",
    "icons/hugeicons/checkmark-circle.svg",
    "icons/hugeicons/radio-button.svg",
    "icons/hugeicons/pull-request.svg",
    "icons/hugeicons/search.svg",
    "icons/hugeicons/send.svg",
    "icons/hugeicons/settings.svg",
    "icons/hugeicons/security-check.svg",
    "icons/hugeicons/shield.svg",
    "icons/hugeicons/split-below.svg",
    "icons/hugeicons/split-right.svg",
    "icons/hugeicons/square.svg",
    "icons/hugeicons/store.svg",
    "icons/hugeicons/task.svg",
    "icons/hugeicons/thinking.svg",
    "icons/hugeicons/wrench.svg",
}

/// The application's asset source: its own HugeIcons glyphs, LobeHub harness
/// marks, and brand tile, with the full GPUI Kit catalog (`AllAssets`) as the
/// fallback so both library internals and extended Lucide icons resolve.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(own) = bundled(path) {
            return Ok(Some(Cow::Borrowed(own)));
        }
        gpui_kit_assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut listed: Vec<SharedString> = APP_ASSETS
            .iter()
            .filter(|asset| asset.starts_with(path))
            .map(|asset| SharedString::from(*asset))
            .collect();
        listed.extend(gpui_kit_assets::AllAssets.list(path)?);
        Ok(listed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_referenced_ui_icons_resolve_through_app_assets() {
        use std::{collections::BTreeSet, fs, path::Path};
        fn collect(path: &Path, resources: &mut BTreeSet<String>) {
            if path.is_dir() {
                for entry in fs::read_dir(path).unwrap() {
                    collect(&entry.unwrap().path(), resources)
                }
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                for literal in fs::read_to_string(path).unwrap().split('"') {
                    if (literal.starts_with("icons/") && literal.ends_with(".svg"))
                        || (literal.starts_with("brand/") && literal.ends_with(".png"))
                    {
                        resources.insert(literal.to_owned());
                    }
                }
            }
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut required = BTreeSet::new();
        collect(&src.join("ui.rs"), &mut required);
        collect(&src.join("ui"), &mut required);
        for path in &required {
            let loaded = AppAssets
                .load(path)
                .unwrap_or_else(|e| panic!("failed loading {path}: {e}"));
            assert!(
                loaded.is_some_and(|bytes| !bytes.is_empty()),
                "missing or empty asset: {path}"
            );
        }
    }
}
