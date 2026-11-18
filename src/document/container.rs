use std::ops::Range;

/// Container semantics currently supported by the document projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContainerKind {
    Blockquote,
}

/// Renderer-independent metadata for one projected container.
///
/// The range uses original document positions, including boundary tokens.
/// This is derived projection data, not a second document node.
///
/// Instances may be shared within one projection. Their allocation identity
/// is not a stable identity across projection rebuilds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ContainerView {
    kind: ContainerKind,
    range: Range<usize>,
}

impl ContainerView {
    pub(super) fn blockquote(range: Range<usize>) -> Self {
        Self {
            kind: ContainerKind::Blockquote,
            range,
        }
    }

    pub(crate) fn kind(&self) -> ContainerKind {
        self.kind
    }

    pub(crate) fn range(&self) -> &Range<usize> {
        &self.range
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, Position, TextSelection};

    fn document() -> Document {
        Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [{"type": "text", "text": "A"}]
                    },
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "B"}]
                            },
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "C"}]
                            }
                        ]
                    },
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "D"}]
                            }
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid document")
    }

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    #[test]
    fn projection_shares_metadata_only_within_the_same_container() {
        let document = document();
        let views = document.paragraph_views().expect("projection");

        assert_eq!(views.len(), 4);
        assert!(views[0].container().is_none());

        let first = views[1].container().expect("first quote");
        let second = views[2].container().expect("same quote");
        let separate = views[3].container().expect("separate quote");

        assert!(std::ptr::eq(first, second));
        assert!(!std::ptr::eq(first, separate));

        assert_eq!(first.kind(), ContainerKind::Blockquote);
        assert_eq!(first.range(), &(3..11));
        assert_eq!(separate.range(), &(11..16));

        assert_eq!(views[1].start(), position(5));
        assert_eq!(views[2].start(), position(8));
        assert_eq!(views[3].start(), position(13));
    }

    #[test]
    fn composition_preserves_original_container_metadata() {
        let document = document();
        let original = document.to_json().expect("serialize original");

        let ordinary = document.paragraph_views().expect("projection");

        let composed = document
            .composition_paragraph_views(
                TextSelection::new(position(9), position(5)),
                "中",
                Some(3),
                None,
            )
            .expect("compose within quote");

        assert_eq!(composed.len(), 3);
        assert_eq!(composed[1].text(), "中");
        assert_eq!(composed[1].start(), position(5));

        // Compare values across snapshots, not allocation identities.
        assert_eq!(composed[1].container(), ordinary[1].container(),);
        assert_eq!(composed[2].container(), ordinary[3].container(),);

        assert_eq!(document.to_json().expect("serialize source"), original,);
    }

    #[test]
    fn composition_still_rejects_distinct_adjacent_containers() {
        let document = document();
        let original = document.to_json().expect("serialize original");

        let result = document.composition_paragraph_views(
            TextSelection::new(position(5), position(14)),
            "中",
            Some(3),
            None,
        );

        assert!(result.is_err());

        assert_eq!(document.to_json().expect("serialize source"), original,);
    }
}
