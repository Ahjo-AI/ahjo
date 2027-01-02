//! The shared kit: every control is drawn from here, at CHROTE's measures,
//! never improvised in a view.

use crate::theme::{Theme, size, ty};
use gpui::{
    AnimationExt, App, BoxShadow, Div, ElementId, FontWeight, Hsla, SharedString, Stateful,
    StyleRefinement, Window, div, point, prelude::*, px,
};

/// A field's or a section's label: the theme's group label, quieter.
pub fn label(t: &Theme, text: impl Into<SharedString>) -> Div {
    group_label(t, text).text_color(t.dim)
}

/// A group's name: the display face, small and weighted, in the theme's
/// case, its letters spaced by the theme's tracking. It clips rather than
/// wraps.
pub fn group_label(t: &Theme, text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    let words = t.label_case(&text);
    let d = div()
        .flex()
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(t.ty.display)
        .font_weight(t.ty.display_weight)
        .text_size(px(t.ty.group))
        .text_color(t.text2);
    if t.ty.tracking <= 0. {
        return d.child(words);
    }
    // Text has no letter spacing of its own: each letter stands apart.
    d.gap(px(t.ty.tracking)).children(words.chars().map(|c| {
        if c == ' ' {
            div().flex_none().w(px(t.ty.group * 0.3))
        } else {
            div().flex_none().child(c.to_string())
        }
    }))
}

/// A page's name at the head of the page: every page draws it the same,
/// in the theme's display face.
pub fn page_title(t: &Theme, text: impl Into<SharedString>) -> Div {
    let text = text.into();
    let selector = format!("page-title-{text}");
    div()
        .debug_selector(move || selector)
        .flex_none()
        .font_family(t.ty.display)
        .font_weight(t.ty.display_weight)
        .text_size(px(ty::PAGE))
        .text_color(t.text)
        .child(text)
}

/// A number worth reading at a glance, in `colour` (the text's unless it
/// is a state), with its unit small after it, on more lines where the room
/// is short.
pub fn glance(
    t: &Theme,
    value: impl Into<SharedString>,
    unit: impl Into<SharedString>,
    colour: Option<Hsla>,
) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(4.))
        .child(
            div()
                .flex_none()
                .font_family(t.ty.display)
                .font_weight(t.ty.display_weight)
                .text_size(px(ty::GLANCE))
                .line_height(px(ty::GLANCE * 1.1))
                .text_color(colour.unwrap_or(t.text))
                .child(value.into()),
        )
        .child(
            div()
                .min_w_0()
                .font_family(t.ty.display)
                .text_size(px(ty::TITLE))
                .text_color(t.text2)
                .child(unit.into()),
        )
}

/// How many a group holds: a small number on a quiet plate.
pub fn count(t: &Theme, n: usize) -> Div {
    div()
        .flex_none()
        .min_w(px(size::COUNT))
        .h(px(size::COUNT))
        .px(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size::RADIUS))
        .bg(t.raised)
        .text_size(px(size::SMALL - 1.))
        .text_color(t.text2)
        .child(n.to_string())
}

/// The bar at a page's head, as high as the tab bar: its title, a note,
/// and its actions to the right.
pub fn page_bar(t: &Theme) -> Div {
    div()
        .flex_none()
        .h(px(size::TAB_BAR))
        .px(px(crate::theme::board::PAD))
        .flex()
        .items_center()
        .gap(px(12.))
        .border_b_1()
        .border_color(t.divider)
}

/// The focus ring of a control filled with the accent, on which the line the
/// others take would hardly show: the accent again, a line of ground between.
fn ring(t: &Theme) -> impl Fn(StyleRefinement) -> StyleRefinement + 'static {
    let (ground, accent) = (t.bg, t.accent);
    move |s| {
        s.border_color(ground).shadow(vec![BoxShadow {
            color: accent,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: false,
        }])
    }
}

/// A small switch, reachable with Tab and flipped with Space or Enter.
pub fn toggle(t: &Theme, id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let accent = t.accent;
    div()
        .id(id)
        .tab_index(0)
        .w(px(36.))
        .h(px(20.))
        .flex_none()
        .rounded_full()
        .p(px(2.))
        .flex()
        .when(on, |d| d.justify_end())
        .bg(if on { t.accent } else { t.raised })
        .border_1()
        .border_color(if on { t.accent } else { t.divider })
        .map(|d| match on {
            true => d.focus(ring(t)),
            false => d.focus(move |s| s.border_color(accent)),
        })
        .cursor_pointer()
        .child(
            div()
                .size(px(14.))
                .rounded_full()
                .bg(if on { t.on_accent() } else { t.text2 }),
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The one button that acts: accent fill.
    Primary,
    /// Outlined.
    Plain,
    /// Words only, for a header or a row.
    Quiet,
}

/// A [`joined_part`]'s padding either side.
pub const JOINED_PAD: f32 = 12.;

/// A few choices that belong together, joined in one outlined row of
/// [`joined_part`]s: the user's panels on the app's bar.
pub fn joined(t: &Theme) -> Div {
    div()
        .flex_none()
        .h(px(size::CONTROL))
        .flex()
        .items_stretch()
        .overflow_hidden()
        .rounded(px(size::RADIUS))
        .border_1()
        .border_color(t.divider)
}

/// One of them: the `chosen` one filled, its words in weight. A press on it
/// leaves the keyboard where it is.
pub fn joined_part(
    t: &Theme,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    chosen: bool,
) -> Stateful<Div> {
    joined_ground(t, id, chosen)
        .flex_none()
        .child(text.into())
        .child(crate::pointer::watch())
}

/// A [`joined_part`] with nothing in it yet.
fn joined_ground(t: &Theme, id: impl Into<ElementId>, chosen: bool) -> Stateful<Div> {
    let lit = t.text;
    div()
        .id(id)
        .relative()
        .px(px(JOINED_PAD))
        .flex()
        .items_center()
        .border_r_1()
        .border_color(t.divider)
        .text_size(px(size::TEXT))
        .text_color(if chosen { t.text } else { t.text2 })
        .when(chosen, |d| d.bg(t.raised).font_weight(FontWeight::SEMIBOLD))
        .hover(move |d| d.text_color(lit))
        .cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
}

/// Which node a page shows or makes something on: its nodes' names joined in
/// one row, the `chosen` one filled, one that is not linked saying why. None
/// with fewer than two. Where the column is too narrow for the names the
/// longest shorten first, and say the whole name to the pointer, so that
/// each node can be told and pressed.
pub fn node_choice(
    t: &Theme,
    id: &str,
    nodes: &[crate::host::Node],
    chosen: &str,
    pick: impl Fn(&ahjo_core::NodeId, &mut Window, &mut App) + 'static,
) -> Option<Div> {
    if nodes.len() < 2 {
        return None;
    }
    Some(div().flex().child(NodeChoice {
        t: t.clone(),
        id: id.to_owned(),
        nodes: nodes.to_vec(),
        chosen: chosen.to_owned(),
        pick: std::rc::Rc::new(pick),
    }))
}

type PickNode = std::rc::Rc<dyn Fn(&ahjo_core::NodeId, &mut Window, &mut App)>;

/// A [`node_choice`], drawn once the width of its letters is known.
#[derive(IntoElement)]
struct NodeChoice {
    t: Theme,
    id: String,
    nodes: Vec<crate::host::Node>,
    chosen: String,
    pick: PickNode,
}

impl gpui::RenderOnce for NodeChoice {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let t = &self.t;
        let text = window.text_system().clone();
        // As its letters are drawn: one of a wide script takes two's room.
        let wide = |words: &str, size: f32| {
            let run = gpui::TextRun {
                len: words.len(),
                font: gpui::font(crate::theme::FAMILY),
                color: t.text,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = text.shape_line(words.to_owned().into(), px(size), &[run], None);
            f32::from(line.width).ceil()
        };
        let mut whole = 0.;
        let parts: Vec<_> = (self.nodes.iter())
            .map(|node| {
                let selector = format!("{}-{}", self.id, node.id);
                let (pick, node_id) = (self.pick.clone(), node.id.clone());
                let name_w = wide(&node.name, size::TEXT);
                let word = node.trouble.map(|trouble| trouble.word());
                let word_w = word.map_or(0., |word| size::HEAD_GAP + wide(word, size::SMALL));
                // Its padding and its rule.
                let part_w = name_w + word_w + 2. * JOINED_PAD + 1.;
                whole += part_w;
                let given = std::rc::Rc::new(std::cell::Cell::new(name_w));
                let (full, room) = (tip(node.name.clone()), given.clone());
                // Each grows alike from nothing to its own width: a short
                // name is whole before a long one takes more.
                joined_ground(
                    t,
                    SharedString::from(selector.clone()),
                    node.id.as_str() == self.chosen,
                )
                .flex_grow_1()
                .flex_basis(px(0.))
                .min_w(px(word_w + 2. * JOINED_PAD + 1.))
                .max_w(px(part_w))
                .gap(px(size::HEAD_GAP))
                .child(
                    div()
                        .relative()
                        .min_w_0()
                        .truncate()
                        .child(node.name.clone())
                        .child(
                            gpui::canvas(
                                move |bounds, _, _| given.set(bounds.size.width.into()),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        ),
                )
                .when_some(word, |part, word| {
                    let said = format!("{selector}-{word}");
                    part.text_color(t.dim).child(
                        div()
                            .flex_none()
                            .text_size(px(size::SMALL))
                            .font_weight(FontWeight::NORMAL)
                            .debug_selector(move || said)
                            .child(word),
                    )
                })
                .child(crate::pointer::watch())
                .tooltip(move |window, cx| match room.get() + 1. < name_w {
                    true => full(window, cx),
                    false => cx.new(|_| Tip(SharedString::default())).into(),
                })
                .debug_selector(move || selector)
                .on_click(move |_, window, cx| pick(&node_id, window, cx))
            })
            .collect();
        // As wide as its names and its outline, and never past the column.
        joined(t)
            .flex_shrink_1()
            .w(px(whole + 2.))
            .min_w_0()
            .children(parts)
    }
}

/// How the tab bar draws its tabs: spaced out where the window has room
/// for every page's tab, close together where it has not. The shell sets
/// it as it draws the bar; every tab on the bar reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabStyle {
    pub compact: bool,
}

impl gpui::Global for TabStyle {}

/// A tab's padding either side, spaced out and compact.
pub const TAB_PAD: f32 = 16.;
pub const TAB_PAD_COMPACT: f32 = 10.;
/// Between what stands on a tab.
pub const TAB_GAP: f32 = 6.;

fn compact(cx: &App) -> bool {
    cx.try_global::<TabStyle>().is_some_and(|s| s.compact)
}

/// A tab's label: its words as written.
pub fn tab_label(title: &str) -> Div {
    let selector = format!("tab-label-{title}");
    div()
        .debug_selector(move || selector)
        .child(title.to_string())
}

/// One tab on the tab bar: the active one in weight over a bar of the
/// accent, standing on the bar's rule; the others words. It never shrinks.
pub fn tab(t: &Theme, id: impl Into<ElementId>, active: bool, cx: &App) -> Stateful<Div> {
    let text = t.text;
    div()
        .id(id)
        .relative()
        .flex_none()
        .px(px(if compact(cx) {
            TAB_PAD_COMPACT
        } else {
            TAB_PAD
        }))
        .flex()
        .items_center()
        .gap(px(TAB_GAP))
        .cursor_pointer()
        .text_size(px(size::TEXT))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active { t.text } else { t.text2 })
        .hover(move |d| d.text_color(text))
        .when(active, |d| {
            // The mark draws out from the middle as the tab is chosen.
            d.child(
                div()
                    .absolute()
                    .bottom_0()
                    .h(px(size::TAB_MARK))
                    .bg(t.accent)
                    .with_animation(
                        "tab-mark",
                        gpui::Animation::new(std::time::Duration::from_millis(
                            crate::theme::motion::TAB_IN,
                        ))
                        .with_easing(gpui::ease_out_quint()),
                        |d, x| {
                            let inset = size::TAB_MARK_INSET + size::TAB_MARK_DRAW * (1. - x);
                            d.left(px(inset)).right(px(inset)).opacity(x)
                        },
                    ),
            )
        })
}

/// The bar tabs sit on: its rule along the bottom, drawn first so the
/// active card covers it, and room above the cards that whatever else is
/// on the bar shares, so all of it stands on one line.
pub fn tab_bar(t: &Theme) -> Div {
    div()
        .relative()
        .flex()
        .items_stretch()
        .bg(t.bg)
        .pt(px(size::TAB_CARD_TOP))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(1.))
                .bg(t.divider),
        )
}

/// A button, reachable with Tab and pressed with Enter or Space. A click
/// on it leaves the keyboard to the page around it.
pub fn button(
    t: &Theme,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    kind: Kind,
) -> Stateful<Div> {
    let b = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(size::CONTROL))
        .px(px(10.))
        .rounded(px(size::RADIUS))
        .text_size(px(size::TEXT))
        .cursor_pointer()
        .relative()
        .keyboard_stop()
        // The key that presses it does nothing more in the page around it.
        .on_key_down(|e, _, cx| {
            let key = &e.keystroke;
            if matches!(key.key.as_str(), "enter" | "space") && !key.modifiers.modified() {
                cx.stop_propagation();
            }
        })
        .child(text.into())
        // A press here quiets its tooltip and places the menu it opens.
        .child(crate::pointer::watch());
    let accent = t.accent;
    let text = t.text;
    // A hairline every kind has, so focus (Tab) can colour it without a jump.
    let b = b.border_1();
    match kind {
        Kind::Primary => b
            .bg(t.accent)
            .border_color(t.accent)
            .text_color(t.on_accent())
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| s.opacity(crate::theme::fade::HOVER))
            .focus(ring(t)),
        Kind::Plain => b
            .border_color(t.divider)
            .text_color(t.text)
            .hover(move |s| s.border_color(accent))
            .focus(move |s| s.border_color(accent)),
        Kind::Quiet => b
            .px(px(6.))
            .border_color(gpui::transparent_black())
            .text_color(t.text2)
            .hover(move |s| s.text_color(text))
            .focus(move |s| s.border_color(accent)),
    }
}

/// An act written as words in running text: where a thing came from, a
/// path that opens, "3 more lines". It wraps with the text around it, in
/// the colour the page gives it, and lights and underlines under the
/// pointer.
pub fn link(
    t: &Theme,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    colour: Hsla,
) -> Stateful<Div> {
    let lit = t.text;
    let accent = t.accent;
    div()
        .id(id)
        .relative()
        .cursor_pointer()
        .text_color(colour)
        .border_b_1()
        .border_color(gpui::transparent_black())
        .hover(move |s| s.text_color(lit).border_color(lit))
        .focus(move |s| s.border_color(accent))
        .child(text.into())
        .child(crate::pointer::watch())
}

/// What shows the rest of a text cut short, or cuts it again once `open`,
/// the same wherever a text folds. The page keeps whether it is open.
pub fn fold(t: &Theme, id: impl Into<ElementId>, open: bool) -> Stateful<Div> {
    link(t, id, if open { "Show less" } else { "Show all" }, t.text2)
}

/// Running text with some of its words as links, drawn as [`link`]
/// draws one, in the running text rather than beside it: in `colour`,
/// lit and underlined under the pointer, which shows a hand. `links` are
/// byte ranges of `text`; a click on one gives its index to `on_click`.
/// The text wraps as prose does. A page finds its links by their shape,
/// such as [`crate::text::paths::find`].
pub fn linked_text(
    t: &Theme,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    links: Vec<std::ops::Range<usize>>,
    colour: Hsla,
    on_click: impl Fn(usize, &mut gpui::Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let id: ElementId = id.into();
    let text: SharedString = text.into();
    let name = id.to_string();
    let lit = HOVERED.with_borrow(|h| h.as_ref().filter(|(n, _)| *n == name).map(|(_, i)| *i));
    let styles = links
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let on = lit == Some(i);
            let style = gpui::HighlightStyle {
                color: Some(if on { t.text } else { colour }),
                underline: on.then_some(gpui::UnderlineStyle {
                    color: Some(t.text),
                    thickness: px(1.),
                    wavy: false,
                }),
                ..Default::default()
            };
            (r.clone(), style)
        })
        .collect::<Vec<_>>();
    let styled = gpui::StyledText::new(text).with_highlights(styles);
    if links.is_empty() {
        return styled.into_any_element();
    }
    let ranges = links.clone();
    gpui::InteractiveText::new(id, styled)
        .on_click(links, on_click)
        .on_hover(move |at, _, window, _| {
            let now = at.and_then(|at| ranges.iter().position(|r| r.contains(&at)));
            let was =
                HOVERED.with_borrow(|h| h.as_ref().filter(|(n, _)| *n == name).map(|(_, i)| *i));
            if now != was {
                HOVERED.with_borrow_mut(|h| {
                    *h = match now {
                        Some(i) => Some((name.clone(), i)),
                        None => h.take().filter(|(n, _)| *n != name),
                    }
                });
                window.refresh();
            }
        })
        .into_any_element()
}

thread_local! {
    /// The link of a [`linked_text`] under the pointer, by the text's id:
    /// one at a time.
    static HOVERED: std::cell::RefCell<Option<(String, usize)>> = const { std::cell::RefCell::new(None) };
}

/// The one close control: a small drawn ×, saying "Close" and the keys
/// that close it too (`keys`, when there are any) on hover. Every surface
/// that opens shows it (docs/adr/0002), so Escape is not the only way to
/// close one: the kit's popups (at the frame's top right), the panel's
/// header and the status line draw it themselves; a layer has it at the
/// top right of its card, or of the room a covering layer fills; and a
/// thing opened in place in a page (Brain's reading sheet, a find bar,
/// Desk's pen) puts it at its own head, wired to close itself. A menu, a
/// confirm, an edit in place and a toast have none. A click on it closes
/// its surface as Escape does, asking a popup's `may_close` first.
pub fn close(t: &Theme, id: impl Into<SharedString>, keys: Option<&str>) -> Stateful<Div> {
    let why = match keys {
        Some(keys) => format!("Close ({keys})"),
        None => "Close".to_string(),
    };
    cross(t, id).tooltip(tip(why))
}

/// The close control's ×, for something taken away that is not a surface
/// closing (a session off a tab, a target off Send): the caller says what
/// it does in its tip. It is [`size::CLOSE`] square; a caller in a tight
/// place may size it smaller, down to the cross.
pub fn cross(t: &Theme, id: impl Into<SharedString>) -> Stateful<Div> {
    let id: SharedString = id.into();
    let selector = id.clone();
    let (ink, raised) = (t.text2, t.raised);
    div()
        .id(ElementId::Name(id))
        .debug_selector(move || selector.to_string())
        .flex_none()
        .size(px(size::CLOSE))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size::RADIUS))
        .cursor_pointer()
        .hover(move |s| s.bg(raised))
        // A press here quiets its tooltip, as on every kit button.
        .child(crate::pointer::watch())
        // Drawn, not the font's ×: that sits at a third of its size and
        // on the text's baseline rather than the middle.
        .child(
            gpui::canvas(
                |_, _, _| {},
                move |b: gpui::Bounds<gpui::Pixels>, _, window, _| {
                    let o = b.origin;
                    let at = |x: f32, y: f32| gpui::point(o.x + px(x), o.y + px(y));
                    let g = size::CLOSE_GLYPH;
                    let mut path = gpui::PathBuilder::stroke(px(size::CLOSE_LINE));
                    path.move_to(at(0., 0.));
                    path.line_to(at(g, g));
                    path.move_to(at(g, 0.));
                    path.line_to(at(0., g));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, ink);
                    }
                },
            )
            .flex_none()
            .size(px(size::CLOSE_GLYPH)),
        )
}

/// One option of a choice (Settings' choices, Work's layouts, a form's
/// sessions and schedule): the chosen one filled as the primary button
/// is, the others outlined, so what is chosen reads at a glance.
pub fn option(
    t: &Theme,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    chosen: bool,
) -> Stateful<Div> {
    button(
        t,
        id,
        text,
        if chosen { Kind::Primary } else { Kind::Plain },
    )
}

/// A key cap: filled for the modifier, outlined for the key.
pub fn cap(t: &Theme, text: &str, filled: bool) -> Div {
    let c = div()
        .px(px(6.))
        .h(px(22.))
        .flex()
        .items_center()
        .rounded(px(size::RADIUS_SMALL))
        .text_size(px(size::NOTE))
        .font_weight(FontWeight::BOLD)
        .child(text.to_string());
    if filled {
        c.bg(t.accent).text_color(t.on_accent())
    } else {
        c.border_1().border_color(t.text2).text_color(t.text)
    }
}

/// The key that picks a thing while its popup has the keyboard, at the
/// head of the thing: a menu's row (AH84 Q2), a card's act.
pub fn letter(t: &Theme, key: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(4.))
        .min_w(px(16.))
        .h(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size::RADIUS_SMALL))
        .border_1()
        .border_color(t.divider)
        .text_size(px(size::SMALL))
        .text_color(t.text2)
        .child(key.into())
}

/// Caps joined with `+`, as the keys panel and the echo show them.
pub fn caps(t: &Theme, list: &[String]) -> Div {
    let mut row = div().flex().items_center().gap(px(6.));
    for (i, c) in list.iter().enumerate() {
        if i > 0 {
            row = row.child(div().text_color(t.dim).text_size(px(size::NOTE)).child("+"));
        }
        // Every cap but the key itself is a modifier (Ctrl, Shift).
        row = row.child(cap(t, c, i + 1 < list.len()));
    }
    row
}

/// A user's square: their initial on their identity colour.
pub fn user_square(t: &Theme, user: &str) -> Div {
    let initial = user
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    div()
        .flex_none()
        .size(px(14.))
        .rounded(px(size::RADIUS_TAG))
        .bg(t.identity_of(user))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(INITIAL))
        .font_weight(FontWeight::BOLD)
        .text_color(t.text)
        .child(initial)
}

/// Where something runs: its node's name, in a colour of its own.
pub fn node_label(t: &Theme, name: &str) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.identity_of(name))
        .child(name.to_string())
}

/// The mark of a session with news for the user: a dot in the colour
/// of what waits for them.
pub fn waiting_dot(t: &Theme) -> Div {
    state_dot(t.needs)
}

/// A state's dot: running, done, failed or waiting, in its colour.
pub fn state_dot(colour: Hsla) -> Div {
    div()
        .flex_none()
        .size(px(size::DOT))
        .rounded_full()
        .bg(colour)
}

/// The box of a row that several are chosen among, ticked when it `is_on`.
pub fn tick(t: &Theme, is_on: bool) -> Div {
    div()
        .flex_none()
        .size(px(14.))
        .rounded(px(size::RADIUS_SMALL))
        .border_1()
        .border_color(if is_on { t.accent } else { t.text2 })
        .when(is_on, |d| d.bg(t.accent))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size::TINY))
        .text_color(t.on_accent())
        .when(is_on, |d| d.child("✓"))
}

/// A popup's frame: raised surface, hairline, shadow.
pub fn panel(t: &Theme) -> Div {
    div()
        .bg(t.surface)
        .border_1()
        .border_color(t.divider)
        .rounded(px(size::RADIUS_PANEL))
        .shadow_lg()
        .text_color(t.text)
        .text_size(px(size::TEXT))
}

/// A thin rule.
pub fn rule(t: &Theme) -> Div {
    div().h(px(1.)).w_full().bg(t.divider)
}

/// Laid in an element, calls `on` each time it is painted with all of the
/// element in view: neither scrolled nor cut off.
pub fn when_seen(on: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let view = window.content_mask().bounds;
            // Layout rounds to whole pixels.
            let slack = px(1.);
            if bounds.top() + slack >= view.top()
                && bounds.bottom() <= view.bottom() + slack
                && bounds.left() + slack >= view.left()
                && bounds.right() <= view.right() + slack
            {
                on(window, cx);
            }
        },
    )
    .absolute()
    .size_full()
    .top_0()
    .left_0()
}

/// A muted line of text.
pub fn note(t: &Theme, text: impl Into<SharedString>, c: Option<Hsla>) -> Div {
    div()
        .text_size(px(size::NOTE))
        .text_color(c.unwrap_or(t.text2))
        .child(text.into())
}

/// A small badge on a row or a tile: words in a hairline box.
pub fn badge(
    t: &Theme,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    why: String,
) -> Stateful<Div> {
    div()
        .id(id)
        .tooltip(move |_, cx| cx.new(|_| Tip(why.clone().into())).into())
        .flex_none()
        .px(px(4.))
        .h(px(16.))
        .flex()
        .items_center()
        .rounded(px(size::RADIUS_SMALL))
        .border_1()
        .border_color(t.divider)
        .text_size(px(size::TINY))
        .text_color(t.text2)
        .child(text.into())
}

/// A user's initial in its square ([`user_square`]).
const INITIAL: f32 = 9.;

/// A hover explanation, drawn like a menu: `.tooltip(kit::tip(why))`.
pub fn tip(
    why: impl Into<SharedString>,
) -> impl Fn(&mut gpui::Window, &mut App) -> gpui::AnyView + 'static {
    let why: SharedString = why.into();
    move |window, cx| {
        // Not over what its button just opened: a menu, a form, a title.
        let words = match crate::pointer::quiet(window, cx) {
            true => SharedString::default(),
            false => why.clone(),
        };
        cx.new(|_| Tip(words)).into()
    }
}

/// The words a [`Tip`] holds, drawn beside the right edge of the thing it is
/// a child of rather than at the pointer: for a row whose neighbours, or own
/// controls, a tip at the pointer would cover. The thing is `relative`, and
/// its page shows this while the pointer rests on it. In a window with no
/// room on the right it is pushed back over the thing.
pub fn side_tip(t: &Theme, words: impl Into<SharedString>) -> Div {
    let tip = tip_panel(t, words.into())
        .max_w(px(420.))
        .debug_selector(|| "side-tip".into());
    div().absolute().top_0().right_0().child(
        gpui::deferred(
            gpui::anchored()
                .snap_to_window_with_margin(px(size::POPUP_EDGE))
                .child(div().pl(px(size::ROW_PAD)).child(tip)),
        )
        .with_priority(1),
    )
}

pub struct Tip(pub SharedString);

fn tip_panel(t: &Theme, words: SharedString) -> Div {
    // Drawn outside the page's tree, so it names the app's face itself.
    panel(t)
        .font_family(crate::theme::FAMILY)
        .max_w(px(320.))
        .px(px(8.))
        .py(px(4.))
        .text_size(px(size::NOTE))
        .text_color(t.text)
        .child(words)
}

impl Render for Tip {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let t = crate::theme::theme(cx);
        if self.0.is_empty() {
            return div().into_any_element();
        }
        tip_panel(t, self.0.clone()).into_any_element()
    }
}

/// Whether a press is a double click's second, on the one rule every
/// element keeps: the first press or click does what one does, and the
/// second asks more of the same thing (a grip back to its natural width,
/// a divider evened, a window head maximized, a picture fitted). It never
/// undoes what the first did, and a third press is not a second double
/// click. Where the double click acts on what is pressed, it acts on the
/// press; a list's row acts on the release ([`super::pick::Pick::Act`]).
pub fn second_press(e: &gpui::MouseDownEvent) -> bool {
    e.click_count == 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Window};

    /// Three rows at the foot of a list, the middle one's tip showing.
    struct Foot;

    impl Render for Foot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::default();
            let row = |n: usize| {
                div()
                    .relative()
                    .h(px(28.))
                    .debug_selector(move || format!("foot-{n}"))
                    .when(n == 1, |d| {
                        d.child(side_tip(
                            &t,
                            "claude\nweek 50% left\n5 hours 90% left\nmore\nmore",
                        ))
                    })
            };
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .child(div().w(px(300.)).children((0..3).map(row)))
        }
    }

    #[gpui::test]
    fn a_side_tip_covers_no_row_and_stays_in_the_window(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Foot);
        let tip = cx.debug_bounds("side-tip").expect("drawn");
        for row in ["foot-0", "foot-1", "foot-2"] {
            let row = cx.debug_bounds(row).expect("drawn");
            assert!(!row.intersects(&tip), "{tip:?} is over {row:?}");
        }
        let window = cx.update(|window, _| window.viewport_size());
        assert!(tip.bottom() <= window.height, "{tip:?} in {window:?}");
    }

    /// Two paths in a line of prose, each a link, the words between not.
    struct Prose(std::rc::Rc<std::cell::RefCell<Vec<usize>>>);

    impl Render for Prose {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::default();
            let text = "/srv/a then /srv/b";
            let links = crate::text::paths::find(text)
                .into_iter()
                .map(|f| f.range)
                .collect();
            let clicked = self.0.clone();
            // In a row, the text is as wide as its words.
            div()
                .flex()
                .child(div().debug_selector(|| "prose".into()).child(linked_text(
                    &t,
                    "prose",
                    text,
                    links,
                    t.accent,
                    move |n, _, _| clicked.borrow_mut().push(n),
                )))
        }
    }

    #[gpui::test]
    fn a_click_on_linked_text_names_the_link_it_lands_on(cx: &mut gpui::TestAppContext) {
        let clicked = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let seen = clicked.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Prose(seen));
        let prose = cx.debug_bounds("prose").expect("drawn");
        // On the line, near its top: the box stretches below the text.
        let y = prose.top() + px(5.);
        let none = gpui::Modifiers::none();
        for x in [
            prose.left() + px(2.),
            prose.center().x,
            prose.right() - px(2.),
        ] {
            // As a hand presses: the pointer comes to it, and the text is
            // drawn again between the press and the release, which is
            // when it listens for the release.
            let at = gpui::point(x, y);
            cx.simulate_mouse_move(at, None, none);
            cx.run_until_parked();
            cx.simulate_mouse_down(at, gpui::MouseButton::Left, none);
            cx.run_until_parked();
            cx.simulate_mouse_up(at, gpui::MouseButton::Left, none);
            cx.run_until_parked();
        }
        assert_eq!(
            *clicked.borrow(),
            [0, 1],
            "the first, nothing between, the second"
        );
        // A quick tap: pressed and let go before anything is drawn again.
        let position = gpui::point(prose.left() + px(2.), y);
        cx.update(|window, cx| {
            let down = gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            };
            let up = gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
            window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
        });
        assert_eq!(*clicked.borrow(), [0, 1, 0]);
    }
}
