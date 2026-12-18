//! Work as other areas reach it (ARCHITECTURE.md, Provided interfaces):
//! the canonical reference for a written one, placed by this node's Work
//! configuration. The work area provides it; the rest name only this trait.

use std::future::Future;
use std::pin::Pin;

use ahjo_core::Error;
use ahjo_issue_ref::IssueRef;

pub type Resolving<'a, T = IssueRef> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// An issue that is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub reference: IssueRef,
    pub title: String,
}

pub trait Resolver: Send + Sync {
    /// The canonical reference for `written` in any written form. A bare
    /// Bead id resolves only when exactly one configured store has its
    /// prefix; otherwise refused as [`crate::BAD_REQUEST`], saying why.
    fn resolve<'a>(&'a self, written: &'a str) -> Resolving<'a>;

    /// [`Self::resolve`], refused as well when there is no such issue or
    /// this node cannot read it.
    fn existing<'a>(&'a self, written: &'a str) -> Resolving<'a, Found>;
}
