use std::ops::Range;

pub(super) struct Query<'a> {
    pub text: &'a str,
    words: Vec<String>,
}

impl<'a> Query<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text: text.trim(),
            words: text.split_whitespace().map(fold).collect(),
        }
    }

    pub fn matches(&self, fields: &[&str]) -> bool {
        self.words.iter().all(|word| {
            fields
                .iter()
                .any(|field| starts(field).any(|(_, rest)| prefix_end(rest, word).is_some()))
        })
    }

    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for (start, rest) in starts(text) {
            let length = self
                .words
                .iter()
                .filter_map(|word| prefix_end(rest, word))
                .max();
            if let Some(length) = length {
                let end = start + length;
                match ranges.last_mut() {
                    Some(previous) if start <= previous.end => previous.end = previous.end.max(end),
                    _ => ranges.push(start..end),
                }
            }
        }
        ranges
    }

    pub fn excerpt<'b>(&self, text: &'b str) -> (bool, &'b str) {
        let match_start = starts(text).find_map(|(start, rest)| {
            self.words
                .iter()
                .any(|word| prefix_end(rest, word).is_some())
                .then_some(start)
        });
        if let Some(at) = match_start
            && text[..at].chars().count() > 72
            && let Some((start, _)) = text[..at].char_indices().rev().nth(47)
        {
            let start = text[start..at]
                .find(' ')
                .map_or(start, |space| start + space + 1);
            (true, &text[start..])
        } else {
            (false, text)
        }
    }
}

fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn starts(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut previous = None;
    text.char_indices().filter_map(move |(index, ch)| {
        let start =
            previous.is_none_or(|ch: char| !ch.is_alphanumeric() || unspaced(ch)) || unspaced(ch);
        previous = Some(ch);
        start.then_some((index, &text[index..]))
    })
}

// Han and kana can start a search match within continuous text.
fn unspaced(ch: char) -> bool {
    matches!(ch,
        '\u{3005}' | '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}'
        | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{ff66}'..='\u{ff9f}' | '\u{20000}'..='\u{2ffff}' | '\u{30000}'..='\u{323af}')
}

fn prefix_end(text: &str, word: &str) -> Option<usize> {
    let mut query = word.chars();
    for (index, ch) in text.char_indices() {
        let end = index + ch.len_utf8();
        for folded in ch.to_lowercase() {
            if query.next()? != folded {
                return None;
            }
            if query.as_str().is_empty() {
                return Some(end);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_every_word_across_fields_from_a_word_start() {
        assert!(Query::new("  sh 配色 ").matches(&["Shell", "界面配色方案"]));
        assert!(!Query::new("sh").matches(&["finished"]));
        assert!(!Query::new("Shell 主题").matches(&["Shell", "字体"]));
        assert!(Query::new("arch cod").matches(&["已归档", "Archive Codex"]));
    }

    #[test]
    fn highlights_merged_utf8_ranges_and_excerpts() {
        let text = "项目设置 İtem";
        let ranges = Query::new("设置 置 i i\u{307}t").ranges(text);
        assert_eq!(
            ranges.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(),
            ["设置", "İt"]
        );
        let description = format!("{}路径终点", "目录".repeat(40));
        let (excerpted, excerpt) = Query::new("终点").excerpt(&description);
        assert!(excerpted);
        assert!(excerpt.ends_with("路径终点"));
        assert_eq!(excerpt.chars().count(), 50);
    }
}
