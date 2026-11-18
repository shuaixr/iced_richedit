use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Node, NodeType, ResolvedPos},
};

use super::{
    DocumentError,
    text_block::{TextBlockKind, TextBlockSource},
};

/// Relationships between supported text positions.
///
/// Sibling blocks share a direct parent but need not be adjacent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextBlockRelation {
    SameBlock,
    SiblingBlocks,
    DifferentContainers,
}

/// Queries structure without validating grapheme boundaries.
///
/// Call inside the document's schema scope. Selection validation remains
/// responsible for grapheme boundaries.
pub(super) fn text_block_relation(
    root: &DynamicNode,
    left: usize,
    right: usize,
) -> Result<TextBlockRelation, DocumentError> {
    let left = TextBlockSource::resolve(root, left)?;
    let right = TextBlockSource::resolve(root, right)?;

    // Keep the current editor support policy.
    left.editing_context()?;
    right.editing_context()?;

    if left.depth == right.depth && left.before() == right.before() {
        return Ok(TextBlockRelation::SameBlock);
    }

    if left.depth == right.depth && left.parent_content_start == right.parent_content_start {
        return Ok(TextBlockRelation::SiblingBlocks);
    }

    Ok(TextBlockRelation::DifferentContainers)
}

/// Selects complete root children touched by a validated text range.
///
/// Call inside the document's schema scope. The caller must validate the
/// selection against this root and provide ordered text endpoints.
///
/// This query does not validate grapheme boundaries or editor capabilities.
/// A container is returned as a complete node, not as its text descendants.
pub(super) fn selected_top_level_blocks(
    root: &DynamicNode,
    from: usize,
    to: usize,
) -> Result<Vec<(usize, DynamicNode)>, DocumentError> {
    let mut blocks = Vec::new();
    let mut before = 0;

    for index in 0..root.child_count() {
        let node = root.maybe_child(index).ok_or_else(|| {
            DocumentError::InvalidDocument("top-level block is missing".to_owned())
        })?;

        let after = before + node.node_size();

        // These are root-child content boundaries, not text-leaf boundaries.
        let content_start = before + 1;
        let content_end = after - 1;

        let touched = if from == to {
            content_start <= from && from <= content_end
        } else {
            content_end >= from && content_start < to
        };

        if touched {
            blocks.push((before, node.clone()));
        }

        before = after;
    }

    Ok(blocks)
}

/// Adjacent text blocks at a currently supported join boundary.
///
/// This query checks structural support, not whether the transform can join.
/// The transaction must still perform can_join and transformation checks.
///
/// Create and consume this value inside the document's schema scope.
pub(super) struct TextBlockBoundary<'a> {
    pub(super) left: &'a DynamicNode,
    pub(super) right: &'a DynamicNode,
    pub(super) left_kind: TextBlockKind,
    pub(super) right_kind: TextBlockKind,
}

impl<'a> TextBlockBoundary<'a> {
    pub(super) fn for_join(root: &'a DynamicNode, offset: usize) -> Result<Self, DocumentError> {
        let resolved = ResolvedPos::<Dyn>::resolve(root, offset)
            .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

        let parent = resolved.node(resolved.depth);

        let inside_blockquote = match resolved.depth {
            0 => false,
            1 if parent.r#type().name() == "blockquote"
                && !parent.is_atom()
                && !parent.r#type().is_isolating() =>
            {
                true
            }
            _ => {
                return Err(DocumentError::TransformFailed(
                    "joining requires a top-level or single-level blockquote boundary".to_owned(),
                ));
            }
        };

        let index = resolved.index(resolved.depth);

        let left = index
            .checked_sub(1)
            .and_then(|index| parent.maybe_child(index));

        let right = parent.maybe_child(index);

        let (Some(left), Some(right)) = (left, right) else {
            return Err(DocumentError::TransformFailed(
                "joining requires text blocks on both sides".to_owned(),
            ));
        };

        if !left.is_textblock()
            || !right.is_textblock()
            || left.is_atom()
            || right.is_atom()
            || left.r#type().is_isolating()
            || right.r#type().is_isolating()
        {
            return Err(DocumentError::TransformFailed(
                "joining requires non-atomic, non-isolating text blocks".to_owned(),
            ));
        }

        let left_kind = TextBlockKind::from_node(left)?;
        let right_kind = TextBlockKind::from_node(right)?;

        if inside_blockquote
            && (left_kind != TextBlockKind::Paragraph || right_kind != TextBlockKind::Paragraph)
        {
            return Err(DocumentError::TransformFailed(
                "joining inside a blockquote currently requires paragraphs".to_owned(),
            ));
        }

        Ok(Self {
            left,
            right,
            left_kind,
            right_kind,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::schema::DocumentSchema;

    fn with_document(value: serde_json::Value, inspect: impl FnOnce(&DynamicNode)) {
        let schema = DocumentSchema::new().expect("valid schema");

        schema.scope(|| {
            let node = schema.parse_node(&value).expect("valid test document");

            inspect(&node);
        });
    }

    #[test]
    fn classifies_text_blocks_by_their_actual_parent() {
        with_document(
            serde_json::json!({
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
                        "type": "paragraph",
                        "content": [{"type": "text", "text": "D"}]
                    },
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "E"}]
                            }
                        ]
                    }
                ]
            }),
            |node| {
                for (left, right, expected) in [
                    (1, 2, TextBlockRelation::SameBlock),
                    (5, 6, TextBlockRelation::SameBlock),
                    (5, 8, TextBlockRelation::SiblingBlocks),
                    (8, 5, TextBlockRelation::SiblingBlocks),
                    (1, 12, TextBlockRelation::SiblingBlocks),
                    (1, 5, TextBlockRelation::DifferentContainers),
                    (5, 12, TextBlockRelation::DifferentContainers),
                    (5, 16, TextBlockRelation::DifferentContainers),
                ] {
                    assert_eq!(
                        text_block_relation(node, left, right).expect("supported text positions"),
                        expected,
                        "positions {left} and {right}",
                    );
                }

                assert!(text_block_relation(node, 0, 1).is_err());
            },
        );
    }

    #[test]
    fn resolves_top_level_and_quoted_join_boundaries() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [{"type": "text", "text": "A"}]
                    },
                    {
                        "type": "heading",
                        "attrs": {"level": 1},
                        "content": [{"type": "text", "text": "B"}]
                    },
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "C"}]
                            },
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "D"}]
                            }
                        ]
                    }
                ]
            }),
            |node| {
                let top = TextBlockBoundary::for_join(node, 3).expect("top-level text boundary");

                assert_eq!(top.left_kind, TextBlockKind::Paragraph);
                assert_eq!(top.right_kind, TextBlockKind::Heading { level: 1 },);
                assert_eq!(top.left.text_content(), "A");
                assert_eq!(top.right.text_content(), "B");

                let quoted =
                    TextBlockBoundary::for_join(node, 10).expect("quoted paragraph boundary");

                assert_eq!(quoted.left_kind, TextBlockKind::Paragraph);
                assert_eq!(quoted.right_kind, TextBlockKind::Paragraph);
                assert_eq!(quoted.left.text_content(), "C");
                assert_eq!(quoted.right.text_content(), "D");

                // A text position is not a supported join boundary.
                assert!(TextBlockBoundary::for_join(node, 2).is_err());

                // A root boundary next to a container is not a text join.
                assert!(TextBlockBoundary::for_join(node, 6).is_err());
            },
        );
    }

    #[test]
    fn structural_queries_keep_nested_quotes_unsupported() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "blockquote",
                                "content": [
                                    {
                                        "type": "paragraph",
                                        "content": [
                                            {"type": "text", "text": "A"}
                                        ]
                                    },
                                    {
                                        "type": "paragraph",
                                        "content": [
                                            {"type": "text", "text": "B"}
                                        ]
                                    }
                                ]
                            }
                        ]
                    }
                ]
            }),
            |node| {
                assert!(text_block_relation(node, 3, 6).is_err());
                assert!(TextBlockBoundary::for_join(node, 5).is_err());
            },
        );
    }

    #[test]
    fn root_range_query_preserves_empty_blocks_and_endpoint_rules() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph"
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            {"type": "text", "text": "A"}
                        ]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            {"type": "text", "text": "Z"}
                        ]
                    }
                ]
            }),
            |node| {
                // Root children:
                // empty: before 0, content 1..=1
                // A:     before 2, content 3..=4
                // Z:     before 5, content 6..=7
                let cases = [
                    (1, 1, vec![0]),
                    (3, 3, vec![2]),
                    (1, 3, vec![0]),
                    (3, 6, vec![2]),
                    (4, 6, vec![2]),
                    (1, 7, vec![0, 2, 5]),
                ];

                for (from, to, expected) in cases {
                    let blocks =
                        selected_top_level_blocks(node, from, to).expect("query root blocks");

                    let actual: Vec<_> = blocks.iter().map(|(before, _)| *before).collect();

                    assert_eq!(actual, expected, "range {from}..{to}",);
                }
            },
        );
    }

    #[test]
    fn root_range_query_returns_whole_quotes_with_container_boundaries() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            {"type": "text", "text": "A"}
                        ]
                    },
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [
                                    {"type": "text", "text": "B"}
                                ]
                            },
                            {
                                "type": "paragraph",
                                "content": [
                                    {"type": "text", "text": "C"}
                                ]
                            }
                        ]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            {"type": "text", "text": "Z"}
                        ]
                    }
                ]
            }),
            |node| {
                // Root children:
                // A:     before 0, content 1..=2
                // quote: before 3, content 4..=10
                // Z:     before 11, content 12..=13
                //
                // Quoted text:
                // B: content 5..=6
                // C: content 8..=9
                let cases = [
                    (5, 5, vec![3]),
                    (5, 9, vec![3]),
                    (1, 5, vec![0, 3]),
                    (5, 12, vec![3]),
                ];

                for (from, to, expected) in cases {
                    let blocks =
                        selected_top_level_blocks(node, from, to).expect("query root blocks");

                    let actual: Vec<_> = blocks.iter().map(|(before, _)| *before).collect();

                    assert_eq!(actual, expected, "range {from}..{to}",);

                    let (_, quote) = blocks
                        .iter()
                        .find(|(before, _)| *before == 3)
                        .expect("whole quote is selected");

                    assert_eq!(quote.r#type().name(), "blockquote");
                    assert_eq!(quote.child_count(), 2);
                    assert_eq!(quote.node_size(), 8);
                }
            },
        );
    }
}
