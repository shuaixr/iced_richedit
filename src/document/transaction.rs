mod blockquote;
mod container;
mod content;
mod convert;
mod editing;
mod list;
mod range;
mod split_join;

use crate::document::text_block::{TextBlockSource, inline_kind_at};
use crate::document::{Document, DocumentError, Mark, Position, schema::DocumentSchema};
use crate::document::{TextBlockKind, TextSelection};
use prosemirror::transform::Step;
use prosemirror::transform::transform::StepError as TransformStepError;
use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Fragment, Node, ResolvedPos},
    transform::{MarkOrType, Transform},
};
use std::sync::Arc;

pub struct Transaction {
    schema: Arc<DocumentSchema>,
    transform: Transform<Dyn>,
}

impl Transaction {
    pub(super) fn new(schema: Arc<DocumentSchema>, document: DynamicNode) -> Self {
        let transform = schema.scope(|| Transform::new(document));

        Self { schema, transform }
    }

    pub fn commit(self) -> Document {
        self.finish().into_document()
    }

    pub(super) fn into_preview_document(self) -> Document {
        Document::from_parts(self.schema, self.transform.doc)
    }

    fn validate_position(&self, position: Position) -> Result<usize, DocumentError> {
        let offset = position.utf16_offset();

        self.schema.scope(|| {
            ResolvedPos::<Dyn>::resolve(&self.transform.doc, offset)
                .map(|_| offset)
                .map_err(|_| DocumentError::InvalidPosition { position: offset })
        })
    }

    pub(crate) fn is_code_block_at(&self, position: Position) -> Result<bool, DocumentError> {
        self.schema.scope(|| {
            Ok(
                inline_kind_at(&self.transform.doc, position.utf16_offset())?
                    == TextBlockKind::CodeBlock,
            )
        })
    }

    pub fn insert_text(
        &mut self,
        position: Position,
        text: &str,
    ) -> Result<&mut Self, DocumentError> {
        self.insert_text_with_marks(position, text, &[])
    }

    pub(crate) fn insert_text_with_marks(
        &mut self,
        position: Position,
        text: &str,
        marks: &[Mark],
    ) -> Result<&mut Self, DocumentError> {
        if text.is_empty() {
            return Ok(self);
        }

        let offset = self.validate_position(position)?;

        if !marks.is_empty() && self.is_code_block_at(position)? {
            return Err(DocumentError::TransformFailed(
                "marked text cannot be inserted into a code block".to_owned(),
            ));
        }

        let text_node = self.schema.text_node_with_marks(text, marks)?;
        let content = Fragment::from(vec![text_node]);
        let previous_step_count = self.transform.steps.len();

        self.schema.scope(|| {
            self.transform.insert(offset, content);
        });

        if self.transform.steps.len() == previous_step_count {
            return Err(DocumentError::TransformFailed(format!(
                "text could not be inserted at position {offset}"
            )));
        }

        Ok(self)
    }

    pub fn delete_range(
        &mut self,
        from: Position,
        to: Position,
    ) -> Result<&mut Self, DocumentError> {
        let from = self.validate_position(from)?;
        let to = self.validate_position(to)?;

        if from > to {
            return Err(DocumentError::TransformFailed(format!(
                "range start {from} is after range end {to}"
            )));
        }

        if from == to {
            return Ok(self);
        }

        let previous_step_count = self.transform.steps.len();

        self.schema.scope(|| {
            self.transform.delete(from, to);
        });

        if self.transform.steps.len() == previous_step_count {
            return Err(DocumentError::TransformFailed(format!(
                "range {from}..{to} could not be deleted"
            )));
        }

        Ok(self)
    }

    fn ensure_inline_formatting_allowed(
        &self,
        from: usize,
        to: usize,
    ) -> Result<(), DocumentError> {
        self.schema.scope(|| {
            super::text_block::ensure_inline_formatting_allowed(&self.transform.doc, from, to)
        })
    }

    pub fn add_mark(
        &mut self,
        from: Position,
        to: Position,
        mark: Mark,
    ) -> Result<&mut Self, DocumentError> {
        let from = self.validate_position(from)?;
        let to = self.validate_position(to)?;

        if from > to {
            return Err(DocumentError::TransformFailed(format!(
                "range start {from} is after range end {to}"
            )));
        }

        self.ensure_inline_formatting_allowed(from, to)?;

        if from == to {
            return Ok(self);
        }

        let dynamic_mark = self.schema.mark(&mark)?;

        self.schema.scope(|| {
            self.transform.add_mark(from, to, dynamic_mark);
        });

        Ok(self)
    }

    pub fn remove_mark(
        &mut self,
        from: Position,
        to: Position,
        mark: Mark,
    ) -> Result<&mut Self, DocumentError> {
        let from = self.validate_position(from)?;
        let to = self.validate_position(to)?;

        if from > to {
            return Err(DocumentError::TransformFailed(format!(
                "range start {from} is after range end {to}"
            )));
        }

        self.ensure_inline_formatting_allowed(from, to)?;

        if from == to {
            return Ok(self);
        }

        let dynamic_mark = self.schema.mark(&mark)?;

        self.schema.scope(|| {
            self.transform
                .remove_mark(from, to, Some(MarkOrType::Mark(dynamic_mark)));
        });

        Ok(self)
    }

    pub(crate) fn finish(self) -> TransactionResult {
        let change = if self.transform.steps.is_empty() {
            None
        } else {
            let inverse = self.schema.scope(|| {
                self.transform
                    .steps
                    .iter()
                    .zip(self.transform.docs.iter())
                    .rev()
                    .map(|(step, document_before_step)| step.invert(document_before_step))
                    .collect()
            });

            Some(DocumentChange {
                schema: Arc::clone(&self.schema),
                forward: self.transform.steps,
                inverse,
            })
        };

        let document = Document::from_parts(self.schema, self.transform.doc);

        TransactionResult { document, change }
    }

    pub(crate) fn remove_link(
        &mut self,
        from: Position,
        to: Position,
    ) -> Result<&mut Self, DocumentError> {
        let from = self.validate_position(from)?;
        let to = self.validate_position(to)?;

        if from > to {
            return Err(DocumentError::TransformFailed(format!(
                "range start {from} is after range end {to}"
            )));
        }
        self.ensure_inline_formatting_allowed(from, to)?;

        if from == to {
            return Ok(self);
        }

        let link_type = self.schema.link_type()?;

        self.schema.scope(|| {
            self.transform
                .remove_mark(from, to, Some(MarkOrType::MarkType(link_type)));
        });

        Ok(self)
    }

    fn apply_steps(&mut self, steps: &[Step<Dyn>]) -> Result<(), DocumentError> {
        self.schema.scope(|| {
            for step in steps {
                self.transform
                    .step(step.clone())
                    .map_err(|error| match error {
                        TransformStepError::ApplyFailed(message) => {
                            DocumentError::TransformFailed(message)
                        }
                    })?;
            }

            Ok(())
        })
    }

    pub(crate) fn reset_text_block_at_start(
        &mut self,
        position: Position,
    ) -> Result<bool, DocumentError> {
        let offset = self.validate_position(position)?;

        let should_convert = self.schema.scope(|| {
            let source = TextBlockSource::resolve(&self.transform.doc, offset)?;

            let context = source.editing_context()?;
            let at_start = offset == source.content_start();

            let should_reset = match context.kind {
                TextBlockKind::Heading { .. } => true,
                TextBlockKind::CodeBlock => offset == 1 || source.node.content_size() == 0,
                TextBlockKind::Paragraph => false,
            };

            Ok(at_start && should_reset)
        })?;

        if !should_convert {
            return Ok(false);
        }

        self.set_text_block_kind(TextSelection::cursor(position), TextBlockKind::Paragraph)?;

        Ok(true)
    }

    pub(crate) fn replace_plain_text(
        &mut self,
        from: Position,
        to: Position,
        text: &str,
        marks: &[Mark],
    ) -> Result<Position, DocumentError> {
        if text.is_empty() {
            return Ok(from);
        }

        // CRLF is one separator; a remaining CR is another separator.
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");

        let from = self.delete_text_range(from, to)?;

        if self.is_code_block_at(from)? {
            self.insert_text_with_marks(from, &normalized, &[])?;

            return Ok(Position::from_utf16_offset(
                from.utf16_offset() + normalized.encode_utf16().count(),
            ));
        }

        let in_list = self.schema.scope(|| {
            let source = TextBlockSource::resolve(&self.transform.doc, from.utf16_offset())?;

            Ok::<_, DocumentError>(source.depth == 3)
        })?;

        let mut cursor = from;

        for (index, part) in normalized.split('\n').enumerate() {
            if index > 0 {
                cursor = if in_list {
                    // Empty lines create empty items; they must not
                    // invoke Enter's empty-item lifting rule.
                    self.split_list_item_at_text_boundary(cursor)?
                } else {
                    self.split_paragraph(cursor)?
                };
            }

            self.insert_text_with_marks(cursor, part, marks)?;

            cursor =
                Position::from_utf16_offset(cursor.utf16_offset() + part.encode_utf16().count());
        }

        Ok(cursor)
    }
}
pub(crate) struct TransactionResult {
    document: Document,
    change: Option<DocumentChange>,
}

impl TransactionResult {
    pub(crate) fn has_document_change(&self) -> bool {
        self.change.is_some()
    }

    pub(crate) fn into_document(self) -> Document {
        self.document
    }

    pub(crate) fn into_parts(self) -> (Document, Option<DocumentChange>) {
        (self.document, self.change)
    }

    pub(crate) fn document(&self) -> &Document {
        &self.document
    }
}

pub(crate) struct DocumentChange {
    schema: Arc<DocumentSchema>,
    forward: Vec<Step<Dyn>>,
    inverse: Vec<Step<Dyn>>,
}

impl DocumentChange {
    pub(crate) fn append(&mut self, next: DocumentChange) -> Result<(), DocumentError> {
        if !Arc::ptr_eq(&self.schema, &next.schema) {
            return Err(DocumentError::TransformFailed(
                "cannot merge changes from different document schemas".to_owned(),
            ));
        }

        let DocumentChange {
            forward,
            mut inverse,
            ..
        } = next;

        self.forward.extend(forward);

        inverse.append(&mut self.inverse);
        self.inverse = inverse;

        Ok(())
    }

    fn apply_steps(
        &self,
        document: &Document,
        steps: &[Step<Dyn>],
    ) -> Result<Document, DocumentError> {
        let mut transaction = document.transaction();
        if !Arc::ptr_eq(&self.schema, &transaction.schema) {
            return Err(DocumentError::TransformFailed(
                "change belongs to a different document schema".to_owned(),
            ));
        }
        transaction.apply_steps(steps)?;

        Ok(transaction.commit())
    }

    pub(crate) fn apply_forward(&self, document: &Document) -> Result<Document, DocumentError> {
        self.apply_steps(document, &self.forward)
    }

    pub(crate) fn apply_inverse(&self, document: &Document) -> Result<Document, DocumentError> {
        self.apply_steps(document, &self.inverse)
    }
}

#[cfg(test)]
mod tests {
    use crate::document::{Document, Mark, Position};

    fn empty_code() -> Document {
        Document::from_json(
            r#"{
                   "type": "doc",
                   "content": [
                       {
                           "type": "code_block"
                       }
                   ]
               }"#,
        )
        .expect("valid code document")
    }

    #[test]
    fn marked_text_insertion_into_code_is_rejected_without_steps() {
        let document = empty_code();

        let original = document.to_json().expect("serialize document");

        let mut transaction = document.transaction();

        assert!(
            transaction
                .insert_text_with_marks(Position::from_utf16_offset(1), "x", &[Mark::Strong],)
                .is_err()
        );

        let result = transaction.finish();

        assert!(result.change.is_none());

        assert_eq!(
            result.document.to_json().expect("serialize document"),
            original
        );
    }

    #[test]
    fn plain_text_replacement_in_code_ignores_requested_marks() {
        let document = empty_code();
        let mut transaction = document.transaction();

        let cursor = transaction
            .replace_plain_text(
                Position::from_utf16_offset(1),
                Position::from_utf16_offset(1),
                "A\r\nB",
                &[Mark::Strong, Mark::Emphasis],
            )
            .expect("replace code text");

        assert_eq!(cursor, Position::from_utf16_offset(4));

        let result = transaction.commit().to_json().expect("serialize document");

        let actual: serde_json::Value = serde_json::from_str(&result).expect("valid JSON");

        assert_eq!(
            actual,
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "code_block",
                        "content": [
                            {
                                "type": "text",
                                "text": "A\nB"
                            }
                        ]
                    }
                ]
            })
        );

        Document::from_json(&result).expect("result satisfies schema");
    }
}
