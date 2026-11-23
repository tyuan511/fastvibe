//! The same prompt text, targets and chip appearance in the editor and sent messages.
use super::*;
use fastvibe_app::presentation::{file_refs::addressed_path as lines, web_url};
use fastvibe_core::{
    attachment::{Attachment, AttachmentKind},
    harness::commands::SlashCommand,
    worktree::mentions::ProjectPaths,
};
use gpui_kit::component::input::InlineToken;
use std::ops::Range;
mod face;

pub(super) fn cjk_punctuation(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}' | '\u{ff3b}'..='\u{ff40}' | '\u{ff5b}'..='\u{ff65}')
}

pub(super) fn url_in_text(s: &str) -> &str {
    let end = s
        .find(|c: char| {
            c.is_whitespace()
                || "<>\"'`".contains(c)
                || cjk_punctuation(c)
                || matches!(c, '\u{4e00}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
        })
        .unwrap_or(s.len());
    let mut url = &s[..end];
    let mut extra_closers = [('(', ')'), ('[', ']'), ('{', '}')].map(|(l, r)| {
        (
            r,
            url.matches(r)
                .count()
                .saturating_sub(url.matches(l).count()),
        )
    });
    while let Some(last) = url.chars().next_back() {
        if let Some((_, count)) = extra_closers.iter_mut().find(|(r, _)| *r == last) {
            if *count == 0 {
                break;
            }
            *count -= 1;
        } else if !".,;:!?>'\"".contains(last) {
            break;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
    url
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    Command(String),
    Attachment(Attachment),
    Project {
        root: PathBuf,
        path: String,
        folder: bool,
    },
    Url {
        href: String,
        host: String,
        tail: String,
        local: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chip {
    pub raw: String,
    pub target: Target,
    pub lines: Option<(usize, usize)>,
}

pub(super) struct Resolver<'a> {
    pub attachments: &'a [Attachment],
    pub commands: &'a [SlashCommand],
    pub root: Option<&'a Path>,
    pub paths: Option<&'a ProjectPaths>,
}

impl Resolver<'_> {
    fn mention(&self, name: &str) -> Option<Target> {
        let relative = name.strip_prefix("./").unwrap_or(name);
        let path = relative.trim_end_matches('/');
        if path.is_empty() {
            return None;
        }
        let mut attachments = self.attachments.iter().filter(|a| {
            a.kind != AttachmentKind::Text
                && (!name.ends_with('/') || a.kind == AttachmentKind::Directory)
        });
        // An explicit path disambiguates two attachments with the same basename.
        let attached = attachments
            .clone()
            .find(|a| self.root.and_then(|root| a.relative_path(root)) == Some(Path::new(path)));
        if let Some(a) = attached.or_else(|| attachments.find(|a| a.name == path)) {
            return Some(Target::Attachment(a.clone()));
        }
        let files = self.paths?;
        let has =
            |set: &[String], value: &str| set.binary_search_by(|p| p.as_str().cmp(value)).is_ok();
        let folder = !has(&files.files, relative);
        if folder && !has(&files.folders, &format!("{path}/")) {
            return None;
        }
        Some(Target::Project {
            root: self.root?.into(),
            path: path.to_owned(),
            folder,
        })
    }
}

pub(super) fn leading_command<'a>(
    text: &str,
    commands: &'a [SlashCommand],
) -> Option<&'a SlashCommand> {
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    commands.iter().find(|c| !name.is_empty() && c.name == name)
}

pub(super) fn url_target(url: &str) -> Option<Target> {
    let href = web_url(url)?;
    let u = url::Url::parse(&href).ok()?;
    let name = u.host_str()?;
    let local = matches!(name, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]")
        || name.ends_with(".localhost");
    let host = u[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
    let tail = &u[url::Position::BeforePath..];
    let tail = if tail == "/" {
        String::new()
    } else {
        tail.to_string()
    };
    Some(Target::Url {
        href,
        host,
        tail,
        local,
    })
}

fn mention_in_text(raw: &str, resolver: &Resolver<'_>) -> Option<Chip> {
    let s = raw.strip_prefix(['@', '＠'])?;
    let mention = |n, target, lines| Chip {
        raw: raw[..raw.len() - s.len() + n].into(),
        target,
        lines,
    };
    // The native composer quotes paths with whitespace as JSON strings. Keep those editable
    // spellings as one object even when the filename contains quotes or a backslash.
    if s.starts_with('"') {
        let mut reader = serde_json::Deserializer::from_str(s).into_iter::<String>();
        let name = reader.next()?.ok()?;
        let n = reader.byte_offset();
        let until = s[n..]
            .find(|c: char| c.is_whitespace() || cjk_punctuation(c))
            .unwrap_or(s.len() - n);
        let suffix = s[n..n + until].trim_end_matches(['.', ',', ';', '!', '?', ')', ']']);
        let (stem, range) = lines(suffix);
        let target = resolver.mention(&name)?;
        return Some(if stem.is_empty() && range.is_some() {
            mention(n + suffix.len(), target, range)
        } else {
            mention(n, target, None)
        });
    }
    let token = &s[..s
        .find(|c: char| c.is_whitespace() || cjk_punctuation(c))
        .unwrap_or(s.len())];
    for tail in [
        token,
        token.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '\'', '"']),
    ] {
        // A picked file can literally be called "chapter:3". Its exact path wins.
        if let Some(target) = resolver.mention(tail) {
            return Some(mention(tail.len(), target, None));
        }
        let (name, range) = lines(tail);
        if range.is_some()
            && !name.is_empty()
            && let Some(target) = resolver.mention(name)
        {
            return Some(mention(tail.len(), target, range));
        }
    }
    None
}

impl Chip {
    pub(in crate::ui) fn references(
        token: &InlineToken,
        root: Option<&Path>,
        attachment: &Attachment,
    ) -> bool {
        let id = token.id().as_ref();
        let path = Path::new(id);
        Attachment::parse_resource_id(id) == Some(attachment.id)
            || attachment.reference_path() == Some(path)
            || root.is_some_and(|root| {
                path.strip_prefix(root)
                    .ok()
                    .is_some_and(|relative| attachment.relative_path(root) == Some(relative))
            })
    }

    pub(in crate::ui) fn pasted_url(raw: &str) -> Option<Self> {
        if !raw.starts_with("https://") && !raw.starts_with("http://") || url_in_text(raw) != raw {
            return None;
        }
        Some(Self {
            raw: raw.into(),
            target: url_target(raw)?,
            lines: None,
        })
    }

    pub(in crate::ui) fn editor_token(&self, root: Option<&Path>) -> InlineToken {
        let (id, label) = match &self.target {
            Target::Command(name) => (format!("command:{name}"), self.raw.clone()),
            Target::Url { href, host, .. } => (href.clone(), host.clone()),
            Target::Project { root, path, folder } => {
                let label = if *folder {
                    format!("{path}/")
                } else {
                    Path::new(path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                };
                (root.join(path).to_string_lossy().into_owned(), label)
            }
            Target::Attachment(a) => {
                let path = root
                    .and_then(|r| a.relative_path(r).map(|p| r.join(p)))
                    .or_else(|| a.reference_path().map(Path::to_owned));
                let label = if a.kind == AttachmentKind::Directory {
                    format!("{}/", a.name)
                } else {
                    a.name.clone()
                };
                (
                    path.map_or_else(|| a.resource_id(), |p| p.to_string_lossy().into_owned()),
                    label,
                )
            }
        };
        let label = label.replace(
            |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
            " ",
        );
        InlineToken::new(id, self.raw.clone()).with_label(label)
    }

    /// The editor keeps only the resource ID and source spelling in undo history. Resolve
    /// the ID again at use time so an attachment can finish importing after insertion.
    pub(in crate::ui) fn from_editor(
        token: &InlineToken,
        root: Option<&Path>,
        attachments: &[Attachment],
    ) -> Option<Self> {
        let id = token.id().as_ref();
        let raw = token.text().to_string();
        if let Some(name) = id.strip_prefix("command:") {
            return Some(Self {
                target: Target::Command(name.into()),
                raw,
                lines: None,
            });
        }
        if id.starts_with("http://") || id.starts_with("https://") {
            return Self::pasted_url(&raw);
        }
        let path = Path::new(id);
        let relative = root.and_then(|root| path.strip_prefix(root).ok());
        let target = if let Some(a) = attachments
            .iter()
            .find(|a| Self::references(token, root, a))
        {
            Target::Attachment(a.clone())
        } else {
            let relative = relative?;
            if !relative
                .components()
                .all(|p| matches!(p, std::path::Component::Normal(_)))
            {
                return None;
            }
            Target::Project {
                root: root?.into(),
                path: relative.to_str()?.trim_end_matches('/').to_owned(),
                folder: token.label().ends_with('/'),
            }
        };
        let name = raw.strip_prefix(['@', '＠'])?;
        let literal = match &target {
            Target::Attachment(a) => {
                a.name == name || root.and_then(|r| a.relative_path(r)) == Some(Path::new(name))
            }
            Target::Project { path, .. } => Path::new(name) == Path::new(path),
            _ => false,
        };
        let lines = if literal { None } else { lines(name).1 };
        Some(Self { raw, target, lines })
    }

    pub(in crate::ui) fn scan(
        text: &str,
        span: Range<usize>,
        resolver: &Resolver<'_>,
        found: &mut Vec<(Range<usize>, Chip)>,
    ) {
        let mut from = span.start;
        if from == 0
            && let Some(command) = leading_command(text, resolver.commands)
        {
            let name = command.name.as_str();
            let end = name.len() + 1;
            if end <= span.end {
                found.push((
                    0..end,
                    Chip {
                        raw: text[..end].into(),
                        target: Target::Command(name.into()),
                        lines: None,
                    },
                ));
                from = end;
            }
        }
        while from < span.end {
            let tail = &text[from..span.end];
            let Some(offset) = tail.find(['h', '@', '＠']) else {
                break;
            };
            let start = from + offset;
            let tail = &text[start..span.end];
            let ch = tail.chars().next().unwrap();
            from = start + ch.len_utf8();
            let result =
                if ch == 'h' && (tail.starts_with("https://") || tail.starts_with("http://")) {
                    let url = url_in_text(tail);
                    url_target(url).map(|target| Chip {
                        raw: url.into(),
                        target,
                        lines: None,
                    })
                } else if ch != 'h'
                    && text[span.start..start]
                        .chars()
                        .next_back()
                        .is_none_or(|c| c.is_whitespace() || !c.is_ascii())
                {
                    mention_in_text(tail, resolver)
                } else {
                    None
                };
            if let Some(chip) = result {
                from = start + chip.raw.len();
                found.push((start..from, chip));
            }
        }
    }
}
