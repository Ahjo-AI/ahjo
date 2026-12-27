//! Ahjo Brain's own server.

use ahjo_app_kit::Error;
use ahjo_app_kit::link::server::Product;
use ahjo_app_kit::release::Greeting;
use ahjo_brain_contract::TypedCommand;
use ahjo_brain_contract::pages::{
    DayList, DaySpan, DaysListed, FiledList, FiledListed, Finding, PAGE_CHANGED, PAGE_EXISTS,
    PageMark, PageSearch, PageShow, PageSync, PageWrite, PagesSynced, SpanShow, SpanShown,
    SpanSumUp, SpanSummed, StatusShow, UNKNOWN_PAGE,
};

use super::{Hit, NotWritten, Over, Pushes, Shown, Written};

pub const BRAIN: Product = Product {
    name: "brain",
    title: "Ahjo Brain",
    who: "the brain",
    unsure: "look at the page before saving it again",
};

/// How many pages a search shows.
const RESULTS: usize = 50;

/// The server at an address, and what it said it is.
pub struct At<'a>(pub &'a str, pub &'a Greeting);

impl At<'_> {
    async fn call<C: TypedCommand>(&self, request: &C) -> Result<C::Output, Error> {
        BRAIN.call(self.0, self.1, request).await
    }

    pub async fn synced(&self, after: PageMark) -> Result<PagesSynced, Error> {
        self.call(&PageSync { after }).await
    }

    pub async fn pushes(&self) -> Result<Pushes, Error> {
        let status = self.call(&StatusShow {}).await?;
        let unpushed = status.unpushed.map(|unpushed| unpushed.text);
        let told = match (&unpushed, &status.lock_fault, &status.maintenance_fault) {
            (Some(_), _, _) => Pushes::Failed,
            (None, Some(_), _) => Pushes::Locked,
            (None, None, Some(_)) => Pushes::Unpacked,
            (None, None, None) => return Ok(Pushes::Fine),
        };
        let all = [unpushed, status.lock_fault, status.maintenance_fault];
        let all: Vec<String> = all.into_iter().flatten().collect();
        Ok(told(all.join("\n")))
    }

    pub async fn search(&self, words: &str) -> Result<Vec<Hit>, Error> {
        let asked = PageSearch {
            words: words.to_owned(),
            limit: Some(RESULTS),
            ..PageSearch::default()
        };
        let found = self.call(&asked).await?.found.into_iter();
        Ok(found
            .map(|it| Hit {
                path: it.page.path,
                snippet: it.excerpt,
            })
            .collect())
    }

    pub async fn show(&self, path: &str) -> Result<Shown, Error> {
        let asked = PageShow {
            page: path.to_owned(),
            section: None,
        };
        let shown = self.call(&asked).await?;
        // A page that was moved also goes by the name it had.
        if shown.page.path != path {
            return Err(Error::new(UNKNOWN_PAGE, format!("{path} is gone")));
        }
        let mut links = Vec::new();
        for link in shown.links {
            let Some(to) = link.page else { continue };
            links.extend((link.written.into_iter()).map(|written| (written, to.path.clone())));
        }
        Ok(Shown {
            path: shown.page.path,
            file: shown.file,
            text: shown.text,
            front_lines: shown.front_lines,
            version: shown.version,
            links: links.into_iter().collect(),
        })
    }

    pub async fn write(
        &self,
        path: &str,
        text: &str,
        message: &str,
        over: Over,
    ) -> Result<Written, NotWritten> {
        let was_there = over != Over::Nothing;
        let (new, base) = match over {
            Over::Nothing => (true, None),
            Over::Version(version) => (false, Some(version)),
        };
        let asked = PageWrite {
            path: path.to_owned(),
            text: text.to_owned(),
            message: message.to_owned(),
            base,
            new,
            ..PageWrite::default()
        };
        let written = self.call(&asked).await.map_err(|e| match e.code.as_str() {
            PAGE_CHANGED | PAGE_EXISTS => NotWritten::Changed,
            // Taken out since it was read.
            UNKNOWN_PAGE if was_there => NotWritten::Changed,
            _ => NotWritten::Refused(e),
        })?;
        match written.version {
            Some(version) if written.problems.is_empty() => Ok(Written {
                path: written.path,
                version,
                commit: written.commit,
            }),
            _ => Err(NotWritten::Refused(found(&written.problems))),
        }
    }

    pub async fn days(&self, zone: &str) -> Result<DaysListed, Error> {
        let span = Some(DaySpan {
            zone: zone.to_owned(),
            ..DaySpan::default()
        });
        match self.call(&DayList { span }).await {
            Err(error) if refuses_span(&error) => {
                // One from before spans refuses to be asked for one, having
                // done nothing, and lists its days in UTC.
                log::warn!("the days are read as UTC's: {}", error.message);
                self.call(&DayList::default()).await
            }
            listed => listed,
        }
    }

    pub async fn span(&self, span: DaySpan, page: Option<String>) -> Result<SpanShown, Error> {
        self.call(&SpanShow { span, page }).await
    }

    pub async fn sum_up(&self, span: DaySpan) -> Result<SpanSummed, Error> {
        self.call(&SpanSumUp { span, key: None }).await
    }

    pub async fn filed(&self) -> Result<FiledListed, Error> {
        self.call(&FiledList {}).await
    }
}

/// A server from before spans says so of a request that asks for one.
fn refuses_span(error: &Error) -> bool {
    error.code == "invalid_argument" && error.message.starts_with("unknown arguments: span;")
}

/// What the brain's check found wrong, which refused a page.
fn found(problems: &[Finding]) -> Error {
    let lines: Vec<&str> = problems.iter().map(|it| it.text.as_str()).collect();
    let why = format!("The brain's check found: {}", lines.join("\n"));
    Error::new("check_refused", why)
}
