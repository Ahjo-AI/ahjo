//! The harnesses a seat can run, the efforts each accepts, and the Codex,
//! Grok and Freehand models this host knows.

use std::path::{Path, PathBuf};

use ahjo_relay_model::{Effort, EffortPolicy, Harness, HarnessChoices, HarnessModel};
use serde::Deserialize;

struct HarnessOptions {
    id: Harness,
    /// What the CLI's effort flag accepts: `claude --effort`, Codex's
    /// `model_reasoning_effort`, Pi's thinking level, Grok's and
    /// Antigravity's and Freehand's `--effort`.
    efforts: &'static [Effort],
}

const HARNESSES: &[HarnessOptions] = &[
    HarnessOptions {
        id: Harness::ClaudeCode,
        efforts: &[
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::Xhigh,
            Effort::Max,
        ],
    },
    // OpenAI models run in Freehand first; Codex stays a choice (AH90).
    // `freehand --effort` also takes `none`, thinking off, which no seat asks for.
    HarnessOptions {
        id: Harness::Freehand,
        efforts: &[
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::Xhigh,
            Effort::Max,
        ],
    },
    HarnessOptions {
        id: Harness::OpenAiCodex,
        efforts: &[
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::Xhigh,
            Effort::Max,
            Effort::Ultra,
        ],
    },
    HarnessOptions {
        id: Harness::Pi,
        efforts: &[
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::Xhigh,
            Effort::Max,
        ],
    },
    HarnessOptions {
        id: Harness::GrokBuild,
        efforts: &[Effort::Low, Effort::Medium, Effort::High, Effort::Xhigh],
    },
    HarnessOptions {
        id: Harness::Antigravity,
        efforts: ANTIGRAVITY_EFFORTS,
    },
];

/// What `agy --effort` accepts for Gemini 4 Hydrogen; `max` it refuses.
const ANTIGRAVITY_EFFORTS: &[Effort] = &[Effort::Low, Effort::Medium, Effort::High, Effort::Xhigh];

/// A harness as the user may name it: the UI's word (`Claude`,
/// `codex`) or its id (`claude-code`).
pub fn harness_id(name: &str) -> String {
    match name.trim().to_lowercase().as_str() {
        "claude" => "claude-code".into(),
        "codex" => "openai-codex".into(),
        "grok" => "grok-build".into(),
        "agy" => "antigravity".into(),
        other => other.into(),
    }
}

/// A harness id as the user says it.
pub fn harness_word(id: &str) -> &str {
    match id {
        "claude-code" => "Claude",
        "openai-codex" => "Codex",
        "pi" => "Pi",
        "grok-build" => "Grok",
        "antigravity" => "Antigravity",
        "freehand" => "Freehand",
        other => other,
    }
}

struct EffortRecommendation {
    effort: Effort,
    usage: &'static str,
    agent_ids: &'static [&'static str],
}

const DEFAULT_EFFORT: Effort = Effort::Medium;

// The current recommendations. Harness/model support is listed separately.
const EFFORT_POLICY: &[EffortRecommendation] = &[
    EffortRecommendation {
        effort: Effort::Low,
        usage: "errands",
        agent_ids: &["scout", "verifier"],
    },
    EffortRecommendation {
        effort: DEFAULT_EFFORT,
        usage: "making things and other substantive work",
        agent_ids: &[],
    },
    EffortRecommendation {
        effort: Effort::High,
        usage: "architecture and review",
        agent_ids: &[
            "architect",
            "designer",
            "judge",
            "orchestrator",
            "planner",
            "reviewer",
        ],
    },
    EffortRecommendation {
        effort: Effort::Xhigh,
        usage: "particularly consequential reviews, deliberately selected",
        agent_ids: &[],
    },
];

pub(crate) fn starter_effort(agent_id: &str) -> Effort {
    EFFORT_POLICY
        .iter()
        .find(|entry| entry.agent_ids.contains(&agent_id))
        .map_or(DEFAULT_EFFORT, |entry| entry.effort)
}

fn effort_policy_text() -> String {
    EFFORT_POLICY
        .iter()
        .map(|entry| format!("{} for {}", entry.effort, entry.usage))
        .collect::<Vec<_>>()
        .join("; ")
}

/// What this host knows about harness models: the efforts each Codex model
/// accepts, from the Codex CLI's model cache, each Grok model's
/// `reasoning_efforts`, from Grok's cache, and the models Freehand lists,
/// from its own cache.
#[derive(Debug, Default)]
pub struct Harnesses {
    codex_models: Vec<CodexModel>,
    grok_models: Vec<GrokModel>,
    freehand_models: FreehandModels,
}

/// What Freehand's model cache says. Missing (no sign-in yet) leaves the
/// model to Freehand; a cache that is there but lists no plan model is a
/// fault to report, not a reason to accept any model.
#[derive(Debug, Default)]
enum FreehandModels {
    #[default]
    Missing,
    Listed(Vec<String>),
    Unusable(String),
}

/// Freehand's `models.json`: what `freehand models` last fetched for the
/// sign-in, each model with whether it is listed or hidden.
#[derive(Deserialize)]
struct FreehandCache {
    #[serde(default)]
    models: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct CodexModel {
    #[serde(default)]
    slug: String,
    #[serde(default, rename = "supported_reasoning_levels")]
    levels: Vec<CodexLevel>,
}

#[derive(Debug, Deserialize)]
struct CodexLevel {
    #[serde(default)]
    effort: String,
}

#[derive(Deserialize)]
struct CodexCache {
    #[serde(default)]
    models: Vec<CodexModel>,
}

#[derive(Debug)]
struct GrokModel {
    id: String,
    efforts: Vec<String>,
}

#[derive(Deserialize)]
struct GrokCache {
    #[serde(default)]
    models: GrokModelList,
}

/// Object order in `models_cache.json`, not a sorted map.
#[derive(Default)]
struct GrokModelList(Vec<GrokModel>);

impl<'de> Deserialize<'de> for GrokModelList {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = GrokModelList;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a map of Grok models")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut models = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, GrokModelBody>()? {
                    let id = if value.info.id.is_empty() {
                        key
                    } else {
                        value.info.id
                    };
                    if value.info.hidden || id.is_empty() {
                        continue;
                    }
                    let efforts = value
                        .info
                        .reasoning_efforts
                        .iter()
                        .filter_map(|level| {
                            let raw = if level.value.is_empty() {
                                level.id.as_str()
                            } else {
                                level.value.as_str()
                            };
                            raw.parse::<Effort>()
                                .ok()
                                .filter(|effort| !effort.is_unset())
                                .map(|effort| effort.to_string())
                        })
                        .collect();
                    models.push(GrokModel { id, efforts });
                }
                Ok(GrokModelList(models))
            }
        }
        deserializer.deserialize_map(Visit)
    }
}

#[derive(Deserialize)]
struct GrokModelBody {
    #[serde(default)]
    info: GrokInfo,
}

#[derive(Deserialize, Default)]
struct GrokInfo {
    #[serde(default)]
    id: String,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    reasoning_efforts: Vec<GrokEffort>,
}

#[derive(Deserialize, Default)]
struct GrokEffort {
    #[serde(default)]
    id: String,
    #[serde(default)]
    value: String,
}

impl Harnesses {
    /// Reads `$CODEX_HOME/models_cache.json` (default `~/.codex`) and
    /// `$GROK_HOME/models_cache.json` (default `~/.grok`). A missing or
    /// malformed cache means no known models for that harness.
    pub fn from_host() -> Harnesses {
        Harnesses {
            codex_models: codex_home()
                .and_then(|home| read_codex_cache(&home))
                .unwrap_or_default(),
            grok_models: grok_home()
                .and_then(|home| read_grok_cache(&home))
                .unwrap_or_default(),
            freehand_models: freehand_home()
                .map(|home| read_freehand_cache(&home))
                .unwrap_or_default(),
        }
    }

    /// Reads the model cache in a Freehand home directory.
    pub fn from_freehand_home(home: &Path) -> Harnesses {
        Harnesses {
            freehand_models: read_freehand_cache(home),
            ..Harnesses::default()
        }
    }

    /// Reads the model cache in a Codex home directory.
    pub fn from_codex_home(home: &Path) -> Harnesses {
        Harnesses {
            codex_models: read_codex_cache(home).unwrap_or_default(),
            ..Harnesses::default()
        }
    }

    /// Reads the model cache in a Grok home directory.
    pub fn from_grok_home(home: &Path) -> Harnesses {
        Harnesses {
            grok_models: read_grok_cache(home).unwrap_or_default(),
            ..Harnesses::default()
        }
    }

    /// The harnesses and models the node offers when authoring an agent or relay.
    pub fn catalog(&self) -> Vec<HarnessChoices> {
        HARNESSES
            .iter()
            .map(|known| HarnessChoices {
                id: known.id,
                efforts: known.efforts.to_vec(),
                default_effort: DEFAULT_EFFORT,
                models: self.models(known.id.as_str()),
            })
            .collect()
    }

    pub fn effort_policy() -> Vec<EffortPolicy> {
        EFFORT_POLICY
            .iter()
            .map(|entry| EffortPolicy {
                effort: entry.effort,
                usage: entry.usage.into(),
            })
            .collect()
    }

    fn models(&self, harness: &str) -> Vec<HarnessModel> {
        let named = |ids: &[&str]| {
            ids.iter()
                .map(|id| HarnessModel {
                    id: (*id).to_owned(),
                    efforts: vec![],
                })
                .collect()
        };
        match harness {
            "claude-code" => named(&["opus", "sonnet", "haiku", "fable"]),
            "pi" => named(&[
                "anthropic/claude-opus-5-5",
                "anthropic/claude-sonnet-5-5",
                "anthropic/claude-haiku-5-5",
                "anthropic/claude-fable-5-1",
            ]),
            // `agy models` asks the network; the base name takes `--effort`.
            "antigravity" => named(&["gemini-4-hydrogen"]),
            "freehand" => match &self.freehand_models {
                FreehandModels::Listed(ids) => ids
                    .iter()
                    .map(|id| HarnessModel {
                        id: id.clone(),
                        efforts: vec![],
                    })
                    .collect(),
                FreehandModels::Missing | FreehandModels::Unusable(_) => vec![],
            },
            "openai-codex" => self
                .codex_models
                .iter()
                .filter(|m| !m.slug.is_empty())
                .map(|m| HarnessModel {
                    id: m.slug.clone(),
                    efforts: m
                        .levels
                        .iter()
                        .filter_map(|level| level.effort.parse::<Effort>().ok())
                        .filter(|effort| !effort.is_unset())
                        .collect(),
                })
                .collect(),
            "grok-build" => self
                .grok_models
                .iter()
                .map(|m| HarnessModel {
                    id: m.id.clone(),
                    efforts: m
                        .efforts
                        .iter()
                        .filter_map(|effort| effort.parse::<Effort>().ok())
                        .filter(|effort| !effort.is_unset())
                        .collect(),
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Checks that a seat can start from a harness, model and effort; the
    /// error says why not. `subject` names what is checked, such as
    /// `seat "Worker" (w1)`.
    pub fn check(
        &self,
        subject: &str,
        harness: &str,
        model: &str,
        effort: &str,
    ) -> Result<(), crate::Error> {
        (|| -> Result<(), String> {
            let ids = HARNESSES
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>()
                .join(" or ");
            if harness.is_empty() {
                return Err(format!("{subject} needs a harness: {ids}"));
            }
            let Some(known) = HARNESSES.iter().find(|h| h.id.as_str() == harness) else {
                return Err(format!(
                    "{subject} harness {harness:?} cannot start seats; use {ids}"
                ));
            };
            if model.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(format!(
                    "{subject} model {model:?} must be one model name without spaces"
                ));
            }
            if effort.is_empty() {
                return Err(format!(
                    "{subject} needs an effort; the policy is {}",
                    effort_policy_text()
                ));
            }
            // A model whose levels the host knows narrows the harness's efforts.
            let (efforts, accepts) = match self.model_efforts(harness, model) {
                Some(efforts) => (efforts, model),
                None => (
                    known.efforts.iter().map(|e| e.to_string()).collect(),
                    harness,
                ),
            };
            if !efforts.iter().any(|candidate| candidate == effort) {
                return Err(format!(
                    "{subject} effort {effort:?} is not one {accepts} accepts; use {}",
                    efforts.join(", ")
                ));
            }
            Ok(())
        })()
        .map_err(|message| crate::Error::new("invalid_contract", message))
    }

    /// [`Harnesses::check`], and also that the model is one the harness
    /// offers on this node when that can be known. For a choice being made
    /// now; a saved relay is not refused for a model the node lacks, and
    /// the harness says so in its own words when the seat starts.
    pub fn check_offered(
        &self,
        subject: &str,
        harness: &str,
        model: &str,
        effort: &str,
    ) -> Result<(), crate::Error> {
        self.check(subject, harness, model, effort)?;
        if let ("freehand", FreehandModels::Unusable(problem)) = (harness, &self.freehand_models) {
            return Err(crate::Error::new(
                "invalid_contract",
                format!("{subject} cannot be checked against Freehand's models: {problem}"),
            ));
        }
        match self.offered(harness) {
            Some(offered)
                if !model.is_empty()
                    && !offered.iter().any(|id| id == model)
                    && !(harness == "claude-code" && model.starts_with("claude-")) =>
            {
                Err(crate::Error::new(
                    "invalid_contract",
                    format!(
                        "{subject} model {model:?} is not one {} offers on this node; use {}, or leave it empty for the harness's default",
                        harness_word(harness),
                        offered.join(", ")
                    ),
                ))
            }
            _ => Ok(()),
        }
    }

    /// The models a harness is known to offer here, when that can be known:
    /// Claude's names, and Codex's, Grok's or Freehand's cached list. Claude also takes
    /// a full `claude-…` id. An empty model means the harness default.
    fn offered(&self, harness: &str) -> Option<Vec<String>> {
        let ids: Vec<String> = self.models(harness).into_iter().map(|m| m.id).collect();
        match harness {
            "openai-codex" | "grok-build" | "freehand" if !ids.is_empty() => Some(ids),
            "claude-code" => Some(ids),
            _ => None,
        }
    }

    fn model_efforts(&self, harness: &str, model: &str) -> Option<Vec<String>> {
        if model.is_empty() {
            return None;
        }
        let efforts = match harness {
            "openai-codex" => {
                let known = self.codex_models.iter().find(|m| m.slug == model)?;
                known
                    .levels
                    .iter()
                    .filter(|level| !level.effort.is_empty())
                    .map(|level| level.effort.clone())
                    .collect::<Vec<_>>()
            }
            "grok-build" => self
                .grok_models
                .iter()
                .find(|m| m.id == model)?
                .efforts
                .clone(),
            // `agy models` names a model per effort (`gemini-4-hydrogen-low`),
            // and agy refuses any other `--effort` with it.
            "antigravity" => {
                let (_, suffix) = model.rsplit_once('-')?;
                let effort = suffix.parse::<Effort>().ok()?;
                if !ANTIGRAVITY_EFFORTS.contains(&effort) {
                    return None;
                }
                vec![effort.to_string()]
            }
            _ => return None,
        };
        (!efforts.is_empty()).then_some(efforts)
    }
}

fn read_codex_cache(home: &Path) -> Option<Vec<CodexModel>> {
    let raw = std::fs::read(home.join("models_cache.json")).ok()?;
    serde_json::from_slice::<CodexCache>(&raw)
        .ok()
        .map(|cache| cache.models)
}

fn read_grok_cache(home: &Path) -> Option<Vec<GrokModel>> {
    let raw = std::fs::read(home.join("models_cache.json")).ok()?;
    serde_json::from_slice::<GrokCache>(&raw)
        .ok()
        .map(|cache| cache.models.0)
}

/// The ChatGPT plan models Freehand lists, in its cache's order. Only the
/// plan's entries carry `visibility`; models another connection lists
/// (OpenRouter's hundreds) do not, and Ahjo launches Freehand on the plan
/// alone, so they are left out with the hidden ones. A cache that lists
/// none of the plan's models is unusable: Freehand has changed its format,
/// or the sign-in is gone.
fn read_freehand_cache(home: &Path) -> FreehandModels {
    let path = home.join("models.json");
    let raw = match std::fs::read(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return FreehandModels::Missing;
        }
        Err(error) => {
            return FreehandModels::Unusable(format!("{} cannot be read: {error}", path.display()));
        }
    };
    let cache = match serde_json::from_slice::<FreehandCache>(&raw) {
        Ok(cache) => cache,
        Err(error) => {
            return FreehandModels::Unusable(format!(
                "{} is not its model cache: {error}",
                path.display()
            ));
        }
    };
    let ids: Vec<String> = cache
        .models
        .into_iter()
        .filter(|(id, model)| !id.is_empty() && model["visibility"] == "list")
        .map(|(id, _)| id)
        .collect();
    if ids.is_empty() {
        return FreehandModels::Unusable(format!(
            "{} lists no ChatGPT plan model (none marked \"visibility\": \"list\"); run `freehand status` and `freehand models`",
            path.display()
        ));
    }
    FreehandModels::Listed(ids)
}

/// `$FREEHAND_HOME`, or `~/.freehand`.
pub(crate) fn freehand_home() -> Option<PathBuf> {
    match std::env::var_os("FREEHAND_HOME") {
        Some(home) if !home.is_empty() => Some(PathBuf::from(home)),
        _ => Some(crate::store::home_dir()?.join(".freehand")),
    }
}

fn codex_home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(home) if !home.is_empty() => Some(PathBuf::from(home)),
        _ => Some(crate::store::home_dir()?.join(".codex")),
    }
}

fn grok_home() -> Option<PathBuf> {
    match std::env::var_os("GROK_HOME") {
        Some(home) if !home.is_empty() => Some(PathBuf::from(home)),
        _ => Some(crate::store::home_dir()?.join(".grok")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_effort_explains_the_same_policy_as_the_catalog() {
        let text = Harnesses::effort_policy()
            .iter()
            .map(|entry| format!("{} for {}", entry.effort, entry.usage))
            .collect::<Vec<_>>()
            .join("; ");
        assert_eq!(
            Harnesses::default()
                .check("seat", "openai-codex", "", "")
                .unwrap_err()
                .message,
            format!("seat needs an effort; the policy is {text}")
        );
    }

    #[test]
    fn a_known_codex_model_narrows_the_efforts() {
        let home = std::env::temp_dir().join(format!("ahjo-64-codex-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("models_cache.json"),
            r#"{"models":[{"slug":"gpt-small","priority":1,"supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"}]}]}"#,
        )
        .unwrap();
        let harnesses = Harnesses::from_codex_home(&home);
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(
            harnesses.check("seat", "openai-codex", "gpt-small", "medium"),
            Ok(())
        );
        assert_eq!(
            harnesses
                .check("seat", "openai-codex", "gpt-small", "ultra")
                .unwrap_err()
                .message,
            r#"seat effort "ultra" is not one gpt-small accepts; use low, medium"#
        );
        assert_eq!(
            harnesses.check("seat", "openai-codex", "gpt-other", "ultra"),
            Ok(())
        );
        assert_eq!(
            harnesses
                .check_offered("seat", "openai-codex", "gpt-5.4-mini", "low")
                .unwrap_err()
                .message,
            r#"seat model "gpt-5.4-mini" is not one Codex offers on this node; use gpt-small, or leave it empty for the harness's default"#
        );
        assert_eq!(
            harnesses.check("seat", "claude-code", "haiku", "low"),
            Ok(())
        );
        assert_eq!(
            harnesses.check_offered("seat", "claude-code", "claude-haiku-5-5", "low"),
            Ok(())
        );
        assert!(
            harnesses
                .check_offered("seat", "claude-code", "gpt-small", "low")
                .is_err()
        );
        assert_eq!(
            harnesses
                .check("seat", "claude-code", "opus", "ultra")
                .unwrap_err()
                .message,
            r#"seat effort "ultra" is not one claude-code accepts; use low, medium, high, xhigh, max"#
        );
    }

    #[test]
    fn a_seat_needs_a_known_harness_one_model_and_an_effort() {
        let harnesses = Harnesses::default();
        assert!(
            harnesses
                .check("s", "", "", "low")
                .unwrap_err()
                .message
                .contains("needs a harness")
        );
        assert!(
            harnesses
                .check("s", "hermes", "", "low")
                .unwrap_err()
                .message
                .contains("cannot start seats")
        );
        assert!(
            harnesses
                .check("s", "pi", "a b", "low")
                .unwrap_err()
                .message
                .contains("without spaces")
        );
        assert!(
            harnesses
                .check("s", "pi", "", "")
                .unwrap_err()
                .message
                .contains("needs an effort")
        );
        assert_eq!(harness_id("grok"), "grok-build");
        assert_eq!(harness_word("grok-build"), "Grok");
        assert_eq!(harness_id("agy"), "antigravity");
        assert_eq!(harness_word("antigravity"), "Antigravity");
    }

    #[test]
    fn an_antigravity_model_named_for_an_effort_takes_only_that_effort() {
        let harnesses = Harnesses::default();
        let check = |model: &str, effort: &str| {
            harnesses
                .check_offered("seat", "antigravity", model, effort)
                .map_err(|error| error.message)
        };
        assert_eq!(check("gemini-4-hydrogen", "xhigh"), Ok(()));
        assert_eq!(check("", "low"), Ok(()));
        assert_eq!(check("gemini-4-hydrogen-low", "low"), Ok(()));
        assert_eq!(
            check("gemini-4-hydrogen-low", "high"),
            Err(r#"seat effort "high" is not one gemini-4-hydrogen-low accepts; use low"#.into())
        );
        assert_eq!(
            check("gemini-4-hydrogen", "max"),
            Err(
                r#"seat effort "max" is not one antigravity accepts; use low, medium, high, xhigh"#
                    .into()
            )
        );
        // A model this node does not list is agy's to refuse when it starts.
        assert_eq!(check("gemini-5", "high"), Ok(()));
    }

    #[test]
    fn freehand_offers_the_models_its_cache_lists() {
        let home = std::env::temp_dir().join(format!("ahjo-d7we-freehand-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("models.json"),
            r#"{"fetched":1.0,"models":{"gpt-6-luna":{"visibility":"list"},"gpt-reserve":{"visibility":"hide"},"gpt-6.1-terra":{"visibility":"list"},"openai/gpt-6-luna":{"context_window":500000}}}"#,
        )
        .unwrap();
        let harnesses = Harnesses::from_freehand_home(&home);
        std::fs::remove_dir_all(&home).unwrap();
        let mut ids: Vec<_> = harnesses
            .models("freehand")
            .into_iter()
            .map(|m| m.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["gpt-6-luna", "gpt-6.1-terra"]);
        assert_eq!(
            harnesses.check_offered("seat", "freehand", "gpt-6-luna", "medium"),
            Ok(())
        );
        assert!(
            harnesses
                .check_offered("seat", "freehand", "gpt-reserve", "medium")
                .is_err()
        );
        // OpenRouter's models bill the key, not the plan: not offered.
        assert!(
            harnesses
                .check_offered("seat", "freehand", "openai/gpt-6-luna", "medium")
                .is_err()
        );
        assert!(harnesses.check("seat", "freehand", "", "ultra").is_err());
        // OpenAI models are offered in Freehand before Codex (AH90).
        let order: Vec<_> = harnesses.catalog().iter().map(|h| h.id.as_str()).collect();
        let position = |id| order.iter().position(|h| *h == id).unwrap();
        assert!(position("freehand") < position("openai-codex"), "{order:?}");
        // Without a sign-in there is no cache, and any model is Freehand's to refuse.
        assert_eq!(
            Harnesses::default().check_offered("seat", "freehand", "anything", "low"),
            Ok(())
        );
    }

    #[test]
    fn a_freehand_cache_without_plan_models_is_reported_not_ignored() {
        let home = std::env::temp_dir().join(format!("ahjo-d7we-unusable-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let refusal = |cache: &str| {
            std::fs::write(home.join("models.json"), cache).unwrap();
            Harnesses::from_freehand_home(&home)
                .check_offered("seat", "freehand", "gpt-6-luna", "medium")
                .unwrap_err()
                .to_string()
        };
        // Only another connection's models, as when Freehand stops marking the plan's.
        let empty =
            refusal(r#"{"fetched":1.0,"models":{"openai/gpt-6-luna":{"context_window":500000}}}"#);
        let malformed = refusal("not json");
        std::fs::remove_dir_all(&home).unwrap();
        assert!(empty.contains("lists no ChatGPT plan model"), "{empty}");
        assert!(malformed.contains("is not its model cache"), "{malformed}");
    }

    #[test]
    fn a_known_grok_model_narrows_the_efforts() {
        let home = std::env::temp_dir().join(format!("ahjo-7en-grok-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("models_cache.json"),
            r#"{"models":{"grok-4.7":{"api_key":"secret","info":{"id":"grok-4.7","hidden":false,"reasoning_efforts":[{"id":"xhigh","value":"xhigh"},{"value":"high"},{"id":"none","value":"none"}]}},"secret-model":{"info":{"id":"","hidden":true,"reasoning_efforts":[{"value":"low"}]}},"grok-4.5":{"info":{"reasoning_efforts":[{"id":"high","value":"high"},{"id":"low","value":"low"}]}}}}"#,
        )
        .unwrap();
        let harnesses = Harnesses::from_grok_home(&home);
        std::fs::remove_dir_all(&home).unwrap();
        let models = harnesses.models("grok-build");
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["grok-4.7", "grok-4.5"]
        );
        assert_eq!(
            models[0]
                .efforts
                .iter()
                .map(|effort| effort.to_string())
                .collect::<Vec<_>>(),
            ["xhigh", "high"]
        );
        assert_eq!(
            harnesses.check("seat", "grok-build", "grok-4.5", "low"),
            Ok(())
        );
        assert_eq!(
            harnesses
                .check("seat", "grok-build", "grok-4.5", "xhigh")
                .unwrap_err()
                .message,
            r#"seat effort "xhigh" is not one grok-4.5 accepts; use high, low"#
        );
        assert_eq!(
            harnesses.check("seat", "grok-build", "grok-9", "xhigh"),
            Ok(())
        );
        assert_eq!(
            harnesses
                .check_offered("seat", "grok-build", "grok-9", "low")
                .unwrap_err()
                .message,
            r#"seat model "grok-9" is not one Grok offers on this node; use grok-4.7, grok-4.5, or leave it empty for the harness's default"#
        );
        assert_eq!(
            harnesses.check_offered("seat", "grok-build", "", "medium"),
            Ok(())
        );
        assert_eq!(
            Harnesses::default().check_offered("seat", "grok-build", "grok-9", "low"),
            Ok(())
        );
        assert_eq!(
            Harnesses::default()
                .check("seat", "grok-build", "", "max")
                .unwrap_err()
                .message,
            r#"seat effort "max" is not one grok-build accepts; use low, medium, high, xhigh"#
        );
    }
}

mod adapter;
mod conversation;
mod launch;
mod tokens;
mod transcript;

pub use adapter::{
    Antigravity, Claude, Codex, Freehand, Grok, HarnessAdapter, Keys, Launch, Pi, Pointer,
    SeatBinding, Shell, TokenUsage, TranscriptRoots, Turn, TurnState,
};

pub use conversation::codex_threads;
pub(crate) use transcript::activity_stamp;
