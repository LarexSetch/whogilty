//! The summary of a block when no description model is used.

use super::model::Kind;
use super::parser::ParsedBlock;

/// The first sentence of the doc comment, otherwise the signature; for a block of a document, its first sentence.
pub fn without_model(block: &ParsedBlock, max_length: usize) -> String {
    let text = if block.kind == Kind::Block { Some(&block.signature) } else { block.comment.as_ref() };
    // A comment may have only tags.
    let sentence = text.map(|t| first_sentence(t)).filter(|s| !s.is_empty());
    sentence.unwrap_or_else(|| block.signature.clone()).chars().take(max_length).collect()
}

/// Up to a `.`, `!` or `?` that is followed by white space and no small letter ("e.g. this" goes on), an empty line or
/// a tag such as `@param`.
fn first_sentence(text: &str) -> String {
    let lines = text.lines().map(str::trim).skip_while(|l| l.is_empty() || l.starts_with('@'));
    let paragraph: Vec<&str> = lines.take_while(|l| !l.is_empty() && !l.starts_with('@')).collect();
    let paragraph = paragraph.join(" ");
    let paragraph = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
    for (i, c) in paragraph.char_indices() {
        let end = i + c.len_utf8();
        let mut rest = paragraph[end..].chars();
        if matches!(c, '.' | '!' | '?') && rest.next() == Some(' ') && !rest.next().is_some_and(char::is_lowercase) {
            return paragraph[..end].to_owned();
        }
    }
    paragraph
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sentences() {
        for (text, expected) in [
            ("One. Two.", "One."),
            ("Uses v1.2, e.g. this\none! Next", "Uses v1.2, e.g. this one!"),
            ("No end\n\nNext paragraph", "No end"),
            ("Returns it\n@param x", "Returns it"),
            ("Привет мир. Ещё.", "Привет мир."),
            ("@return int", ""),
            ("", ""),
        ] {
            assert_eq!(first_sentence(text), expected, "{text}");
        }
    }
}
