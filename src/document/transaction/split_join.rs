use prosemirror::transform::transform::StepError as TransformStepError;
use prosemirror::{
    dynamic::types::Dyn,
    model::{Fragment, Node},
    transform::structure::can_join,
};

use super::{Transaction, content::convert_text_content};
use crate::document::{
    DocumentError, Position, TextBlockKind, structure::TextBlockBoundary,
    text_block::editing_context_at,
};

impl Transaction {
    /// Splits a supported text block and returns the right block's content start.
    ///
    /// This is a structural position, not a grapheme-snapped caret position.
    /// Code-block Enter semantics belong to the higher-level editing rule.
    pub(crate) fn split_paragraph(
        &mut self,
        position: Position,
    ) -> Result<Position, DocumentError> {
        let offset = self.validate_position(position)?;

        self.schema.scope(|| {
            let context = editing_context_at(&self.transform.doc, offset)?;

            if context.kind == TextBlockKind::CodeBlock {
                return Err(DocumentError::TransformFailed(
                    "code blocks cannot be split into separate blocks".to_owned(),
                ));
            }

            self.transform
                .split(offset, Some(1), None)
                .map_err(|error| match error {
                    TransformStepError::ApplyFailed(message) => {
                        DocumentError::TransformFailed(message)
                    }
                })?;

            Ok(())
        })?;

        // Splitting one text block adds its closing and opening boundaries.
        Ok(Position::from_utf16_offset(offset + 2))
    }

    /// Joins supported adjacent text blocks and returns their content junction.
    ///
    /// The left block determines the resulting type and attrs. This is a
    /// structural position; the editor still applies its normal caret snapping.
    pub(crate) fn join_paragraphs(
        &mut self,
        position: Position,
    ) -> Result<Position, DocumentError> {
        let offset = position.utf16_offset();
        let previous_step_count = self.transform.steps.len();

        self.schema.scope(|| {
            let TextBlockBoundary {
                left,
                right,
                left_kind,
                right_kind,
            } = TextBlockBoundary::for_join(&self.transform.doc, offset)?;

            if left_kind == TextBlockKind::CodeBlock || right_kind == TextBlockKind::CodeBlock {
                left.check().map_err(DocumentError::InvalidDocument)?;
                right.check().map_err(DocumentError::InvalidDocument)?;

                let right_content = convert_text_content(
                    &self.schema,
                    right,
                    left_kind,
                    "joining must preserve converted content positions",
                )?;

                let replacement = left.copy(|content| content.clone().append(right_content));

                replacement
                    .check()
                    .map_err(DocumentError::InvalidDocument)?;

                let from = offset - left.node_size();
                let to = offset + right.node_size();

                self.transform
                    .replace_with(from, to, Fragment::from(vec![replacement]));
            } else {
                if can_join::<Dyn>(&self.transform.doc, offset) != Some(true) {
                    return Err(DocumentError::TransformFailed(format!(
                        "paragraphs cannot be joined at position {offset}"
                    )));
                }

                self.transform.join(offset, Some(1));
            }

            if self.transform.steps.len() == previous_step_count {
                return Err(DocumentError::TransformFailed(format!(
                    "paragraphs could not be joined at position {offset}"
                )));
            }

            Ok(())
        })?;

        // The left block's closing boundary disappears at the junction.
        Ok(Position::from_utf16_offset(offset - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, text_block::TextBlockSource};

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    #[test]
    fn split_and_join_return_positions_in_the_original_container() {
        for quoted in [false, true] {
            let paragraph = serde_json::json!({
                "type": "paragraph",
                "content": [
                    {
                        "type": "text",
                        "text": "😀Z",
                        "marks": [{"type": "strong"}]
                    }
                ]
            });

            let block = if quoted {
                serde_json::json!({
                    "type": "blockquote",
                    "content": [paragraph]
                })
            } else {
                paragraph
            };

            let document = Document::from_json(
                &serde_json::json!({
                    "type": "doc",
                    "content": [block]
                })
                .to_string(),
            )
            .expect("valid document");

            let original = document.to_json().expect("serialize original");
            let mut transaction = document.transaction();

            // The emoji occupies two UTF-16 positions.
            let split_at = if quoted { 4 } else { 3 };

            let right_start = transaction
                .split_paragraph(position(split_at))
                .expect("split text block");

            assert_eq!(right_start, position(split_at + 2));

            transaction.schema.scope(|| {
                let source = TextBlockSource::resolve(
                    &transaction.transform.doc,
                    right_start.utf16_offset(),
                )
                .expect("resolve right block");

                assert_eq!(source.content_start(), split_at + 2);
                assert_eq!(source.node.text_content(), "Z");
                assert_eq!(source.depth, if quoted { 2 } else { 1 });
            });

            let junction = transaction
                .join_paragraphs(position(right_start.utf16_offset() - 1))
                .expect("join split blocks");

            assert_eq!(junction, position(split_at));

            let actual = transaction
                .commit()
                .to_json()
                .expect("serialize joined document");

            assert_eq!(actual, original);
        }
    }

    #[test]
    fn code_boundary_join_returns_the_content_junction() {
        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "code_block",
                        "content": [
                            {"type": "text", "text": "😀"}
                        ]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "Z",
                                "marks": [{"type": "strong"}]
                            }
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid document");

        let mut transaction = document.transaction();

        let junction = transaction
            .join_paragraphs(position(4))
            .expect("join into code block");

        assert_eq!(junction, position(3));

        transaction.schema.scope(|| {
            let source =
                TextBlockSource::resolve(&transaction.transform.doc, junction.utf16_offset())
                    .expect("resolve joined block");

            assert_eq!(
                source.editing_context().expect("supported block").kind,
                TextBlockKind::CodeBlock,
            );
            assert_eq!(source.node.text_content(), "😀Z");
            assert_eq!(transaction.transform.doc.child_count(), 1);
        });
    }

    #[test]
    fn splitting_code_rejects_without_appending_steps() {
        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "code_block",
                        "content": [
                            {"type": "text", "text": "AB"}
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid document");

        let original = document.to_json().expect("serialize original");
        let mut transaction = document.transaction();

        assert!(transaction.split_paragraph(position(2)).is_err());
        assert!(transaction.transform.steps.is_empty());

        let actual = transaction
            .commit()
            .to_json()
            .expect("serialize unchanged document");

        assert_eq!(actual, original);
    }
}
