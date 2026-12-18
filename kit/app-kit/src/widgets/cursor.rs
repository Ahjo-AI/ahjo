//! The keyboard cursor of a page's list: Up and Down move it a row, Page Up
//! and Page Down a page, Home and End to the ends. It stops at the ends
//! rather than wrapping. With nothing chosen, End chooses the last row and
//! every other move the first.
//!
//! A page keeps what is chosen (an id, a path) and its rows in their shown
//! order; [`step`] says which row a key chooses next. A grid of things
//! (Desk's pictures, all in one view) moves the same way in two directions:
//! [`grid`].
//!
//! A list with this cursor, where the arrows choose the thing the page
//! shows (Files' entries, Issues' list, Desk's asks, Processes' rows), is a
//! selection list, not a pick list ([`super::pick`]): the pointer moving
//! over it chooses nothing, and its hover tint stays the pointer's mark
//! beside the chosen row. Only the list's keys and a click choose.

/// One move of the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// This many rows down (up when negative), stopping at the ends.
    By(isize),
    First,
    Last,
}

impl Step {
    /// The move an unmodified `key` (GPUI's name) makes in a list showing
    /// `page` rows at once, if it is one.
    pub fn of_key(key: &str, page: usize) -> Option<Step> {
        let page = page.max(1) as isize;
        Some(match key {
            "down" => Step::By(1),
            "up" => Step::By(-1),
            "pagedown" => Step::By(page),
            "pageup" => Step::By(-page),
            "home" => Step::First,
            "end" => Step::Last,
            _ => return None,
        })
    }
}

/// How many rows Page Up and Page Down move in a list `height` tall: one
/// fewer than fit, so the row last in view stays in view, and at least one.
pub fn page_rows(height: gpui::Pixels) -> usize {
    ((f32::from(height) / crate::theme::size::ROW).floor() as usize).max(2) - 1
}

/// [`page_rows`] for a list drawn in `scroll` whose rows are not one
/// [`ROW`](crate::theme::size::ROW) tall: as many as fit at the rows' mean
/// pitch, one fewer, and at least one. `rows` are the scroll's children that
/// are rows; a label or a note among them is no row, so it does not count
/// towards the pitch. One before the list is drawn.
pub fn page_in(scroll: &gpui::ScrollHandle, rows: impl IntoIterator<Item = usize>) -> usize {
    // A row's pitch reaches to the top of the row after it, their gap
    // included; one followed by no row (a label, the list's thumb, the
    // end) counts its own height.
    let rows: std::collections::BTreeSet<usize> = rows.into_iter().collect();
    let pitches: Vec<f32> = rows
        .iter()
        .filter_map(|&i| {
            let row = scroll.bounds_for_item(i)?;
            let end = rows
                .contains(&(i + 1))
                .then(|| scroll.bounds_for_item(i + 1))
                .flatten()
                .map_or(row.bottom(), |next| next.top());
            Some(f32::from(end - row.top()))
        })
        .collect();
    if pitches.is_empty() {
        return 1;
    }
    let pitch = pitches.iter().sum::<f32>() / pitches.len() as f32;
    if pitch <= 0. {
        return 1;
    }
    ((f32::from(scroll.bounds().size.height) / pitch).floor() as usize).max(2) - 1
}

/// The row of `order` that `step` from `at` chooses; `None` when the list
/// is empty. An `at` no longer in the list counts as nothing chosen.
pub fn step<T: Clone + PartialEq>(order: &[T], at: Option<&T>, step: Step) -> Option<T> {
    let last = order.len().checked_sub(1)?;
    let at = at.and_then(|a| order.iter().position(|o| o == a));
    let to = match (step, at) {
        (Step::First, _) | (Step::By(_), None) => 0,
        (Step::Last, _) => last,
        (Step::By(by), Some(i)) => i.saturating_add_signed(by).min(last),
    };
    Some(order[to].clone())
}

/// The cell of a grid of `len` things in rows of `cols` that an unmodified
/// `key` chooses from `at`, if it is a grid's key: Left and Right one cell,
/// stopping at the ends; Up and Down a row, staying in the column, onto
/// the last thing when the row below is shorter; Home and End the ends.
/// `None` for another key or an empty grid.
pub fn grid(len: usize, cols: usize, at: usize, key: &str) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let cols = cols.max(1);
    let at = at.min(last);
    Some(match key {
        "left" => at.saturating_sub(1),
        "right" => (at + 1).min(last),
        "up" => at.checked_sub(cols).unwrap_or(at),
        "down" if at / cols < last / cols => (at + cols).min(last),
        "down" => at,
        "home" => 0,
        "end" => last,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_moves_by_cells_and_rows_and_stops_at_its_edges() {
        // Ten in rows of four: 0 1 2 3 / 4 5 6 7 / 8 9.
        assert_eq!(grid(10, 4, 2, "right"), Some(3));
        assert_eq!(grid(10, 4, 3, "right"), Some(4));
        assert_eq!(grid(10, 4, 9, "right"), Some(9));
        assert_eq!(grid(10, 4, 0, "left"), Some(0));
        assert_eq!(grid(10, 4, 2, "down"), Some(6));
        assert_eq!(grid(10, 4, 6, "down"), Some(9));
        assert_eq!(grid(10, 4, 9, "down"), Some(9));
        assert_eq!(grid(10, 4, 2, "up"), Some(2));
        assert_eq!(grid(10, 4, 9, "up"), Some(5));
        assert_eq!(grid(10, 4, 5, "home"), Some(0));
        assert_eq!(grid(10, 4, 5, "end"), Some(9));
        assert_eq!(grid(10, 4, 5, "enter"), None);
        assert_eq!(grid(0, 4, 0, "right"), None);
    }

    #[test]
    fn moves_stop_at_the_ends_and_start_from_the_first() {
        let rows = ["a", "b", "c", "d"];
        let at = |a: Option<&'static str>, key: &str| {
            step(&rows, a.as_ref(), Step::of_key(key, 2).unwrap())
        };
        assert_eq!(at(Some("b"), "down"), Some("c"));
        assert_eq!(at(Some("d"), "down"), Some("d"));
        assert_eq!(at(Some("a"), "up"), Some("a"));
        assert_eq!(at(Some("a"), "pagedown"), Some("c"));
        assert_eq!(at(Some("b"), "pageup"), Some("a"));
        assert_eq!(at(Some("c"), "pagedown"), Some("d"));
        assert_eq!(at(Some("b"), "end"), Some("d"));
        assert_eq!(at(Some("c"), "home"), Some("a"));
        assert_eq!(at(None, "down"), Some("a"));
        assert_eq!(at(None, "up"), Some("a"));
        assert_eq!(at(None, "end"), Some("d"));
        assert_eq!(at(Some("gone"), "up"), Some("a"));
        assert_eq!(step::<&str>(&[], None, Step::By(1)), None);
        assert_eq!(Step::of_key("left", 2), None);
    }
}
