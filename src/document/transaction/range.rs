use std::sync::Arc;

use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Fragment, Node, NodeType, Slice},
    transform::{ReplaceStep, Span, Step, Transform, map::Mappable},
};

use super::{Transaction, content::convert_text_content};
use crate::document::{
    Document, DocumentError, Position, TextBlockKind, TextSelection,
    list::{ListItemSource, ListKind},
    schema::DocumentSchema,
    text_block::{TextBlockSource, ensure_supported_edit_range, inline_kind_at},
};

impl Transaction {
    pub(crate) fn delete_text_range(
        &mut self,
        from: Position,
        to: Position,
    ) -> Result<Position, DocumentError> {
        if from > to {
            return Err(DocumentError::TransformFailed(
                "text range start is after range end".to_owned(),
            ));
        }

        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let source = Document::from_parts(Arc::clone(&schema), self.transform.doc.clone());

            source.ensure_text_edit_allowed(TextSelection::new(from, to))?;

            if from == to {
                return Ok(from);
            }

            let mut candidate = Self {
                schema: Arc::clone(&schema),
                transform: Transform {
                    doc: self.transform.doc.clone(),
                    steps: self.transform.steps.clone(),
                    docs: self.transform.docs.clone(),
                    mapping: self.transform.mapping.clone(),
                },
            };

            let start = from.utf16_offset();
            let end = to.utf16_offset();

            let first = TextBlockSource::resolve(&candidate.transform.doc, start)?;
            let last = TextBlockSource::resolve(&candidate.transform.doc, end)?;

            let same_block = first.before() == last.before();

            let same_list = first.depth == 3
                && last.depth == 3
                && ListItemSource::resolve(&candidate.transform.doc, start)?
                    .list
                    .before
                    == ListItemSource::resolve(&candidate.transform.doc, end)?
                        .list
                        .before;

            if !same_block && !same_list {
                if let Some(step) =
                    separate_right_container_tail(&schema, &candidate.transform.doc, start, end)?
                {
                    candidate.apply_steps(&[step])?;
                }

                if let Some(step) =
                    prepare_code_suffix(&schema, &candidate.transform.doc, start, end)?
                {
                    candidate.apply_steps(&[step])?;
                }
            }

            // Preparation preserves both endpoint positions. The container
            // split is after the right endpoint, and code conversion preserves size.
            // Use a local mapping for deletion, not the mapping of whole-node
            // preparation replacements.
            let mut deletion = Transform::<Dyn>::new(candidate.transform.doc.clone());

            if same_block || same_list {
                // Exact deletion preserves existing inline and same-list
                // semantics, including an empty item after deleting all text.
                deletion.delete(start, end);
            } else {
                deletion.delete_range(start, end);
            }

            if deletion.steps.is_empty() {
                return Err(DocumentError::TransformFailed(
                    "text range deletion did not produce a change".to_owned(),
                ));
            }

            candidate.apply_steps(&deletion.steps)?;

            candidate
                .transform
                .doc
                .check()
                .map_err(DocumentError::InvalidDocument)?;

            let cursor = deletion_cursor(
                &candidate.transform.doc,
                deletion.mapping.map(start, 1),
                deletion.mapping.map(end, 1),
            )?;

            // This is an internal structural position. Public grapheme
            // snapping remains the responsibility of EditorState dispatch.
            ensure_supported_edit_range(
                &candidate.transform.doc,
                cursor.utf16_offset(),
                cursor.utf16_offset(),
            )?;

            self.transform = candidate.transform;

            Ok(cursor)
        })
    }
}

fn separate_right_container_tail(
    schema: &DocumentSchema,
    root: &DynamicNode,
    start: usize,
    end: usize,
) -> Result<Option<Step<Dyn>>, DocumentError> {
    let first = TextBlockSource::resolve(root, start)?;
    let last = TextBlockSource::resolve(root, end)?;

    let (container, before, split_index, list_kind) = match last.depth {
        2 if last.parent.r#type().name() == "blockquote" => {
            // Editing within one quote must not split that quote into
            // independent containers.
            if first.depth == 2 && first.parent_content_start == last.parent_content_start {
                return Ok(None);
            }

            (
                last.parent,
                last.parent_content_start - 1,
                last.index_in_parent + 1,
                None,
            )
        }
        3 => {
            let item = ListItemSource::resolve(root, end)?;

            (
                item.list.node,
                item.list.before,
                item.index + 1,
                Some(item.list.kind),
            )
        }
        _ => return Ok(None),
    };

    if split_index == container.child_count() {
        return Ok(None);
    }

    let content = container
        .content()
        .ok_or_else(|| DocumentError::InvalidDocument("container content is missing".to_owned()))?;

    let prefix = content.cut_by_index(0, split_index);
    let suffix = content.cut_by_index(split_index, container.child_count());

    let (left, right) = match list_kind {
        Some(kind) => {
            let suffix_kind = match kind {
                ListKind::Bullet => ListKind::Bullet,
                ListKind::Ordered { order } => {
                    let offset = u32::try_from(split_index).map_err(|_| {
                        DocumentError::TransformFailed("list numbering overflow".to_owned())
                    })?;

                    let order = order.checked_add(offset).ok_or_else(|| {
                        DocumentError::TransformFailed("list numbering overflow".to_owned())
                    })?;

                    ListKind::Ordered { order }
                }
            };

            (
                schema.rebuild_list_with_content(container, kind, &prefix)?,
                schema.rebuild_list_with_content(container, suffix_kind, &suffix)?,
            )
        }
        None => (container.copy(|_| prefix), container.copy(|_| suffix)),
    };

    left.check().map_err(DocumentError::InvalidDocument)?;
    right.check().map_err(DocumentError::InvalidDocument)?;

    Ok(Some(replace_nodes(
        before,
        before + container.node_size(),
        vec![left, right],
    )))
}

fn prepare_code_suffix(
    schema: &DocumentSchema,
    root: &DynamicNode,
    start: usize,
    end: usize,
) -> Result<Option<Step<Dyn>>, DocumentError> {
    let first = TextBlockSource::resolve(root, start)?;
    let last = TextBlockSource::resolve(root, end)?;
    let target_kind = TextBlockKind::from_node(first.node)?;

    if target_kind == TextBlockKind::CodeBlock
        || TextBlockKind::from_node(last.node)? != TextBlockKind::CodeBlock
        || start == first.content_start()
        || end == last.content_end()
    {
        return Ok(None);
    }

    // Only code content passes through this conversion. Converting ordinary
    // rich text here would incorrectly remove unselected marks.
    let content = convert_text_content(
        schema,
        last.node,
        target_kind,
        "code suffix conversion changed endpoint positions",
    )?;

    let replacement =
        first
            .node
            .r#type()
            .create(first.node.attrs_json(), Some(&content), first.node.marks());

    replacement
        .check()
        .map_err(DocumentError::InvalidDocument)?;

    Ok(Some(replace_nodes(
        last.before(),
        last.before() + last.node.node_size(),
        vec![replacement],
    )))
}

fn replace_nodes(from: usize, to: usize, nodes: Vec<DynamicNode>) -> Step<Dyn> {
    Step::Replace(ReplaceStep {
        span: Span { from, to },
        slice: Slice::new(Fragment::from(nodes), 0, 0),
        structure: false,
    })
}

fn deletion_cursor(
    root: &DynamicNode,
    left: usize,
    right: usize,
) -> Result<Position, DocumentError> {
    for offset in [left, right] {
        let resolved = root
            .resolve(offset)
            .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

        if resolved.parent().is_textblock() {
            inline_kind_at(root, offset)?;
            return Ok(Position::from_utf16_offset(offset));
        }
    }

    // Complete range deletion can leave one empty paragraph while both
    // mapped endpoints point to root boundaries.
    if root.child_count() == 1 {
        let node = root.maybe_child(0).ok_or_else(|| {
            DocumentError::InvalidDocument("empty result block is missing".to_owned())
        })?;

        if node.r#type().name() == "paragraph" && node.content_size() == 0 {
            inline_kind_at(root, 1)?;
            return Ok(Position::from_utf16_offset(1));
        }
    }

    Err(DocumentError::TransformFailed(
        "range deletion did not produce an editable junction".to_owned(),
    ))
}
#[cfg(test)]
mod tests {
    use crate::document::{Document, Position};

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    fn document() -> Document {
        Document::from_json(
            r#"{
                "type": "doc",
                "content": [{
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "abcd"
                    }]
                }]
            }"#,
        )
        .expect("valid document")
    }

    #[test]
    fn range_deletion_preserves_existing_steps_and_inverse_history() {
        let original = document();
        let mut transaction = original.transaction();

        transaction
            .insert_text(position(1), "X")
            .expect("insert prefix");

        let cursor = transaction
            .delete_text_range(position(3), position(5))
            .expect("delete range");

        assert_eq!(cursor, position(3));

        let (updated, change) = transaction.finish().into_parts();

        assert_eq!(updated.text(), "Xad");

        let restored = change
            .expect("document change")
            .apply_inverse(&updated)
            .expect("restore original document");

        assert_eq!(
            restored.to_json().expect("serialize restored document"),
            original.to_json().expect("serialize original document"),
        );
    }

    #[test]
    fn rejected_range_deletion_preserves_the_existing_transaction() {
        let original = document();
        let mut transaction = original.transaction();

        transaction
            .insert_text(position(1), "X")
            .expect("insert prefix");

        let before = transaction.transform.doc.clone();
        let step_count = transaction.transform.steps.len();
        let document_count = transaction.transform.docs.len();

        assert!(
            transaction
                .delete_text_range(position(5), position(3))
                .is_err()
        );

        assert_eq!(transaction.transform.doc, before);
        assert_eq!(transaction.transform.steps.len(), step_count);
        assert_eq!(transaction.transform.docs.len(), document_count);
    }

    #[test]
    fn empty_range_deletion_does_not_append_steps() {
        let original = document();
        let mut transaction = original.transaction();

        let cursor = transaction
            .delete_text_range(position(2), position(2))
            .expect("accept empty range");

        assert_eq!(cursor, position(2));
        assert!(transaction.transform.steps.is_empty());
        assert_eq!(
            transaction.commit().to_json().expect("serialize document"),
            original.to_json().expect("serialize original document"),
        );
    }
}
