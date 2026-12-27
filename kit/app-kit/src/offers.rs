//! What commands asked to show while the user typed: each waits until the
//! user goes to it. The status line says it for a moment; after that the
//! dot on the page's name finds it, and a press there opens it.

use crate::ask::Ask;

/// Page `page`, and the thing to show on it, if one was named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub page: &'static str,
    pub reveal: Option<Ask>,
}

/// The offers the user has not gone to, the first first.
#[derive(Default)]
pub struct Offers(Vec<Offer>);

impl Offers {
    /// Adds `offer`; one that waits already keeps its place.
    pub fn add(&mut self, offer: Offer) {
        if !self.0.contains(&offer) {
            self.0.push(offer);
        }
    }

    pub fn of(&self, page: &str) -> impl Iterator<Item = &Offer> {
        self.0.iter().filter(move |o| o.page == page)
    }

    /// The first of page `page`, which waits no longer.
    pub fn take(&mut self, page: &str) -> Option<Offer> {
        let at = self.0.iter().position(|o| o.page == page)?;
        Some(self.0.remove(at))
    }

    /// `offer` was shown. Whether it waited.
    pub fn forget(&mut self, offer: &Offer) -> bool {
        let before = self.0.len();
        self.0.retain(|o| o != offer);
        self.0.len() < before
    }
}

/// What a command asks to show: `reveal`, or the page titled `title`.
pub fn words(title: &str, reveal: Option<&Ask>) -> String {
    match reveal {
        Some(ask) => format!("A command asks to {}.", ask.describe()),
        None => format!("A command asks to show {title}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_offer_waits_until_the_user_goes_to_it() {
        let offer = |page, path: Option<&str>| Offer {
            page,
            reveal: path.map(|path| Ask::OpenPath {
                node: ahjo_core::NodeId("n".into()),
                path: path.into(),
                beside: false,
            }),
        };
        let (a, b) = (offer("files", Some("/a")), offer("files", Some("/b")));
        let page = offer("relays", None);
        let mut offers = Offers::default();
        for o in [&a, &page, &b, &a] {
            offers.add(o.clone());
        }
        assert_eq!(offers.of("files").collect::<Vec<_>>(), [&a, &b]);
        assert_eq!(offers.take("files"), Some(a));
        assert_eq!(offers.of("relays").count(), 1, "the others wait on");
        assert!(offers.forget(&b) && !offers.forget(&b));
        assert_eq!(offers.take("files"), None);
    }
}
