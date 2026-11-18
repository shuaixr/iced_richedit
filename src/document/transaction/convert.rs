use std::sync::Arc;

use prosemirror::{
    dynamic::{DynamicNode, DynamicNodeType},
    model::{Fragment, Node, NodeType},
};
use serde_json::Value;

use super::{Transaction, content::convert_text_content};
use crate::document::{DocumentError, TextBlockKind, TextSelection, text_block::text_blocks};

/// Prepared operations for one conversion call.
///
/// All positions refer to the same candidate document. Operations preserve
/// node sizes, so executing one does not shift subsequent target positions.
enum ConversionTarget {
    SetMarkup {
        before: usize,
    },
    ReplaceNode {
        before: usize,
        size: usize,
        node: DynamicNode,
    },
}

impl Transaction {
    pub(crate) fn set_text_block_kind(
        &mut self,
        selection: TextSelection,
        kind: TextBlockKind,
    ) -> Result<&mut Self, DocumentError> {
        let from = self.validate_position(selection.from())?;
        let to = self.validate_position(selection.to())?;

        let attrs = match kind {
            TextBlockKind::Paragraph | TextBlockKind::CodeBlock => {
                serde_json::json!({})
            }
            TextBlockKind::Heading { level } => {
                TextBlockKind::heading(level)?;
                serde_json::json!({
                    "level": level
                })
            }
        };

        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let target_type = schema.text_block_type(kind)?;
            // Prepare every target before changing the candidate document.
            let targets =
                self.prepare_text_block_conversion(from, to, kind, target_type, &attrs)?;

            for target in targets {
                let previous = self.transform.steps.len();

                let before = match target {
                    ConversionTarget::SetMarkup { before } => {
                        self.transform.set_node_markup(
                            before,
                            Some(target_type),
                            Some(attrs.clone()),
                            None,
                        );

                        before
                    }
                    ConversionTarget::ReplaceNode { before, size, node } => {
                        self.transform.replace_with(
                            before,
                            before + size,
                            Fragment::from(vec![node]),
                        );

                        before
                    }
                };

                if self.transform.steps.len() == previous {
                    return Err(DocumentError::TransformFailed(format!(
                        "text block could not be converted at position {before}"
                    )));
                }
            }

            Ok(())
        })?;

        Ok(self)
    }

    /// Reads the current candidate document without appending transform steps.
    ///
    /// Call inside the transaction's schema scope. Consume the result before
    /// performing any unrelated document mutation.
    fn prepare_text_block_conversion(
        &self,
        from: usize,
        to: usize,
        kind: TextBlockKind,
        target_type: DynamicNodeType,
        attrs: &Value,
    ) -> Result<Vec<ConversionTarget>, DocumentError> {
        let mut targets = Vec::new();
        let mut selected = false;
        let mut selected_container = None;

        for source in text_blocks(&self.transform.doc)? {
            if !source.is_touched_by(from, to) {
                continue;
            }

            let context = source.editing_context()?;

            if selected && selected_container != context.blockquote {
                return Err(DocumentError::TransformFailed(
                    "block conversion across container boundaries is not supported".to_owned(),
                ));
            }

            if context.blockquote.is_some() && !kind.is_quoted_text() {
                return Err(DocumentError::TransformFailed(
                    "quoted text blocks can only be converted to paragraphs or headings".to_owned(),
                ));
            }

            selected_container = context.blockquote;
            selected = true;

            let source_kind = context.kind;
            source
                .node
                .check()
                .map_err(DocumentError::InvalidDocument)?;

            if source_kind == kind {
                continue;
            }

            let target = if source_kind == TextBlockKind::CodeBlock
                || kind == TextBlockKind::CodeBlock
            {
                let content = convert_text_content(
                    &self.schema,
                    source.node,
                    kind,
                    "block conversion must preserve content positions",
                )?;

                let node = target_type.create(attrs.clone(), Some(&content), source.node.marks());

                node.check().map_err(DocumentError::InvalidDocument)?;

                if node.node_size() != source.node.node_size() {
                    return Err(DocumentError::TransformFailed(
                        "block conversion must preserve content positions".to_owned(),
                    ));
                }

                ConversionTarget::ReplaceNode {
                    before: source.before(),
                    size: source.node.node_size(),
                    node,
                }
            } else {
                ConversionTarget::SetMarkup {
                    before: source.before(),
                }
            };

            targets.push(target);
        }

        if !selected {
            return Err(DocumentError::InvalidPosition { position: from });
        }

        Ok(targets)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, Position};

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    #[test]
    fn later_unsupported_target_does_not_apply_earlier_conversion() {
        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "A",
                                "marks": [{"type": "strong"}]
                            }
                        ]
                    },
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [
                                    {
                                        "type": "text",
                                        "text": "B"
                                    }
                                ]
                            }
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid document");

        let original = document.to_json().expect("serialize original");
        let mut transaction = document.transaction();

        // The first paragraph can be prepared for code conversion.
        // The later quoted paragraph must reject the complete operation.
        let result = transaction.set_text_block_kind(
            TextSelection::new(position(1), position(6)),
            TextBlockKind::CodeBlock,
        );

        assert!(result.is_err());
        assert!(transaction.transform.steps.is_empty());

        let actual = transaction
            .commit()
            .to_json()
            .expect("serialize unchanged document");

        assert_eq!(actual, original);
    }

    #[test]
    fn already_matching_blocks_do_not_generate_conversion_steps() {
        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "A",
                                "marks": [{"type": "strong"}]
                            }
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid document");

        let original = document.to_json().expect("serialize original");
        let mut transaction = document.transaction();

        transaction
            .set_text_block_kind(
                TextSelection::new(position(1), position(2)),
                TextBlockKind::Paragraph,
            )
            .expect("matching type is a valid no-op");

        assert!(transaction.transform.steps.is_empty());

        let actual = transaction
            .commit()
            .to_json()
            .expect("serialize unchanged document");

        assert_eq!(actual, original);
    }
}
