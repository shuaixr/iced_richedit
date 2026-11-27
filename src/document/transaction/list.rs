use std::sync::Arc;

use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Fragment, Node, NodeType, ResolvedPos, Slice},
    transform::{
        ReplaceStep, Span, Step, Transform, structure::can_join,
        transform::StepError as TransformStepError,
    },
};

use super::Transaction;
use crate::document::{
    Document, DocumentError, Position, TextSelection,
    list::{ListItemSource, ListKind, ListSource, selected_list_items},
    structure::selected_top_level_blocks,
    text_block::TextBlockSource,
};

enum ListChange {
    Bullet,
    Ordered,
    Order(u32),
}

impl ListChange {
    fn target_kind(self, current: ListKind) -> Result<ListKind, DocumentError> {
        match self {
            Self::Bullet => Ok(ListKind::Bullet),
            Self::Ordered => Ok(match current {
                ListKind::Bullet => ListKind::Ordered { order: 1 },
                ordered @ ListKind::Ordered { .. } => ordered,
            }),
            Self::Order(order) => {
                if order == 0 {
                    return Err(DocumentError::TransformFailed(
                        "ordered list order must be greater than zero".to_owned(),
                    ));
                }

                match current {
                    ListKind::Ordered { .. } => Ok(ListKind::Ordered { order }),
                    ListKind::Bullet => Err(DocumentError::TransformFailed(
                        "changing list order requires an ordered list".to_owned(),
                    )),
                }
            }
        }
    }
}

impl Transaction {
    /// Wraps selected root paragraphs in one list, with one item per paragraph.
    ///
    /// Validates and constructs the complete replacement before applying a
    /// step. This primitive does not dispatch editor state changes.
    pub(in crate::document) fn wrap_in_list(
        &mut self,
        selection: TextSelection,
        kind: ListKind,
    ) -> Result<TextSelection, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let candidate = Document::from_parts(Arc::clone(&schema), self.transform.doc.clone());

            candidate.validate_selection(selection)?;

            let blocks = selected_top_level_blocks(
                &self.transform.doc,
                selection.from().utf16_offset(),
                selection.to().utf16_offset(),
            )?;

            if blocks.is_empty() {
                return Err(DocumentError::TransformFailed(
                    "list wrapping requires at least one paragraph".to_owned(),
                ));
            }

            // Preflight all source nodes before constructing or applying
            // the replacement.
            for (_, paragraph) in &blocks {
                ensure_wrappable_paragraph(paragraph)?;
            }

            let before = blocks[0].0;
            let (last_before, last) = blocks.last().expect("selected blocks are nonempty");

            let after = last_before
                .checked_add(last.node_size())
                .ok_or_else(position_overflow)?;

            let added_positions = blocks
                .len()
                .checked_mul(2)
                .and_then(|size| size.checked_add(2))
                .ok_or_else(position_overflow)?;

            let mut items = Vec::with_capacity(blocks.len());

            for (_, paragraph) in &blocks {
                items.push(schema.list_item_node(paragraph)?);
            }

            let list =
                schema
                    .list_node(kind, &Fragment::from(items))
                    .map_err(|error| match error {
                        DocumentError::InvalidDocument(message) => {
                            DocumentError::TransformFailed(message)
                        }
                        error => error,
                    })?;

            let expected_size = after
                .checked_sub(before)
                .and_then(|size| size.checked_add(added_positions))
                .ok_or_else(position_overflow)?;

            if list.node_size() != expected_size {
                return Err(DocumentError::TransformFailed(
                    "list wrapping must preserve paragraph content positions".to_owned(),
                ));
            }

            // Compute both endpoints before mutating the candidate.
            let mapped = map_wrapped_selection(selection, &blocks, before, after, added_positions)?;

            self.apply_steps(&[Step::Replace(ReplaceStep {
                span: Span {
                    from: before,
                    to: after,
                },
                slice: Slice::new(Fragment::from(vec![list]), 0, 0),
                structure: false,
            })])?;

            Ok(mapped)
        })
    }

    pub(in crate::document) fn convert_list_to_bullet(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextSelection, DocumentError> {
        self.change_list(selection, ListChange::Bullet)
    }

    pub(in crate::document) fn convert_list_to_ordered(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextSelection, DocumentError> {
        self.change_list(selection, ListChange::Ordered)
    }

    pub fn set_list_order(
        &mut self,
        selection: TextSelection,
        order: u32,
    ) -> Result<TextSelection, DocumentError> {
        self.change_list(selection, ListChange::Order(order))
    }

    fn change_list(
        &mut self,
        selection: TextSelection,
        change: ListChange,
    ) -> Result<TextSelection, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let candidate = Document::from_parts(Arc::clone(&schema), self.transform.doc.clone());

            candidate.validate_selection(selection)?;

            let source = selected_supported_list(&self.transform.doc, selection)?;

            let target = change.target_kind(source.kind)?;

            if target == source.kind {
                return Ok(selection);
            }

            let replacement = schema
                .rebuild_list_node(source.node, target)
                .map_err(|error| match error {
                    DocumentError::InvalidDocument(message) => {
                        DocumentError::TransformFailed(message)
                    }
                    error => error,
                })?;

            if replacement.node_size() != source.node.node_size() {
                return Err(DocumentError::TransformFailed(
                    "list conversion must preserve document positions".to_owned(),
                ));
            }

            let before = source.before;
            let after = before
                .checked_add(source.node.node_size())
                .ok_or_else(position_overflow)?;

            self.apply_steps(&[Step::Replace(ReplaceStep {
                span: Span {
                    from: before,
                    to: after,
                },
                slice: Slice::new(Fragment::from(vec![replacement]), 0, 0),
                structure: false,
            })])?;

            Ok(selection)
        })
    }

    pub(in crate::document) fn lift_list_items(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextSelection, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let candidate = Document::from_parts(Arc::clone(&schema), self.transform.doc.clone());

            candidate.validate_selection(selection)?;

            // This command rebuilds the surrounding list segments, so
            // validate the whole supported list before preparing changes.
            let source = selected_supported_list(&self.transform.doc, selection)?;

            let selected = selected_list_items(
                &self.transform.doc,
                selection.from().utf16_offset(),
                selection.to().utf16_offset(),
            )?;

            let first = selected.first().expect("selected list items are nonempty");

            let last = selected.last().expect("selected list items are nonempty");

            let start_index = first.index;
            let end_index = last.index + 1;
            let item_count = source.node.child_count();

            let original_items = source.node.content().ok_or_else(|| {
                DocumentError::InvalidDocument("list content is missing".to_owned())
            })?;

            let build_segment = |kind, content: &Fragment<_>| {
                schema
                    .rebuild_list_with_content(source.node, kind, content)
                    .map_err(|error| match error {
                        DocumentError::InvalidDocument(message) => {
                            DocumentError::TransformFailed(message)
                        }
                        error => error,
                    })
            };

            let mut replacement_nodes = Vec::new();
            let mut new_content_starts = Vec::with_capacity(item_count);
            let mut output_before = source.before;

            if start_index != 0 {
                let prefix_content = original_items.cut_by_index(0, start_index);

                let prefix = build_segment(source.kind, &prefix_content)?;

                append_list_content_starts(&prefix, output_before, &mut new_content_starts)?;

                output_before = output_before
                    .checked_add(prefix.node_size())
                    .ok_or_else(position_overflow)?;

                replacement_nodes.push(prefix);
            }

            for item in &selected {
                let paragraph = item.paragraph.clone();

                new_content_starts
                    .push(output_before.checked_add(1).ok_or_else(position_overflow)?);

                output_before = output_before
                    .checked_add(paragraph.node_size())
                    .ok_or_else(position_overflow)?;

                replacement_nodes.push(paragraph);
            }

            if end_index < item_count {
                let suffix_kind = match source.kind {
                    ListKind::Bullet => ListKind::Bullet,
                    ListKind::Ordered { order } => {
                        let order = u32::try_from(end_index)
                            .ok()
                            .and_then(|index| order.checked_add(index))
                            .ok_or_else(|| {
                                DocumentError::TransformFailed(
                                    "remaining list numbering exceeds 4294967295".to_owned(),
                                )
                            })?;

                        ListKind::Ordered { order }
                    }
                };

                let suffix_content = original_items.cut_by_index(end_index, item_count);

                let suffix = build_segment(suffix_kind, &suffix_content)?;

                append_list_content_starts(&suffix, output_before, &mut new_content_starts)?;

                replacement_nodes.push(suffix);
            }

            if new_content_starts.len() != item_count {
                return Err(DocumentError::TransformFailed(
                    "list lifting must map every original paragraph".to_owned(),
                ));
            }

            let replacement = Fragment::from(replacement_nodes);

            // With at least one lifted item, removing item/list boundaries
            // cannot increase the total size for this supported shape.
            let removed_positions = source
                .node
                .node_size()
                .checked_sub(replacement.size())
                .ok_or_else(|| {
                    DocumentError::TransformFailed(
                        "list lifting produced an unexpected replacement size".to_owned(),
                    )
                })?;

            let before = source.before;
            let after = before
                .checked_add(source.node.node_size())
                .ok_or_else(position_overflow)?;

            let mut mappings = Vec::with_capacity(item_count);
            let mut item_before = before.checked_add(1).ok_or_else(position_overflow)?;

            for (index, new_start) in new_content_starts.into_iter().enumerate() {
                let item = source.node.maybe_child(index).ok_or_else(|| {
                    DocumentError::InvalidDocument("original list item is missing".to_owned())
                })?;

                let paragraph = item.maybe_child(0).ok_or_else(|| {
                    DocumentError::InvalidDocument("original list paragraph is missing".to_owned())
                })?;

                let start = item_before.checked_add(2).ok_or_else(position_overflow)?;

                let end = start
                    .checked_add(paragraph.content_size())
                    .ok_or_else(position_overflow)?;

                mappings.push((start, end, new_start));

                item_before = item_before
                    .checked_add(item.node_size())
                    .ok_or_else(position_overflow)?;
            }

            let mapped =
                map_lifted_selection(selection, before, after, removed_positions, &mappings)?;

            self.apply_steps(&[Step::Replace(ReplaceStep {
                span: Span {
                    from: before,
                    to: after,
                },
                slice: Slice::new(replacement, 0, 0),
                structure: false,
            })])?;

            Ok(mapped)
        })
    }

    /// Splits both the paragraph and its list item at a validated cursor.
    ///
    /// Returns the right paragraph's structural content start.
    pub(in crate::document) fn split_list_item(
        &mut self,
        position: Position,
    ) -> Result<Position, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let candidate = Document::from_parts(Arc::clone(&schema), self.transform.doc.clone());

            candidate.validate_selection(TextSelection::cursor(position))?;

            self.split_list_item_at_text_boundary(position)
        })
    }

    /// Splits a candidate at a known Unicode scalar boundary.
    ///
    /// Internal text replacement may temporarily place this boundary
    /// inside a newly formed grapheme. Callers must derive the position
    /// from validated source positions and inserted Rust strings.
    ///
    /// This is not an entry point for unvalidated user cursors.
    pub(super) fn split_list_item_at_text_boundary(
        &mut self,
        position: Position,
    ) -> Result<Position, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let offset = self.validate_position(position)?;

            let source =
                selected_supported_list(&self.transform.doc, TextSelection::cursor(position))?;

            let expected_count = source
                .node
                .child_count()
                .checked_add(1)
                .ok_or_else(position_overflow)?;

            let list_before = source.before;

            let cursor = offset
                .checked_add(4)
                .map(Position::from_utf16_offset)
                .ok_or_else(position_overflow)?;

            let mut prepared = Transform::<Dyn>::new(self.transform.doc.clone());

            prepared
                .split(offset, Some(2), None)
                .map_err(list_step_error)?;

            validate_prepared_list_change(&prepared, list_before, expected_count)?;

            self.apply_steps(&prepared.steps)?;

            Ok(cursor)
        })
    }

    /// Joins two adjacent single-paragraph items in one supported list.
    ///
    /// The position is the boundary between the items, not a text cursor.
    /// Returns the original left paragraph's content end in the joined
    /// document. The editor remains responsible for grapheme snapping.
    pub(crate) fn join_list_items(
        &mut self,
        boundary: Position,
    ) -> Result<Position, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let offset = boundary.utf16_offset();

            let left_end = offset
                .checked_sub(2)
                .ok_or(DocumentError::InvalidPosition { position: offset })?;

            let right_start = offset.checked_add(2).ok_or_else(position_overflow)?;

            let left = ListItemSource::resolve(&self.transform.doc, left_end)?;

            let right = ListItemSource::resolve(&self.transform.doc, right_start)?;

            if left.list.before != right.list.before
                || left.index.checked_add(1) != Some(right.index)
                || left.content_end() != left_end
                || right.content_start() != right_start
                || right.before != offset
                || left.before.checked_add(left.item.node_size()) != Some(offset)
            {
                return Err(DocumentError::TransformFailed(
                    "joining list items requires an adjacent item boundary".to_owned(),
                ));
            }

            let source = selected_supported_list(
                &self.transform.doc,
                TextSelection::new(
                    Position::from_utf16_offset(left_end),
                    Position::from_utf16_offset(right_start),
                ),
            )?;

            let list_before = source.before;

            let expected_count = source
                .node
                .child_count()
                .checked_sub(1)
                .ok_or_else(position_overflow)?;

            if can_join::<Dyn>(&self.transform.doc, offset) != Some(true) {
                return Err(DocumentError::TransformFailed(
                    "list items cannot be joined at this boundary".to_owned(),
                ));
            }

            let mut prepared = Transform::<Dyn>::new(self.transform.doc.clone());

            prepared.join(offset, Some(2));

            validate_prepared_list_change(&prepared, list_before, expected_count)?;

            self.apply_steps(&prepared.steps)?;

            Ok(Position::from_utf16_offset(left_end))
        })
    }

    /// Creates a bullet list from selected root paragraphs, or converts
    /// the current supported list to a bullet list.
    ///
    /// Returns the mapped directional selection. Mixed containers,
    /// nested lists, and multi-block items are not supported.
    pub fn set_bullet_list(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextSelection, DocumentError> {
        self.set_list_kind(selection, ListKind::Bullet)
    }

    /// Creates an ordered list starting at one, or converts the current
    /// supported list to an ordered list.
    ///
    /// An existing ordered list retains its starting number.
    /// Returns the mapped directional selection.
    pub fn set_ordered_list(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextSelection, DocumentError> {
        self.set_list_kind(selection, ListKind::Ordered { order: 1 })
    }

    /// Lifts selected contiguous items into root paragraphs.
    ///
    /// Unselected list segments remain lists. A remaining ordered suffix
    /// retains the original displayed numbering.
    pub fn remove_list(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextSelection, DocumentError> {
        self.lift_list_items(selection)
    }

    fn set_list_kind(
        &mut self,
        selection: TextSelection,
        kind: ListKind,
    ) -> Result<TextSelection, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let candidate = Document::from_parts(Arc::clone(&schema), self.transform.doc.clone());

            candidate.validate_selection(selection)?;

            let source =
                TextBlockSource::resolve(&self.transform.doc, selection.from().utf16_offset())?;

            // Choose by the actual candidate structure, not by retrying
            // another command after a failed transform.
            if source.depth == 1 {
                return self.wrap_in_list(selection, kind);
            }

            match kind {
                ListKind::Bullet => self.convert_list_to_bullet(selection),
                ListKind::Ordered { .. } => self.convert_list_to_ordered(selection),
            }
        })
    }

    /// Joins a root paragraph into the preceding list's final item.
    ///
    /// The position is the root boundary between the list and paragraph.
    /// None means this boundary is not applicable and appends no steps.
    ///
    /// Returns the structural text junction. The editor performs its
    /// normal grapheme snapping before committing the candidate.
    pub(crate) fn join_list_with_following_paragraph(
        &mut self,
        boundary: Position,
    ) -> Result<Option<Position>, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
               let offset = boundary.utf16_offset();

               let resolved =
                   ResolvedPos::<Dyn>::resolve(&self.transform.doc, offset)
                       .map_err(|_| DocumentError::InvalidPosition {
                           position: offset,
                       })?;

               if resolved.depth != 0 {
                   return Ok(None);
               }

               let index = resolved.index(0);

               let left = index
                   .checked_sub(1)
                   .and_then(|index| self.transform.doc.maybe_child(index));

               let right = self.transform.doc.maybe_child(index);

               let (Some(left), Some(right)) = (left, right) else {
                   return Ok(None);
               };

               if !matches!(
                   left.r#type().name(),
                   "bullet_list" | "ordered_list"
               ) || right.r#type().name() != "paragraph"
               {
                   return Ok(None);
               }

               if right.is_atom() || right.r#type().is_isolating() {
                   return Err(DocumentError::TransformFailed(
                       "joining a paragraph into a list requires a non-atomic, non-isolating paragraph"
                           .to_owned(),
                   ));
               }

               right.check().map_err(DocumentError::InvalidDocument)?;

               // A supported final item closes paragraph, item, and list
               // after its content end.
               let junction = offset
                   .checked_sub(3)
                   .ok_or_else(position_overflow)?;

               let cursor = Position::from_utf16_offset(junction);

               let source = selected_supported_list(
                   &self.transform.doc,
                   TextSelection::cursor(cursor),
               )?;

               let last =
                   ListItemSource::resolve(&self.transform.doc, junction)?;

               if source.before.checked_add(source.node.node_size())
                   != Some(offset)
                   || last.content_end() != junction
                   || last.index.checked_add(1)
                       != Some(source.node.child_count())
               {
                   return Err(DocumentError::TransformFailed(
                       "joining requires the final item of the preceding root list"
                           .to_owned(),
                   ));
               }

               let right_content = right.content().ok_or_else(|| {
                   DocumentError::TransformFailed(
                       "the following paragraph has no content fragment"
                           .to_owned(),
                   )
               })?;

               let merged_paragraph = last.paragraph.copy(|content| {
                   content.clone().append(right_content.clone())
               });

               let merged_item = last.item.copy(|_| {
                   Fragment::from(vec![merged_paragraph])
               });

               let mut children = (0..source.node.child_count())
                   .map(|index| {
                       source.node.maybe_child(index).cloned().ok_or_else(
                           || {
                               DocumentError::TransformFailed(
                                   "list item is missing".to_owned(),
                               )
                           },
                       )
                   })
                   .collect::<Result<Vec<_>, DocumentError>>()?;

               let final_item = children.last_mut().ok_or_else(|| {
                   DocumentError::TransformFailed(
                       "joining requires a nonempty list".to_owned(),
                   )
               })?;

               *final_item = merged_item;

               let replacement = schema.rebuild_list_with_content(
                   source.node,
                   source.kind,
                   &Fragment::from(children),
               )?;

               let original_size = source
                   .node
                   .node_size()
                   .checked_add(right.node_size())
                   .ok_or_else(position_overflow)?;

               // Removing the root paragraph removes exactly its two
               // boundary tokens; all inline content remains.
               if replacement.node_size().checked_add(2)
                   != Some(original_size)
               {
                   return Err(DocumentError::TransformFailed(
                       "joining a paragraph into a list produced an unexpected size"
                           .to_owned(),
                   ));
               }

               let before = source.before;
               let after = offset
                   .checked_add(right.node_size())
                   .ok_or_else(position_overflow)?;

               self.apply_steps(&[Step::Replace(ReplaceStep {
                   span: Span {
                       from: before,
                       to: after,
                   },
                   slice: Slice::new(
                       Fragment::from(vec![replacement]),
                       0,
                       0,
                   ),
                   structure: false,
               })])?;

               Ok(Some(cursor))
           })
    }

    /// Deletes an editable text range from the current candidate.
    ///
    /// Same-list cross-item deletion retains the first item's prefix
    /// and the last item's suffix in the first item.
    ///
    /// Unlike formatting ranges, an endpoint at the next item's content
    /// start participates in the structural replacement.
    pub(crate) fn delete_text_range(
        &mut self,
        from: Position,
        to: Position,
    ) -> Result<(), DocumentError> {
        if from > to {
            return Err(DocumentError::TransformFailed(
                "text range start is after range end".to_owned(),
            ));
        }

        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let candidate = Document::from_parts(Arc::clone(&schema), self.transform.doc.clone());

            let selection = TextSelection::new(from, to);

            candidate.ensure_text_edit_allowed(selection)?;

            if from == to {
                return Ok(());
            }

            let from_offset = from.utf16_offset();
            let to_offset = to.utf16_offset();

            let source = TextBlockSource::resolve(&self.transform.doc, from_offset)?;

            if source.depth != 3 {
                self.delete_range(from, to)?;
                return Ok(());
            }

            let first = ListItemSource::resolve(&self.transform.doc, from_offset)?;

            let end_block = TextBlockSource::resolve(&self.transform.doc, to_offset)?;

            if end_block.depth == 1 {
                // The candidate capability check above guarantees that this
                // is the ordinary paragraph immediately after the list.
                let prefix = first
                    .paragraph
                    .content()
                    .ok_or_else(|| {
                        DocumentError::TransformFailed(
                            "first paragraph has no content fragment".to_owned(),
                        )
                    })?
                    .cut(..from_offset - first.content_start());

                let suffix = end_block
                    .node
                    .content()
                    .ok_or_else(|| {
                        DocumentError::TransformFailed(
                            "last paragraph has no content fragment".to_owned(),
                        )
                    })?
                    .cut(to_offset - end_block.content_start()..);

                let merged_paragraph = first.paragraph.copy(|_| prefix.append(suffix));

                let merged_item = first.item.copy(|_| Fragment::from(vec![merged_paragraph]));

                let items = first.list.node.content().ok_or_else(|| {
                    DocumentError::TransformFailed("list has no content fragment".to_owned())
                })?;

                let content = items
                    .cut_by_index(0, first.index)
                    .append(Fragment::from(vec![merged_item]));

                let replacement =
                    schema.rebuild_list_with_content(first.list.node, first.list.kind, &content)?;

                let before = first.list.before;

                let after = end_block
                    .content_start()
                    .checked_sub(1)
                    .and_then(|before| before.checked_add(end_block.node.node_size()))
                    .ok_or_else(position_overflow)?;

                self.apply_steps(&[Step::Replace(ReplaceStep {
                    span: Span {
                        from: before,
                        to: after,
                    },
                    slice: Slice::new(Fragment::from(vec![replacement]), 0, 0),
                    structure: false,
                })])?;

                return Ok(());
            }

            let last = ListItemSource::resolve(&self.transform.doc, to_offset)?;

            if first.before == last.before {
                self.delete_range(from, to)?;
                return Ok(());
            }

            let list = selected_supported_list(&self.transform.doc, selection)?;

            let first_content = first.paragraph.content().ok_or_else(|| {
                DocumentError::TransformFailed("first paragraph has no content fragment".to_owned())
            })?;

            let last_content = last.paragraph.content().ok_or_else(|| {
                DocumentError::TransformFailed("last paragraph has no content fragment".to_owned())
            })?;

            let prefix_end = from_offset - first.content_start();
            let suffix_start = to_offset - last.content_start();

            let merged_content = first_content
                .cut(..prefix_end)
                .append(last_content.cut(suffix_start..));

            let merged_paragraph = first.paragraph.copy(|_| merged_content);

            let merged_item = first.item.copy(|_| Fragment::from(vec![merged_paragraph]));

            let items = list.node.content().ok_or_else(|| {
                DocumentError::TransformFailed("list has no content fragment".to_owned())
            })?;

            let replacement_content = items
                .cut_by_index(0, first.index)
                .append(Fragment::from(vec![merged_item]))
                .append(items.cut_by_index(last.index + 1, list.node.child_count()));

            let replacement =
                schema.rebuild_list_with_content(list.node, list.kind, &replacement_content)?;

            let before = list.before;

            let after = before
                .checked_add(list.node.node_size())
                .ok_or_else(position_overflow)?;

            self.apply_steps(&[Step::Replace(ReplaceStep {
                span: Span {
                    from: before,
                    to: after,
                },
                slice: Slice::new(Fragment::from(vec![replacement]), 0, 0),
                structure: false,
            })])?;

            Ok(())
        })
    }
}

/// Validates the selection's list and every item affected by a whole-list
/// conversion. This is intentionally broader than a local item query.
///
/// Call inside the current candidate's schema scope.
fn selected_supported_list(
    root: &DynamicNode,
    selection: TextSelection,
) -> Result<ListSource<'_>, DocumentError> {
    let first = ListItemSource::resolve(root, selection.from().utf16_offset())?;

    let last = ListItemSource::resolve(root, selection.to().utf16_offset())?;

    if first.list.before != last.list.before {
        return Err(DocumentError::TransformFailed(
            "list conversion must stay within one list".to_owned(),
        ));
    }

    let list = first.list;
    let mut item_before = list.before + 1;

    for index in 0..list.node.child_count() {
        let item = list
            .node
            .maybe_child(index)
            .ok_or_else(|| DocumentError::InvalidDocument("list item is missing".to_owned()))?;

        let content_start = item_before.checked_add(2).ok_or_else(position_overflow)?;

        ListItemSource::resolve(root, content_start)?;

        item_before = item_before
            .checked_add(item.node_size())
            .ok_or_else(position_overflow)?;
    }

    Ok(list)
}

fn ensure_wrappable_paragraph(paragraph: &DynamicNode) -> Result<(), DocumentError> {
    if paragraph.r#type().name() != "paragraph"
        || !paragraph.is_textblock()
        || paragraph.is_atom()
        || paragraph.r#type().is_isolating()
    {
        return Err(DocumentError::TransformFailed(
            "list wrapping currently requires root-level paragraphs".to_owned(),
        ));
    }

    paragraph.check().map_err(DocumentError::InvalidDocument)?;

    Ok(())
}

fn map_wrapped_selection(
    selection: TextSelection,
    blocks: &[(usize, DynamicNode)],
    before: usize,
    after: usize,
    added_positions: usize,
) -> Result<TextSelection, DocumentError> {
    let map_position = |position: Position| {
        let offset = position.utf16_offset();

        let shift = if offset <= before {
            0
        } else if offset >= after {
            added_positions
        } else {
            let index = blocks
                .iter()
                .position(|(block_before, block)| {
                    let start = block_before + 1;
                    let end = start + block.content_size();

                    start <= offset && offset <= end
                })
                .ok_or(DocumentError::InvalidPosition { position: offset })?;

            index
                .checked_mul(2)
                .and_then(|shift| shift.checked_add(2))
                .ok_or_else(position_overflow)?
        };

        offset
            .checked_add(shift)
            .map(Position::from_utf16_offset)
            .ok_or_else(position_overflow)
    };

    Ok(TextSelection::new(
        map_position(selection.anchor())?,
        map_position(selection.head())?,
    ))
}

fn position_overflow() -> DocumentError {
    DocumentError::TransformFailed(
        "list wrapping exceeds the supported document position range".to_owned(),
    )
}

fn append_list_content_starts(
    list: &DynamicNode,
    before: usize,
    starts: &mut Vec<usize>,
) -> Result<(), DocumentError> {
    let mut item_before = before.checked_add(1).ok_or_else(position_overflow)?;

    for index in 0..list.child_count() {
        let item = list.maybe_child(index).ok_or_else(|| {
            DocumentError::InvalidDocument("rebuilt list item is missing".to_owned())
        })?;

        starts.push(item_before.checked_add(2).ok_or_else(position_overflow)?);

        item_before = item_before
            .checked_add(item.node_size())
            .ok_or_else(position_overflow)?;
    }

    Ok(())
}

fn map_lifted_selection(
    selection: TextSelection,
    before: usize,
    after: usize,
    removed_positions: usize,
    mappings: &[(usize, usize, usize)],
) -> Result<TextSelection, DocumentError> {
    let map_position = |position: Position| {
        let offset = position.utf16_offset();

        let mapped = if offset <= before {
            offset
        } else if offset >= after {
            offset
                .checked_sub(removed_positions)
                .ok_or_else(position_overflow)?
        } else {
            let &(start, _, new_start) = mappings
                .iter()
                .find(|&&(start, end, _)| start <= offset && offset <= end)
                .ok_or(DocumentError::InvalidPosition { position: offset })?;

            new_start
                .checked_add(offset - start)
                .ok_or_else(position_overflow)?
        };

        Ok(Position::from_utf16_offset(mapped))
    };

    Ok(TextSelection::new(
        map_position(selection.anchor())?,
        map_position(selection.head())?,
    ))
}

fn list_step_error(error: TransformStepError) -> DocumentError {
    match error {
        TransformStepError::ApplyFailed(message) => DocumentError::TransformFailed(message),
    }
}

/// Checks the prepared document before any steps are appended to the
/// caller's transaction.
fn validate_prepared_list_change(
    prepared: &Transform<Dyn>,
    list_before: usize,
    expected_count: usize,
) -> Result<(), DocumentError> {
    if prepared.steps.is_empty() {
        return Err(DocumentError::TransformFailed(
            "list transformation did not produce any steps".to_owned(),
        ));
    }

    prepared
        .doc
        .check()
        .map_err(DocumentError::InvalidDocument)?;

    let first_content_start = list_before.checked_add(3).ok_or_else(position_overflow)?;

    // Resolving the first item also validates the ordered list's complete
    // displayed numbering range through ordered_list_order.
    let first =
        ListItemSource::resolve(&prepared.doc, first_content_start).map_err(
            |error| match error {
                DocumentError::InvalidDocument(message) => DocumentError::TransformFailed(message),
                error => error,
            },
        )?;

    if first.list.before != list_before || first.list.node.child_count() != expected_count {
        return Err(DocumentError::TransformFailed(
            "list transformation produced an unexpected item count".to_owned(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    fn paragraph(text: &str) -> Value {
        if text.is_empty() {
            json!({"type": "paragraph"})
        } else {
            json!({
                "type": "paragraph",
                "content": [{"type": "text", "text": text}]
            })
        }
    }

    fn document(children: Vec<Value>) -> Document {
        Document::from_json(
            &json!({
                "type": "doc",
                "content": children
            })
            .to_string(),
        )
        .expect("valid document")
    }

    fn document_json(document: &Document) -> Value {
        serde_json::from_str(&document.to_json().expect("serialize document")).expect("valid JSON")
    }

    fn list(kind: ListKind, paragraphs: Vec<Value>) -> Value {
        let items: Vec<Value> = paragraphs
            .into_iter()
            .map(|paragraph| {
                json!({
                    "type": "list_item",
                    "content": [paragraph]
                })
            })
            .collect();

        match kind {
            ListKind::Bullet => json!({
                "type": "bullet_list",
                "content": items
            }),
            ListKind::Ordered { order } => json!({
                "type": "ordered_list",
                "attrs": {"order": order},
                "content": items
            }),
        }
    }

    #[test]
    fn wrapping_preserves_rich_content_direction_and_inverse_history() {
        for kind in [ListKind::Bullet, ListKind::Ordered { order: 7 }] {
            for reverse in [false, true] {
                let rich = json!({
                    "type": "paragraph",
                    "content": [
                        {
                            "type": "text",
                            "text": "😀",
                            "marks": [{"type": "strong"}]
                        },
                        {"type": "hard_break"},
                        {
                            "type": "text",
                            "text": "A",
                            "marks": [{"type": "em"}]
                        }
                    ]
                });

                let original = document(vec![
                    paragraph("P"),
                    rich.clone(),
                    paragraph("B"),
                    paragraph("Z"),
                ]);

                let selection = if reverse {
                    TextSelection::new(position(11), position(4))
                } else {
                    TextSelection::new(position(4), position(11))
                };

                let mut transaction = original.transaction();

                let mapped = transaction
                    .wrap_in_list(selection, kind)
                    .expect("wrap paragraphs");

                let expected_selection = if reverse {
                    TextSelection::new(position(15), position(6))
                } else {
                    TextSelection::new(position(6), position(15))
                };

                assert_eq!(mapped, expected_selection);

                let (wrapped, change) = transaction.finish().into_parts();
                let change = change.expect("structural history");

                wrapped
                    .validate_selection(mapped)
                    .expect("mapped text selection");

                assert_eq!(
                    document_json(&wrapped),
                    json!({
                        "type": "doc",
                        "content": [
                            paragraph("P"),
                            list(kind, vec![rich, paragraph("B")]),
                            paragraph("Z")
                        ]
                    }),
                );

                let restored = change.apply_inverse(&wrapped).expect("apply inverse");

                assert_eq!(document_json(&restored), document_json(&original),);

                let replayed = change.apply_forward(&restored).expect("apply forward");

                assert_eq!(document_json(&replayed), document_json(&wrapped),);
            }
        }
    }

    #[test]
    fn cursor_wrapping_keeps_an_empty_paragraph_inside_one_item() {
        for kind in [ListKind::Bullet, ListKind::Ordered { order: u32::MAX }] {
            let original = document(vec![paragraph("")]);
            let mut transaction = original.transaction();

            let mapped = transaction
                .wrap_in_list(TextSelection::cursor(position(1)), kind)
                .expect("wrap empty paragraph");

            assert_eq!(mapped, TextSelection::cursor(position(3)),);

            let wrapped = transaction.commit();

            assert_eq!(
                document_json(&wrapped),
                json!({
                    "type": "doc",
                    "content": [list(kind, vec![paragraph("")])]
                }),
            );
        }
    }

    #[test]
    fn range_ending_at_next_paragraph_start_excludes_that_paragraph() {
        let original = document(vec![paragraph("A"), paragraph("B"), paragraph("C")]);

        let mut transaction = original.transaction();

        let mapped = transaction
            .wrap_in_list(
                TextSelection::new(position(1), position(4)),
                ListKind::Bullet,
            )
            .expect("wrap only first paragraph");

        assert_eq!(mapped, TextSelection::new(position(3), position(8)),);

        assert_eq!(
            document_json(&transaction.commit()),
            json!({
                "type": "doc",
                "content": [
                    list(ListKind::Bullet, vec![paragraph("A")]),
                    paragraph("B"),
                    paragraph("C")
                ]
            }),
        );
    }

    #[test]
    fn unsupported_later_blocks_leave_the_transaction_unchanged() {
        for (unsupported, end) in [
            (
                json!({
                    "type": "heading",
                    "attrs": {"level": 2},
                    "content": [{"type": "text", "text": "B"}]
                }),
                5,
            ),
            (
                json!({
                    "type": "code_block",
                    "content": [{"type": "text", "text": "B"}]
                }),
                5,
            ),
            (
                json!({
                    "type": "blockquote",
                    "content": [paragraph("B")]
                }),
                6,
            ),
            (list(ListKind::Bullet, vec![paragraph("B")]), 7),
        ] {
            let original = document(vec![paragraph("A"), unsupported]);

            let mut transaction = original.transaction();

            assert!(
                transaction
                    .wrap_in_list(
                        TextSelection::new(position(1), position(end)),
                        ListKind::Bullet,
                    )
                    .is_err()
            );

            assert!(transaction.transform.steps.is_empty());

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }
    }

    #[test]
    fn invalid_order_and_numbering_overflow_do_not_append_steps() {
        for (order, paragraphs, end) in [
            (0, vec![paragraph("A")], 2),
            (u32::MAX, vec![paragraph("A"), paragraph("B")], 5),
        ] {
            let original = document(paragraphs);
            let mut transaction = original.transaction();

            assert!(matches!(
                transaction.wrap_in_list(
                    TextSelection::new(position(1), position(end)),
                    ListKind::Ordered { order },
                ),
                Err(DocumentError::TransformFailed(_)),
            ));

            assert!(transaction.transform.steps.is_empty());

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }
    }

    #[test]
    fn invalid_grapheme_endpoints_are_rejected_before_wrapping() {
        let original = document(vec![paragraph("😀")]);
        let mut transaction = original.transaction();

        assert!(
            transaction
                .wrap_in_list(TextSelection::cursor(position(2)), ListKind::Bullet,)
                .is_err()
        );

        assert!(transaction.transform.steps.is_empty());

        assert_eq!(
            document_json(&transaction.commit()),
            document_json(&original),
        );
    }

    #[test]
    fn list_conversion_preserves_items_direction_and_inverse_history() {
        for reverse in [false, true] {
            let original = document(vec![
                list(ListKind::Bullet, vec![paragraph("A"), paragraph("B")]),
                paragraph("Z"),
            ]);

            let selection = if reverse {
                TextSelection::new(position(9), position(3))
            } else {
                TextSelection::new(position(3), position(9))
            };

            let mut transaction = original.transaction();

            assert_eq!(
                transaction
                    .convert_list_to_ordered(selection)
                    .expect("convert to ordered"),
                selection,
            );

            let (converted, change) = transaction.finish().into_parts();
            let change = change.expect("conversion history");

            assert_eq!(
                document_json(&converted),
                json!({
                    "type": "doc",
                    "content": [
                        list(
                            ListKind::Ordered { order: 1 },
                            vec![paragraph("A"), paragraph("B")],
                        ),
                        paragraph("Z")
                    ]
                }),
            );

            converted
                .validate_selection(selection)
                .expect("unchanged text positions");

            let restored = change
                .apply_inverse(&converted)
                .expect("inverse conversion");

            assert_eq!(document_json(&restored), document_json(&original),);

            assert_eq!(
                document_json(&change.apply_forward(&restored).expect("forward conversion")),
                document_json(&converted),
            );

            let mut transaction = converted.transaction();

            assert_eq!(
                transaction
                    .convert_list_to_bullet(selection)
                    .expect("convert back to bullet"),
                selection,
            );

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }
    }

    #[test]
    fn converting_one_item_changes_the_whole_list() {
        let original = document(vec![list(
            ListKind::Ordered { order: 7 },
            vec![paragraph("A"), paragraph("B")],
        )]);

        let selection = TextSelection::cursor(position(8));
        let mut transaction = original.transaction();

        assert_eq!(
            transaction
                .convert_list_to_bullet(selection)
                .expect("convert whole list"),
            selection,
        );

        assert_eq!(
            document_json(&transaction.commit()),
            json!({
                "type": "doc",
                "content": [
                    list(
                        ListKind::Bullet,
                        vec![paragraph("A"), paragraph("B")],
                    )
                ]
            }),
        );
    }

    #[test]
    fn matching_list_settings_do_not_append_steps_or_reset_order() {
        let selection = TextSelection::cursor(position(3));

        let original = document(vec![list(
            ListKind::Ordered { order: 7 },
            vec![paragraph("A"), paragraph("B")],
        )]);

        let mut transaction = original.transaction();

        assert_eq!(
            transaction
                .convert_list_to_ordered(selection)
                .expect("keep existing ordered list"),
            selection,
        );

        transaction
            .set_list_order(selection, 7)
            .expect("keep existing order");

        assert!(transaction.transform.steps.is_empty());

        let result = transaction.finish();

        assert!(!result.has_document_change());
        assert_eq!(document_json(result.document()), document_json(&original),);

        let original = document(vec![list(ListKind::Bullet, vec![paragraph("A")])]);

        let mut transaction = original.transaction();

        transaction
            .convert_list_to_bullet(selection)
            .expect("keep existing bullet list");

        assert!(transaction.transform.steps.is_empty());
        assert!(!transaction.finish().has_document_change());
    }

    #[test]
    fn changing_list_order_preserves_positions_and_has_inverse_history() {
        let original = document(vec![list(
            ListKind::Ordered { order: 3 },
            vec![paragraph("A"), paragraph("B")],
        )]);

        let selection = TextSelection::new(position(9), position(3));

        let mut transaction = original.transaction();

        assert_eq!(
            transaction
                .set_list_order(selection, 10)
                .expect("change order"),
            selection,
        );

        let (changed, change) = transaction.finish().into_parts();
        let change = change.expect("attribute history");

        assert_eq!(
            document_json(&changed),
            json!({
                "type": "doc",
                "content": [
                    list(
                        ListKind::Ordered { order: 10 },
                        vec![paragraph("A"), paragraph("B")],
                    )
                ]
            }),
        );

        assert_eq!(
            document_json(
                &change
                    .apply_inverse(&changed)
                    .expect("restore original order")
            ),
            document_json(&original),
        );

        assert_eq!(
            document_json(
                &change
                    .apply_forward(&original)
                    .expect("replay changed order")
            ),
            document_json(&changed),
        );
    }

    #[test]
    fn invalid_order_changes_leave_the_candidate_unchanged() {
        for (kind, order) in [
            (ListKind::Bullet, 2),
            (ListKind::Ordered { order: 3 }, 0),
            (ListKind::Ordered { order: 3 }, u32::MAX),
        ] {
            let original = document(vec![list(kind, vec![paragraph("A"), paragraph("B")])]);

            let mut transaction = original.transaction();

            assert!(matches!(
                transaction.set_list_order(TextSelection::cursor(position(3)), order,),
                Err(DocumentError::TransformFailed(_)),
            ));

            assert!(transaction.transform.steps.is_empty());

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }
    }

    #[test]
    fn list_conversion_rejects_cross_container_selections() {
        let original = document(vec![
            list(ListKind::Bullet, vec![paragraph("A")]),
            list(ListKind::Bullet, vec![paragraph("B")]),
            paragraph("Z"),
        ]);

        for selection in [
            TextSelection::new(position(3), position(10)),
            TextSelection::new(position(10), position(3)),
            TextSelection::new(position(3), position(15)),
        ] {
            let mut transaction = original.transaction();

            assert!(transaction.convert_list_to_ordered(selection).is_err());

            assert!(transaction.transform.steps.is_empty());

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }
    }

    #[test]
    fn whole_list_conversion_checks_unselected_items_before_no_op() {
        let original = document(vec![json!({
            "type": "bullet_list",
            "content": [
                {
                    "type": "list_item",
                    "content": [paragraph("A")]
                },
                {
                    "type": "list_item",
                    "content": [
                        paragraph("B"),
                        paragraph("C")
                    ]
                }
            ]
        })]);

        let selection = TextSelection::cursor(position(3));

        for ordered in [false, true] {
            let mut transaction = original.transaction();

            let result = if ordered {
                transaction.convert_list_to_ordered(selection)
            } else {
                transaction.convert_list_to_bullet(selection)
            };

            assert!(result.is_err());
            assert!(transaction.transform.steps.is_empty());

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }
    }

    #[test]
    fn whole_list_conversion_includes_an_empty_final_item() {
        let original = document(vec![list(
            ListKind::Bullet,
            vec![paragraph("A"), paragraph("")],
        )]);

        let mut transaction = original.transaction();

        transaction
            .convert_list_to_ordered(TextSelection::cursor(position(3)))
            .expect("convert list with empty final item");

        assert_eq!(
            document_json(&transaction.commit()),
            json!({
                "type": "doc",
                "content": [
                    list(
                        ListKind::Ordered { order: 1 },
                        vec![paragraph("A"), paragraph("")],
                    )
                ]
            }),
        );
    }

    #[test]
    fn lifting_items_preserves_segments_numbering_direction_and_history() {
        for kind in [ListKind::Bullet, ListKind::Ordered { order: 3 }] {
            for reverse in [false, true] {
                for (start_index, end_index, from, to, mapped_from, mapped_to) in [
                    (0, 1, 6, 7, 4, 5),
                    (1, 2, 11, 12, 11, 12),
                    (2, 3, 16, 17, 16, 17),
                    (0, 2, 6, 12, 4, 8),
                    (1, 3, 11, 17, 11, 15),
                    (0, 3, 6, 17, 4, 11),
                ] {
                    let paragraphs = [paragraph("A"), paragraph("B"), paragraph("C")];

                    let original = document(vec![
                        paragraph("P"),
                        list(kind, paragraphs.to_vec()),
                        paragraph("Z"),
                    ]);

                    let selection = if reverse {
                        TextSelection::new(position(to), position(from))
                    } else {
                        TextSelection::new(position(from), position(to))
                    };

                    let expected_selection = if reverse {
                        TextSelection::new(position(mapped_to), position(mapped_from))
                    } else {
                        TextSelection::new(position(mapped_from), position(mapped_to))
                    };

                    let mut expected = vec![paragraph("P")];

                    if start_index != 0 {
                        expected.push(list(kind, paragraphs[..start_index].to_vec()));
                    }

                    expected.extend_from_slice(&paragraphs[start_index..end_index]);

                    if end_index != paragraphs.len() {
                        let suffix_kind = match kind {
                            ListKind::Bullet => ListKind::Bullet,
                            ListKind::Ordered { order } => ListKind::Ordered {
                                order: order
                                    + u32::try_from(end_index).expect(
                                        "small test
 index",
                                    ),
                            },
                        };

                        expected.push(list(suffix_kind, paragraphs[end_index..].to_vec()));
                    }

                    expected.push(paragraph("Z"));

                    let mut transaction = original.transaction();

                    let mapped = transaction
                        .lift_list_items(selection)
                        .expect("lift selected items");

                    assert_eq!(mapped, expected_selection);

                    let (lifted, change) = transaction.finish().into_parts();

                    let change = change.expect("lifting history");

                    assert_eq!(
                        document_json(&lifted),
                        json!({
                            "type": "doc",
                            "content": expected
                        }),
                    );

                    lifted
                        .validate_selection(mapped)
                        .expect("valid mapped selection");

                    let restored = change
                        .apply_inverse(&lifted)
                        .expect("restore original list");

                    assert_eq!(document_json(&restored), document_json(&original),);

                    assert_eq!(
                        document_json(&change.apply_forward(&restored).expect("replay lifting")),
                        document_json(&lifted),
                    );
                }
            }
        }
    }

    #[test]
    fn lifting_excludes_the_ending_item_but_maps_its_text_endpoint() {
        for reverse in [false, true] {
            let original = document(vec![
                paragraph("P"),
                list(
                    ListKind::Ordered { order: 3 },
                    vec![paragraph("A"), paragraph("B"), paragraph("C")],
                ),
                paragraph("Z"),
            ]);

            let selection = if reverse {
                TextSelection::new(position(11), position(6))
            } else {
                TextSelection::new(position(6), position(11))
            };

            let expected_selection = if reverse {
                TextSelection::new(position(9), position(4))
            } else {
                TextSelection::new(position(4), position(9))
            };

            let mut transaction = original.transaction();

            assert_eq!(
                transaction
                    .lift_list_items(selection)
                    .expect("lift only the first item"),
                expected_selection,
            );

            assert_eq!(
                document_json(&transaction.commit()),
                json!({
                    "type": "doc",
                    "content": [
                        paragraph("P"),
                        paragraph("A"),
                        list(
                            ListKind::Ordered { order: 4 },
                            vec![paragraph("B"), paragraph("C")],
                        ),
                        paragraph("Z")
                    ]
                }),
            );
        }
    }

    #[test]
    fn lifting_an_empty_middle_item_preserves_both_lists() {
        let original = document(vec![list(
            ListKind::Ordered { order: 3 },
            vec![paragraph("A"), paragraph(""), paragraph("C")],
        )]);

        let selection = TextSelection::cursor(position(8));
        let mut transaction = original.transaction();

        let mapped = transaction
            .lift_list_items(selection)
            .expect("lift empty middle item");

        assert_eq!(mapped, TextSelection::cursor(position(8)),);

        assert_eq!(
            document_json(&transaction.commit()),
            json!({
                "type": "doc",
                "content": [
                    list(
                        ListKind::Ordered { order: 3 },
                        vec![paragraph("A")],
                    ),
                    paragraph(""),
                    list(
                        ListKind::Ordered { order: 5 },
                        vec![paragraph("C")],
                    )
                ]
            }),
        );

        let original = document(vec![list(
            ListKind::Ordered { order: u32::MAX },
            vec![paragraph("")],
        )]);

        let mut transaction = original.transaction();

        assert_eq!(
            transaction
                .lift_list_items(TextSelection::cursor(position(3)),)
                .expect("lift the only empty item"),
            TextSelection::cursor(position(1)),
        );

        assert_eq!(
            document_json(&transaction.commit()),
            json!({
                "type": "doc",
                "content": [paragraph("")]
            }),
        );
    }

    #[test]
    fn lifting_preserves_unicode_marks_and_hard_breaks() {
        let rich = json!({
            "type": "paragraph",
            "content": [
                {
                    "type": "text",
                    "text": "😀",
                    "marks": [{"type": "strong"}]
                },
                {"type": "hard_break"},
                {
                    "type": "text",
                    "text": "A",
                    "marks": [{"type": "em"}]
                }
            ]
        });

        let original = document(vec![list(ListKind::Bullet, vec![rich.clone()])]);

        let mut transaction = original.transaction();

        assert_eq!(
            transaction
                .lift_list_items(TextSelection::new(position(7), position(3)),)
                .expect("lift rich paragraph"),
            TextSelection::new(position(5), position(1)),
        );

        assert_eq!(
            document_json(&transaction.commit()),
            json!({
                "type": "doc",
                "content": [rich]
            }),
        );
    }

    #[test]
    fn lifting_rejects_cross_container_selections_without_steps() {
        let original = document(vec![
            list(ListKind::Bullet, vec![paragraph("A")]),
            list(ListKind::Bullet, vec![paragraph("B")]),
            paragraph("Z"),
        ]);

        for selection in [
            TextSelection::new(position(3), position(10)),
            TextSelection::new(position(10), position(3)),
            TextSelection::new(position(3), position(15)),
        ] {
            let mut transaction = original.transaction();

            assert!(transaction.lift_list_items(selection).is_err());

            assert!(transaction.transform.steps.is_empty());

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }
    }

    #[test]
    fn lifting_rejects_unsupported_remaining_items_without_steps() {
        let original = document(vec![json!({
            "type": "ordered_list",
            "attrs": {"order": 3},
            "content": [
                {
                    "type": "list_item",
                    "content": [paragraph("A")]
                },
                {
                    "type": "list_item",
                    "content": [
                        paragraph("B"),
                        paragraph("C")
                    ]
                }
            ]
        })]);

        let mut transaction = original.transaction();

        assert!(
            transaction
                .lift_list_items(TextSelection::cursor(position(3)),)
                .is_err()
        );

        assert!(transaction.transform.steps.is_empty());

        assert_eq!(
            document_json(&transaction.commit()),
            document_json(&original),
        );
    }

    #[test]
    fn splitting_items_returns_right_content_start_and_preserves_history() {
        for kind in [ListKind::Bullet, ListKind::Ordered { order: 7 }] {
            for (offset, left, right, cursor) in
                [(3, "", "😀A", 7), (5, "😀", "A", 9), (6, "😀A", "", 10)]
            {
                let original = document(vec![list(kind, vec![paragraph("😀A")]), paragraph("Z")]);

                let mut transaction = original.transaction();

                let actual = transaction
                    .split_list_item(position(offset))
                    .expect("split list item");

                assert_eq!(actual, position(cursor));

                let (split, change) = transaction.finish().into_parts();

                let change = change.expect("split history");

                split
                    .validate_selection(TextSelection::cursor(actual))
                    .expect("right content start");

                assert_eq!(
                    document_json(&split),
                    json!({
                        "type": "doc",
                        "content": [
                            list(
                                kind,
                                vec![
                                    paragraph(left),
                                    paragraph(right),
                                ],
                            ),
                            paragraph("Z")
                        ]
                    }),
                );

                let restored = change.apply_inverse(&split).expect("undo split");

                assert_eq!(document_json(&restored), document_json(&original),);

                assert_eq!(
                    document_json(&change.apply_forward(&restored).expect("redo split")),
                    document_json(&split),
                );
            }
        }
    }

    #[test]
    fn splitting_items_preserves_marks_and_hard_breaks() {
        let left = json!({
            "type": "paragraph",
            "content": [{
                "type": "text",
                "text": "😀",
                "marks": [{"type": "strong"}]
            }]
        });

        let right = json!({
            "type": "paragraph",
            "content": [
                {"type": "hard_break"},
                {
                    "type": "text",
                    "text": "A",
                    "marks": [{"type": "em"}]
                }
            ]
        });

        let rich = json!({
            "type": "paragraph",
            "content": [
                {
                    "type": "text",
                    "text": "😀",
                    "marks": [{"type": "strong"}]
                },
                {"type": "hard_break"},
                {
                    "type": "text",
                    "text": "A",
                    "marks": [{"type": "em"}]
                }
            ]
        });

        let original = document(vec![list(ListKind::Bullet, vec![rich])]);

        let mut transaction = original.transaction();

        assert_eq!(
            transaction
                .split_list_item(position(5))
                .expect("split before hard break"),
            position(9),
        );

        assert_eq!(
            document_json(&transaction.commit()),
            json!({
                "type": "doc",
                "content": [
                    list(ListKind::Bullet, vec![left, right])
                ]
            }),
        );
    }

    #[test]
    fn joining_items_returns_the_junction_and_preserves_history() {
        for kind in [ListKind::Bullet, ListKind::Ordered { order: 7 }] {
            for (left, right) in [("A", "B"), ("", "B"), ("A", ""), ("", ""), ("😀", "B")] {
                let left_size = left.encode_utf16().count();

                let boundary = 5 + left_size;
                let junction = 3 + left_size;

                let original = document(vec![
                    list(kind, vec![paragraph(left), paragraph(right)]),
                    paragraph("Z"),
                ]);

                let mut transaction = original.transaction();

                let actual = transaction
                    .join_list_items(position(boundary))
                    .expect("join list items");

                assert_eq!(actual, position(junction));

                let (joined, change) = transaction.finish().into_parts();

                let change = change.expect("join history");

                assert_eq!(
                    document_json(&joined),
                    json!({
                                              "type": "doc",
                                              "content": [
                                                  list(
                                                      kind,

                    vec![paragraph(&format!("{left}{right}"))],
                                                  ),
                                                  paragraph("Z")
                                              ]
                                          }),
                );

                let restored = change.apply_inverse(&joined).expect("undo join");

                assert_eq!(document_json(&restored), document_json(&original),);

                assert_eq!(
                    document_json(&change.apply_forward(&restored).expect("redo join")),
                    document_json(&joined),
                );
            }
        }
    }

    #[test]
    fn item_join_returns_a_structural_junction_without_grapheme_snapping() {
        let original = document(vec![list(
            ListKind::Bullet,
            vec![paragraph("a"), paragraph("\u{0301}")],
        )]);

        let mut transaction = original.transaction();

        let cursor = transaction
            .join_list_items(position(6))
            .expect("join across combining character");

        assert_eq!(cursor, position(4));

        let joined = transaction.commit();

        assert_eq!(
            document_json(&joined),
            json!({
                "type": "doc",
                "content": [
                    list(
                        ListKind::Bullet,
                        vec![paragraph("a\u{0301}")],
                    )
                ]
            }),
        );

        // Joining creates one grapheme across the old boundary. The
        // higher-level editor dispatch must perform its normal snapping.
        assert!(
            joined
                .validate_selection(TextSelection::cursor(cursor))
                .is_err()
        );
    }

    #[test]
    fn failed_item_splits_do_not_append_steps() {
        for (kind, text, cursor) in [
            (ListKind::Bullet, "😀", 4),
            (ListKind::Ordered { order: u32::MAX }, "A", 3),
        ] {
            let original = document(vec![list(kind, vec![paragraph(text)])]);

            let mut transaction = original.transaction();

            assert!(transaction.split_list_item(position(cursor)).is_err());

            assert!(transaction.transform.steps.is_empty());

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }

        let original = document(vec![list(
            ListKind::Ordered {
                order: u32::MAX - 1,
            },
            vec![paragraph("A")],
        )]);

        let mut transaction = original.transaction();

        transaction
            .split_list_item(position(3))
            .expect("last displayed number still fits");

        assert_eq!(
            document_json(&transaction.commit()),
            json!({
                "type": "doc",
                "content": [
                    list(
                        ListKind::Ordered {
                            order: u32::MAX - 1,
                        },
                        vec![paragraph(""), paragraph("A")],
                    )
                ]
            }),
        );
    }

    #[test]
    fn item_join_rejects_invalid_and_cross_list_boundaries() {
        let original = document(vec![
            list(ListKind::Bullet, vec![paragraph("A")]),
            list(ListKind::Bullet, vec![paragraph("B")]),
        ]);

        for boundary in [0, 3, 7, 100] {
            let mut transaction = original.transaction();

            assert!(transaction.join_list_items(position(boundary)).is_err());

            assert!(transaction.transform.steps.is_empty());

            assert_eq!(
                document_json(&transaction.commit()),
                document_json(&original),
            );
        }

        let original = document(vec![json!({
            "type": "bullet_list",
            "content": [
                {
                    "type": "list_item",
                    "content": [paragraph("A")]
                },
                {
                    "type": "list_item",
                    "content": [paragraph("B")]
                },
                {
                    "type": "list_item",
                    "content": [
                        paragraph("C"),
                        paragraph("D")
                    ]
                }
            ]
        })]);

        let mut transaction = original.transaction();

        assert!(transaction.join_list_items(position(6)).is_err());

        assert!(transaction.transform.steps.is_empty());

        assert_eq!(
            document_json(&transaction.commit()),
            document_json(&original),
        );
    }
}
