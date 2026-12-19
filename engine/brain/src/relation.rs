//! The typed relationships a page can hold: each is a field of its front
//! matter, a quoted list of wikilinks, and shows on its target by the other
//! name. A relationship is written once, on the page that holds it.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize, Serialize)]
pub enum Relation {
    About,
    PartOf,
    Supports,
    Contradicts,
    Supersedes,
    DerivedFrom,
    SameAs,
}

impl Relation {
    pub const ALL: [Relation; 7] = [
        Relation::About,
        Relation::PartOf,
        Relation::Supports,
        Relation::Contradicts,
        Relation::Supersedes,
        Relation::DerivedFrom,
        Relation::SameAs,
    ];

    /// The field that holds it.
    pub fn name(self) -> &'static str {
        match self {
            Relation::About => "about",
            Relation::PartOf => "part_of",
            Relation::Supports => "supports",
            Relation::Contradicts => "contradicts",
            Relation::Supersedes => "supersedes",
            Relation::DerivedFrom => "derived_from",
            Relation::SameAs => "same_as",
        }
    }

    /// What it is called from its target's side.
    pub fn inverse(self) -> &'static str {
        match self {
            Relation::About => "subject_of",
            Relation::PartOf => "has_part",
            Relation::Supports => "supported_by",
            Relation::Contradicts => "contradicted_by",
            Relation::Supersedes => "superseded_by",
            Relation::DerivedFrom => "used_to_derive",
            Relation::SameAs => "same_as",
        }
    }

    pub fn named(name: &str) -> Option<Relation> {
        Relation::ALL
            .into_iter()
            .find(|relation| relation.name() == name)
    }
}
