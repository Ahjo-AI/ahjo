//! Saved-agent files and their revision-checked edits.
use std::path::{Path, PathBuf};

use ahjo_relay_model::{
    SAVED_AGENT_SCHEMA, SavedAgent, SavedAgentUsage, SavedAgentUse, TrackRecordEntry,
    UnreadableSavedAgent,
};

use crate::fault::{Fault, Kind};
use crate::{Error, links};

#[derive(Clone, Debug)]
pub struct SavedAgentStore {
    dir: PathBuf,
}

#[derive(Clone, Debug)]
pub struct SavedAgentEdit {
    pub agent: SavedAgent,
    pub etag: String,
}

pub fn check_agent_id(id: &str) -> Result<(), Error> {
    if !id.is_empty()
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        Ok(())
    } else {
        Err(Error::new(
            "invalid_name",
            format!("agent {id:?} must use lowercase letters, digits and dashes"),
        ))
    }
}

impl SavedAgentStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn upgrade(&self) -> Result<(), Error> {
        crate::agents_migration::upgrade(&self.dir)
    }

    /// The relays beside the agents, whose seats name them.
    fn root(&self) -> PathBuf {
        crate::store::beside(&self.dir, "relays")
    }

    fn read_raw(&self, id: &str) -> Result<(SavedAgent, String), Error> {
        check_agent_id(id)?;
        let raw = links::read_definition(&self.dir.join(format!("{id}.toml")))?;
        let agent = parse_agent(id, &raw)?;
        Ok((agent, raw))
    }

    pub fn source(&self, id: &str) -> Result<String, Error> {
        self.upgrade()?;
        self.read_raw(id).map(|(_, raw)| raw)
    }

    pub fn read(&self, id: &str) -> Result<SavedAgent, Error> {
        self.upgrade()?;
        self.read_raw(id).map(|(agent, _)| agent)
    }

    pub fn list(&self) -> Result<(Vec<SavedAgent>, Vec<UnreadableSavedAgent>), Error> {
        self.upgrade()?;
        let mut agents = Vec::new();
        let mut unreadable = Vec::new();
        for name in links::list_names(&self.dir, ".toml")? {
            match self.read_raw(&name) {
                Ok((agent, _)) => agents.push(agent),
                Err(error) => unreadable.push(UnreadableSavedAgent {
                    name,
                    reason: error.to_string(),
                }),
            }
        }
        Ok((agents, unreadable))
    }

    pub fn agent_edit(&self, id: &str) -> Result<SavedAgentEdit, Error> {
        self.upgrade()?;
        let locks = crate::write::locks(&self.root(), &format!("agent:{id}"));
        let _guard = locks
            .document
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let (agent, raw) = self.read_raw(id)?;
        Ok(SavedAgentEdit {
            agent,
            etag: crate::authoring::etag(&raw),
        })
    }

    pub fn create(&self, agent: SavedAgent) -> Result<SavedAgentEdit, Error> {
        self.upgrade()?;
        check_agent_id(&agent.id)?;
        self.validate(&agent)?;
        let locks = crate::write::locks(&self.root(), &format!("agent:{}", agent.id));
        let _guard = locks
            .document
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = self.dir.join(format!("{}.toml", agent.id));
        let archive = self.dir.join("archive").join(format!("{}.toml", agent.id));
        if std::fs::symlink_metadata(&path).is_ok() || std::fs::symlink_metadata(&archive).is_ok() {
            return Err(Error::new(
                "already_exists",
                "agent already exists or is archived",
            ));
        }
        let raw = encode_agent(&agent)?;
        crate::write::atomic(&path, raw.as_bytes()).map_err(crate::error::io)?;
        Ok(SavedAgentEdit {
            agent,
            etag: crate::authoring::etag(&raw),
        })
    }

    pub fn edit(&self, id: &str, etag: &str, agent: SavedAgent) -> Result<SavedAgentEdit, Error> {
        self.upgrade()?;
        self.validate(&agent)?;
        if agent.id != id {
            return Err(Error::new("invalid_agent", "agent id cannot change"));
        }
        let locks = crate::write::locks(&self.root(), &format!("agent:{id}"));
        let _guard = locks
            .document
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let (current, raw) = self.read_raw(id)?;
        check_etag(etag, &raw)?;
        if current == agent {
            return Ok(SavedAgentEdit {
                agent,
                etag: crate::authoring::etag(&raw),
            });
        }
        let raw = encode_agent(&agent)?;
        crate::write::atomic(&self.dir.join(format!("{id}.toml")), raw.as_bytes())
            .map_err(crate::error::io)?;
        Ok(SavedAgentEdit {
            agent,
            etag: crate::authoring::etag(&raw),
        })
    }

    /// Adds one entry to the end of a saved agent's track record, stamped now.
    /// No version is needed: an entry only adds, so it cannot undo another's.
    pub fn record(&self, id: &str, by: &str, text: &str) -> Result<SavedAgentEdit, Error> {
        self.upgrade()?;
        if text.trim().is_empty() {
            return Err(Error::new(
                "invalid_agent",
                "a track record entry needs text",
            ));
        }
        let locks = crate::write::locks(&self.root(), &format!("agent:{id}"));
        let _guard = locks
            .document
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let (mut agent, _) = self.read_raw(id)?;
        agent.track_record.push(TrackRecordEntry {
            at: crate::authoring::now()?,
            by: by.to_owned(),
            text: text.to_owned(),
        });
        let raw = encode_agent(&agent)?;
        crate::write::atomic(&self.dir.join(format!("{id}.toml")), raw.as_bytes())
            .map_err(crate::error::io)?;
        Ok(SavedAgentEdit {
            agent,
            etag: crate::authoring::etag(&raw),
        })
    }

    pub fn delete(&self, id: &str, etag: &str) -> Result<(), Error> {
        self.upgrade()?;
        let locks = crate::write::locks(&self.root(), &format!("agent:{id}"));
        let _references = locks
            .references
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let _guard = locks
            .document
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let (_, raw) = self.read_raw(id)?;
        check_etag(etag, &raw)?;
        let archive = self.dir.join("archive");
        std::fs::create_dir_all(&archive).map_err(crate::error::io)?;
        let target = archive.join(format!("{id}.toml"));
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err(Error::new("already_exists", "agent archive already exists"));
        }
        std::fs::rename(self.dir.join(format!("{id}.toml")), target).map_err(crate::error::io)
    }

    fn validate(&self, agent: &SavedAgent) -> Result<(), Error> {
        check_agent_id(&agent.id)?;
        if agent.schema != SAVED_AGENT_SCHEMA || agent.name.trim().is_empty() {
            return Err(Error::new(
                "invalid_agent",
                format!("a saved agent needs schema {SAVED_AGENT_SCHEMA} and a name"),
            ));
        }
        crate::Harnesses::from_host()
            .check(
                "agent",
                agent.harness.as_str(),
                &agent.model,
                agent.effort.as_str(),
            )
            .map_err(|error| Error::new("invalid_agent", error.message))
    }

    pub fn usage(&self, id: &str) -> Result<SavedAgentUsage, Error> {
        self.upgrade()?;
        check_agent_id(id)?;
        let locks = crate::write::locks(&self.root(), "agent-references");
        let _guard = locks
            .references
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let store = crate::Store::new(self.root());
        let mut result = SavedAgentUsage {
            complete: true,
            ..Default::default()
        };
        for listing in store.list_relays()? {
            let relay = match store.read_relay(&listing.slug) {
                Ok(relay) => relay,
                Err(error) => {
                    result.unreadable.push(UnreadableSavedAgent {
                        name: listing.slug,
                        reason: error.to_string(),
                    });
                    continue;
                }
            };
            for step in &relay.steps {
                for seat in &step.seats {
                    if seat.agent == id {
                        result.usage.push(SavedAgentUse {
                            relay_id: relay.id.clone(),
                            relay_slug: listing.slug.clone(),
                            relay_title: relay.title.clone(),
                            step_id: step.id.clone(),
                            step_title: step.title.clone(),
                            seat_id: seat.id.clone(),
                            seat_label: seat.label.clone(),
                        });
                    }
                }
            }
        }
        result.complete = result.unreadable.is_empty();
        Ok(result)
    }
}

pub(crate) fn encode_agent(agent: &SavedAgent) -> Result<String, Error> {
    toml_edit::ser::to_string_pretty(agent)
        .map_err(|error| Error::new("invalid_agent", error.to_string()))
}

fn check_etag(etag: &str, raw: &str) -> Result<(), Error> {
    if etag.is_empty() {
        return Err(Error::new(
            "precondition_required",
            "agent ETag is required",
        ));
    }
    if etag != crate::authoring::etag(raw) {
        return Err(Error::new("conflict", "agent changed"));
    }
    Ok(())
}

/// What keeps a saved agent's file from being read: its name, the place, a
/// fixed reason and what to do. Never the parser's own words, which quote the
/// line: a chat may read this, in a relay's findings too.
fn refusal(id: &str, raw: &str, span: Option<std::ops::Range<usize>>) -> String {
    if id == crate::agents_migration::SETUPS_UNREADABLE {
        return "the older saved setups in roles/characters.json could not be read, so none \
                became a saved agent. Its file in the agents folder says why"
            .into();
    }
    let kind = match raw.parse::<toml_edit::DocumentMut>() {
        Ok(_) => Kind::Field,
        Err(_) => Kind::NotToml,
    };
    // A missing field has no place but the file's start.
    let before = span
        .filter(|span| span.start > 0 || kind == Kind::NotToml)
        .and_then(|span| raw.get(..span.start));
    let place = before.map_or((0, 0), |before| {
        let line = before.rsplit('\n').next().unwrap_or_default();
        (before.matches('\n').count() + 1, line.chars().count() + 1)
    });
    let what = Fault { place, kind }.what(id, "toml");
    format!("agent {id:?}: {what}. Repair it in the agents folder")
}

pub(crate) fn parse_agent(id: &str, raw: &str) -> Result<SavedAgent, Error> {
    let upgraded = crate::agents_migration::track_record_source(raw);
    let agent: SavedAgent =
        toml::from_str(upgraded.as_deref().unwrap_or(raw)).map_err(|error| {
            // The upgrade moves lines, so a place in it is not the file's.
            let span = error.span().filter(|_| upgraded.is_none());
            Error::new("invalid_definition_source", refusal(id, raw, span))
        })?;
    if agent.schema != SAVED_AGENT_SCHEMA {
        return Err(Error::new(
            "unsupported_schema",
            format!("agent {id:?} has schema {}", agent.schema),
        ));
    }
    if agent.id != id || agent.name.trim().is_empty() {
        return Err(Error::new(
            "invalid_definition_source",
            format!("agent {id:?} needs its matching id and a name"),
        ));
    }
    Ok(agent)
}
