use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Fragment, Node, NodeType},
};

use crate::document::{DocumentError, TextBlockKind, schema::DocumentSchema};

/// Converts inline content for operations involving code blocks.
///
/// The conversion intentionally removes inline marks and preserves content
/// position size. It is not the ordinary paragraph/heading conversion path.
///
/// Call inside the document's schema scope. The caller remains responsible
/// for source-node validation and constructing a valid destination node.
pub(super) fn convert_text_content(
    schema: &DocumentSchema,
    node: &DynamicNode,
    kind: TextBlockKind,
    position_error: &'static str,
) -> Result<Fragment<Dyn>, DocumentError> {
    let mut text = String::new();

    for index in 0..node.child_count() {
        let child = node.maybe_child(index).ok_or_else(|| {
            DocumentError::InvalidDocument("text block child is missing".to_owned())
        })?;

        if child.is_text() {
            text.push_str(&child.text_content());
        } else if child.r#type().name() == "hard_break" {
            text.push('\n');
        } else {
            return Err(DocumentError::InvalidDocument(
                "block conversion encountered unsupported inline content".to_owned(),
            ));
        }
    }

    let mut children = Vec::new();

    if kind == TextBlockKind::CodeBlock {
        if !text.is_empty() {
            children.push(schema.text_node_with_marks(&text, &[])?);
        }
    } else {
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                children.push(schema.hard_break_node()?);
            }

            if !part.is_empty() {
                children.push(schema.text_node_with_marks(part, &[])?);
            }
        }
    }

    let content = Fragment::from(children);

    if content.size() != node.content_size() {
        return Err(DocumentError::TransformFailed(position_error.to_owned()));
    }

    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_source(value: serde_json::Value, inspect: impl FnOnce(&DocumentSchema, &DynamicNode)) {
        let schema = DocumentSchema::new().expect("valid schema");

        schema.scope(|| {
            let document = schema
                .parse_node(&serde_json::json!({
                    "type": "doc",
                    "content": [value]
                }))
                .expect("valid source document");

            let source = document.maybe_child(0).expect("source text block");

            inspect(&schema, source);
        });
    }

    #[test]
    fn rich_content_conversion_preserves_positions_and_removes_marks() {
        with_source(
            serde_json::json!({
                "type": "paragraph",
                "content": [
                    {
                        "type": "text",
                        "text": "😀",
                        "marks": [{"type": "strong"}]
                    },
                    {
                        "type": "hard_break"
                    },
                    {
                        "type": "text",
                        "text": "Z",
                        "marks": [{"type": "em"}]
                    }
                ]
            }),
            |schema, source| {
                let content = convert_text_content(
                    schema,
                    source,
                    TextBlockKind::CodeBlock,
                    "test conversion must preserve positions",
                )
                .expect("convert rich content");

                assert_eq!(content.size(), source.content_size());
                assert_eq!(content.size(), 4);
                assert_eq!(content.child_count(), 1);

                let text = content.child(0);

                assert_eq!(text.text_content(), "😀\nZ");
                assert!(text.marks().is_none_or(|marks| marks.is_empty()));

                // The source node remains unchanged.
                let source_text = source.maybe_child(0).expect("original marked text");
                assert!(source_text.marks().is_some_and(|marks| !marks.is_empty()));
            },
        );
    }

    #[test]
    fn code_conversion_preserves_empty_and_trailing_lines_as_hard_breaks() {
        with_source(
            serde_json::json!({
                "type": "code_block",
                "content": [
                    {
                        "type": "text",
                        "text": "😀\n\nZ\n"
                    }
                ]
            }),
            |schema, source| {
                let content = convert_text_content(
                    schema,
                    source,
                    TextBlockKind::Paragraph,
                    "test conversion must preserve positions",
                )
                .expect("convert code content");

                assert_eq!(content.size(), source.content_size());
                assert_eq!(content.size(), 6);

                let kinds: Vec<_> = content
                    .children()
                    .iter()
                    .map(|node| node.r#type().name().to_owned())
                    .collect();

                assert_eq!(
                    kinds,
                    vec!["text", "hard_break", "hard_break", "text", "hard_break",],
                );

                assert_eq!(content.child(0).text_content(), "😀");
                assert_eq!(content.child(3).text_content(), "Z");

                for child in content.children() {
                    assert!(child.marks().is_none_or(|marks| marks.is_empty()));
                }
            },
        );
    }

    #[test]
    fn empty_content_conversion_does_not_insert_placeholder_nodes() {
        for (source_type, target) in [
            ("paragraph", TextBlockKind::CodeBlock),
            ("code_block", TextBlockKind::Paragraph),
        ] {
            with_source(
                serde_json::json!({
                    "type": source_type
                }),
                |schema, source| {
                    let content = convert_text_content(
                        schema,
                        source,
                        target,
                        "test conversion must preserve positions",
                    )
                    .expect("convert empty content");

                    assert_eq!(content.size(), 0);
                    assert_eq!(content.child_count(), 0);
                },
            );
        }
    }
}
