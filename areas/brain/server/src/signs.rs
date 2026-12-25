//! The signs that a page may be wrong which somebody has judged: the page
//! still holds. They are in a file of the server's own. One that does not
//! read is never written over, as it may have what the user judged.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use ahjo_brain_contract::pages::{JUDGED_UNREADABLE, SignJudge, SignsListed, UNKNOWN_SIGN};
use ahjo_brain_engine::{Brain, Signs};
use ahjo_core::Error;
use ahjo_node_kit::mcp;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::wire;

pub struct Judged {
    file: PathBuf,
    /// Held from reading the file until it is written.
    writing: Mutex<()>,
}

/// What the file holds.
#[derive(Default, Deserialize, Serialize)]
struct Known {
    judged: Vec<Judgement>,
}

#[derive(Deserialize, Serialize)]
struct Judgement {
    /// The sign's id, which changes with its paragraph and what it points at.
    id: String,
    /// The path of its page then.
    page: String,
    target: String,
    /// Nobody where neither the caller nor Git said.
    by: Option<String>,
    at: Timestamp,
}

impl Judged {
    pub fn new(file: PathBuf) -> Judged {
        Judged {
            file,
            writing: Mutex::default(),
        }
    }

    /// The signs that nobody has judged; all of them when the file does not
    /// read.
    pub fn left(&self, brain: &Brain) -> Result<SignsListed, Error> {
        let signs = brain.signs()?;
        Ok(match self.read() {
            Ok(known) => left(signs, &known),
            Err(why) => SignsListed {
                fault: Some(why),
                ..left(signs, &Known::default())
            },
        })
    }

    /// Notes that the page still holds, and gives the signs that are left.
    pub fn judge(&self, brain: &Brain, asked: &SignJudge) -> Result<SignsListed, Error> {
        let signs = brain.signs()?;
        let Some(sign) = signs.all.iter().find(|sign| sign.id == asked.id) else {
            let message = format!(
                "no page has the sign {} now; brain signs lists them",
                asked.id
            );
            return Err(Error::new(UNKNOWN_SIGN, message));
        };
        let said = |name: &String| !name.trim().is_empty();
        let by = mcp::chat().or(asked.by.clone().filter(said));
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut known = self
            .read()
            .map_err(|why| Error::new(JUDGED_UNREADABLE, why))?;
        if known.judged.iter().any(|it| it.id == sign.id) {
            return Ok(left(signs, &known));
        }
        // What has gone from the pages is judged no longer.
        known.judged.retain(|it| {
            signs.all.iter().any(|sign| sign.id == it.id) || signs.unread.contains(&it.page)
        });
        known.judged.push(Judgement {
            id: sign.id.clone(),
            page: sign.page.path.clone(),
            target: sign.target.clone(),
            by: by.or_else(|| brain.user()),
            at: Timestamp::now(),
        });
        ahjo_brain_engine::replace(&self.file, &known).map_err(|error| {
            Error::new("brain_failed", format!("{}: {error}", self.file.display()))
        })?;
        Ok(left(signs, &known))
    }

    fn read(&self) -> Result<Known, String> {
        let read = match std::fs::read(&self.file) {
            Ok(text) => serde_json::from_slice(&text).map_err(|error| error.to_string()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Known::default()),
            Err(error) => Err(error.to_string()),
        };
        read.map_err(|error| {
            format!(
                "{} has the signs that were judged and does not read, so they are listed again and \
                 none can be judged until it is mended or taken away: {error}",
                self.file.display()
            )
        })
    }
}

fn left(signs: Signs, known: &Known) -> SignsListed {
    let is_judged = |id: &str| known.judged.iter().any(|it| it.id == id);
    let left = signs.all.into_iter().filter(|sign| !is_judged(&sign.id));
    SignsListed {
        signs: left.map(wire::sign).collect(),
        fault: None,
    }
}
