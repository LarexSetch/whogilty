//! Semantic search. Every vector is a row of the `vectors` table pointing at its target element:
//! `indexer` writes the rows, `searcher` searches them in memory (see docs/domains/vector.md).

pub mod indexer;
pub mod searcher;

pub use indexer::{index, Source};
pub use searcher::{Hit, Searcher};

/// The kind of element a vector belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetType {
    Unit,
    File,
    Doc,
    Skill,
    Domain,
}

impl TargetType {
    pub const ALL: [TargetType; 5] =
        [TargetType::Unit, TargetType::File, TargetType::Doc, TargetType::Skill, TargetType::Domain];

    /// The value of `vectors.target_type`. The delete triggers in `store` use the same names.
    pub fn label(self) -> &'static str {
        match self {
            TargetType::Unit => "unit",
            TargetType::File => "file",
            TargetType::Doc => "doc",
            TargetType::Skill => "skill",
            TargetType::Domain => "domain",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.label() == label)
    }
}
