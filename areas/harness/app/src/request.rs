//! Typed requests shared by the harness and skills views.
use crate::HarnessPage;
use ahjo_core::unanswered::NotConfirmed;
use ahjo_core::{NodeId, TypedCommand};
use gpui::Context;

/// `error` as the page shows it, its code for the program alone.
fn said(error: ahjo_core::Error) -> ahjo_core::Error {
    ahjo_core::Error::new(error.code, ahjo_core::plain(&error.message))
}

impl HarnessPage {
    pub(crate) fn harness_call<C: TypedCommand>(
        &mut self,
        node: &str,
        input: C,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<C::Output, ahjo_core::Error>, &mut Context<Self>) + 'static,
    ) {
        let task = self.host.call(NodeId(node.into()), input, cx);
        cx.spawn(async move |page, cx| {
            let answer = task.await.map_err(said);
            let _ = page.update(cx, |page, cx| done(page, answer, cx));
        })
        .detach();
    }

    /// [`Self::harness_call`] for what changes something.
    pub(crate) fn harness_change<C: TypedCommand>(
        &mut self,
        node: &str,
        input: C,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<C::Output, NotConfirmed>, &mut Context<Self>) + 'static,
    ) {
        let task = self.host.change(NodeId(node.into()), input, cx);
        cx.spawn(async move |page, cx| {
            let answer = task.await;
            let _ = page.update(cx, |page, cx| done(page, answer, cx));
        })
        .detach();
    }
}
