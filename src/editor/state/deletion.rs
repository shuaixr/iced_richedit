use super::{EditorError, EditorState};
use crate::document::{Position, Transaction};

enum DeleteOutcome {
    Edited(Position),
    Blocked,
}

impl EditorState {
    pub(super) fn delete_adjacent(
        &mut self,
        forward: bool,
        by_word: bool,
    ) -> Result<(), EditorError> {
        // Selection replacement remains a separate, protected operation.
        if !self.selection.is_empty() {
            return self.delete_selection();
        }

        let current = self.selection.head();
        let mut transaction = self.document.transaction();

        let outcome = self.cursor_delete_rules(&mut transaction, current, forward, by_word)?;

        match outcome {
            DeleteOutcome::Edited(cursor) => {
                self.dispatch_cursor_edit(transaction.finish(), cursor, None, None)
            }
            DeleteOutcome::Blocked => Ok(()),
        }
    }

    /// Applies cursor deletion rules in their existing priority order.
    ///
    /// A declined start rule leaves the candidate unchanged, so subsequent
    /// queries may use self.document. A successful mutation ends dispatch.
    fn cursor_delete_rules(
        &self,
        transaction: &mut Transaction,
        current: Position,
        forward: bool,
        by_word: bool,
    ) -> Result<DeleteOutcome, EditorError> {
        if let Some(outcome) = self.list_delete_rule(transaction, current, forward, by_word)? {
            return Ok(outcome);
        }
        // Rules 1 and 2: quote unwrapping, then heading/code start reset.
        if let Some(cursor) = Self::backward_start_rule(transaction, current, forward)? {
            return Ok(DeleteOutcome::Edited(cursor));
        }
        // Preserve quote unwrapping and heading/code reset priority.
        // Only then try the root list -> paragraph boundary.
        if !forward
            && self
                .document
                .cursor_at_paragraph_boundary(current, false)
                .map_err(EditorError::Document)?
        {
            let offset = current.utf16_offset().checked_sub(1).ok_or_else(|| {
                EditorError::Document(crate::document::DocumentError::InvalidPosition {
                    position: current.utf16_offset(),
                })
            })?;

            if let Some(cursor) = transaction
                .join_list_with_following_paragraph(Position::from_utf16_offset(offset))
                .map_err(EditorError::Document)?
            {
                return Ok(DeleteOutcome::Edited(cursor));
            }
        }

        // Rule 3: find the adjacent character or word position.
        let adjacent = if by_word {
            self.document.adjacent_word_position(current, forward)
        } else if forward {
            self.document.next_cursor_position(current)
        } else {
            self.document.previous_cursor_position(current)
        }
        .map_err(EditorError::Document)?;

        let Some(adjacent) = adjacent else {
            return Ok(DeleteOutcome::Blocked);
        };

        // List cursors were handled by list_delete_rule above.
        // A list neighbor here is therefore a container boundary.
        if self
            .document
            .list_item_context(adjacent)
            .map_err(EditorError::Document)?
            .is_some()
        {
            return Ok(DeleteOutcome::Blocked);
        }

        // Rule 4: do not merge or delete across container boundaries.
        if !self
            .document
            .same_text_container(current, adjacent)
            .map_err(EditorError::Document)?
        {
            return Ok(DeleteOutcome::Blocked);
        }

        let at_boundary = self
            .document
            .cursor_at_paragraph_boundary(current, forward)
            .map_err(EditorError::Document)?;

        // Fallback: join at a block boundary, otherwise delete inline content.
        let cursor = if at_boundary {
            let join_offset = if forward {
                current.utf16_offset() + 1
            } else {
                current.utf16_offset() - 1
            };

            transaction
                .join_paragraphs(Position::from_utf16_offset(join_offset))
                .map_err(EditorError::Document)?
        } else {
            let (from, to) = if forward {
                (current, adjacent)
            } else {
                (adjacent, current)
            };

            transaction
                .delete_range(from, to)
                .map_err(EditorError::Document)?;

            from
        };

        Ok(DeleteOutcome::Edited(cursor))
    }

    /// None means not applicable and must not mutate the candidate.
    ///
    /// Errors propagate instead of falling through to another rule.
    fn backward_start_rule(
        transaction: &mut Transaction,
        current: Position,
        forward: bool,
    ) -> Result<Option<Position>, EditorError> {
        if forward {
            return Ok(None);
        }

        if let Some(cursor) = transaction
            .unwrap_blockquote_at_start(current)
            .map_err(EditorError::Document)?
        {
            return Ok(Some(cursor));
        }

        if transaction
            .reset_text_block_at_start(current)
            .map_err(EditorError::Document)?
        {
            return Ok(Some(current));
        }

        Ok(None)
    }

    /// None means this is not a supported list-item path.
    fn list_delete_rule(
        &self,
        transaction: &mut Transaction,
        current: Position,
        forward: bool,
        by_word: bool,
    ) -> Result<Option<DeleteOutcome>, EditorError> {
        let Some(item) = self
            .document
            .list_item_context(current)
            .map_err(EditorError::Document)?
        else {
            return Ok(None);
        };

        if !forward && current == item.start {
            let cursor = match item.previous_boundary {
                Some(boundary) => transaction
                    .join_list_items(boundary)
                    .map_err(EditorError::Document)?,
                None => transaction
                    .remove_list(crate::document::TextSelection::cursor(current))
                    .map_err(EditorError::Document)?
                    .head(),
            };

            return Ok(Some(DeleteOutcome::Edited(cursor)));
        }

        if forward && current == item.end {
            if let Some(boundary) = item.next_boundary {
                let cursor = transaction
                    .join_list_items(boundary)
                    .map_err(EditorError::Document)?;

                return Ok(Some(DeleteOutcome::Edited(cursor)));
            }

            let offset = current.utf16_offset().checked_add(3).ok_or_else(|| {
                EditorError::Document(crate::document::DocumentError::TransformFailed(
                    "list boundary position overflow".to_owned(),
                ))
            })?;

            let cursor = transaction
                .join_list_with_following_paragraph(Position::from_utf16_offset(offset))
                .map_err(EditorError::Document)?;

            return Ok(Some(match cursor {
                Some(cursor) => DeleteOutcome::Edited(cursor),
                None => DeleteOutcome::Blocked,
            }));
        }
        let adjacent = if by_word {
            self.document.adjacent_word_position(current, forward)
        } else if forward {
            self.document.next_cursor_position(current)
        } else {
            self.document.previous_cursor_position(current)
        }
        .map_err(EditorError::Document)?;

        let Some(adjacent) = adjacent else {
            return Ok(Some(DeleteOutcome::Blocked));
        };

        if adjacent < item.start || adjacent > item.end {
            return Ok(Some(DeleteOutcome::Blocked));
        }

        let (from, to) = if forward {
            (current, adjacent)
        } else {
            (adjacent, current)
        };

        transaction
            .delete_range(from, to)
            .map_err(EditorError::Document)?;

        Ok(Some(DeleteOutcome::Edited(from)))
    }
}
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::document::{Document, Mark, TextSelection};

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    fn editor() -> EditorState {
        let document = Document::from_json(
            &json!({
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
                        "content": [{"type": "text", "text": "Z"}]
                    }
                ]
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

    fn delete(editor: &mut EditorState, forward: bool, by_word: bool) -> Result<(), EditorError> {
        match (forward, by_word) {
            (false, false) => editor.delete_backward(),
            (true, false) => editor.delete_forward(),
            (false, true) => editor.delete_word_backward(),
            (true, true) => editor.delete_word_forward(),
        }
    }

    #[test]
    fn blocked_cursor_deletion_preserves_history_marks_and_context() {
        for by_word in [false, true] {
            for (cursor, forward) in [(1, false), (13, true), (2, true), (9, true), (12, false)] {
                let mut editor = editor();

                editor.insert_text("x").expect("create history");
                editor.undo().expect("create redo entry");

                let selection = TextSelection::cursor(position(cursor));

                editor.set_selection(selection).expect("valid cursor");
                editor.toggle_mark(Mark::Strong).expect("set stored mark");

                let original = document_json(&editor);
                let stored_marks = editor.stored_marks().map(|marks| marks.to_vec());
                let can_undo = editor.can_undo();
                let can_redo = editor.can_redo();
                let context = editor.composition_context();

                delete(&mut editor, forward, by_word).expect("blocked deletion is a no-op");

                assert_eq!(document_json(&editor), original);
                assert_eq!(editor.selection(), selection);
                assert_eq!(editor.stored_marks(), stored_marks.as_deref(),);
                assert_eq!(editor.can_undo(), can_undo);
                assert_eq!(editor.can_redo(), can_redo);
                assert!(editor.is_composition_context_current(&context));
            }
        }
    }

    #[test]
    fn backward_deletion_at_quote_start_unwraps_before_other_rules() {
        for by_word in [false, true] {
            let mut editor = editor();

            let selection = TextSelection::cursor(position(5));

            editor.set_selection(selection).expect("quote start");

            let original = document_json(&editor);

            delete(&mut editor, false, by_word).expect("unwrap quote");

            assert_eq!(
                document_json(&editor),
                json!({
                    "type": "doc",
                    "content": [
                        {
                            "type": "paragraph",
                            "content": [{"type": "text", "text": "A"}]
                        },
                        {
                            "type": "paragraph",
                            "content": [{"type": "text", "text": "B"}]
                        },
                        {
                            "type": "paragraph",
                            "content": [{"type": "text", "text": "C"}]
                        },
                        {
                            "type": "paragraph",
                            "content": [{"type": "text", "text": "Z"}]
                        }
                    ]
                }),
            );

            assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);

            editor.undo().expect("undo quote unwrapping");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
        }
    }

    #[test]
    fn cursor_deletion_joins_paragraphs_inside_the_same_quote() {
        for by_word in [false, true] {
            for (cursor, forward) in [(6, true), (8, false)] {
                let mut editor = editor();

                let selection = TextSelection::cursor(position(cursor));

                editor.set_selection(selection).expect("paragraph edge");

                let original = document_json(&editor);

                delete(&mut editor, forward, by_word).expect("join quoted paragraphs");

                assert_eq!(
                    document_json(&editor),
                    json!({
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
                                            {"type": "text", "text": "BC"}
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
                );

                assert_eq!(editor.selection(), TextSelection::cursor(position(6)),);

                editor.undo().expect("undo quoted join");

                assert_eq!(document_json(&editor), original);
                assert_eq!(editor.selection(), selection);
            }
        }
    }
}
