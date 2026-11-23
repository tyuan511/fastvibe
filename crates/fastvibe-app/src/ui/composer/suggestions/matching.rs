//! All offsets refer to UTF-8 editor text. Mouse and keyboard use the same edits.
use super::SlashCommand;
use fastvibe_core::worktree::mentions::ProjectPaths;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Mention,
    Slash,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Trigger {
    pub kind: Kind,
    pub range: Range<usize>,
    pub query: String,
}

pub(super) fn starts_word(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || !c.is_ascii())
}

pub(super) fn trigger(text: &str, caret: usize) -> Option<Trigger> {
    let before = text.get(..caret)?;
    // A Tab-completed folder can contain spaces. Its unfinished quoted path
    // remains a single reference until the user types its closing quote.
    if let Some(start) = before.rfind("@\"")
        && starts_word(text, start)
    {
        let quoted = &before[start + 1..];
        if let Ok(query) = serde_json::from_str::<String>(&format!("{quoted}\"")) {
            return Some(Trigger {
                kind: Kind::Mention,
                range: start..caret,
                query,
            });
        }
    }
    let mut slash = None;
    for (start, c) in before
        .char_indices()
        .rev()
        .take_while(|(_, c)| !c.is_whitespace())
    {
        if !starts_word(text, start) {
            continue;
        }
        if matches!(c, '@' | '＠') {
            return Some(Trigger {
                kind: Kind::Mention,
                range: start..caret,
                query: text[start + c.len_utf8()..caret].into(),
            });
        }
        if c == '/' && slash.is_none() {
            let end = caret
                + text[caret..]
                    .find(char::is_whitespace)
                    .unwrap_or(text.len() - caret);
            slash = Some(Trigger {
                kind: Kind::Slash,
                range: start..end,
                query: text[start + 1..end].into(),
            });
        }
    }
    slash
}

pub(super) fn place_command(
    text: &str,
    t: &Trigger,
    name: &str,
    commands: &[SlashCommand],
) -> (String, usize) {
    let head = format!("/{name} ");
    let after = &text[t.range.end..];
    if t.range.start == 0 {
        return (
            format!("{head}{}", after.strip_prefix(' ').unwrap_or(after)),
            head.len(),
        );
    }
    let before = &text[..t.range.start];
    let rest = format!(
        "{before}{}",
        if before.ends_with(' ') {
            after.strip_prefix(' ').unwrap_or(after)
        } else {
            after
        }
    );
    let mut tail = rest.as_str();
    let leading = tail
        .split_whitespace()
        .next()
        .and_then(|word| word.strip_prefix('/'));
    if let Some(leading) = leading
        && commands.iter().any(|c| c.name == leading)
    {
        tail = tail
            .trim_start()
            .get(leading.len() + 1..)
            .unwrap_or_default();
    }
    tail = tail.trim_start();
    let caret = head.len() + before.len().saturating_sub(rest.len() - tail.len());
    (format!("{head}{tail}"), caret)
}

pub(super) fn mention_text(path: &str) -> String {
    if path.contains(|c: char| {
        c.is_whitespace()
            || c.is_control()
            || c == '"'
            || c == '\\'
            || crate::ui::prompt_chips::cjk_punctuation(c)
    }) {
        format!(
            "@{}",
            serde_json::Value::String(path.to_owned())
                .to_string()
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029")
        )
    } else {
        format!("@{path}")
    }
}

pub(super) fn folder_prefix(path: &str) -> String {
    let mut value = mention_text(path);
    if value.starts_with("@\"") {
        value.pop();
    }
    value
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Choice {
    pub key: String,
    pub detail: String,
    pub highlights: Vec<Range<usize>>,
}

pub(super) fn commands(list: &[SlashCommand], query: &str) -> Vec<Choice> {
    let q = query.to_lowercase();
    let mut found: Vec<_> = list
        .iter()
        .filter_map(|c| {
            let name = c.name.to_lowercase();
            name.contains(&q).then(|| {
                (
                    !name.starts_with(&q),
                    Choice {
                        key: c.name.clone(),
                        detail: [c.hint.as_str(), c.description.as_str()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join("　"),
                        highlights: vec![],
                    },
                )
            })
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, c)| c).collect()
}

fn path_score(path: &str, q: &[char]) -> Option<(i64, Vec<Range<usize>>)> {
    let chars: Vec<_> = path.char_indices().collect();
    let equal = |a: char, b: char| a.to_lowercase().eq(b.to_lowercase());
    let mut end = 0;
    for c in q {
        end += chars[end..].iter().position(|(_, p)| equal(*p, *c))? + 1;
    }
    let mut indices = Vec::with_capacity(q.len());
    for c in q.iter().rev() {
        end = chars[..end].iter().rposition(|(_, p)| equal(*p, *c))?;
        indices.push(end);
    }
    indices.reverse();
    let basename = path.trim_end_matches('/').rfind('/').map_or(0, |i| i + 1);
    let mut score = 0;
    let mut prev = None;
    let mut ranges = vec![];
    for i in indices {
        let (pos, c) = chars[i];
        score += 1
            + 5 * i64::from(i.checked_sub(1).is_some_and(|i| Some(i) == prev))
            + 4 * i64::from(i == 0 || "/-_. ".contains(chars[i - 1].1))
            + 2 * i64::from(pos >= basename);
        ranges.push(pos..pos + c.len_utf8());
        prev = Some(i);
    }
    Some((score * 1000 - chars.len() as i64, ranges))
}

pub(super) fn paths(paths: &ProjectPaths, query: &str, recent: &[String]) -> Vec<Choice> {
    if query.is_empty() {
        return recent
            .iter()
            .filter(|s| paths.files.binary_search(s).is_ok())
            .take(50)
            .map(|s| Choice {
                key: s.clone(),
                detail: String::new(),
                highlights: vec![],
            })
            .collect();
    }
    let query_chars: Vec<_> = query.chars().collect();
    let mut best = vec![];
    for path in paths.files.iter().chain(&paths.folders) {
        if path == query && path.ends_with('/') {
            continue;
        }
        if let Some((score, ranges)) = path_score(path, &query_chars) {
            let rank = std::cmp::Reverse(score);
            let i = best.partition_point(|(r, p, _): &(_, &String, _)| (*r, *p) < (rank, path));
            if i < 50 {
                best.insert(i, (rank, path, ranges));
                best.truncate(50);
            }
        }
    }
    best.into_iter()
        .map(|(_, p, highlights)| Choice {
            key: p.clone(),
            detail: String::new(),
            highlights,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_and_caret_are_unicode_safe() {
        let text = "看看＠报告 后面";
        let t = trigger(text, "看看＠报".len()).unwrap();
        assert_eq!(t.query, "报");
        assert_eq!(&text[t.range], "＠报");
        for s in ["a@b", "https://host/src", "a/b"] {
            assert!(trigger(s, s.len()).is_none());
        }
        assert_eq!(
            trigger("切换/review x", "切换/re".len()).unwrap().query,
            "review"
        );
    }
    #[test]
    fn command_replaces_only_a_known_head_and_preserves_suffix() {
        let list = [SlashCommand {
            name: "old".into(),
            hint: "".into(),
            description: "".into(),
        }];
        let text = "/old 查一下 /ne 余下";
        let t = trigger(text, "/old 查一下 /n".len()).unwrap();
        assert_eq!(
            place_command(text, &t, "new", &list),
            ("/new 查一下 余下".into(), "/new 查一下 ".len())
        );
    }
    #[test]
    fn ranks_contiguous_basename_and_preserves_utf8_highlights() {
        let p = ProjectPaths {
            files: vec![
                "a/report/long.txt".into(),
                "src/Report.rs".into(),
                "报告.rs".into(),
            ],
            folders: vec![],
        };
        assert_eq!(paths(&p, "reP", &[])[0].key, "src/Report.rs");
        let m = &paths(&p, "告", &[])[0];
        assert_eq!(&m.key[m.highlights[0].clone()], "告");
        assert_eq!(mention_text("src/报告 1"), "@\"src/报告 1\"");
    }
}
