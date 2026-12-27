//! An area running another area's command (ARCHITECTURE.md, One API): the
//! same handler `/api/call` and `tools/call` run, with the same `node`
//! check and a call-log line naming the area as the caller. Such a call
//! has no sender ([`crate::from`]): what it puts into a session is the
//! area's own.

use std::sync::{Arc, OnceLock, Weak};

use ahjo_core::{Error, TypedCommand};

use super::Mcp;
use super::rpc::Caller;

/// Every command on this node, for an area that runs another area's
/// command through the one API instead of reaching into its state. A
/// handle in [`crate::Setup::commands`], cloned into the area as it is
/// built and filled once every area is: a call while areas are still being
/// built is refused (`commands_early`), so call from a command's handler,
/// not from the build.
#[derive(Clone, Default)]
pub struct Commands {
    table: Arc<OnceLock<Table>>,
}

struct Table {
    /// The node's to keep, not the handle's: the commands hold their areas,
    /// and an area holding them would keep a stopped node's areas, with
    /// their locks and files, for good.
    mcp: Weak<Mcp>,
    /// Each command of an area the config turned off, with that area's
    /// name.
    off: Vec<(&'static str, &'static str)>,
}

impl Commands {
    /// Runs the command `C` names with `request`, as `caller` (the calling
    /// area's name, which the call log shows), and decodes its answer as
    /// `C`'s output. Refused as `area_off` when the command's area is turned
    /// off on this node, as `area_closed` when it could not open its stored
    /// data, and `unknown_command` when no area has it; any
    /// other error is the command's own. No timeout of its own: a caller
    /// that must not wait long bounds the call itself.
    pub async fn call<C: TypedCommand>(
        &self,
        caller: &str,
        request: &C,
    ) -> Result<C::Output, Error> {
        let table = self.table.get().ok_or_else(|| {
            Error::new(
                "commands_early",
                format!("{} is called while areas are still being built", C::NAME),
            )
        })?;
        if let Some((_, area)) = table.off.iter().find(|(name, _)| *name == C::NAME) {
            return Err(Error::new(
                "area_off",
                format!("the area {area} is turned off on this node"),
            ));
        }
        let mcp = table.mcp.upgrade().ok_or_else(|| {
            Error::new(
                "node_stopped",
                format!("{} is called after the node stopped", C::NAME),
            )
        })?;
        let reach = mcp.everything();
        let command = mcp.command(&reach, C::NAME).ok_or_else(|| {
            mcp.closed(&reach, C::NAME).unwrap_or_else(|| {
                Error::new(
                    "unknown_command",
                    format!("no command {} on this node", C::NAME),
                )
            })
        })?;
        let args = serde_json::to_value(request).map_err(|error| {
            Error::new(
                "internal",
                format!("cannot encode the {} request: {error}", C::NAME),
            )
        })?;
        let caller = Caller {
            who: caller.to_owned(),
            transport: "area",
            set: None,
            connector: false,
            is_test: false,
            context: None,
            kept: Default::default(),
        };
        let answer = mcp
            .invoke(&caller, None, command.name, command, args)
            .await?;
        serde_json::from_value(answer).map_err(|error| {
            Error::new(
                "internal",
                format!(
                    "the {} answer does not read as its output: {error}",
                    C::NAME
                ),
            )
        })
    }

    /// Fills the handle once the node's commands are assembled.
    pub(crate) fn fill(&self, mcp: &Arc<Mcp>, off: Vec<(&'static str, &'static str)>) {
        // A node fills its handle once; a second fill would be a kit bug.
        assert!(
            self.table
                .set(Table {
                    mcp: Arc::downgrade(mcp),
                    off
                })
                .is_ok(),
            "a node's commands are filled once"
        );
    }
}
