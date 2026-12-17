//! Node types of the structure of files and documents.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceType {
    File,
    Test,
    Doc,
}

impl SourceType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Test => "test",
            Self::Doc => "doc",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        [Self::File, Self::Test, Self::Doc].into_iter().find(|t| t.as_str() == label)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Class,
    Func,
    Method,
    Prop,
    GlobalConst,
    Header,
    Block,
}

impl Kind {
    const ALL: [Self; 7] =
        [Self::Class, Self::Func, Self::Method, Self::Prop, Self::GlobalConst, Self::Header, Self::Block];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Func => "func",
            Self::Method => "method",
            Self::Prop => "prop",
            Self::GlobalConst => "global_const",
            Self::Header => "h",
            Self::Block => "block",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == label)
    }
}

/// In bytes of the UTF-8 file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub offset: usize,
    pub length: usize,
}

/// Which kinds a source type may have, and whether the name is required. Checked when a node is saved.
pub fn check_node(source_type: SourceType, kind: Kind, name: Option<&str>) -> Result<(), String> {
    let allowed = match kind {
        Kind::Header | Kind::Block => source_type == SourceType::Doc,
        _ => source_type != SourceType::Doc,
    };
    if !allowed {
        return Err(format!("a node of type '{}' cannot have the kind '{}'", source_type.as_str(), kind.as_str()));
    }
    match (kind, name) {
        (Kind::Block, Some(_)) => Err("a block cannot have a name".to_owned()),
        (Kind::Block, None) => Ok(()),
        (_, None) => Err(format!("a node of the kind '{}' needs a name", kind.as_str())),
        // A header may be empty in Markdown (`##`), so an empty text is still a name.
        (Kind::Header, Some(_)) => Ok(()),
        (_, Some("")) => Err(format!("a node of the kind '{}' needs a name", kind.as_str())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_names_depend_on_the_source_type() {
        assert!(check_node(SourceType::File, Kind::Class, Some("A")).is_ok());
        assert!(check_node(SourceType::Test, Kind::GlobalConst, Some("A")).is_ok());
        assert!(check_node(SourceType::Doc, Kind::Header, Some("A")).is_ok());
        assert!(check_node(SourceType::Doc, Kind::Block, None).is_ok());
        assert!(check_node(SourceType::Doc, Kind::Class, Some("A")).is_err());
        assert!(check_node(SourceType::File, Kind::Block, None).is_err());
        assert!(check_node(SourceType::File, Kind::Func, None).is_err());
        assert!(check_node(SourceType::File, Kind::Func, Some("")).is_err());
        assert!(check_node(SourceType::Doc, Kind::Block, Some("A")).is_err());
    }

    #[test]
    fn labels_are_read_back() {
        for kind in Kind::ALL {
            assert_eq!(Kind::parse(kind.as_str()), Some(kind));
        }
        for label in ["file", "test", "doc"] {
            assert_eq!(SourceType::parse(label).unwrap().as_str(), label);
        }
    }
}
