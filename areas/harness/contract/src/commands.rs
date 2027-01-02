//! Typed commands for the harness setup area.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Report this node’s harnesses, skills and checkouts.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShowHarness {}

/// Sync a skills checkout in a terminal session.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncSkills {
    /// The checkout path listed by harness show.
    pub checkout: String,
}

/// Mirror a checkout’s skills selected in ~/.agents/skills into other skills folders missing them.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkSkills {
    /// The checkout path listed by harness show.
    pub checkout: String,
}

/// Show a folder’s instructions, skills, hooks, settings and servers in the harness that reads them.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShowShape {
    /// The folder the agent starts in.
    pub dir: String,
    /// The harness, by its id or its name in session list. Defaults to claude.
    pub harness: Option<String>,
}

/// Read an instruction, skill or settings file and its version.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadFile {
    /// The file path listed by harness show-shape.
    pub path: String,
}

/// Find the skills an agent in a folder can use, by words in their name or description.
///
/// A skill that is only for when the user asks for it by name is found only by its whole name.
///
/// Example: ahjo skill search ~/code/ahjo --query review
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchSkills {
    /// The folder the agent starts in, such as a project's; ~ for the user's own skills.
    pub dir: String,
    /// Words to look for; omit to list them all.
    pub query: Option<String>,
    /// The harness, by its id or its name in session list. Defaults to claude.
    pub harness: Option<String>,
}

/// Use a skill by name: read its instructions as an agent in the folder gets them, with the names of its other files.
///
/// Read a skill that is only for when the user asks for it by name only when they did.
///
/// Example: ahjo skill read ~/code/ahjo grilling
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadSkill {
    /// The folder the agent starts in, such as a project's; ~ for the user's own skills.
    pub dir: String,
    /// The skill's name, as skill_search gives it.
    pub name: String,
    /// The harness, by its id or its name in session list. Defaults to claude.
    pub harness: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SkillsFound {
    pub skills: Vec<FoundSkill>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct FoundSkill {
    pub name: String,
    pub description: String,
    /// When it may be used, if not whenever it fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SkillRead {
    pub name: String,
    /// Its SKILL.md.
    pub path: String,
    pub text: String,
    /// Its other files, by full path: read one with harness_read.
    pub files: Vec<String>,
}

/// Add a hook to a harness settings file.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateHook {
    /// The harness: claude or codex.
    pub harness: String,
    /// The file listed by harness show-shape.
    pub file: String,
    /// The event that triggers the hook.
    pub event: String,
    /// The optional match condition for the event.
    pub matcher: Option<String>,
    /// The command to run.
    pub command: String,
    /// The hook timeout in seconds.
    pub timeout: Option<u64>,
}

/// Change an existing hook.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditHook {
    /// The harness: claude or codex.
    pub harness: String,
    /// The file listed by harness show-shape.
    pub file: String,
    /// The hook’s current event.
    pub event: String,
    /// The hook’s current group index.
    pub group: usize,
    /// The hook’s index within its group.
    pub index: usize,
    /// The command as harness show-shape gave it, or as the file has it.
    pub was: String,
    /// The hook’s current matcher as harness show-shape gave it, "" for none.
    /// Another hook at that place is then refused, also one that runs the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    /// Whether the hook was switched off and kept aside.
    pub parked: Option<bool>,
    /// The replacement event. Omit it to keep the current event.
    pub new_event: Option<String>,
    /// The match condition for the event. Omit it to keep the current one;
    /// an empty one ("") takes it away.
    pub new_matcher: Option<String>,
    /// The command to run. Omit it to keep the current one.
    pub new_command: Option<String>,
    /// The hook timeout in seconds. Omit it to keep the current one; 0 takes
    /// it away.
    pub new_timeout: Option<u64>,
}

/// Remove a hook.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteHook {
    /// The harness: claude or codex.
    pub harness: String,
    /// The file listed by harness show-shape.
    pub file: String,
    /// The hook’s current event.
    pub event: String,
    /// The hook’s current group index.
    pub group: usize,
    /// The hook’s index within its group.
    pub index: usize,
    /// The command as harness show-shape gave it, or as the file has it.
    pub was: String,
    /// The hook’s current matcher as harness show-shape gave it, "" for none.
    /// Another hook at that place is then refused, also one that runs the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    /// Whether the hook was switched off and kept aside.
    pub parked: Option<bool>,
}

/// Switch a hook off or on.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SwitchHook {
    /// The harness: claude or codex.
    pub harness: String,
    /// The file listed by harness show-shape.
    pub file: String,
    /// The hook’s current event.
    pub event: String,
    /// The hook’s current group index.
    pub group: usize,
    /// The hook’s index within its group.
    pub index: usize,
    /// The command as harness show-shape gave it, or as the file has it.
    pub was: String,
    /// The hook’s current matcher as harness show-shape gave it, "" for none.
    /// Another hook at that place is then refused, also one that runs the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    /// Whether the hook was switched off and kept aside.
    pub parked: Option<bool>,
    /// Whether the hook should be on.
    pub on: bool,
}

/// Set or unset a harness setting.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditSetting {
    /// The harness: claude or codex.
    pub harness: String,
    /// The file listed by harness show-shape.
    pub file: String,
    /// The dotted setting key, as harness show-shape gives it. A new name with a
    /// dot in it goes in quotes: profiles."gpt-5.6".model.
    pub key: String,
    /// The new value. On the command line, pass JSON or plain words. A part
    /// that show-shape gave a chat as `(set, not shown …)` keeps its value.
    pub value: Option<serde_json::Value>,
    /// Remove this key from the file.
    pub unset: Option<bool>,
}

/// A result from the node named in the receipt.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AtNode<T> {
    #[serde(flatten)]
    pub result: T,
    pub node: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SyncStarted {
    pub node: String,
    pub session: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct LinksMade {
    pub node: String,
    pub linked: Vec<Linked>,
}

/// A skill and the folder that received a link to it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct Linked {
    pub skill: String,
    pub folder: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HookEdited {
    pub file: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SettingEdited {
    pub file: String,
    pub key: String,
}

ahjo_core::typed_commands! {
    names NAMES;
    ShowHarness => "harness_show", AtNode<crate::Report>;
    SyncSkills => "harness_sync", SyncStarted;
    LinkSkills => "harness_link", LinksMade;
    // A fresh agy reading starts agy once per account.
    crate::quota::ShowQuota => "harness_show_quota", crate::quota::Quotas,
        timeout std::time::Duration::from_secs(300);
    ShowShape => "harness_show_shape", AtNode<crate::shape::Shape>;
    ReadFile => "harness_read", AtNode<crate::shape::Text>;
    SearchSkills => "skill_search", AtNode<SkillsFound>;
    ReadSkill => "skill_read", AtNode<SkillRead>;
    crate::shape::Write => "harness_write", AtNode<crate::shape::Text>;
    CreateHook => "harness_create_hook", AtNode<HookEdited>;
    EditHook => "harness_edit_hook", AtNode<HookEdited>;
    DeleteHook => "harness_delete_hook", AtNode<HookEdited>;
    SwitchHook => "harness_switch_hook", AtNode<HookEdited>;
    EditSetting => "harness_edit_setting", AtNode<SettingEdited>;
}
