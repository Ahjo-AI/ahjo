//! The values shared by relay documents, edits and command schemas.

use std::fmt;

macro_rules! relay_enum {
    ($(#[$attr:meta])* pub enum $name:ident { $($(#[$variant_attr:meta])* $variant:ident => $wire:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
        $(#[$attr])*
        pub enum $name {
            $($(#[$variant_attr])* #[serde(rename = $wire)] $variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire),+
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl std::str::FromStr for $name {
            type Err = String;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($wire => Ok(Self::$variant),)+
                    _ => Err(format!("unknown {} {value:?}; expected {}", stringify!($name), [$($wire),+].join(", "))),
                }
            }
        }
    };
}

relay_enum! {
    #[derive(Default)]
    pub enum Formation {
        #[default] Unset => "",
        Solo => "solo",
        Peer => "peer",
        Orchestrated => "orchestrated",
    }
}

impl Formation {
    pub const fn is_unset(&self) -> bool {
        matches!(self, Self::Unset)
    }
}

relay_enum! {
    /// A comment asks for a change and is open until resolved; an
    /// annotation explains the shape and is never open.
    #[derive(Default)]
    pub enum CommentKind {
        #[default] Change => "change",
        Annotation => "annotation",
    }
}

relay_enum! {
    pub enum GateKind {
        Code => "code",
        Judge => "judge",
        // Only in older relays: see `crate::old_user_gates`.
        User => "user",
    }
}

relay_enum! {
    #[derive(Default)]
    pub enum EndOutcome {
        #[default] Unset => "",
        Done => "done",
        Desk => "desk",
        Rejected => "rejected",
    }
}

relay_enum! {
    #[derive(Default)]
    pub enum PortKind {
        #[default] Unset => "",
        Text => "text",
        File => "file",
        Folder => "folder",
    }
}

impl PortKind {
    pub const fn effective(self) -> Self {
        match self {
            Self::Unset => Self::Text,
            kind => kind,
        }
    }

    pub const fn is_unset(&self) -> bool {
        matches!(self, Self::Unset)
    }
}

relay_enum! {
    /// How an older run asked the user: see [`crate::old_user_gates`].
    #[derive(Default)]
    pub enum UserChannel {
        #[default] Unset => "",
        Notify => "notify",
        Session => "session",
    }
}

impl UserChannel {
    pub const fn is_unset(&self) -> bool {
        matches!(self, Self::Unset)
    }
}

relay_enum! {
    #[derive(Default)]
    pub enum WhenSpent {
        #[default] Unset => "",
        Stop => "stop",
        Best => "best",
        Fail => "fail",
    }
}

impl WhenSpent {
    pub const fn is_unset(&self) -> bool {
        matches!(self, Self::Unset)
    }

    /// Whether a run waits for a person when the limit is spent. Only runs
    /// and documents from before nobody waits for a person say so (`stop`);
    /// unset means fail.
    pub const fn waits(&self) -> bool {
        matches!(self, Self::Stop)
    }

    /// Whether the run fails when the limit is spent: `fail`, or unset.
    pub const fn fails(&self) -> bool {
        matches!(self, Self::Fail | Self::Unset)
    }
}

relay_enum! {
    #[derive(Default)]
    pub enum Effort {
        #[default] Unset => "",
        Low => "low",
        Medium => "medium",
        High => "high",
        Xhigh => "xhigh",
        Max => "max",
        Ultra => "ultra",
    }
}

impl Effort {
    pub const fn is_unset(&self) -> bool {
        matches!(self, Self::Unset)
    }
}

relay_enum! {
    #[derive(Default)]
    pub enum Harness {
        #[default] Unset => "",
        ClaudeCode => "claude-code",
        OpenAiCodex => "openai-codex",
        Pi => "pi",
        GrokBuild => "grok-build",
        Antigravity => "antigravity",
        Freehand => "freehand",
    }
}

impl Harness {
    pub const fn is_unset(&self) -> bool {
        matches!(self, Self::Unset)
    }
}
