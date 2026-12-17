//! Native file picking with an in-app fallback when the desktop has no picker.
use crate::frame::{AppFrame, Layer, Surface};
use crate::host::Host;
use crate::theme::{board, size, theme};
use crate::widgets::field::{FieldEvent, TextField};
use crate::widgets::kit::{self, Kind};
use gpui::{
    App, AppContext, Context, Entity, Focusable, PathPromptOptions, Render, WeakEntity, Window,
    div, prelude::*, px,
};
use std::path::{Path, PathBuf};

const LAYER: &str = "path-picker";
type Picked = Box<dyn FnOnce(Vec<PathBuf>, &mut App)>;

/// Where the typed path field opens when the desktop has no picker: a
/// page's host, or the frame of an app that holds its own.
#[derive(Clone)]
pub enum Over {
    Host(Host),
    Frame(WeakEntity<AppFrame>),
}

impl From<Host> for Over {
    fn from(host: Host) -> Self {
        Over::Host(host)
    }
}

impl From<&Entity<AppFrame>> for Over {
    fn from(frame: &Entity<AppFrame>) -> Self {
        Over::Frame(frame.downgrade())
    }
}

impl Over {
    fn layer(&self, layer: Layer, cx: &mut App) {
        match self {
            Over::Host(host) => host.layer(layer, cx),
            Over::Frame(frame) => {
                let _ = frame.update(cx, |f, cx| f.open(Surface::Layer(layer), cx));
            }
        }
    }

    fn close(&self, cx: &mut App) {
        match self {
            Over::Host(host) => host.close_layer(LAYER, cx),
            Over::Frame(frame) => {
                let _ = frame.update(cx, |f, cx| f.close(LAYER, cx));
            }
        }
    }
}

/// What the person is choosing.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    Files,
    Folder,
    /// A file to write, which need not exist yet.
    New,
}

/// Opens the native picker. A picker error opens a path field; cancellation
/// does nothing. The callback runs only when files have been selected.
pub fn pick<T: 'static>(
    host: Host,
    prompt: &'static str,
    window: &mut Window,
    cx: &mut Context<T>,
    selected: impl FnOnce(&mut T, Vec<PathBuf>, &mut Context<T>) + 'static,
) {
    pick_paths(host, prompt, Want::Files, window, cx, selected)
}

/// [`pick`] for one folder.
pub fn pick_folder<T: 'static>(
    host: Host,
    prompt: &'static str,
    window: &mut Window,
    cx: &mut Context<T>,
    selected: impl FnOnce(&mut T, Vec<PathBuf>, &mut Context<T>) + 'static,
) {
    pick_paths(host, prompt, Want::Folder, window, cx, selected)
}

/// The native save dialog in `directory`, suggesting `name`; the path field,
/// filled with both, when the desktop has none. Cancellation does nothing;
/// `chosen` runs with the path to write.
pub fn save<T: 'static>(
    over: impl Into<Over>,
    prompt: &'static str,
    directory: &Path,
    name: &str,
    window: &mut Window,
    cx: &mut Context<T>,
    chosen: impl FnOnce(&mut T, PathBuf, &mut Context<T>) + 'static,
) {
    let over = over.into();
    let page = cx.weak_entity();
    let suggested = directory.join(name);
    let asked = cx.prompt_for_new_path(directory, Some(name));
    window
        .spawn(cx, async move |cx| {
            let answer = asked.await.map(|a| a.map(|p| p.map(|p| vec![p])));
            let _ = cx.update(|window, cx| {
                let callback: Picked = Box::new(move |paths, cx| {
                    if let Some(path) = paths.into_iter().next() {
                        let _ = page.update(cx, |page, cx| chosen(page, path, cx));
                    }
                });
                match choice(answer) {
                    Choice::Selected(paths) => callback(paths, cx),
                    Choice::Cancelled => {}
                    Choice::Fallback => {
                        let text = suggested.to_string_lossy().into_owned();
                        open(over, prompt, Want::New, Some(text), callback, window, cx)
                    }
                }
            });
        })
        .detach();
}

/// The path field straight away, without the native picker first: what
/// [`pick`] falls back to when that picker fails. A test's platform never
/// fails one, so a test opens the field this way.
pub fn field<T: 'static>(
    host: Host,
    prompt: &'static str,
    window: &mut Window,
    cx: &mut Context<T>,
    selected: impl FnOnce(&mut T, Vec<PathBuf>, &mut Context<T>) + 'static,
) {
    let page = cx.weak_entity();
    let callback: Picked = Box::new(move |paths, cx| {
        let _ = page.update(cx, |page, cx| selected(page, paths, cx));
    });
    open(host.into(), prompt, Want::Files, None, callback, window, cx);
}

fn pick_paths<T: 'static>(
    host: Host,
    prompt: &'static str,
    want: Want,
    window: &mut Window,
    cx: &mut Context<T>,
    selected: impl FnOnce(&mut T, Vec<PathBuf>, &mut Context<T>) + 'static,
) {
    let page = cx.weak_entity();
    let folders = want == Want::Folder;
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: !folders,
        directories: folders,
        multiple: !folders,
        prompt: Some(prompt.into()),
    });
    window
        .spawn(cx, async move |cx| {
            let answer = picked.await;
            let _ = cx.update(|window, cx| {
                let callback: Picked = Box::new(move |paths, cx| {
                    let _ = page.update(cx, |page, cx| selected(page, paths, cx));
                });
                match choice(answer) {
                    Choice::Selected(paths) => callback(paths, cx),
                    Choice::Cancelled => {}
                    Choice::Fallback => open(host.into(), prompt, want, None, callback, window, cx),
                }
            });
        })
        .detach();
}

enum Choice {
    Selected(Vec<PathBuf>),
    Cancelled,
    Fallback,
}

fn choice<E, C>(answer: Result<Result<Option<Vec<PathBuf>>, E>, C>) -> Choice {
    match answer {
        Ok(Ok(Some(paths))) => Choice::Selected(paths),
        Ok(Ok(None)) => Choice::Cancelled,
        Ok(Err(_)) | Err(_) => Choice::Fallback,
    }
}

fn open(
    over: Over,
    prompt: &'static str,
    want: Want,
    text: Option<String>,
    picked: Picked,
    window: &mut Window,
    cx: &mut App,
) {
    let opener = window.focused(cx);
    let view = cx.new(|cx| Picker::new(over.clone(), prompt, want, picked, window, cx));
    if let Some(text) = text {
        let field = view.read(cx).field.clone();
        field.update(cx, |f, cx| f.set(&text, false, cx));
    }
    let focus = view.read(cx).field.focus_handle(cx);
    let dropped_on = view.downgrade();
    let layer = Layer::new(LAYER, view)
        .card()
        .focus(focus.clone())
        .on_dismiss(move |window, cx| {
            if let Some(opener) = &opener {
                window.focus(opener, cx);
            }
        });
    // A file dropped anywhere over the window is picked, as on the card
    // itself; never as the file to save over.
    let layer = if want == Want::New {
        layer
    } else {
        layer.takes_drops(move |paths, _, cx| {
            let _ = dropped_on.update(cx, |picker, cx| picker.finish(paths.paths().to_vec(), cx));
        })
    };
    over.layer(layer, cx);
    window.focus(&focus, cx);
}

struct Picker {
    over: Over,
    title: &'static str,
    want: Want,
    field: Entity<TextField>,
    error: Option<String>,
    /// A file that exists, named once: the next Save replaces it.
    replacing: Option<PathBuf>,
    picked: Option<Picked>,
}

impl Picker {
    fn new(
        over: Over,
        title: &'static str,
        want: Want,
        picked: Picked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new(cx, "Path on this device"));
        cx.subscribe_in(
            &field,
            window,
            |picker: &mut Self, _, event, _, cx| match event {
                FieldEvent::Submit => picker.submit(cx),
                FieldEvent::Tab => picker.complete(cx),
                FieldEvent::Changed => {
                    picker.error = None;
                    picker.replacing = None;
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        Self {
            over,
            title,
            want,
            field,
            error: None,
            replacing: None,
            picked: Some(picked),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.field.read(cx).text.trim());
        let wrong = match self.want {
            Want::Folder => (!path.is_dir()).then_some("Enter a path to a folder on this device."),
            Want::Files => (!path.is_file()).then_some("Enter a path to a file on this device."),
            Want::New => {
                (!path.is_absolute() || path.is_dir() || !path.parent().is_some_and(Path::is_dir))
                    .then_some("Enter a whole file path, in a folder on this device.")
            }
        };
        if let Some(wrong) = wrong {
            self.error = Some(wrong.into());
            cx.notify();
            return;
        }
        // A native save dialog asks before it replaces a file; so does this.
        if self.want == Want::New && path.exists() && self.replacing.as_ref() != Some(&path) {
            self.error = Some("A file of that name is there. Save again to replace it.".into());
            self.replacing = Some(path);
            cx.notify();
            return;
        }
        self.finish(vec![path], cx);
    }

    fn finish(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let callback = self.picked.take();
        self.over.close(cx);
        if let Some(callback) = callback {
            callback(paths, cx);
        }
    }

    fn complete(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = complete(&self.field.read(cx).text) {
            self.field
                .update(cx, |field, cx| field.set(&path, false, cx));
        }
    }
}

/// Complete the final component, stopping at the common prefix of matches.
fn complete(input: &str) -> Option<String> {
    if input.is_empty() {
        return None;
    }
    let path = Path::new(input);
    let trailing = input.ends_with(std::path::MAIN_SEPARATOR);
    let (dir, prefix) = if trailing {
        (path, "")
    } else {
        (
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
            path.file_name()?.to_str()?,
        )
    };
    let mut matches: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            name.starts_with(prefix)
                .then_some((name, entry.path().is_dir()))
        })
        .collect();
    matches.sort_by(|a, b| a.0.cmp(&b.0));
    let (first, is_dir) = matches.first()?;
    let mut end = first.len();
    for (name, _) in &matches[1..] {
        end = first[..end]
            .chars()
            .zip(name.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
    }
    let base = &input[..input.len() - prefix.len()];
    let mut result = format!("{base}{}", &first[..end]);
    if matches.len() == 1 && *is_dir {
        result.push(std::path::MAIN_SEPARATOR);
    }
    Some(result)
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        // In the shell's card, which draws its frame and close control and
        // takes what is dropped.
        div().child(
            div()
                .id("path-picker")
                .debug_selector(|| "path-picker".into())
                .w(px(size::KEYS))
                .p(px(board::PAD))
                .flex()
                .flex_col()
                .gap(px(board::GAP))
                .child(kit::label(&t, self.title))
                .child(kit::note(
                    &t,
                    match self.want {
                        Want::Folder => {
                            "Enter a folder path, or drop a folder here. Tab completes."
                        }
                        Want::Files => "Enter a file path, or drop files here. Tab completes.",
                        Want::New => "Enter the path to save to. Tab completes.",
                    },
                    Some(t.dim),
                ))
                .child(
                    div()
                        .debug_selector(|| "path-picker-field".into())
                        .child(self.field.clone()),
                )
                .when_some(self.error.clone(), |d, error| {
                    d.child(kit::note(&t, error, Some(t.error)))
                })
                .child(
                    div()
                        .flex()
                        .gap(px(board::GAP))
                        .child(
                            kit::button(
                                &t,
                                "path-picker-select",
                                match (self.want, &self.replacing) {
                                    (Want::New, Some(_)) => "Replace",
                                    (Want::New, None) => "Save",
                                    _ => "Select",
                                },
                                Kind::Primary,
                            )
                            .on_click(cx.listener(|picker, _, _, cx| picker.submit(cx))),
                        )
                        .child(
                            kit::button(&t, "path-picker-cancel", "Cancel", Kind::Quiet)
                                .on_click(cx.listener(|picker, _, _, cx| picker.over.close(cx))),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    #[test]
    fn native_picker_selection_cancellation_and_failure() {
        let path = PathBuf::from("example.txt");
        assert!(
            matches!(choice::<(), ()>(Ok(Ok(Some(vec![path.clone()])))), Choice::Selected(paths) if paths == vec![path])
        );
        assert!(matches!(choice::<(), ()>(Ok(Ok(None))), Choice::Cancelled));
        assert!(matches!(choice::<(), ()>(Ok(Err(()))), Choice::Fallback));
        assert!(matches!(choice::<(), ()>(Err(())), Choice::Fallback));
    }
    #[test]
    fn tab_completes_files_and_directories() {
        let dir = std::env::temp_dir().join(format!("ahjo-path-picker-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("file one"), b"").unwrap();
        let prefix = format!("{}/fi", dir.display());
        assert_eq!(
            complete(&prefix),
            Some(format!("{}/file one", dir.display()))
        );
        assert_eq!(
            complete(&format!("{}/fo", dir.display())),
            Some(format!(
                "{}/folder{}",
                dir.display(),
                std::path::MAIN_SEPARATOR
            ))
        );
        assert_eq!(complete(&format!("{}/missing", dir.display())), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn path_field_completes_and_submits_a_file(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("ahjo-path-field-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("picked.txt");
        std::fs::write(&path, b"picked").unwrap();
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::default());
            crate::widgets::field::bind_keys(cx);
        });
        let (tx, _rx) = async_channel::unbounded();
        let hub = cx.new(|cx| crate::Hub::new(crate::link::socket::Net::start(), tx, None, cx));
        let host = Host::new(&hub);
        let received = Rc::new(RefCell::new(Vec::new()));
        let selected = received.clone();
        let (picker, cx) = cx.add_window_view(move |window, cx| {
            Picker::new(
                host.into(),
                "Attach",
                Want::Files,
                Box::new(move |paths, _| *selected.borrow_mut() = paths),
                window,
                cx,
            )
        });
        cx.update(|window, cx| {
            let focus = picker.read(cx).field.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.simulate_input(&format!("{}/pick", dir.display()));
        cx.simulate_keystrokes("tab");
        assert_eq!(
            picker.read_with(cx, |p, cx| p.field.read(cx).text.clone()),
            path.to_string_lossy()
        );
        cx.simulate_keystrokes("enter");
        assert_eq!(*received.borrow(), vec![path]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    type Received = Rc<RefCell<Vec<PathBuf>>>;

    /// A save field in a window of its own, focused, and what it chose.
    fn save_field(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<Picker>, &mut gpui::VisualTestContext, Received) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::default());
            crate::widgets::field::bind_keys(cx);
        });
        let (tx, _rx) = async_channel::unbounded();
        let hub = cx.new(|cx| crate::Hub::new(crate::link::socket::Net::start(), tx, None, cx));
        let host = Host::new(&hub);
        let received = Rc::new(RefCell::new(Vec::new()));
        let selected = received.clone();
        let (picker, cx) = cx.add_window_view(move |window, cx| {
            Picker::new(
                host.into(),
                "Save",
                Want::New,
                Box::new(move |paths, _| *selected.borrow_mut() = paths),
                window,
                cx,
            )
        });
        cx.update(|window, cx| {
            let focus = picker.read(cx).field.focus_handle(cx);
            window.focus(&focus, cx);
        });
        (picker, cx, received)
    }

    fn submit(picker: &Entity<Picker>, cx: &mut gpui::VisualTestContext, path: &Path) {
        picker.update(cx, |p, cx| {
            p.field
                .update(cx, |f, cx| f.set(&path.to_string_lossy(), false, cx))
        });
        cx.simulate_keystrokes("enter");
    }

    #[gpui::test]
    fn save_field_takes_a_whole_path_in_a_folder_that_exists(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("ahjo-save-field-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (picker, cx, received) = save_field(cx);
        submit(&picker, cx, Path::new("relative.md"));
        assert!(
            picker.read_with(cx, |p, _| p.error.is_some()),
            "a relative path"
        );
        submit(&picker, cx, &dir.join("missing/new.md"));
        assert!(
            picker.read_with(cx, |p, _| p.error.is_some()),
            "no such folder"
        );
        assert!(received.borrow().is_empty());
        let path = dir.join("new.md");
        submit(&picker, cx, &path);
        assert_eq!(*received.borrow(), vec![path]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn save_field_asks_before_it_replaces_a_file(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("ahjo-save-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kept.md");
        std::fs::write(&path, b"kept").unwrap();
        let (picker, cx, received) = save_field(cx);
        submit(&picker, cx, &path);
        assert!(received.borrow().is_empty(), "asked first");
        assert!(picker.read_with(cx, |p, _| p.replacing.is_some()));
        cx.simulate_keystrokes("enter");
        assert_eq!(*received.borrow(), vec![path]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
