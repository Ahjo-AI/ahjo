pub mod boundary;
pub mod calendar;
pub mod chart;
pub mod code;
pub mod comment;
pub mod cursor;
pub mod day_range;
pub mod dial;
pub mod document;
pub mod drag;
pub mod field;
pub mod finder;
pub mod fit;
pub mod grip;
pub mod inline_edit;
pub mod kit;
pub mod markdown;
pub mod marks;
pub mod merge;
pub mod pane;
pub mod path_picker;
pub mod pick;
pub mod select;
pub mod syntax;
pub mod theme_picker;
mod typing;
pub mod undo;
pub mod what_moved;

/// The key context of what hands the keys to a program, such as a terminal
/// with a session.
pub const TYPED_INTO: &str = "TypedInto";

/// The keyboard is in a field, in an editor that is being edited or in a
/// terminal with a session, as the window was last drawn.
pub fn is_typing(window: &gpui::Window) -> bool {
    let typed = [field::CONTEXT, code::EDITING, TYPED_INTO];
    (window.context_stack().iter()).any(|context| typed.iter().any(|t| context.contains(t)))
}
