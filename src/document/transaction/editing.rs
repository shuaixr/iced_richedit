use std::sync::Arc;

use prosemirror::{
    model::{Fragment, Node, Slice},
    transform::{ReplaceStep, Span, Step},
};

use super::Transaction;
use crate::document::{
    DocumentError, Mark, Position, TextBlockKind, TextSelection, list::ListItemSource,
    text_block::TextBlockSource,
};

enum EnterRuleResult {
    NotApplicable,
    Handled(Position),
}

/// Facts about the candidate text block before an Enter action.
///
/// This value is local to one dispatch. It does not retain node references
/// across mutations.
#[derive(Clone, Copy)]
struct EnterContext {
    kind: TextBlockKind,
    at_start: bool,
    at_end: bool,
}

impl Transaction {
    /// Applies Enter rules to the current candidate document.
    ///
    /// The editor must validate the selection and delete selected content
    /// before calling this method.
    pub(crate) fn split_text_block_for_enter(
        &mut self,
        position: Position,
    ) -> Result<Position, DocumentError> {
        self.validate_position(position)?;

        if let EnterRuleResult::Handled(cursor) = self.enter_list_rule(position)? {
            return Ok(cursor);
        }

        // Leave an empty final paragraph in a quote.

        // Rule 1: leave an empty final paragraph in a quote.
        if let EnterRuleResult::Handled(cursor) = self.enter_quote_exit_rule(position)? {
            return Ok(cursor);
        }

        // Resolve only after preceding rules have declined the action.
        let context = self.enter_context(position)?;

        // Rule 2: code blocks insert a literal LF.
        if let EnterRuleResult::Handled(cursor) = self.enter_code_rule(position, context)? {
            return Ok(cursor);
        }

        // Rule 3: empty headings become paragraphs.
        if let EnterRuleResult::Handled(cursor) =
            self.enter_empty_heading_rule(position, context)?
        {
            return Ok(cursor);
        }

        // Fallback: split, then apply the existing heading edge policy.
        self.enter_split_rule(position, context)
    }

    fn enter_context(&self, position: Position) -> Result<EnterContext, DocumentError> {
        let offset = position.utf16_offset();

        self.schema.scope(|| {
            let source = TextBlockSource::resolve(&self.transform.doc, offset)?;

            let context = source.editing_context()?;

            Ok(EnterContext {
                kind: context.kind,
                at_start: offset == source.content_start(),
                at_end: offset == source.content_end(),
            })
        })
    }

    /// NotApplicable must leave the candidate document unchanged.
    fn enter_quote_exit_rule(
        &mut self,
        position: Position,
    ) -> Result<EnterRuleResult, DocumentError> {
        let cursor = self.exit_blockquote_from_empty_tail(position)?;

        Ok(match cursor {
            Some(cursor) => EnterRuleResult::Handled(cursor),
            None => EnterRuleResult::NotApplicable,
        })
    }

    fn enter_code_rule(
        &mut self,
        position: Position,
        context: EnterContext,
    ) -> Result<EnterRuleResult, DocumentError> {
        if context.kind != TextBlockKind::CodeBlock {
            return Ok(EnterRuleResult::NotApplicable);
        }

        self.insert_text_with_marks(position, "\n", &[])?;

        Ok(EnterRuleResult::Handled(Position::from_utf16_offset(
            position.utf16_offset() + 1,
        )))
    }

    fn enter_empty_heading_rule(
        &mut self,
        position: Position,
        context: EnterContext,
    ) -> Result<EnterRuleResult, DocumentError> {
        if !matches!(context.kind, TextBlockKind::Heading { .. })
            || !context.at_start
            || !context.at_end
        {
            return Ok(EnterRuleResult::NotApplicable);
        }

        self.set_text_block_kind(TextSelection::cursor(position), TextBlockKind::Paragraph)?;

        Ok(EnterRuleResult::Handled(position))
    }

    fn enter_split_rule(
        &mut self,
        position: Position,
        context: EnterContext,
    ) -> Result<Position, DocumentError> {
        let cursor = self.split_paragraph(position)?;

        if matches!(context.kind, TextBlockKind::Heading { .. }) {
            // These flags describe the original block before splitting.
            // All subsequent mutations resolve their own candidate targets.
            let paragraph_cursor = if context.at_start {
                Some(position)
            } else if context.at_end {
                Some(cursor)
            } else {
                None
            };

            if let Some(paragraph_cursor) = paragraph_cursor {
                self.set_text_block_kind(
                    TextSelection::cursor(paragraph_cursor),
                    TextBlockKind::Paragraph,
                )?;
            }
        }

        Ok(cursor)
    }

    fn enter_list_rule(&mut self, position: Position) -> Result<EnterRuleResult, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let offset = position.utf16_offset();
            let source = TextBlockSource::resolve(&self.transform.doc, offset)?;

            if source.depth != 3 {
                return Ok(EnterRuleResult::NotApplicable);
            }

            let item = ListItemSource::resolve(&self.transform.doc, offset)?;

            let empty = item.content_start() == item.content_end();

            let cursor = if empty {
                self.remove_list(TextSelection::cursor(position))?.head()
            } else {
                self.split_list_item(position)?
            };

            Ok(EnterRuleResult::Handled(cursor))
        })
    }

    /// Inserts a hard break without splitting the containing text block.
    ///
    /// Code blocks use their existing literal-LF representation.
    pub(crate) fn insert_hard_break(
        &mut self,
        position: Position,
        marks: &[Mark],
    ) -> Result<Position, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let offset = self.validate_position(position)?;

            let cursor = offset
                .checked_add(1)
                .map(Position::from_utf16_offset)
                .ok_or_else(|| {
                    DocumentError::TransformFailed("hard break position overflow".to_owned())
                })?;

            if self.is_code_block_at(position)? {
                self.insert_text_with_marks(position, "\n", &[])?;
                return Ok(cursor);
            }

            let node = schema.hard_break_node()?.mark(schema.mark_set(marks)?);

            node.check().map_err(DocumentError::InvalidDocument)?;

            self.apply_steps(&[Step::Replace(ReplaceStep {
                span: Span {
                    from: offset,
                    to: offset,
                },
                slice: Slice::new(Fragment::from(vec![node]), 0, 0),
                structure: false,
            })])?;

            Ok(cursor)
        })
    }
}
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::{
        document::{Document, Position, TextSelection},
        editor::EditorState,
    };

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    fn editor_with(content: Value) -> EditorState {
        let document = Document::from_json(
            &json!({
                "type": "doc",
                "content": content
            })
            .to_string(),
        )
        .expect("valid document");

        EditorState::new(document).expect("valid editor")
    }

    fn document_json(editor: &EditorState) -> Value {
        serde_json::from_str(&editor.document().to_json().expect("serialize document"))
            .expect("valid JSON")
    }

    #[test]
    fn enter_exits_empty_quote_tails_before_the_split_fallback() {
        for only_empty in [false, true] {
            let children = if only_empty {
                json!([
                    {"type": "paragraph"}
                ])
            } else {
                json!([
                    {
                        "type": "paragraph",
                        "content": [
                            {"type": "text", "text": "😀"}
                        ]
                    },
                    {"type": "paragraph"}
                ])
            };

            let mut editor = editor_with(json!([
                {
                    "type": "blockquote",
                    "content": children
                }
            ]));

            let old_cursor = if only_empty { 2 } else { 6 };
            let new_cursor = if only_empty { 1 } else { 7 };

            let selection = TextSelection::cursor(position(old_cursor));

            editor.set_selection(selection).expect("empty tail cursor");

            let original = document_json(&editor);

            editor.split_paragraph().expect("exit quote");

            let expected = if only_empty {
                json!({
                    "type": "doc",
                    "content": [
                        {"type": "paragraph"}
                    ]
                })
            } else {
                json!({
                    "type": "doc",
                    "content": [
                        {
                            "type": "blockquote",
                            "content": [
                                {
                                    "type": "paragraph",
                                    "content": [
                                        {"type": "text", "text": "😀"}
                                    ]
                                }
                            ]
                        },
                        {"type": "paragraph"}
                    ]
                })
            };

            assert_eq!(document_json(&editor), expected);
            assert_eq!(
                editor.selection(),
                TextSelection::cursor(position(new_cursor)),
            );

            editor.undo().expect("undo quote exit");
            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);

            editor.redo().expect("redo quote exit");
            assert_eq!(document_json(&editor), expected);
            assert_eq!(
                editor.selection(),
                TextSelection::cursor(position(new_cursor)),
            );
        }
    }

    #[test]
    fn enter_uses_the_candidate_after_selected_text_is_deleted() {
        for code in [false, true] {
            let block = if code {
                json!({
                    "type": "code_block",
                    "content": [{"type": "text", "text": "AB"}]
                })
            } else {
                json!({
                    "type": "heading",
                    "attrs": {"level": 1},
                    "content": [{"type": "text", "text": "AB"}]
                })
            };

            let mut editor = editor_with(json!([block]));

            let selection = TextSelection::new(position(3), position(1));

            editor.set_selection(selection).expect("reverse selection");

            let original = document_json(&editor);

            editor
                .split_paragraph()
                .expect("replace selection with Enter");

            let expected = if code {
                json!({
                    "type": "doc",
                    "content": [
                        {
                            "type": "code_block",
                            "content": [{"type": "text", "text": "\n"}]
                        }
                    ]
                })
            } else {
                json!({
                    "type": "doc",
                    "content": [
                        {"type": "paragraph"}
                    ]
                })
            };

            assert_eq!(document_json(&editor), expected);
            assert_eq!(
                editor.selection(),
                TextSelection::cursor(position(if code { 2 } else { 1 })),
            );

            editor.undo().expect("undo replacement");
            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
        }
    }

    #[test]
    fn enter_replaces_cross_container_selection_and_restores_it_on_undo() {
        for reverse in [false, true] {
            let mut editor = editor_with(json!([
                {
                    "type": "paragraph",
                    "content": [{"type": "text", "text": "A"}]
                },
                {
                    "type": "blockquote",
                    "content": [{
                        "type": "paragraph",
                        "content": [{"type": "text", "text": "B"}]
                    }]
                }
            ]));

            let selection = if reverse {
                TextSelection::new(position(6), position(1))
            } else {
                TextSelection::new(position(1), position(6))
            };

            editor
                .set_selection(selection)
                .expect("select cross-container content");

            let original = document_json(&editor);
            let context = editor.composition_context();

            editor
                .split_paragraph()
                .expect("replace cross-container selection with Enter");

            let expected = json!({
                "type": "doc",
                "content": [
                    {"type": "paragraph"},
                    {"type": "paragraph"}
                ]
            });

            assert_eq!(document_json(&editor), expected);
            assert_eq!(editor.selection(), TextSelection::cursor(position(3)),);
            assert!(editor.can_undo());

            assert!(!editor.is_composition_context_current(&context));

            editor.undo().expect("undo replacement");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
            assert!(!editor.can_undo());

            editor.redo().expect("redo replacement");

            assert_eq!(document_json(&editor), expected);
            assert_eq!(editor.selection(), TextSelection::cursor(position(3)),);
        }
    }
}
