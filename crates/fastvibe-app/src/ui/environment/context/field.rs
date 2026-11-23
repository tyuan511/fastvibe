use super::{CELLS, Part};

/// Each measured nonempty part gets a hit target while there is room. Rounding the
/// cumulative count keeps a sequence of small parts from inflating the whole field.
pub(super) fn cell_owners(
    capacity: u64,
    parts: impl IntoIterator<Item = (Part, u64)>,
) -> [Part; CELLS] {
    let mut cells = [Part::Free; CELLS];
    if capacity == 0 {
        return cells;
    }
    let mut assigned = 0;
    let mut tokens = 0u64;
    for (part, count) in parts.into_iter().filter(|(_, count)| *count > 0) {
        tokens = tokens.saturating_add(count).min(capacity);
        let rounded =
            (u128::from(tokens) * CELLS as u128 + u128::from(capacity / 2)) / u128::from(capacity);
        let end = (rounded as usize).max(assigned + 1).min(CELLS);
        cells[assigned..end].fill(part);
        assigned = end;
        if assigned == CELLS {
            break;
        }
    }
    cells
}

/// The changing figures retain a decimal place. Stationary captions omit a trailing zero.
pub(super) fn token_figure(n: u64, fixed: bool) -> String {
    let (unit, suffix) = match n {
        999_950_000.. => (1_000_000_000, "B"),
        999_950.. => (1_000_000, "M"),
        1_000.. => (1_000, "K"),
        _ => return n.to_string(),
    };
    let tenths = (u128::from(n) * 10 + unit / 2) / unit;
    if fixed && tenths.is_multiple_of(10) {
        format!("{}{suffix}", tenths / 10)
    } else {
        format!("{}.{}{suffix}", tenths / 10, tenths % 10)
    }
}

pub(super) fn part_caption(label: &str, count: u64, capacity: u64) -> String {
    let share = if capacity > 0 {
        count as f64 / capacity as f64 * 100.
    } else {
        0.
    };
    let digits = usize::from(share < 10.);
    format!("{label} · 占上下文的 {share:.digits$}%")
}

pub(super) fn capacity_caption(used: u64, cap: u64, free: u64) -> String {
    let ratio = u128::from(used) * 100;
    if used > cap {
        format!("超出 {} tokens", token_figure(used - cap, true))
    } else if ratio >= u128::from(cap) * 95 {
        "上下文已满".into()
    } else {
        let state = if ratio >= u128::from(cap) * 80 {
            "仅剩"
        } else {
            "剩余"
        };
        format!("{state} {}", token_figure(free, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_measured_parts_remain_selectable_and_free_space_is_unassigned() {
        let cells = cell_owners(
            216_000,
            [
                (Part::Used, 0),
                (Part::Category(1), 1),
                (Part::Category(2), 1),
                (Part::Category(3), 100_000),
            ],
        );
        assert_eq!(cells[0], Part::Category(1));
        assert_eq!(cells[1], Part::Category(2));
        assert_eq!(cells[2..100], [Part::Category(3); 98]);
        assert_eq!(cells[100..], [Part::Free; CELLS - 100]);
        assert_eq!(cell_owners(0, [(Part::Used, 1)]), [Part::Free; CELLS]);
        assert_eq!(
            cell_owners(1, [(Part::Used, u64::MAX), (Part::Category(1), 1)]),
            [Part::Used; CELLS]
        );
    }

    #[test]
    fn figures_and_hover_captions_keep_small_and_large_counts_legible() {
        assert_eq!(token_figure(999, false), "999");
        assert_eq!(token_figure(1_000, false), "1.0K");
        assert_eq!(token_figure(200_000, true), "200K");
        assert_eq!(token_figure(999_949, false), "999.9K");
        assert_eq!(token_figure(999_950, false), "1.0M");
        assert_eq!(token_figure(999_950_000, true), "1B");
        assert_eq!(part_caption("工具", 128, 20_000), "工具 · 占上下文的 0.6%");
        assert_eq!(capacity_caption(16_000, 20_000, 2_500), "仅剩 2.5K");
        assert_eq!(capacity_caption(21_000, 20_000, 0), "超出 1K tokens");
    }
}
