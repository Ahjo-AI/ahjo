//! A setting that is a table ([`Control::Table`]) as the Settings page
//! shows it: a field for each cell, a row added at the foot, each taken
//! away at its end. What is typed is kept as soon as its column takes it;
//! until then the row keeps what it had and the table says why.

use crate::kept::{self, Owner};
use ahjo_app_kit::declared::{Cell, Column};
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::{Control, Hub, Setting};
use gpui::{
    AnyWindowHandle, AppContext, Context, Entity, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use serde_json::{Map, Value};

const DATE_W: f32 = 96.;
/// Wide enough for "Cache write" on one line.
const NUMBER_W: f32 = 80.;
/// The least a cell of words has before its row takes another line.
const TEXT_LEAST: f32 = 160.;

pub(crate) struct SettingTable {
    hub: Entity<Hub>,
    owner: Owner,
    setting: &'static Setting,
    columns: &'static [Column],
    window: AnyWindowHandle,
    /// The kept rows' cells, each shown in its field.
    rows: Vec<Vec<Entity<TextField>>>,
    _fields: Vec<Subscription>,
}

impl SettingTable {
    pub(crate) fn new(
        hub: Entity<Hub>,
        owner: Owner,
        setting: &'static Setting,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let columns = match setting.control {
            Control::Table { columns } => columns,
            _ => &[],
        };
        let mut table = Self {
            hub,
            owner,
            setting,
            columns,
            window: window.window_handle(),
            rows: vec![],
            _fields: vec![],
        };
        table.refresh(true, cx);
        table
    }

    fn kept(&self, cx: &gpui::App) -> Vec<Value> {
        match kept::value(self.hub.read(cx), self.owner, self.setting) {
            Value::Array(rows) => rows,
            _ => vec![],
        }
    }

    fn keep(&self, rows: Vec<Value>, cx: &mut Context<Self>) {
        let (owner, key) = (self.owner, self.setting.key);
        self.hub
            .update(cx, |h, cx| kept::keep(h, owner, key, rows.into(), cx));
        cx.notify();
    }

    /// The fields show what is kept now; one whose words are not kept as
    /// they stand keeps them unless `drafts`.
    pub(crate) fn refresh(&mut self, drafts: bool, cx: &mut Context<Self>) {
        let kept = self.kept(cx);
        if kept.len() != self.rows.len() {
            self.fields(&kept, cx);
            return;
        }
        for (row, cells) in kept.iter().zip(&self.rows) {
            for (column, field) in self.columns.iter().zip(cells) {
                let shown = column.shown(row);
                let typed = column.parse(&field.read(cx).text);
                // "5." is kept as 5 and stays as typed while it is typed.
                let is_kept = typed == column.parse(&shown);
                if !is_kept && (drafts || typed.is_ok()) {
                    field.update(cx, |f, cx| f.set(&shown, false, cx));
                }
            }
        }
        cx.notify();
    }

    /// A field for every cell of `kept`.
    fn fields(&mut self, kept: &[Value], cx: &mut Context<Self>) {
        self._fields.clear();
        self.rows.clear();
        for (at, row) in kept.iter().enumerate() {
            let mut cells = vec![];
            for (i, column) in self.columns.iter().enumerate() {
                let field = cx.new(|cx| {
                    // Its label stands over it, and would be cut in a narrow one.
                    let label = match column.cell {
                        Cell::Text => column.label,
                        Cell::Date | Cell::Number => "",
                    };
                    let mut field = TextField::new(cx, label);
                    field.set(&column.shown(row), false, cx);
                    field
                });
                self._fields.push(
                    cx.subscribe(
                        &field,
                        move |table, _, event: &FieldEvent, cx| match event {
                            FieldEvent::Changed => table.typed(at, i, cx),
                            FieldEvent::Tab => table.focus_beside(at, i, 1, cx),
                            FieldEvent::TabBack => table.focus_beside(at, i, -1, cx),
                            _ => {}
                        },
                    ),
                );
                cells.push(field);
            }
            self.rows.push(cells);
        }
        cx.notify();
    }

    fn typed(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        cx.notify();
        let at = &self.columns[column];
        let Ok(value) = at.parse(&self.rows[row][column].read(cx).text) else {
            return;
        };
        let mut rows = self.kept(cx);
        let Some(cells) = rows.get_mut(row).and_then(Value::as_object_mut) else {
            return;
        };
        if cells.get(at.key) == value.as_ref() {
            return;
        }
        match value {
            Some(value) => cells.insert(at.key.into(), value),
            None => cells.remove(at.key),
        };
        self.keep(rows, cx);
    }

    /// The keyboard goes `by` cells on, round the table's ends.
    fn focus_beside(&self, row: usize, column: usize, by: isize, cx: &mut Context<Self>) {
        let all: Vec<_> = self.rows.iter().flatten().cloned().collect();
        let at = (row * self.columns.len() + column) as isize + by;
        let to = all[at.rem_euclid(all.len() as isize) as usize].clone();
        self.focus(to, cx);
    }

    fn focus(&self, field: Entity<TextField>, cx: &mut Context<Self>) {
        let window = self.window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| field::focus(&field, window, cx));
        });
    }

    /// A row at the foot, from today, the keyboard in its first cell.
    fn add(&mut self, cx: &mut Context<Self>) {
        let mut row = Map::new();
        for column in self.columns {
            if column.cell == Cell::Date {
                let today = jiff::Zoned::now().date().to_string();
                row.insert(column.key.into(), today.into());
            }
        }
        let mut rows = self.kept(cx);
        rows.push(row.into());
        self.keep(rows.clone(), cx);
        self.fields(&rows, cx);
        if let Some(first) = self.rows.last().and_then(|r| r.first()) {
            self.focus(first.clone(), cx);
        }
    }

    fn remove(&mut self, row: usize, cx: &mut Context<Self>) {
        let mut rows = self.kept(cx);
        if row < rows.len() {
            rows.remove(row);
            self.keep(rows.clone(), cx);
            self.fields(&rows, cx);
        }
    }

    /// Why the first cell that is not kept as typed is not.
    fn refusal(&self, cx: &gpui::App) -> Option<String> {
        self.rows.iter().find_map(|cells| {
            self.columns
                .iter()
                .zip(cells)
                .find_map(|(column, field)| column.parse(&field.read(cx).text).err())
        })
    }
}

impl Render for SettingTable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t: Theme = theme(cx).clone();
        let id = format!("setting-{}-{}", self.owner.name(), self.setting.key);
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(row, cells)| {
                let cells = cells.iter().zip(self.columns).map(|(field, column)| {
                    let selector = format!("{id}-{row}-{}", column.key);
                    let cell = match column.cell {
                        Cell::Text => div().flex_grow(1.).flex_basis(px(TEXT_LEAST)).min_w_0(),
                        Cell::Date => div().flex_none().w(px(DATE_W)),
                        Cell::Number => div().flex_none().w(px(NUMBER_W)),
                    };
                    cell.debug_selector(move || selector)
                        .child(pane::meta(&t, column.label, None))
                        .child(field.clone())
                });
                let selector = format!("{id}-{row}-remove");
                // Its cells go on to a next line where the page is too
                // narrow for one, so all of them show at every width.
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(size::HEAD_GAP))
                    .pb(px(size::HEAD_GAP))
                    .border_b_1()
                    .border_color(t.rule())
                    .children(cells)
                    .child(
                        pane::act(&t, SharedString::from(selector.clone()), "Remove")
                            .debug_selector(move || selector)
                            .on_click(cx.listener(move |table, _, _, cx| table.remove(row, cx))),
                    )
            })
            .collect();
        let selector = format!("{id}-add");
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .pt(px(size::HEAD_GAP))
            .gap(px(size::HEAD_GAP))
            .children(rows)
            .children(self.refusal(cx).map(|why| {
                div()
                    .debug_selector(|| "setting-table-refused".into())
                    .child(kit::note(&t, format!("Not kept: {why}."), Some(t.error)))
            }))
            .child(
                kit::button(&t, SharedString::from(selector.clone()), "Add", Kind::Plain)
                    .debug_selector(move || selector)
                    .on_click(cx.listener(|table, _, _, cx| table.add(cx))),
            )
    }
}
