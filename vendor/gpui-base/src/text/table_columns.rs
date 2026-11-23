#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct ColumnPresentation {
    pub prose: bool,
    pub numeric: bool,
}

pub(super) fn classify<'a>(
    cells: impl Iterator<Item = &'a str>,
    infer_alignment: bool,
) -> ColumnPresentation {
    let mut populated = false;
    let mut numeric = infer_alignment;
    let mut prose = false;
    for text in cells.map(str::trim).filter(|text| !text.is_empty()) {
        populated = true;
        numeric = numeric && numeric_cell(text);
        prose = prose || prose_cell(text);
    }
    ColumnPresentation {
        prose,
        numeric: numeric && populated,
    }
}

fn numeric_cell(text: &str) -> bool {
    let number = text
        .strip_prefix(['+', '-', '−', '±', '~', '≈'])
        .unwrap_or(text);
    let number = number.strip_prefix(char::is_whitespace).unwrap_or(number);
    let number = number.strip_prefix(['$', '€', '£', '¥']).unwrap_or(number);
    if !number.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let rest = number.trim_start_matches(|c: char| {
        c.is_ascii_digit() || [',', '_', ' ', '\u{2009}'].contains(&c)
    });
    let unit = if let Some(fraction) = rest.strip_prefix('.') {
        if !fraction.starts_with(|c: char| c.is_ascii_digit()) {
            return false;
        }
        fraction.trim_start_matches(|c: char| c.is_ascii_digit())
    } else {
        rest
    };
    let unit = unit.strip_prefix(char::is_whitespace).unwrap_or(unit);
    unit.is_empty()
        || matches!(unit, "%" | "×")
        || (unit.chars().count() <= 3 && unit.chars().all(|c| c.is_ascii_alphabetic() || c == 'µ'))
}

fn prose_cell(text: &str) -> bool {
    let han = text
        .chars()
        .filter(|c| matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}'))
        .count();
    (han > 0 || text.contains(char::is_whitespace)) && text.encode_utf16().count() + han > 48
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_inference_accepts_units_but_preserves_explicit_alignment() {
        let amounts = ["7", "≈ €8.20", "1,219 ms", "-19.1×", "4\u{2009}000", ""];
        assert!(classify(amounts.into_iter(), true).numeric);
        assert!(!classify(amounts.into_iter(), false).numeric);
        for value in ["n/a", "nine", "7 days", "2019-12-12", "4.2.1", ""] {
            assert!(!classify(std::iter::once(value), true).numeric, "{value}");
        }
        assert!(!classify(["7", "有数据"].into_iter(), true).numeric);
    }

    #[test]
    fn prose_wraps_but_long_paths_and_short_han_values_keep_their_width() {
        let path = "very-long-directory/".repeat(8);
        let prose = "This cell has a long explanation with room for line breaks.";
        assert!(classify([prose, "Short"].into_iter(), true).prose);
        assert!(!classify([path.as_str(), "Short"].into_iter(), true).prose);
        assert!(prose_cell(&"字".repeat(25)));
        assert!(!prose_cell(&"字".repeat(24)));
    }
}
