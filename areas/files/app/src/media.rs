//! A larger look at the current image or movie. The layer moves the existing
//! player; a window owns its own player and outlives the selection.
use crate::{
    live,
    open::Show,
    page::{FilesPage, RenameIn},
    store::{kinds::Kind, paths, zoom},
};
use ahjo_app_kit::{
    Host,
    frame::{Cover, Layer},
    menu::MenuRow,
    own_window,
    popup::{OpensPopup, Spot},
    theme::{size, theme},
    web_view::{WebSurface, WebViewSetup},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc, sync::Arc};
pub(crate) const LAYER: &str = "media-view";
/// Stops what the player's page plays.
const PAUSE: &str = "document.querySelectorAll('video,audio').forEach(m => m.pause())";
#[derive(serde::Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Action {
    Expand,
    Menu,
}
#[derive(serde::Deserialize)]
struct Gesture {
    site: String,
    name: String,
    open_id: u64,
    action: Action,
    /// Where on the player's page, in its CSS pixels.
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
}
/// What a player page asked, and where on it, when the page is the open
/// `id` of `name` at `site`.
fn gesture(message: &str, site: &str, name: &str, id: u64) -> Option<(Action, Point<f32>)> {
    let g: Gesture = serde_json::from_str(message.strip_prefix("ahjo-video:")?).ok()?;
    (live::site_of(&g.site) == site && g.name == name && g.open_id == id)
        .then_some((g.action, point(g.x, g.y)))
}
#[derive(Clone)]
enum Content {
    Picture(Arc<RenderImage>),
    Video {
        url: String,
        served: live::Live,
        site: String,
        id: u64,
    },
}
#[derive(Clone)]
struct Media {
    name: String,
    content: Content,
}
impl Media {
    fn from(p: &FilesPage, cx: &App) -> Option<Self> {
        let o = p.opened.as_ref()?;
        let content = match &o.show {
            Show::Picture { image, .. } => Content::Picture(image.clone()),
            Show::Media(Kind::Video) if p.plays_inside() => {
                let folder = paths::parent(&o.path);
                let served = live::Live::default();
                let url = served.play(
                    &o.node,
                    &folder,
                    &o.name,
                    o.open_id,
                    false,
                    "#000000",
                    p.host.reach(cx)?,
                );
                Content::Video {
                    url,
                    served,
                    site: live::site(&o.node, &folder),
                    id: o.open_id,
                }
            }
            _ => return None,
        };
        Some(Self {
            name: o.name.clone(),
            content,
        })
    }
    /// In a window of its own; whether it opened.
    fn pop(&self, host: &Host, w: &mut Window, cx: &mut App) -> bool {
        let media = self.clone();
        let opened = own_window::open(self.name.clone(), w, cx, move |_, w, cx| {
            cx.new(|cx| Viewer::new(media, None, w, cx)).into()
        });
        if let Err(e) = &opened {
            host.toast(&format!("Could not open {}: {e}", self.name), cx);
        }
        opened.is_ok()
    }
}
impl FilesPage {
    /// The picture as drawn, opening the full view on a double-click and
    /// its menu, against it, on a right-click.
    pub(crate) fn picture_gestures(
        &self,
        picture: impl IntoElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .id("media-preview")
            .debug_selector(|| "media-preview".into())
            .flex_none()
            .child(picture)
            .on_click(cx.listener(|p, e: &ClickEvent, w, cx| {
                if e.click_count() == 2 {
                    p.media_action(Action::Expand, None, w, cx)
                }
            }))
            .on_popup(
                MouseButton::Right,
                self.host
                    .menu_from(self.me.clone(), |p, _, _| p.media_rows()),
            )
            .into_any_element()
    }
    /// The picture's or video's menu: Pop out, then the file's own rows.
    fn media_rows(&self) -> Vec<MenuRow> {
        let Some(path) = self.opened.as_ref().map(|o| o.path.clone()) else {
            return vec![];
        };
        let me = self.me.clone();
        let mut rows = vec![
            MenuRow::new("Pop out", move |w, cx| {
                let _ = me.update(cx, |p, cx| {
                    if let Some(media) = Media::from(p, cx)
                        && media.pop(&p.host, w, cx)
                    {
                        // It plays in its own window now: not here too.
                        p.web.run(PAUSE);
                    }
                });
            }),
            MenuRow::rule(),
        ];
        rows.extend(self.menu_rows(path, false, Some(RenameIn::Viewer)));
        rows
    }
    pub(crate) fn video_gesture(&self, message: &str) -> Option<(Action, Point<f32>)> {
        let o = self.opened.as_ref()?;
        if !self.plays_inside() || !matches!(o.show, Show::Media(Kind::Video)) {
            return None;
        }
        gesture(
            message,
            &live::site(&o.node, &paths::parent(&o.path)),
            &o.name,
            o.open_id,
        )
    }
    /// A double-click or a right-click on the picture or video; `at` is
    /// where on the player's page, when it came from one.
    pub(crate) fn media_action(
        &self,
        action: Action,
        at: Option<Point<f32>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == Action::Menu {
            // The window sees no pointer over the web view: the page says
            // where, in its pixels, which are the system's.
            let spot = match (at, self.web.bounds()) {
                (Some(at), Some(b)) => {
                    let ui = w.ui_scale();
                    b.origin + point(px(at.x / ui), px(at.y / ui))
                }
                _ => w.mouse_position(),
            };
            self.host.menu_on(self.media_rows(), Spot::point(spot), cx);
            return;
        }
        if self.host.is_open(LAYER, cx) {
            self.host.close_layer(LAYER, cx);
            return;
        }
        let Some(media) = Media::from(self, cx) else {
            return;
        };
        let page = cx.weak_entity();
        let view = cx.new(|cx| Viewer::new(media, Some((self.host.clone(), page)), w, cx));
        let focus = view.read(cx).focus.clone();
        self.host.layer(
            Layer::new(LAYER, view).cover(Cover::Window).focus(focus),
            cx,
        );
    }
}
struct Viewer {
    media: Media,
    layer: Option<(Host, WeakEntity<FilesPage>)>,
    focus: FocusHandle,
    web: WebSurface,
    said: async_channel::Sender<String>,
    error: Option<String>,
    /// The room the picture is fitted to, as last laid out.
    room: Rc<Cell<Option<zoom::Px>>>,
}
impl Viewer {
    fn new(
        media: Media,
        layer: Option<(Host, WeakEntity<FilesPage>)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (said, heard) = async_channel::unbounded::<String>();
        if layer.is_none() && matches!(media.content, Content::Video { .. }) {
            let window = w.window_handle();
            cx.spawn(async move |this, cx| {
                while let Ok(message) = heard.recv().await {
                    if window
                        .update(cx, |_, w, cx| {
                            let _ = this.update(cx, |v, cx| v.hear(&message, w, cx));
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        Self {
            media,
            layer,
            focus: cx.focus_handle(),
            web: WebSurface::default(),
            said,
            error: None,
            room: Rc::default(),
        }
    }
    fn hear(&mut self, message: &str, w: &mut Window, cx: &mut Context<Self>) {
        if let Content::Video { site, id, .. } = &self.media.content
            && gesture(message, site, &self.media.name, *id).map(|g| g.0) == Some(Action::Expand)
        {
            w.toggle_fullscreen();
        }
        if let Some(failed) = live::CannotShow::of(message) {
            self.error = Some(failed.why());
            cx.notify();
        }
    }
    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.media.content {
            // Fit as the page fits: whole, at its own ratio, never up.
            Content::Picture(image) => {
                let natural = image.size(0);
                let natural = zoom::Px {
                    w: natural.width.0 as f32,
                    h: natural.height.0 as f32,
                };
                let mut picture = img(image.clone()).flex_none();
                if let Some(room) = self.room.get() {
                    let d = zoom::fit(natural, room);
                    picture = picture.w(px(d.w)).h(px(d.h));
                }
                div()
                    .size_full()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(measure(self.room.clone()))
                    .child(
                        // Its menu opens against the picture, in the layer;
                        // a popped-out window has no menu.
                        div()
                            .id("media-view-picture")
                            .flex_none()
                            .child(picture)
                            .when_some(self.layer.clone(), |d, (host, page)| {
                                d.on_popup(
                                    MouseButton::Right,
                                    host.menu_from(page, |p, _, _| p.media_rows()),
                                )
                            }),
                    )
                    .into_any_element()
            }
            Content::Video { url, served, .. } => {
                if let Some((_, page)) = &self.layer
                    && let Some(page) = page.upgrade()
                {
                    // The player lies over all it is drawn on: it leaves the
                    // layer's Close a strip of its own.
                    let player = page.update(cx, |p, cx| p.live_page(&theme(cx).clone(), cx));
                    return div()
                        .size_full()
                        .pt(px(size::TAB_BAR))
                        .child(player)
                        .into_any_element();
                }
                if let Some(error) = self
                    .error
                    .clone()
                    .or_else(|| self.web.failed().map(|e| e.to_string()))
                {
                    return div().child(error).into_any_element();
                }
                let served = served.clone();
                let said = self.said.clone();
                let focus = self.focus.clone();
                self.web
                    .element(url.clone(), move || setup(served, focus, said))
                    .into_any_element()
            }
        }
    }
}
impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.media.name.clone();
        div()
            .id("media-view")
            .debug_selector(move || format!("media-view-{name}"))
            .track_focus(&self.focus)
            .size_full()
            .bg(black())
            .occlude()
            .child(self.body(cx))
            .on_click(cx.listener(|v, e: &ClickEvent, w, cx| {
                if e.click_count() == 2 {
                    if let Some((host, _)) = &v.layer {
                        host.close_layer(LAYER, cx);
                    } else {
                        w.toggle_fullscreen();
                    }
                }
            }))
    }
}

/// Records the room as laid out, and draws again when it changed.
fn measure(room: Rc<Cell<Option<zoom::Px>>>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let now = zoom::Px {
                w: f32::from(bounds.size.width).max(1.),
                h: f32::from(bounds.size.height).max(1.),
            };
            if room.get() != Some(now) {
                room.set(Some(now));
                // A refresh asked for while drawing is dropped, so ask after it.
                window.defer(cx, |window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

pub(crate) fn setup(
    live: live::Live,
    focus: FocusHandle,
    said: async_channel::Sender<String>,
) -> WebViewSetup {
    WebViewSetup {
        data_dir: std::env::var_os("LOCALAPPDATA")
            .map(|d| std::path::PathBuf::from(d).join("Ahjo").join("files-web")),
        scheme: Some(live.scheme()),
        on_message: Some(Box::new(move |message| {
            let _ = said.try_send(message);
        })),
        focus: Some(focus),
        ..WebViewSetup::default()
    }
}
#[cfg(test)]
#[::core::prelude::v1::test]
fn video_gestures_only_act_on_the_current_open() {
    // As a player page says it: its host, and where on it.
    let m = r#"ahjo-video:{"site":"ahjo-file.here.localhost","name":"test.mp4","open_id":3,"action":"menu","x":12,"y":34}"#;
    assert!(gesture(m, "here", "test.mp4", 3) == Some((Action::Menu, point(12., 34.))));
    assert!(gesture(m, "here", "test.mp4", 2).is_none());
    assert!(gesture(m, "elsewhere", "test.mp4", 3).is_none());
    assert!(gesture(m, "here", "next.mp4", 3).is_none());
}
