//! Download small, raster-only avatars for the authors shown on GitHub cards.
use super::{gh_command, read_in_background, run_query};
use crate::attachment::raster_preview;
use image::ImageFormat;
use std::{ffi::OsStr, time::Duration};
use url::Url;

const EDGE: u32 = 64;
const MAX_BYTES: usize = 100 * 1024;

pub fn read_avatar(login: String) -> async_channel::Receiver<Option<Vec<u8>>> {
    read_in_background(
        async move {
            let url = lookup(&login, OsStr::new("gh")).await?;
            tokio::task::spawn_blocking(move || download(url))
                .await
                .ok()
                .flatten()
        },
        None,
    )
}

fn valid_login(login: &str) -> bool {
    let base = login.strip_suffix("[bot]").unwrap_or(login);
    base.len() <= 100
        && base
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && base
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

async fn lookup(login: &str, executable: &OsStr) -> Option<Url> {
    if !valid_login(login) {
        return None;
    }
    let mut command = gh_command(&std::env::temp_dir(), executable);
    command.args(["api", "--hostname", "github.com", &format!("users/{login}")]);
    let response = run_query(command).await.ok()?;
    if !response.status.success() {
        return None;
    }
    let body: serde_json::Value = serde_json::from_slice(&response.stdout).ok()?;
    request_url(body["avatar_url"].as_str()?)
}

fn request_url(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("avatars.githubusercontent.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let query = url
        .query_pairs()
        .filter(|(name, _)| name != "s")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(query)
        .append_pair("s", &EDGE.to_string());
    url.set_fragment(None);
    Some(url)
}

fn download(url: Url) -> Option<Vec<u8>> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .max_redirects(0)
        .build()
        .new_agent();
    let mut response = agent
        .get(url.as_str())
        .header("User-Agent", "FastVibe")
        .call()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let content_type = response.headers().get("content-type")?.to_str().ok()?;
    let format = match content_type
        .split(';')
        .next()?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::WebP,
        _ => return None,
    };
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_BYTES as u64)
        .read_to_vec()
        .ok()?;
    thumbnail(&bytes, format)
}

fn thumbnail(bytes: &[u8], format: ImageFormat) -> Option<Vec<u8>> {
    if image::guess_format(bytes).ok()? != format {
        return None;
    }
    raster_preview(bytes, EDGE).ok().map(|(png, _, _)| png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_keeps_the_github_avatar_origin_and_sets_one_size() {
        let url = request_url("https://avatars.githubusercontent.com/u/15?s=128&v=4&s=36#example")
            .unwrap();
        assert_eq!(
            url.as_str(),
            "https://avatars.githubusercontent.com/u/15?v=4&s=64"
        );
        for url in [
            "http://avatars.githubusercontent.com/u/15",
            "https://avatars.githubusercontent.com.example.com/u/15",
            "https://avatars.githubusercontent.com:8080/u/15",
            "https://user@avatars.githubusercontent.com/u/15",
            "https://avatars.githubusercontent.com@example.com/u/15",
        ] {
            assert!(request_url(url).is_none(), "{url}");
        }
        assert!(valid_login("test-account[bot]"));
        for login in ["", "-test", "test?extra", "test[other]", "test/path"] {
            assert!(!valid_login(login), "{login}");
        }
    }

    #[test]
    fn normalizes_raster_avatars_to_a_small_png() -> anyhow::Result<()> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(128, 128).write_to(&mut bytes, ImageFormat::Png)?;
        let bytes = bytes.into_inner();
        assert!(thumbnail(&bytes, ImageFormat::Gif).is_none());
        let png = thumbnail(&bytes, ImageFormat::Png).unwrap();
        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png)?;
        assert_eq!((decoded.width(), decoded.height()), (64, 64));
        Ok(())
    }
}
