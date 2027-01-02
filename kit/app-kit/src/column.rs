//! A column beside a page's detail (its list, its events): dragged by its
//! edge, a double press gives its first width back, and its width is kept on
//! this device by its name.

use crate::hub::Hub;
use crate::settings::keep_by_name;
use crate::theme::{size, theme};
use crate::widgets::grip::{self, Edge, Sizing};
use gpui::{App, Div, Entity, Window, prelude::*, px};

/// A column by the name its width is kept under, and how wide it is until it
/// is dragged.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub name: &'static str,
    pub first: f32,
    /// The least and the most it is dragged to.
    pub range: (f32, f32),
    /// The edge it is dragged by: the one towards the detail.
    pub edge: Edge,
}

impl Column {
    /// A list left of its detail.
    pub const fn list(name: &'static str, first: f32) -> Self {
        Self {
            name,
            first,
            range: (size::COLUMN_MIN, size::COLUMN_MAX),
            edge: Edge::Right,
        }
    }

    /// How wide it is drawn on a page `room` wide: its first width, or as
    /// dragged, but then no more than its share of the page.
    pub fn width(&self, hub: &Hub, room: f32) -> f32 {
        match hub.settings.columns.get(self.name) {
            Some(kept) => kept.clamp(self.range.0, self.most(room)),
            None => self.first.clamp(self.range.0, self.range.1),
        }
    }

    fn most(&self, room: f32) -> f32 {
        (self.range.1.min(room * size::COLUMN_SHARE)).max(self.range.0)
    }

    /// `frame` as wide as the column is on a page `room` wide, with the edge
    /// that sizes it.
    pub fn sized(
        &self,
        frame: Div,
        room: f32,
        hub: &Entity<Hub>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let t = theme(cx).clone();
        let width = self.width(hub.read(cx), room);
        let sizing = Sizing {
            drawn: width,
            kept: hub.read(cx).settings.columns.get(self.name).copied(),
            range: (self.range.0, self.most(room)),
        };
        let name = self.name;
        let keeps = Hub::on_sized(hub, move |settings, width| {
            keep_by_name(&mut settings.columns, name, width)
        });
        let id = format!("column-grip-{name}");
        let grip = grip::grip(&t, id, self.edge, sizing, window, cx, keeps);
        frame.w(px(width)).flex_none().relative().child(grip)
    }
}
