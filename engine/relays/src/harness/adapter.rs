use super::{conversation, launch, tokens, transcript};
use ahjo_term::{
    Screen,
    waiting::harness::{self, Harness},
};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Posix,
    PowerShell,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeatBinding {
    pub model: String,
    pub effort: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub command: String,
    /// Executable and arguments for an owned terminal session.
    pub argv: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys(pub String);
#[derive(Debug, Clone, Default)]
pub struct TranscriptRoots {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub pi: PathBuf,
    pub grok: PathBuf,
    /// Grok Build 2.0's sessions, `$GROK_HOME/agent-host/sessions`: one
    /// folder each, its `meta.json` naming the folders it works in, its
    /// turns in `session.sqlite`.
    pub grok_host: PathBuf,
    /// Antigravity's own folder, `~/.gemini/antigravity-cli`: its
    /// transcripts are under `brain/`, its folder records under `cache/`.
    /// An account kept for one use runs in a data folder beside it, named
    /// `agy-<account>` (`agy --app_data_dir`), which is read too.
    pub antigravity: PathBuf,
    /// Freehand's sessions, `$FREEHAND_HOME/sessions`: one folder each,
    /// its `session.json` naming the folder it runs in, its record in
    /// `log/journal.jsonl`.
    pub freehand: PathBuf,
}
impl TranscriptRoots {
    /// Native transcript locations, respecting the harnesses' environment overrides.
    pub fn from_host() -> Self {
        let home = crate::store::home_dir().unwrap_or_default();
        let claude = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude"));
        let codex = std::env::var_os("CODEX_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));
        let pi = std::env::var_os("PI_CODING_AGENT_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".pi/agent"));
        let grok = std::env::var_os("GROK_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".grok"));
        Self {
            claude: claude.join("projects"),
            codex: codex.join("sessions"),
            pi: pi.join("sessions"),
            grok: grok.join("sessions"),
            grok_host: grok.join("agent-host/sessions"),
            antigravity: home.join(".gemini/antigravity-cli"),
            freehand: super::freehand_home()
                .unwrap_or_else(|| home.join(".freehand"))
                .join("sessions"),
        }
    }
}
/// A dispatched native user message. Once discovered, retain the transcript
/// path and session ID; this prevents a later unrelated session being chosen.
#[derive(Debug, Clone, Default)]
pub struct Pointer {
    pub text: String,
    pub cwd: PathBuf,
    pub transcript: Option<PathBuf>,
    pub session_id: Option<String>,
    pub pid: Option<u32>,
    pub known_threads: BTreeSet<PathBuf>,
    /// Ignore transcripts last written before this dispatch was prepared.
    pub not_before: Option<std::time::SystemTime>,
    /// The model and effort selected for this dispatch. Required for completion.
    pub binding: Option<SeatBinding>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: i64,
    pub cache_write: i64,
    pub cache_read: i64,
    pub output: i64,
}
impl TokenUsage {
    pub fn counted(self) -> i64 {
        self.input + self.cache_write + self.output
    }
    pub(super) fn add(&mut self, other: Self) {
        self.input += other.input;
        self.cache_write += other.cache_write;
        self.cache_read += other.cache_read;
        self.output += other.output;
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnState {
    Pending,
    Completed {
        text: String,
    },
    EndedWithoutSentinel,
    BackgroundWork,
    /// The agent stopped because its harness's quota is spent, as the
    /// harness said at `said_at`, until then where it told when.
    QuotaSpent {
        until: Option<time::OffsetDateTime>,
        said_at: Option<time::OffsetDateTime>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub state: TurnState,
    pub consumed: bool,
    pub session_id: String,
    pub model: String,
    pub effort: String,
    pub user_turns: usize,
    pub transcript: Option<PathBuf>,
    /// The agent's last reply in this turn, as its harness recorded it: what
    /// it said, or asked, when it stopped without the done line.
    pub last_reply: String,
}
impl Default for Turn {
    fn default() -> Self {
        Self {
            state: TurnState::Pending,
            consumed: false,
            session_id: String::new(),
            model: String::new(),
            effort: String::new(),
            user_turns: 0,
            transcript: None,
            last_reply: String::new(),
        }
    }
}

pub trait HarnessAdapter: Send + Sync {
    fn launch(
        &self,
        binding: &SeatBinding,
        cwd: &Path,
        shell: Shell,
        roots: &TranscriptRoots,
    ) -> Result<Launch, crate::Error>;
    fn ready(&self, screen: &Screen) -> bool;
    fn working(&self, screen: &Screen) -> bool;
    /// Recognition is valid only before a brief is sent and when no input is active.
    fn trust_dialog(&self, screen: &Screen) -> Option<Keys>;
    fn turn(
        &self,
        roots: &TranscriptRoots,
        pointer: &Pointer,
        sentinel: &str,
    ) -> Result<Turn, crate::Error>;
    /// `None` means the process cannot be inspected on this platform.
    fn conversation_replaced(
        &self,
        roots: &TranscriptRoots,
        pointer: &Pointer,
    ) -> Result<Option<bool>, crate::Error>;
    fn tokens_since(&self, pointer: &Pointer) -> Result<TokenUsage, crate::Error>;
    /// The same by model, where more than one spent them; else empty.
    fn tokens_by_model(
        &self,
        pointer: &Pointer,
    ) -> Result<std::collections::BTreeMap<String, TokenUsage>, crate::Error>;
}
pub struct Claude;
pub struct Codex;
pub struct Pi;
pub struct Grok;
pub struct Antigravity;
pub struct Freehand;
macro_rules! adapter {
    ($name:ident, $kind:expr) => {
        impl HarnessAdapter for $name {
            fn launch(
                &self,
                binding: &SeatBinding,
                cwd: &Path,
                shell: Shell,
                roots: &TranscriptRoots,
            ) -> Result<Launch, crate::Error> {
                launch::render($kind, binding, cwd, shell, roots).map_err(crate::error::io)
            }
            fn ready(&self, screen: &Screen) -> bool {
                harness::ready($kind, screen)
            }
            fn working(&self, screen: &Screen) -> bool {
                harness::working($kind, screen)
            }
            fn trust_dialog(&self, screen: &Screen) -> Option<Keys> {
                if !harness::trust_dialog($kind, screen) {
                    return None;
                }
                // Claude may initially select “No”; wait for the next screen
                // after moving the selection before asking for Enter.
                let selected = screen
                    .rows
                    .iter()
                    .map(|row| {
                        row.iter()
                            .filter(|cell| cell.width != 0)
                            .map(|cell| {
                                if cell.text.is_empty() {
                                    " "
                                } else {
                                    cell.text.as_str()
                                }
                            })
                            .collect::<String>()
                    })
                    .any(|line| {
                        line.contains("❯ Yes, I trust this folder")
                            || line.contains("❯ 1. Yes, I trust this folder")
                            || line.starts_with("> Yes, I trust this folder")
                    });
                // Antigravity lists “Yes” first and selects it; Enter on its
                // “No, exit” would end the seat.
                Some(Keys(
                    match $kind {
                        Harness::Claude if !selected => "Down",
                        Harness::Antigravity if !selected => "Up",
                        _ => "Enter",
                    }
                    .into(),
                ))
            }
            fn turn(
                &self,
                roots: &TranscriptRoots,
                pointer: &Pointer,
                sentinel: &str,
            ) -> Result<Turn, crate::Error> {
                transcript::find($kind, roots, pointer, sentinel).map_err(crate::error::io)
            }
            fn conversation_replaced(
                &self,
                roots: &TranscriptRoots,
                pointer: &Pointer,
            ) -> Result<Option<bool>, crate::Error> {
                conversation::replaced($kind, roots, pointer).map_err(crate::error::io)
            }
            fn tokens_since(&self, pointer: &Pointer) -> Result<TokenUsage, crate::Error> {
                tokens::read($kind, pointer).map_err(crate::error::io)
            }
            fn tokens_by_model(
                &self,
                pointer: &Pointer,
            ) -> Result<std::collections::BTreeMap<String, TokenUsage>, crate::Error> {
                tokens::read_by_model($kind, pointer).map_err(crate::error::io)
            }
        }
    };
}
adapter!(Claude, Harness::Claude);
adapter!(Codex, Harness::Codex);
adapter!(Pi, Harness::Pi);
adapter!(Grok, Harness::Grok);
adapter!(Antigravity, Harness::Antigravity);
adapter!(Freehand, Harness::Freehand);
