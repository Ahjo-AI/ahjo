//! A menu's rows, and what a person's pointer and keys do to an open menu
//! ([`Menu::input`]). Each row carries what it does, so the shell that
//! draws the menu knows nothing of what its rows are about, and nothing of
//! how picking, sub-menus or arming work: it passes each press, pointer
//! move and key here and does what comes back ([`Outcome`]).

use crate::chords::Run;
use gpui::{App, Window};
use std::rc::Rc;

/// The key that picks a row in its own menu (AH84 Q2), shown at the row's
/// head: a letter, or the Delete key for a row that deletes. It works only
/// while that menu has the keyboard, with no Ctrl, Alt or Shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKey {
    /// A lowercase letter or a digit.
    Letter(char),
    Delete,
}

impl RowKey {
    /// How it reads at the row's head.
    pub fn shown(self) -> String {
        match self {
            RowKey::Letter(c) => c.to_ascii_uppercase().to_string(),
            RowKey::Delete => "Del".into(),
        }
    }
}

#[derive(Clone)]
pub struct MenuRow {
    pub label: String,
    /// A shortcut that does the same anywhere on its page, shown dim at
    /// the right; not a key of the menu.
    pub chord: Option<String>,
    /// The shortcut whose keys stand there instead ([`MenuRow::runs_on`]).
    pub action: Option<std::borrow::Cow<'static, str>>,
    /// What stands at the right after the label: a sub-menu's state and ›.
    pub info: Option<String>,
    /// The keys it would take, the first free one among its siblings
    /// given when its menu is made ([`MenuRow::key`]).
    prefer: Vec<RowKey>,
    /// The key it took, if any: none on a note, a rule or a refused row.
    key: Option<RowKey>,
    pub run: Option<Run>,
    /// Destroys something: the first click arms it, the second runs it.
    pub danger: bool,
    pub checked: bool,
    /// Something waits behind it: the dot stands after its label.
    pub waits: bool,
    /// Offered and refused; its hint says why.
    pub refused: bool,
    /// A line under the label: what the row does, or why it is refused.
    pub hint: Option<String>,
    /// The rows it opens beside itself.
    pub sub: Vec<MenuRow>,
}

impl MenuRow {
    pub fn new(label: impl Into<String>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        let mut row = Self::note(label);
        row.run = Some(Rc::new(run));
        row
    }
    /// A row that opens `rows` beside itself; `state` reads beside it.
    pub fn sub(label: impl Into<String>, state: Option<String>, rows: Vec<MenuRow>) -> Self {
        let mut row = Self::note(label);
        row.info = Some(match state {
            Some(s) => format!("{s} ›"),
            None => "›".into(),
        });
        row.sub = rows;
        row
    }
    /// A row that does nothing now, saying why.
    pub fn refused(mut self, why: impl Into<String>) -> Self {
        self.refused = true;
        self.hint = Some(why.into());
        self
    }
    pub fn hint(mut self, text: impl Into<String>) -> Self {
        self.hint = Some(text.into());
        self
    }
    /// A row that only says something.
    pub fn note(label: impl Into<String>) -> Self {
        let mut row = Self::rule();
        row.label = label.into();
        row
    }
    /// The letters it would be picked by, in order: the first one no
    /// sibling took before it. `"cp"`: C, else P.
    pub fn key(mut self, letters: &str) -> Self {
        self.prefer = letters
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| RowKey::Letter(c.to_ascii_lowercase()))
            .collect();
        self
    }

    /// Picked by the Delete key, as a row that deletes is.
    pub fn delete_key(mut self) -> Self {
        self.prefer = vec![RowKey::Delete];
        self
    }

    /// The key that picks it in its menu, once the menu is made.
    pub fn row_key(&self) -> Option<RowKey> {
        self.key
    }

    /// The shortcut that does the same, by its name in `keys.toml`.
    pub fn runs_on(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.action = Some(id.into());
        self
    }

    /// The keys shown at its right, as they are now.
    pub fn keys_shown(&self, cx: &gpui::App) -> Option<String> {
        match &self.action {
            Some(id) => crate::keys_file::hint(id, cx),
            None => self.chord.clone(),
        }
    }

    pub fn chord(mut self, c: &str) -> Self {
        self.chord = Some(c.into());
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }
    pub fn waits(mut self, on: bool) -> Self {
        self.waits = on;
        self
    }
    pub fn rule() -> Self {
        Self {
            label: String::new(),
            chord: None,
            action: None,
            info: None,
            prefer: vec![],
            key: None,
            run: None,
            danger: false,
            checked: false,
            waits: false,
            refused: false,
            hint: None,
            sub: vec![],
        }
    }
    pub fn is_rule(&self) -> bool {
        self.run.is_none() && self.sub.is_empty() && self.label.is_empty()
    }
    /// Gives each row that can run a key: first the rows that say which
    /// they prefer ([`MenuRow::key`]), each the first no row before it
    /// took, then every other row the first letter of its label left free,
    /// then a free digit to any row still without.
    /// A row that asked for keys all taken is said in the log, for its
    /// menu's maker to give it an alternate, and takes a letter of its
    /// label like the rest.
    fn assign_keys(rows: &mut [MenuRow]) {
        let mut taken: Vec<RowKey> = vec![];
        for row in rows.iter_mut() {
            row.key = None;
            if row.inert() || row.prefer.is_empty() {
                continue;
            }
            row.key = row.prefer.iter().copied().find(|k| !taken.contains(k));
            match row.key {
                Some(k) => taken.push(k),
                None => log::warn!("menu row {:?}: its keys are taken", row.label),
            }
        }
        for row in rows.iter_mut() {
            if row.inert() || row.key.is_some() {
                continue;
            }
            row.key = (row.label.chars())
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| RowKey::Letter(c.to_ascii_lowercase()))
                .find(|k| !taken.contains(k));
            if let Some(k) = row.key {
                taken.push(k);
            }
        }
        // Rows whose letters are all taken (six tabs of one name) take the
        // digits left free, 1 to 9; past those a row is picked by pointer
        // or arrows only.
        for row in rows.iter_mut().filter(|r| !r.inert() && r.key.is_none()) {
            row.key = ('1'..='9').map(RowKey::Letter).find(|k| !taken.contains(k));
            match row.key {
                Some(k) => taken.push(k),
                None => log::warn!("menu row {:?}: no letter or digit is free", row.label),
            }
        }
    }

    /// A note, or a row refused now: it reads dim and takes no click.
    pub fn inert(&self) -> bool {
        self.refused || (self.run.is_none() && self.sub.is_empty())
    }
}

/// An open menu's rows, the danger row armed, the keyboard's row and the
/// sub-menu standing beside one of its rows; a popup
/// ([`crate::popup::Popup::menu`]) says where it stands.
#[derive(Clone)]
pub struct Menu {
    rows: Vec<MenuRow>,
    armed: Option<usize>,
    /// The lit row (AH63, one highlight): the pointer's motion or Up and
    /// Down move it, Enter or Right picks it. None until the pointer or a
    /// key moves it, or from a key that opened it.
    cursor: Option<usize>,
    /// The row whose sub-rows stand beside it, as a menu of their own.
    open: Option<(usize, Box<Menu>)>,
}

/// What a person does to an open menu. A row is named by `path`, the rows
/// whose sub-menus stand open from the top menu down to the one it is in
/// (empty for the top menu), and its index there.
pub enum Input<'a> {
    /// The pointer moved onto a row.
    Point(&'a [usize], usize),
    /// A click on a row.
    Pick(&'a [usize], usize),
    /// A key, in the menu the keyboard is in.
    Key(Key),
}

/// The keys an open menu takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Down,
    Up,
    /// Left or Escape: out of a sub-menu the keyboard went into.
    Back,
    /// Enter, Space or Right: picks the keyboard's row.
    Choose,
    /// A row's own key ([`RowKey`]): picks that row.
    Row(RowKey),
}

impl Key {
    /// The key a key name is, for a menu.
    pub fn named(key: &str) -> Option<Key> {
        Some(match key {
            "down" => Key::Down,
            "up" => Key::Up,
            "left" | "escape" => Key::Back,
            "enter" | "space" | "right" => Key::Choose,
            "delete" => Key::Row(RowKey::Delete),
            k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => {
                Key::Row(RowKey::Letter(k.chars().next()?.to_ascii_lowercase()))
            }
            _ => return None,
        })
    }
}

/// What an input to an open menu comes to.
pub enum Outcome {
    /// Not the menu's: a note, a rule, a refused row, Escape in the top
    /// menu. The input goes on as if there were no menu.
    Ignored,
    /// The menu changed and stays open: a row lit, a sub-menu opened or
    /// closed, a danger row armed.
    Changed,
    /// The menu closes, and then the row runs.
    Run(Run),
}

/// What a click on row `index` of one menu comes to.
enum Pick {
    Nothing,
    Stays,
    Run(Run),
}

impl Menu {
    pub fn new(mut rows: Vec<MenuRow>) -> Self {
        MenuRow::assign_keys(&mut rows);
        Self {
            rows,
            armed: None,
            cursor: None,
            open: None,
        }
    }

    /// What `input` does to the menu.
    pub fn input(&mut self, input: Input) -> Outcome {
        match input {
            Input::Point(path, row) => match self.at(path) {
                Some(m) => {
                    m.point(row);
                    Outcome::Changed
                }
                None => Outcome::Ignored,
            },
            Input::Pick(path, row) => self.pick_at(path, row),
            Input::Key(Key::Down | Key::Up) => {
                let by = if matches!(input, Input::Key(Key::Down)) {
                    1
                } else {
                    -1
                };
                self.keyboard_menu().step(by);
                Outcome::Changed
            }
            Input::Key(Key::Back) => match self.back() {
                true => Outcome::Changed,
                false => Outcome::Ignored,
            },
            Input::Key(Key::Row(key)) => {
                let path = self.keyboard_path();
                let Some(m) = self.at(&path) else {
                    return Outcome::Ignored;
                };
                match m.rows.iter().position(|r| r.key == Some(key)) {
                    Some(row) => {
                        // The keyboard goes on from the row its key picked.
                        m.cursor = Some(row);
                        self.pick_at(&path, row)
                    }
                    None => Outcome::Ignored,
                }
            }
            Input::Key(Key::Choose) => {
                let path = self.keyboard_path();
                match self.at(&path).and_then(|m| m.cursor) {
                    Some(row) => self.pick_at(&path, row),
                    None => Outcome::Ignored,
                }
            }
        }
    }

    fn pick_at(&mut self, path: &[usize], row: usize) -> Outcome {
        match self.at(path).map(|m| m.pick(row)) {
            Some(Pick::Run(run)) => Outcome::Run(run),
            Some(Pick::Stays) => Outcome::Changed,
            Some(Pick::Nothing) | None => Outcome::Ignored,
        }
    }

    /// The rows that could run but got no key, its sub-menus' included:
    /// none in a menu assembled well. Tests run real menus through it.
    pub fn unkeyed(&self) -> Vec<String> {
        let mut out = vec![];
        for row in &self.rows {
            if !row.inert() && row.key.is_none() {
                out.push(row.label.clone());
            }
            if !row.sub.is_empty() {
                out.extend(Menu::new(row.sub.clone()).unkeyed());
            }
        }
        out
    }

    /// Its rows, for drawing.
    pub fn rows(&self) -> &[MenuRow] {
        &self.rows
    }

    /// The one lit row: the keyboard's, else the row whose sub-menu
    /// stands open beside it.
    pub fn lit(&self) -> Option<usize> {
        self.cursor.or(self.open.as_ref().map(|(at, _)| *at))
    }

    /// Row `index` is a danger row armed: the next pick runs it.
    pub fn is_armed(&self, index: usize) -> bool {
        self.armed == Some(index)
    }

    /// The sub-menu standing beside one of its rows, and that row.
    pub fn open_child(&self) -> Option<(usize, &Menu)> {
        self.open.as_ref().map(|(at, child)| (*at, &**child))
    }

    /// The menu the keyboard is in: this one, or the sub-menu a key went
    /// into (one with a keyboard row), as deep as it goes.
    fn keyboard_menu(&mut self) -> &mut Menu {
        let path = self.keyboard_path();
        self.at(&path)
            .expect("the keyboard's path runs through open sub-menus")
    }

    /// The path to the menu the keyboard is in ([`Menu::keyboard_menu`]).
    fn keyboard_path(&self) -> Vec<usize> {
        match &self.open {
            Some((at, child)) if child.cursor.is_some() => {
                let mut path = vec![*at];
                path.extend(child.keyboard_path());
                path
            }
            _ => vec![],
        }
    }

    /// The menu at `path`: each step a row whose sub-menu stands open.
    fn at(&mut self, path: &[usize]) -> Option<&mut Menu> {
        match path.split_first() {
            None => Some(self),
            Some((row, rest)) => match &mut self.open {
                Some((at, child)) if at == row => child.at(rest),
                _ => None,
            },
        }
    }

    /// The pointer moved onto row `index`: it is lit, so the keys go on
    /// from it and Enter picks it, and its sub-menu opens beside it while
    /// any other row's closes. Back on the row whose sub-menu stands open,
    /// the keys are this menu's again. A note or a rule lights nothing.
    fn point(&mut self, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if !row.inert() {
            self.cursor = Some(index);
        }
        if let Some((at, child)) = &mut self.open
            && *at == index
        {
            child.cursor = None;
            child.open = None;
            return;
        }
        self.open = self
            .rows
            .get(index)
            .filter(|row| !row.inert() && !row.sub.is_empty())
            .map(|row| (index, Box::new(Menu::new(row.sub.clone()))));
    }

    /// Left, or Escape, in a sub-menu the keyboard went into: it closes and
    /// the keyboard is back on its row. False when the keyboard is in the
    /// top menu.
    fn back(&mut self) -> bool {
        let Some((_, child)) = &mut self.open else {
            return false;
        };
        if child.cursor.is_none() {
            return false;
        }
        if child.back() {
            return true;
        }
        self.open = None;
        true
    }

    /// Opened from a key: its first row it can pick is the keyboard's, so
    /// Enter runs it and the arrows move on.
    pub fn keyed(mut self) -> Self {
        self.step(1);
        self
    }

    /// Row `index`, a danger row, armed already: one click or Enter runs
    /// it, as when a key asked for the danger.
    pub fn armed(mut self, index: usize) -> Self {
        self.armed = Some(index);
        self.cursor = Some(index);
        self
    }

    /// Moves the keyboard's row `by` rows over the rows it can pick,
    /// round the ends; from none, Down takes the first and Up the last.
    fn step(&mut self, by: isize) {
        let live: Vec<usize> = (0..self.rows.len())
            .filter(|i| !self.rows[*i].inert())
            .collect();
        if live.is_empty() {
            self.cursor = None;
            return;
        }
        let n = live.len() as isize;
        let at = match self.cursor.and_then(|c| live.iter().position(|i| *i == c)) {
            Some(at) => (at as isize + by).rem_euclid(n),
            None if by < 0 => n - 1,
            None => 0,
        };
        self.cursor = Some(live[at as usize]);
    }

    fn pick(&mut self, index: usize) -> Pick {
        let Some(row) = self.rows.get(index).cloned() else {
            return Pick::Nothing;
        };
        if row.inert() {
            return Pick::Nothing;
        }
        if !row.sub.is_empty() {
            self.armed = None;
            let mut child = Menu::new(row.sub);
            // Opened from the keyboard, the keyboard goes on in it.
            if self.cursor.is_some() {
                self.cursor = Some(index);
                child.step(1);
            }
            self.open = Some((index, Box::new(child)));
            return Pick::Stays;
        }
        if row.danger && self.armed != Some(index) {
            self.armed = Some(index);
            return Pick::Stays;
        }
        match row.run {
            Some(run) => Pick::Run(run),
            None => Pick::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row whose act is known by `name`, to tell which one ran.
    fn act(name: &'static str) -> MenuRow {
        MenuRow::new(name, |_, _| {})
    }

    /// The label of the row whose act `outcome` runs, searched through
    /// `rows` and their sub-rows; None when nothing runs.
    fn ran(outcome: Outcome, rows: &[MenuRow]) -> Option<String> {
        let Outcome::Run(run) = outcome else {
            return None;
        };
        fn find(run: &Run, rows: &[MenuRow]) -> Option<String> {
            rows.iter().find_map(|r| match &r.run {
                Some(x) if Rc::ptr_eq(x, run) => Some(r.label.clone()),
                _ => find(run, &r.sub),
            })
        }
        Some(find(&run, rows).expect("a row's own act"))
    }

    fn rows() -> Vec<MenuRow> {
        vec![
            MenuRow::note("Says"),
            act("Split"),
            MenuRow::rule(),
            act("Claim").refused("Nothing to claim."),
            MenuRow::sub("Windows", Some("2".into()), vec![act("1"), act("2")]),
            act("Kill").danger(),
        ]
    }

    #[test]
    fn a_note_a_rule_or_a_refused_row_never_runs() {
        let rows = rows();
        let mut m = Menu::new(rows.clone());
        for i in [0, 2, 3] {
            assert!(matches!(m.input(Input::Pick(&[], i)), Outcome::Ignored));
        }
        assert_eq!(
            ran(m.input(Input::Pick(&[], 1)), &rows).as_deref(),
            Some("Split")
        );
    }

    #[test]
    fn a_danger_row_runs_on_the_second_pick_only() {
        let rows = rows();
        let mut m = Menu::new(rows.clone());
        assert!(
            matches!(m.input(Input::Pick(&[], 5)), Outcome::Changed),
            "armed"
        );
        assert_eq!(
            ran(m.input(Input::Pick(&[], 5)), &rows).as_deref(),
            Some("Kill")
        );

        // Armed already, as a confirm opens: one pick runs it.
        let mut m = Menu::new(rows.clone()).armed(5);
        assert_eq!(
            ran(m.input(Input::Key(Key::Choose)), &rows).as_deref(),
            Some("Kill")
        );
    }

    #[test]
    fn the_keys_step_over_what_cannot_run_and_go_on_into_a_sub_menu() {
        let rows = rows();
        let mut m = Menu::new(rows.clone()).keyed();
        // Down from Split passes the rule and the refused row.
        m.input(Input::Key(Key::Down));
        assert!(
            matches!(m.input(Input::Key(Key::Choose)), Outcome::Changed),
            "Windows opens"
        );
        m.input(Input::Key(Key::Down));
        assert_eq!(
            ran(m.input(Input::Key(Key::Choose)), &rows).as_deref(),
            Some("2")
        );

        // Left backs out of the sub-menu; Escape in the top menu is not the
        // menu's, so the stack closes it.
        let mut m = Menu::new(rows.clone()).keyed();
        m.input(Input::Key(Key::Down));
        m.input(Input::Key(Key::Choose));
        assert!(matches!(m.input(Input::Key(Key::Back)), Outcome::Changed));
        assert!(matches!(m.input(Input::Key(Key::Back)), Outcome::Ignored));
        m.input(Input::Key(Key::Down));
        assert!(
            matches!(m.input(Input::Key(Key::Choose)), Outcome::Changed),
            "the keys went on from Windows to the danger row, which arms"
        );
        assert_eq!(
            ran(m.input(Input::Key(Key::Choose)), &rows).as_deref(),
            Some("Kill")
        );
    }

    #[test]
    fn up_from_nothing_takes_the_last_row_and_down_goes_round() {
        let rows = rows();
        let mut m = Menu::new(rows.clone());
        m.input(Input::Key(Key::Up));
        assert!(
            matches!(m.input(Input::Key(Key::Choose)), Outcome::Changed),
            "Kill arms"
        );
        m.input(Input::Key(Key::Down));
        assert_eq!(
            ran(m.input(Input::Key(Key::Choose)), &rows).as_deref(),
            Some("Split")
        );
    }

    #[test]
    fn the_pointer_and_the_keys_share_one_lit_row() {
        let rows = rows();
        let mut m = Menu::new(rows.clone());
        // Pointing at Windows opens its rows; pointing into them gives the
        // keys to the sub-menu, and Enter runs the row pointed at.
        m.input(Input::Point(&[], 4));
        m.input(Input::Point(&[4], 1));
        assert_eq!(
            ran(m.input(Input::Key(Key::Choose)), &rows).as_deref(),
            Some("2")
        );

        // Back on Windows the keys are the top menu's, and Down goes on
        // from the row pointed at.
        let mut m = Menu::new(rows.clone());
        m.input(Input::Point(&[], 4));
        m.input(Input::Point(&[4], 0));
        m.input(Input::Point(&[], 4));
        m.input(Input::Point(&[], 1));
        assert!(m.open_child().is_none(), "another row closes the sub-menu");
        m.input(Input::Key(Key::Down));
        assert_eq!(m.lit(), Some(4));
        m.input(Input::Point(&[], 0));
        assert_eq!(m.lit(), Some(4), "a note lights nothing");
    }

    #[test]
    fn a_row_without_keys_takes_its_labels_first_free_letter_after_those_asked_for() {
        let rows = vec![
            act("Open"),
            act("Open to the side"),
            act("Rename").key("o"),
            act("Gone").refused("Not here."),
            MenuRow::note("A note"),
        ];
        let m = Menu::new(rows);
        let keys: Vec<_> = m.rows().iter().map(|r| r.row_key()).collect();
        let l = |c| Some(RowKey::Letter(c));
        // Rename asked for O: Open takes P, the next Open E.
        assert_eq!(keys, [l('p'), l('e'), l('o'), None, None]);
    }

    #[test]
    fn rows_of_one_name_take_digits_when_their_letters_run_out() {
        // Files' open tabs: six mod.rs among others.
        let mut rows: Vec<MenuRow> = (0..6).map(|_| act("mod.rs")).collect();
        rows.extend([act("main.rs"), act("Cargo.toml"), act("README.md")]);
        rows.push(MenuRow::sub(
            "Close",
            None,
            (0..12).map(|_| act("x")).collect(),
        ));
        let m = Menu::new(rows);
        let keys: Vec<_> = m.rows().iter().map(|r| r.row_key()).collect();
        let l = |c| Some(RowKey::Letter(c));
        assert_eq!(
            keys,
            [
                l('m'),
                l('o'),
                l('d'),
                l('r'),
                l('s'),
                l('1'),
                l('a'),
                l('c'),
                l('e'),
                l('l')
            ]
        );
        // Twelve x's: X, then nine digits, and two picked by pointer only.
        assert_eq!(m.unkeyed().len(), 2);
    }

    #[test]
    fn a_rows_key_picks_it_only_in_the_menu_the_keyboard_is_in() {
        let rows = vec![
            act("Copy path").key("c"),
            MenuRow::sub(
                "Send",
                None,
                vec![act("Claude").key("c"), act("Codex").key("x")],
            ),
            act("Cut").key("c").refused("Nothing to cut."),
            act("Delete").danger().delete_key(),
        ];
        let mut m = Menu::new(rows.clone());
        let key = |c| Input::Key(Key::Row(RowKey::Letter(c)));
        assert_eq!(ran(m.input(key('c')), &rows).as_deref(), Some("Copy path"));

        // The same letter in a sub-menu is that menu's, once the keyboard
        // is in it.
        let mut m = Menu::new(vec![
            act("Copy path").key("c"),
            MenuRow::sub("Send", None, vec![act("Claude").key("c")]).key("s"),
        ]);
        let all = m.rows().to_vec();
        assert!(matches!(m.input(key('s')), Outcome::Changed), "Send opens");
        assert_eq!(ran(m.input(key('c')), &all).as_deref(), Some("Claude"));

        // A letter no row has is not the menu's; a refused row has none.
        let mut m = Menu::new(rows.clone());
        assert!(matches!(m.input(key('q')), Outcome::Ignored));
        assert!(
            m.rows()[2].row_key().is_none(),
            "a refused row takes no key"
        );

        // Delete arms the row that deletes; again runs it.
        let del = Input::Key(Key::Row(RowKey::Delete));
        assert!(matches!(
            m.input(Input::Key(Key::Row(RowKey::Delete))),
            Outcome::Changed
        ));
        assert_eq!(ran(m.input(del), &rows).as_deref(), Some("Delete"));
    }

    #[test]
    fn a_taken_letter_gives_way_to_the_rows_alternate() {
        let m = Menu::new(vec![
            act("Copy").key("c"),
            act("Copy path").key("cp"),
            act("Cut").key("c"),
            MenuRow::note("Says").key("s"),
        ]);
        let keys: Vec<_> = m.rows().iter().map(|r| r.row_key()).collect();
        assert_eq!(
            keys,
            [
                Some(RowKey::Letter('c')),
                Some(RowKey::Letter('p')),
                Some(RowKey::Letter('u')),
                None
            ],
            "first come keeps its letter, the second takes one of its \
             label's; a note takes none"
        );
        assert_eq!(Key::named("delete"), Some(Key::Row(RowKey::Delete)));
        assert_eq!(Key::named("C"), Some(Key::Row(RowKey::Letter('c'))));
        assert_eq!(Key::named("f5"), None, "not a row's key");
    }
}
