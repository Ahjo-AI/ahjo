//! Whose words the Sessions area draws, and where: what a picture of the
//! app's window can show of a session, for a report to judge (ADR 0008).

/// Where in the app's window a session's words are drawn. Layers and the
/// panel's content go by the names the Sessions page gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawnAt {
    /// The Sessions page itself: a window of the tab shown.
    Page,
    /// Its section of the left column, on every page while that is open.
    LeftColumn,
    Layer(&'static str),
    Panel(&'static str),
}

/// A session whose words are drawn, as its node last listed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub at: DrawnAt,
    pub node: String,
    /// tmux's id, as the session commands take it.
    pub id: String,
    pub name: String,
    /// As `Session::private` says; `None` too for one not known.
    pub private: Option<bool>,
    /// It runs no more: its last screen is drawn, and its node can say
    /// nothing of it now.
    pub ended: bool,
}

/// Every place the Sessions area has something to draw a session's words
/// in, whether that place shows now or not: the read model it publishes
/// (`ahjo_app_kit::Host::model`). [`SessionsDrawn::shown`] says which do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionsDrawn {
    /// The Sessions page's id, which its layers' and panels' names begin
    /// with; empty until it first publishes.
    pub page: &'static str,
    pub drawn: Vec<Drawn>,
}

/// The same from the Relays page, whose step panel draws the screens of
/// its live seats' sessions. Empty while it draws none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeatsDrawn(pub SessionsDrawn);

/// What the app's window shows, as `ahjo_app_kit::host::WindowState` has it.
#[derive(Clone, Copy, Debug)]
pub struct Showing<'a> {
    pub page: Option<&'a str>,
    pub left_column: bool,
    /// The layers and popups open, each `<page>/<name>`.
    pub layers: &'a [String],
    /// The open panel's content, `<page>/<name>`.
    pub panel: Option<&'a str>,
}

impl SessionsDrawn {
    /// The sessions whose words a window showing this draws, each once.
    pub fn shown(&self, showing: Showing) -> Vec<Drawn> {
        let is = |full: &str, name: &str| full.split_once('/') == Some((self.page, name));
        let mut shown: Vec<Drawn> = Vec::new();
        for drawn in &self.drawn {
            let there = match drawn.at {
                DrawnAt::Page => showing.page == Some(self.page),
                DrawnAt::LeftColumn => showing.left_column,
                DrawnAt::Layer(name) => showing.layers.iter().any(|l| is(l, name)),
                DrawnAt::Panel(name) => showing.panel.is_some_and(|p| is(p, name)),
            };
            let same =
                |d: &Drawn| (&d.node, &d.id, &d.name) == (&drawn.node, &drawn.id, &drawn.name);
            if there && !shown.iter().any(same) {
                shown.push(drawn.clone());
            }
        }
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_shows_only_where_the_window_shows_what_draws_it() {
        let drawn = |at, name: &str| Drawn {
            at,
            node: "n".into(),
            id: format!("${name}"),
            name: name.into(),
            private: Some(false),
            ended: false,
        };
        let all = SessionsDrawn {
            page: "sessions",
            drawn: vec![
                drawn(DrawnAt::Page, "tile"),
                drawn(DrawnAt::LeftColumn, "asks"),
                drawn(DrawnAt::Layer("peek"), "peeked"),
                drawn(DrawnAt::Layer("peek"), "tile"),
                drawn(DrawnAt::Panel("find"), "found"),
            ],
        };
        let nothing = Showing {
            page: Some("toy"),
            left_column: false,
            layers: &[],
            panel: None,
        };
        let names =
            |showing| -> Vec<String> { all.shown(showing).into_iter().map(|d| d.name).collect() };
        assert!(names(nothing).is_empty());
        let peek = ["sessions/peek".to_string()];
        let other = ["toy/peek".to_string()];
        assert_eq!(
            names(Showing {
                layers: &peek,
                ..nothing
            }),
            ["peeked", "tile"]
        );
        assert!(
            names(Showing {
                layers: &other,
                ..nothing
            })
            .is_empty()
        );
        assert_eq!(
            names(Showing {
                left_column: true,
                ..nothing
            }),
            ["asks"]
        );
        assert_eq!(
            names(Showing {
                panel: Some("sessions/find"),
                ..nothing
            }),
            ["found"]
        );
        let page = Showing {
            page: Some("sessions"),
            layers: &peek,
            ..nothing
        };
        assert_eq!(names(page), ["tile", "peeked"], "each once");
    }
}
