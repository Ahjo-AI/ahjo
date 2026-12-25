//! Who has room now and who waits for it, in words for whoever asks.

use std::collections::BTreeMap;

use ahjo_host_contract::claims::{Asked, ClaimEvent, ClaimLine};

use super::words::{self, NowHas, NowWaits, Whose};
use super::{Admission, Error, clock_ms};

impl Admission {
    /// The ledger in words. The jobs' names are the record's: where that
    /// cannot be read they have none.
    pub(super) fn room(&self) -> Result<Vec<String>, Error> {
        let mut shown = self.show()?;
        // What is over is cleared away here alone, for whoever asks to see.
        self.reconcile(&mut shown.ledger, &self.here()?);
        let ledger = &shown.ledger;
        let asked = self.asked_by(|claim| ledger.has(claim));
        let whose = |claim: &str| {
            let asked = asked.get(claim);
            let folder = asked.and_then(|asked| asked.project_folder.value());
            Whose {
                program: asked.and_then(|asked| asked.program.value().cloned()),
                project: folder.map(|folder| name_of(&super::project_of(folder))),
                claim: claim.to_owned(),
            }
        };
        let now = clock_ms();
        let has = ledger.granted.iter().map(|grant| NowHas {
            whose: whose(&grant.claim),
            needs: grant.needs.clone(),
            for_ms: now.saturating_sub(grant.granted_at),
            is_told: !shown
                .cannot_tell
                .iter()
                .any(|(claim, _)| *claim == grant.claim),
        });
        let waits = ledger.waiting.iter().map(|asked| NowWaits {
            whose: whose(&asked.claim),
            needs: asked.needs.clone(),
            for_ms: now.saturating_sub(asked.asked_at),
            is_change: asked.is_change,
            reason: asked.waited_for.last().copied(),
        });
        let (has, waits): (Vec<_>, Vec<_>) = (has.collect(), waits.collect());
        Ok(words::room(
            self.limits.pool,
            &has,
            &waits,
            ledger.card_reserved,
        ))
    }

    /// What was asked for each claim that `is_wanted`.
    fn asked_by(&self, is_wanted: impl Fn(&str) -> bool) -> BTreeMap<String, Asked> {
        let text = std::fs::read(&self.record).unwrap_or_default();
        let lines = text.split(|byte| *byte == b'\n');
        lines
            .filter_map(|line| serde_json::from_slice::<ClaimLine>(line).ok())
            .filter(|line| is_wanted(&line.claim))
            .filter_map(|line| match line.event {
                ClaimEvent::Asked(asked) => Some((line.claim, *asked)),
                _ => None,
            })
            .collect()
    }
}

/// The project's folder without where it is.
fn name_of(folder: &str) -> String {
    folder.rsplit('/').next().unwrap_or(folder).to_owned()
}
