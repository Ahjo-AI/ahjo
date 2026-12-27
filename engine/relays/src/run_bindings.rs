//! Frozen settings and agent definitions for a run.
use crate::SavedAgentStore;

pub(crate) const BINDINGS_SCHEMA: u8 = 7;
use ahjo_relay_model::{Relay, SavedAgent, Seat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BindingsSnapshot {
    pub schema: u8,
    pub run_id: String,
    pub relay_id: String,
    pub relay_slug: String,
    pub relay_rev: i64,
    pub input_card_id: String,
    #[serde(default, rename = "binding")]
    pub bindings: Vec<RunBinding>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RunBinding {
    pub step_id: String,
    pub seat_id: String,
    pub agent: String,
    pub harness: String,
    pub model: String,
    pub effort: String,
    #[serde(default)]
    pub agent_path: String,
    #[serde(default)]
    pub agent_toml: String,
    #[serde(default)]
    pub agent_sha256: String,
}
impl RunBinding {
    pub(crate) fn agent_definition(&self) -> Result<Option<SavedAgent>, crate::Error> {
        if self.agent.is_empty() {
            return Ok(None);
        }
        if self.agent_toml.is_empty() || hash(&self.agent_toml) != self.agent_sha256 {
            return Err(crate::Error::new(
                "saved_agent_snapshot_invalid",
                "frozen agent definition failed its integrity check",
            ));
        }
        crate::agents::parse_agent(&self.agent, &self.agent_toml).map(Some)
    }

    pub(crate) fn instructions(&self) -> Option<String> {
        self.agent_definition()
            .ok()
            .flatten()
            .map(|agent| agent.instructions)
    }
}

impl BindingsSnapshot {
    pub fn capture(
        run_id: &str,
        relay: &Relay,
        input_card_id: &str,
        agents: &SavedAgentStore,
    ) -> Result<Self, crate::Error> {
        (|| -> Result<Self, String> {
            let mut bindings = Vec::new();
            for step in &relay.steps {
                for seat in &step.seats {
                    if !seat.staffed() {
                        continue;
                    }
                    let agent_toml = if seat.agent.is_empty() {
                        String::new()
                    } else {
                        agents.source(&seat.agent).map_err(|e| e.to_string())?
                    };
                    let agent_sha256 = if agent_toml.is_empty() {
                        String::new()
                    } else {
                        hash(&agent_toml)
                    };
                    let agent = if seat.agent.is_empty() {
                        None
                    } else {
                        Some(
                            crate::agents::parse_agent(&seat.agent, &agent_toml)
                                .map_err(|e| e.to_string())?,
                        )
                    };
                    let settings = seat.settings(agent.as_ref());
                    bindings.push(RunBinding {
                        step_id: step.id.clone(),
                        seat_id: seat.id.clone(),
                        agent: seat.agent.clone(),
                        harness: settings.harness.as_str().to_owned(),
                        model: settings.model,
                        effort: settings.effort.as_str().to_owned(),
                        agent_path: if seat.agent.is_empty() {
                            String::new()
                        } else {
                            agents
                                .dir()
                                .join(format!("{}.toml", seat.agent))
                                .to_string_lossy()
                                .into_owned()
                        },
                        agent_toml,
                        agent_sha256,
                    });
                }
            }
            Ok(Self {
                schema: BINDINGS_SCHEMA,
                run_id: run_id.into(),
                relay_id: relay.id.clone(),
                relay_slug: relay.slug.clone(),
                relay_rev: relay.rev,
                input_card_id: input_card_id.into(),
                bindings,
            })
        })()
        .map_err(|message| crate::Error::new("invalid_contract", message))
    }
    /// A mismatched or altered binding must never be used to launch a seat.
    pub fn binding(
        &self,
        relay: &Relay,
        run_id: &str,
        input_card_id: &str,
        step_id: &str,
        seat: &Seat,
    ) -> Result<&RunBinding, crate::Error> {
        let invalid = || {
            crate::Error::new(
                "saved_agent_snapshot_invalid",
                "saved agent snapshot does not match the requested seat",
            )
        };
        if self.schema != BINDINGS_SCHEMA
            || self.run_id != run_id
            || self.relay_id != relay.id
            || self.relay_slug != relay.slug
            || self.relay_rev != relay.rev
            || self.input_card_id != input_card_id
        {
            return Err(invalid());
        }
        let mut matches = self
            .bindings
            .iter()
            .filter(|binding| binding.step_id == step_id && binding.seat_id == seat.id);
        let Some(binding) = matches.next() else {
            return Err(invalid());
        };
        let agent = binding.agent_definition().map_err(|_| invalid())?;
        let settings = seat.settings(agent.as_ref());
        if matches.next().is_some()
            || binding.agent != seat.agent
            || binding.harness != settings.harness.as_str()
            || binding.model != settings.model
            || binding.effort != settings.effort.as_str()
            || settings.harness.is_unset()
            || settings.effort.is_unset()
        {
            return Err(invalid());
        }
        Ok(binding)
    }
}
pub(crate) fn hash(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}
