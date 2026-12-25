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
    /// Held from finding the signs until the file is written: a list from
    /// before another's judgement would drop it.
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
    /// The path of its page then, for whoever reads the file.
    page: String,
    target: String,
    /// As the caller claims, or as Git has its user. Nobody where neither
    /// said.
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
        self.judge_in(brain, asked, || brain.signs())
    }

    fn judge_in(
        &self,
        brain: &Brain,
        asked: &SignJudge,
        find: impl FnOnce() -> Result<Signs, Error>,
    ) -> Result<SignsListed, Error> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let signs = find()?;
        let Some(sign) = signs.all.iter().find(|sign| sign.id == asked.id) else {
            let message = format!(
                "no page has the sign {} now; brain signs lists them",
                asked.id
            );
            return Err(Error::new(UNKNOWN_SIGN, message));
        };
        let said = |name: &String| !name.trim().is_empty();
        let by = mcp::chat().or(asked.by.clone().filter(said));
        let mut known = self
            .read()
            .map_err(|why| Error::new(JUDGED_UNREADABLE, why))?;
        if known.judged.iter().any(|it| it.id == sign.id) {
            return Ok(left(signs, &known));
        }
        // What has gone from the pages is judged no longer. What could not be
        // looked at may still be there.
        if signs.unseen.is_empty() {
            (known.judged).retain(|it| signs.all.iter().any(|sign| sign.id == it.id));
        }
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
    let left = (signs.all.into_iter()).filter(|sign| !is_judged(&sign.id));
    SignsListed {
        signs: left.map(wire::sign).collect(),
        fault: None,
        unseen: signs.unseen,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_judgement_made_while_another_is_under_way_stays() {
        let home = tempfile::tempdir().unwrap();
        let at = |name: &str| home.path().join(name);
        std::fs::create_dir(at("pages")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(at("pages").join(name), text).unwrap();
        write("oak.md", "# Oak\n\nOf [[tar]].\n");
        let brain = Brain::open(&ahjo_brain_engine::Places {
            pages: at("pages"),
            sources: at("sources"),
            index: at("index"),
            model: None,
            policy: String::new(),
        })
        .unwrap();
        let judged = Judged::new(at("signs.json"));
        let asked = |target: &str| {
            let signs = brain.signs().unwrap().all;
            let sign = signs.iter().find(|sign| sign.target == target).unwrap();
            SignJudge {
                id: sign.id.clone(),
                by: None,
            }
        };
        std::thread::scope(|scope| {
            let (done, is_done) = mpsc::channel();
            let find = || {
                let before = brain.signs();
                write("elm.md", "# Elm\n\nOf [[pitch]].\n");
                let pitch = asked("pitch");
                let (judged, brain) = (&judged, &brain);
                scope.spawn(move || {
                    judged.judge(brain, &pitch).unwrap();
                    let _ = done.send(());
                });
                // It ends now only if it did not wait for this one.
                let _ = is_done.recv_timeout(Duration::from_millis(300));
                before
            };
            judged.judge_in(&brain, &asked("tar"), find).unwrap();
        });
        let left = judged.left(&brain).unwrap();
        assert!(left.signs.is_empty(), "{:?}", left.signs);
    }
}
