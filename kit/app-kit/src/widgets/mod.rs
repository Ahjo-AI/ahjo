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
pub mod inline_edit;
pub mod kit;
pub mod markdown;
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

/// The keyboard is in a field, or in an editor that is being edited, as the
/// window was last drawn.
pub fn is_typing(window: &gpui::Window) -> bool {
    (window.context_stack().iter())
        .any(|context| context.contains(field::CONTEXT) || context.contains(code::EDITING))
}
