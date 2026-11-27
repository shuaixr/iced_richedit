use super::EditorState;

use crate::{
    document::{DocumentError, TextSelection, TransactionResult},
    editor::error::EditorError,
};

impl EditorState {
    /// Creates a bullet list from selected root paragraphs, or converts
    /// the current supported list as one history event.
    ///
    /// Stored marks and selection direction are preserved.
    pub fn set_bullet_list(&mut self) -> Result<(), EditorError> {
        let mut transaction = self.document.transaction();

        let selection = transaction
            .set_bullet_list(self.selection)
            .map_err(EditorError::Document)?;

        self.dispatch_list_result(transaction.finish(), selection)
    }

    /// Creates an ordered list starting at one, or converts the current
    /// supported list as one history event.
    ///
    /// An existing ordered list retains its starting number.
    pub fn set_ordered_list(&mut self) -> Result<(), EditorError> {
        let mut transaction = self.document.transaction();

        let selection = transaction
            .set_ordered_list(self.selection)
            .map_err(EditorError::Document)?;

        self.dispatch_list_result(transaction.finish(), selection)
    }

    /// Changes the starting number of the current ordered list.
    ///
    /// The order and the last displayed number must fit in a positive
    /// u32. A matching order is a true no-op.
    pub fn set_list_order(&mut self, order: u32) -> Result<(), EditorError> {
        let mut transaction = self.document.transaction();

        let selection = transaction
            .set_list_order(self.selection, order)
            .map_err(EditorError::Document)?;

        self.dispatch_list_result(transaction.finish(), selection)
    }

    /// Removes list structure from the selected contiguous items.
    ///
    /// Unselected prefix and suffix segments remain lists. An ordered
    /// suffix retains the original displayed numbering.
    pub fn remove_list(&mut self) -> Result<(), EditorError> {
        let mut transaction = self.document.transaction();

        let selection = transaction
            .remove_list(self.selection)
            .map_err(EditorError::Document)?;

        self.dispatch_list_result(transaction.finish(), selection)
    }

    fn dispatch_list_result(
        &mut self,
        result: TransactionResult,
        selection: TextSelection,
    ) -> Result<(), EditorError> {
        // These commands do not independently change stored marks.
        // A document no-op with unchanged selection must not invalidate
        // composition context, close input groups, or clear redo.
        if !result.has_document_change() && selection == self.selection {
            return Ok(());
        }

        self.dispatch_transaction(result, selection, self.stored_marks.clone())
    }

    pub(super) fn ensure_single_line_list_input(&self, text: &str) -> Result<(), EditorError> {
        if (text.contains('\n') || text.contains('\r'))
            && self
                .document
                .list_item_context(self.selection.from())
                .map_err(EditorError::Document)?
                .is_some()
        {
            return Err(EditorError::Document(DocumentError::TransformFailed(
                "multiline list input and paste are not supported yet".to_owned(),
            )));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    use crate::document::Document;

    #[test]
    fn list_commands_separate_surrounding_typing_history() {
        let mut editor =
            EditorState::new(Document::empty().expect("empty document")).expect("editor");

        let empty = editor.document().to_json().expect("serialize empty");

        let now = Instant::now();

        editor.insert_text_at("A", now).expect("type before list");

        let plain = editor.document().to_json().expect("serialize plain");

        editor.set_bullet_list().expect("wrap");

        let listed = editor.document().to_json().expect("serialize list");

        editor.remove_list().expect("lift");

        editor
            .insert_text_at("B", now + Duration::from_millis(100))
            .expect("type after list");

        assert_eq!(editor.document().text(), "AB");

        editor.undo().expect("undo second input");
        assert_eq!(editor.document().to_json().expect("serialize"), plain,);

        editor.undo().expect("undo lift");
        assert_eq!(editor.document().to_json().expect("serialize"), listed,);

        editor.undo().expect("undo wrap");
        assert_eq!(editor.document().to_json().expect("serialize"), plain,);

        editor.undo().expect("undo first input");
        assert_eq!(editor.document().to_json().expect("serialize"), empty,);

        assert!(!editor.can_undo());
    }
}
