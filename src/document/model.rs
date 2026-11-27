use crate::document::{
    ContainerView, DocumentError, Mark, ParagraphView, Position, TextBlockKind, TextSelection,
    container::ListView,
    list::{
        ListItemContext, ListItemRelation, ListItemSource, ensure_supported_item,
        list_item_relation,
    },
    schema::DocumentSchema,
    structure::{TextBlockRelation, text_block_relation},
    text_block::{TextBlockSource, ensure_editable_range, inline_kind_at, text_blocks},
    transaction::Transaction,
    view::{MarkedRange, append_text_run},
};
use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Mark as ProseMirrorMark, Node, NodeType, ResolvedPos},
};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

pub struct Document {
    schema: Arc<DocumentSchema>,
    node: DynamicNode,
}

impl Document {
    pub fn empty() -> Result<Self, DocumentError> {
        let schema = Arc::new(DocumentSchema::new()?);
        let value = serde_json::json!({
            "type": "doc",
            "content": [
                { "type": "paragraph" }
            ]
        });
        let node: DynamicNode = schema.parse_node(&value)?;
        Ok(Self { schema, node })
    }

    pub fn text(&self) -> String {
        self.schema.scope(|| self.node.text_content())
    }

    pub fn from_json(json: &str) -> Result<Self, DocumentError> {
        let value: serde_json::Value = serde_json::from_str(json)
            .map_err(|error| DocumentError::InvalidDocument(error.to_string()))?;

        if value.get("type").and_then(serde_json::Value::as_str) != Some("doc") {
            return Err(DocumentError::InvalidDocument(
                "the root node must be doc".to_owned(),
            ));
        }

        let schema = Arc::new(DocumentSchema::new()?);
        let node = schema.parse_node(&value)?;

        Ok(Self { schema, node })
    }

    pub fn to_json(&self) -> Result<String, DocumentError> {
        self.schema.scope(|| {
            serde_json::to_string(&self.node)
                .map_err(|error| DocumentError::SerializationFailed(error.to_string()))
        })
    }

    pub fn transaction(&self) -> Transaction {
        Transaction::new(Arc::clone(&self.schema), self.node.clone())
    }
    pub(crate) fn from_parts(schema: Arc<DocumentSchema>, node: DynamicNode) -> Self {
        Self { schema, node }
    }

    pub(crate) fn initial_selection(&self) -> Result<TextSelection, DocumentError> {
        self.schema.scope(|| {
            let blocks = text_blocks(&self.node)?;

            let first = blocks.first().ok_or_else(|| {
                DocumentError::InvalidDocument("document contains no text block".to_owned())
            })?;

            Ok(TextSelection::cursor(Position::from_utf16_offset(
                first.content_start(),
            )))
        })
    }
    pub(crate) fn validate_selection(&self, selection: TextSelection) -> Result<(), DocumentError> {
        self.schema.scope(|| {
            for position in [selection.anchor(), selection.head()] {
                let offset = position.utf16_offset();

                let resolved = ResolvedPos::<Dyn>::resolve(&self.node, offset)
                    .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

                if !resolved.parent().inline_content() {
                    return Err(DocumentError::InvalidPosition { position: offset });
                }

                let content_start = resolved.start(resolved.depth);
                let local_offset = offset - content_start;

                let text = Self::navigation_text(resolved.parent())?;

                let mut boundary = 0;
                let mut valid = local_offset == 0;

                for grapheme in text.graphemes(true) {
                    boundary += grapheme.encode_utf16().count();

                    if boundary == local_offset {
                        valid = true;
                        break;
                    }

                    if boundary > local_offset {
                        break;
                    }
                }

                if !valid {
                    return Err(DocumentError::InvalidPosition { position: offset });
                }
            }

            Ok(())
        })
    }
    pub(crate) fn marks_at(&self, position: Position) -> Result<Vec<Mark>, DocumentError> {
        self.schema.scope(|| {
            let offset = position.utf16_offset();

            let resolved = ResolvedPos::<Dyn>::resolve(&self.node, offset)
                .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

            if !resolved.parent().inline_content() {
                return Err(DocumentError::InvalidPosition { position: offset });
            }

            let marks = resolved.marks();

            marks
                .iter()
                .map(|mark| self.schema.public_mark(mark))
                .collect()
        })
    }

    pub(crate) fn normalize_marks(&self, marks: &[Mark]) -> Result<Vec<Mark>, DocumentError> {
        self.schema.scope(|| {
            let set = self.schema.mark_set(marks)?;

            set.iter()
                .map(|mark| self.schema.public_mark(mark))
                .collect()
        })
    }

    pub(crate) fn range_has_mark(
        &self,
        selection: TextSelection,
        mark: &Mark,
    ) -> Result<bool, DocumentError> {
        self.validate_selection(selection)?;

        if selection.is_empty() {
            return Ok(false);
        }

        self.schema.scope(|| {
            let dynamic_mark = self.schema.mark(mark)?;
            let mark_type = dynamic_mark.r#type();

            let from = selection.from().utf16_offset();
            let to = selection.to().utf16_offset();

            let mut found_inline = false;
            let mut all_marked = true;

            self.node.nodes_between(
                from,
                to,
                &mut |node, position, parent, _index| {
                    if !all_marked {
                        return false;
                    }

                    if !node.is_inline() {
                        return true;
                    }

                    // Only inspect inline nodes that overlap the selected range.
                    if position >= to || position + node.node_size() <= from {
                        return false;
                    }

                    let Some(parent) = parent else {
                        return false;
                    };

                    if !parent.r#type().allows_mark_type(mark_type) {
                        return false;
                    }

                    found_inline = true;

                    if !node
                        .marks()
                        .is_some_and(|marks| marks.contains(&dynamic_mark))
                    {
                        all_marked = false;
                    }

                    false
                },
                0,
            );

            Ok(found_inline && all_marked)
        })
    }

    pub(crate) fn previous_cursor_position(
        &self,
        position: Position,
    ) -> Result<Option<Position>, DocumentError> {
        self.adjacent_cursor_position(position, false)
    }

    pub(crate) fn next_cursor_position(
        &self,
        position: Position,
    ) -> Result<Option<Position>, DocumentError> {
        self.adjacent_cursor_position(position, true)
    }

    fn adjacent_cursor_position(
        &self,
        position: Position,
        forward: bool,
    ) -> Result<Option<Position>, DocumentError> {
        self.validate_selection(TextSelection::cursor(position))?;

        let current = position.utf16_offset();

        self.schema.scope(|| {
            let mut adjacent: Option<usize> = None;

            let mut consider = |candidate: usize| {
                if forward {
                    if candidate > current && adjacent.is_none_or(|previous| candidate < previous) {
                        adjacent = Some(candidate);
                    }
                } else if candidate < current
                    && adjacent.is_none_or(|previous| candidate > previous)
                {
                    adjacent = Some(candidate);
                }
            };
            for source in text_blocks(&self.node)? {
                inline_kind_at(&self.node, source.content_start())?;

                let text = Self::navigation_text(source.node)?;
                let content_start = source.content_start();
                let mut utf16_offset = 0;

                // An empty text block still has one valid cursor position.
                consider(content_start);

                for grapheme in text.graphemes(true) {
                    utf16_offset += grapheme.encode_utf16().count();
                    consider(content_start + utf16_offset);
                }
            }

            Ok(adjacent.map(Position::from_utf16_offset))
        })
    }

    pub(crate) fn cursor_at_paragraph_boundary(
        &self,
        position: Position,
        forward: bool,
    ) -> Result<bool, DocumentError> {
        let offset = position.utf16_offset();

        self.schema.scope(|| {
            let source = TextBlockSource::resolve(&self.node, offset)?;

            inline_kind_at(&self.node, offset)?;

            let boundary = if forward {
                source.content_end()
            } else {
                source.content_start()
            };

            Ok(offset == boundary)
        })
    }

    fn navigation_text(block: &DynamicNode) -> Result<String, DocumentError> {
        let mut text = String::new();

        for index in 0..block.child_count() {
            let inline = block.maybe_child(index).ok_or_else(|| {
                DocumentError::InvalidDocument("text block child is missing".to_owned())
            })?;

            if inline.is_text() {
                text.push_str(&inline.text_content());
            } else if inline.is_leaf() && inline.is_inline() && inline.node_size() == 1 {
                // The current schema's only inline leaf is hard_break.
                text.push('\n');
            } else {
                return Err(DocumentError::InvalidDocument(
                    "cursor navigation encountered unsupported inline content".to_owned(),
                ));
            }
        }

        Ok(text)
    }

    pub(crate) fn snap_cursor_forward(
        &self,
        position: Position,
    ) -> Result<Position, DocumentError> {
        let offset = position.utf16_offset();

        self.schema.scope(|| {
            let resolved = ResolvedPos::<Dyn>::resolve(&self.node, offset)
                .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

            if !resolved.parent().inline_content() {
                return Err(DocumentError::InvalidPosition { position: offset });
            }

            let content_start = resolved.start(resolved.depth);
            let local_offset = offset - content_start;

            if local_offset == 0 {
                return Ok(position);
            }

            let text = Self::navigation_text(resolved.parent())?;
            let mut boundary = 0;

            for grapheme in text.graphemes(true) {
                boundary += grapheme.encode_utf16().count();

                if boundary >= local_offset {
                    return Ok(Position::from_utf16_offset(content_start + boundary));
                }
            }

            Err(DocumentError::InvalidPosition { position: offset })
        })
    }

    fn paragraph_text_runs(
        &self,
        block: &DynamicNode,
    ) -> Result<(String, Vec<MarkedRange>), DocumentError> {
        let mut text = String::new();
        let mut runs = Vec::new();

        for index in 0..block.child_count() {
            let inline = block.maybe_child(index).ok_or_else(|| {
                DocumentError::InvalidDocument("text block child is missing".to_owned())
            })?;

            let start = text.len();

            if inline.is_text() {
                text.push_str(&inline.text_content());
            } else if inline.is_leaf() && inline.is_inline() && inline.node_size() == 1 {
                // The current schema's only inline leaf is hard_break.
                text.push('\n');
            } else {
                return Err(DocumentError::InvalidDocument(
                    "paragraph projection encountered unsupported inline content".to_owned(),
                ));
            }

            let marks = inline
                .marks()
                .into_iter()
                .flat_map(|marks| marks.iter())
                .map(|mark| self.schema.public_mark(mark))
                .collect::<Result<Vec<_>, DocumentError>>()?;

            append_text_run(&mut runs, start..text.len(), &marks);
        }

        Ok((text, runs))
    }

    pub(crate) fn paragraph_views(&self) -> Result<Vec<ParagraphView>, DocumentError> {
        self.schema.scope(|| {
            let blocks = text_blocks(&self.node)?;
            let mut views = Vec::with_capacity(blocks.len());

            let mut current_quote: Option<Arc<ContainerView>> = None;
            let mut current_list: Option<Arc<ListView>> = None;

            for source in blocks {
                let (kind, container) = if source.depth == 3 {
                    let item = ListItemSource::resolve(&self.node, source.content_start())?;

                    let list_range =
                        item.list.before..item.list.before + item.list.node.node_size();

                    let needs_list = current_list.as_ref().is_none_or(|list| {
                        list.range() != &list_range || list.kind() != item.list.kind
                    });

                    if needs_list {
                        current_list = Some(Arc::new(ListView::new(
                            item.list.kind,
                            list_range,
                            item.list.node.child_count(),
                        )));
                    }

                    let list = Arc::clone(
                        current_list
                            .as_ref()
                            .expect("current list metadata was created"),
                    );

                    let item_range = item.before..item.before + item.item.node_size();

                    current_quote = None;

                    (
                        TextBlockKind::Paragraph,
                        Some(Arc::new(ContainerView::in_list(
                            item_range, item.index, list,
                        ))),
                    )
                } else {
                    let context = source.editing_context()?;
                    current_list = None;

                    let container = if let Some(before) = context.blockquote {
                        let range = before..before + source.parent.node_size();

                        if current_quote
                            .as_ref()
                            .is_none_or(|container| container.range() != &range)
                        {
                            current_quote = Some(Arc::new(ContainerView::blockquote(range)));
                        }

                        current_quote.clone()
                    } else {
                        current_quote = None;
                        None
                    };

                    (context.kind, container)
                };

                let (text, runs) = self.paragraph_text_runs(source.node)?;

                let mut view = ParagraphView::with_runs(
                    Position::from_utf16_offset(source.content_start()),
                    text,
                    runs,
                    kind,
                );

                if let Some(container) = container {
                    view = view.with_container(container);
                }

                views.push(view);
            }

            Ok(views)
        })
    }

    pub(crate) fn ensure_text_edit_allowed(
        &self,
        selection: TextSelection,
    ) -> Result<(), DocumentError> {
        self.validate_selection(selection)?;

        let first = self.list_item_context(selection.from())?;
        let last = self.list_item_context(selection.to())?;

        match (first, last) {
            (Some(_), Some(_)) => self.schema.scope(|| {
                let from = selection.from().utf16_offset();
                let to = selection.to().utf16_offset();

                match list_item_relation(&self.node, from, to)? {
                    ListItemRelation::SameItem => Ok(()),
                    ListItemRelation::SiblingItems => {
                        let first = ListItemSource::resolve(&self.node, from)?;

                        // A structural replacement validates the complete
                        // list, including unselected remaining items.
                        for index in 0..first.list.node.child_count() {
                            let item = first.list.node.maybe_child(index).ok_or_else(|| {
                                DocumentError::InvalidDocument("list item is missing".to_owned())
                            })?;

                            ensure_supported_item(item)?;
                        }

                        Ok(())
                    }
                    ListItemRelation::DifferentLists => Err(DocumentError::TransformFailed(
                        "text replacement across different lists is not supported".to_owned(),
                    )),
                }
            }),
            (None, None) => self.schema.scope(|| {
                ensure_editable_range(
                    &self.node,
                    selection.from().utf16_offset(),
                    selection.to().utf16_offset(),
                )
            }),

            (Some(_), None) => self.schema.scope(|| {
                let first = ListItemSource::resolve(&self.node, selection.from().utf16_offset())?;

                let last = TextBlockSource::resolve(&self.node, selection.to().utf16_offset())?;

                let list_end = first
                    .list
                    .before
                    .checked_add(first.list.node.node_size())
                    .ok_or_else(|| {
                        DocumentError::TransformFailed("list boundary position overflow".to_owned())
                    })?;

                if last.depth != 1
                    || last.node.r#type().name() != "paragraph"
                    || last.content_start().checked_sub(1) != Some(list_end)
                {
                    return Err(DocumentError::TransformFailed(
                        "replacement must end in the paragraph immediately after the list"
                            .to_owned(),
                    ));
                }

                if last.node.is_atom() || last.node.r#type().is_isolating() {
                    return Err(DocumentError::TransformFailed(
                        "replacement requires a non-atomic, non-isolating paragraph".to_owned(),
                    ));
                }

                last.node.check().map_err(DocumentError::InvalidDocument)?;

                for index in 0..first.list.node.child_count() {
                    let item = first.list.node.maybe_child(index).ok_or_else(|| {
                        DocumentError::InvalidDocument("list item is missing".to_owned())
                    })?;

                    ensure_supported_item(item)?;
                }

                Ok(())
            }),
            _ => Err(DocumentError::TransformFailed(
                "text replacement across list and non-list containers is not supported".to_owned(),
            )),
        }
    }

    pub(crate) fn full_selection(&self) -> Result<TextSelection, DocumentError> {
        let selection = self.schema.scope(|| {
            let blocks = text_blocks(&self.node)?;

            let first = blocks.first().ok_or_else(|| {
                DocumentError::InvalidDocument("document contains no selectable content".to_owned())
            })?;

            let last = blocks
                .last()
                .expect("a first text block must also have a last block");

            Ok(TextSelection::new(
                Position::from_utf16_offset(first.content_start()),
                Position::from_utf16_offset(last.content_end()),
            ))
        })?;

        self.validate_selection(selection)?;

        Ok(selection)
    }

    pub(crate) fn selection_text(&self, selection: TextSelection) -> Result<String, DocumentError> {
        self.validate_selection(selection)?;

        if selection.is_empty() {
            return Ok(String::new());
        }

        let from = selection.from().utf16_offset();
        let to = selection.to().utf16_offset();

        let mut parts = Vec::new();

        for view in self.paragraph_views()? {
            let start = view.start().utf16_offset();
            let length = view.text().encode_utf16().count();
            let end = start + length;

            if to < start || from > end {
                continue;
            }

            let local_from = from.max(start) - start;
            let local_to = to.min(end) - start;

            let units: Vec<u16> = view
                .text()
                .encode_utf16()
                .skip(local_from)
                .take(local_to - local_from)
                .collect();

            let text = String::from_utf16(&units).map_err(|_| {
                DocumentError::InvalidDocument(
                    "selected text contains an invalid UTF-16 boundary".to_owned(),
                )
            })?;

            parts.push(text);
        }

        Ok(parts.join("\n"))
    }

    pub(crate) fn adjacent_word_position(
        &self,
        position: Position,
        forward: bool,
    ) -> Result<Option<Position>, DocumentError> {
        if self.cursor_at_paragraph_boundary(position, forward)? {
            return if forward {
                self.next_cursor_position(position)
            } else {
                self.previous_cursor_position(position)
            };
        }

        self.schema.scope(|| {
            let offset = position.utf16_offset();

            let resolved = ResolvedPos::<Dyn>::resolve(&self.node, offset)
                .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

            let content_start = resolved.start(resolved.depth);
            let local_offset = offset - content_start;
            let text = Self::navigation_text(resolved.parent())?;

            let mut byte = 0;
            let mut utf16_offset = 0;

            for character in text.chars() {
                if utf16_offset >= local_offset {
                    break;
                }

                byte += character.len_utf8();
                utf16_offset += character.len_utf16();
            }

            let target_byte = if forward {
                text[byte..]
                    .split_word_bound_indices()
                    .find(|(_, segment)| !segment.trim().is_empty())
                    .map(|(index, segment)| byte + index + segment.len())
                    .unwrap_or(text.len())
            } else {
                text[..byte]
                    .split_word_bound_indices()
                    .rfind(|(_, segment)| !segment.trim().is_empty())
                    .map(|(index, _)| index)
                    .unwrap_or(0)
            };

            // Word boundaries must not produce a cursor inside a grapheme.
            let mut boundaries = text
                .grapheme_indices(true)
                .map(|(index, _)| index)
                .chain(std::iter::once(text.len()));

            let target_byte = if forward {
                boundaries.find(|&index| index >= target_byte)
            } else {
                boundaries.take_while(|&index| index <= target_byte).last()
            }
            .ok_or_else(|| {
                DocumentError::InvalidDocument(
                    "word navigation found no valid grapheme boundary".to_owned(),
                )
            })?;

            let target_offset = text[..target_byte].encode_utf16().count();

            Ok(Some(Position::from_utf16_offset(
                content_start + target_offset,
            )))
        })
    }

    pub(crate) fn composition_paragraph_views(
        &self,
        selection: TextSelection,
        preedit: &str,
        cursor_byte: Option<usize>,
        stored_marks: Option<&[Mark]>,
    ) -> Result<Vec<ParagraphView>, DocumentError> {
        self.ensure_composition_text_allowed(selection, preedit)?;

        let mut views = self.paragraph_views()?;

        let contains = |view: &ParagraphView, position: Position| {
            let start = view.start().utf16_offset();
            let end = start + view.text().encode_utf16().count();
            let offset = position.utf16_offset();

            start <= offset && offset <= end
        };

        let first = views
            .iter()
            .position(|view| contains(view, selection.from()))
            .ok_or_else(|| {
                DocumentError::InvalidDocument("composition start paragraph is missing".to_owned())
            })?;

        let last = views
            .iter()
            .position(|view| contains(view, selection.to()))
            .ok_or_else(|| {
                DocumentError::InvalidDocument("composition end paragraph is missing".to_owned())
            })?;

        let list_projection = if let Some(first_item) = views[first]
            .container()
            .and_then(|container| container.list_item())
        {
            let last_item = views[last]
                .container()
                .and_then(|container| container.list_item())
                .ok_or_else(|| {
                    DocumentError::InvalidDocument(
                        "list composition end item is missing".to_owned(),
                    )
                })?;

            if first_item.list().range() != last_item.list().range() {
                return Err(DocumentError::InvalidDocument(
                    "composition must stay within one list".to_owned(),
                ));
            }

            let removed_items = last_item.index() - first_item.index();

            Some((
                first_item.list().kind(),
                first_item.list().range().clone(),
                first_item.range().start..last_item.range().end,
                first_item.list().item_count() - removed_items,
            ))
        } else {
            None
        };

        if list_projection.is_none() {
            let container = views[first].container();

            if views[first..=last]
                .iter()
                .any(|view| view.container() != container)
            {
                return Err(DocumentError::InvalidDocument(
                    "composition across blockquote boundaries is not supported yet".to_owned(),
                ));
            }
        }

        let inherited_marks;

        let preedit_marks = match stored_marks {
            Some(marks) => marks,
            None => {
                inherited_marks = self.marks_at(selection.from())?;

                &inherited_marks
            }
        };

        let preedit_marks = self.normalize_marks(preedit_marks)?;

        let composed = if list_projection.is_some() {
            ParagraphView::compose_list(
                &views[first],
                &views[last],
                selection,
                preedit,
                cursor_byte,
                &preedit_marks,
            )?
        } else {
            vec![ParagraphView::compose(
                &views[first],
                &views[last],
                selection,
                preedit,
                cursor_byte,
                &preedit_marks,
            )?]
        };

        let replacement_end = first + composed.len();
        let additional_items = composed.len() - 1;

        views.splice(first..=last, composed);

        if let Some((kind, source_range, replacement_range, projected_count)) = list_projection {
            let list = Arc::new(ListView::new(
                kind,
                source_range.clone(),
                projected_count + additional_items,
            ));
            let mut projected_index = 0;

            views = views
                .into_iter()
                .enumerate()
                .map(|(view_index, view)| {
                    let item_range = view
                        .container()
                        .and_then(|container| container.list_item())
                        .filter(|item| item.list().range() == &source_range)
                        .map(|item| item.range().clone());

                    let Some(item_range) = item_range else {
                        return view;
                    };

                    let range = if first <= view_index && view_index < replacement_end {
                        replacement_range.clone()
                    } else {
                        item_range
                    };

                    let container = Arc::new(ContainerView::in_list(
                        range,
                        projected_index,
                        Arc::clone(&list),
                    ));

                    projected_index += 1;

                    view.with_container(container)
                })
                .collect();
        }

        Ok(views)
    }

    pub(crate) fn ensure_inline_formatting_allowed(
        &self,
        selection: TextSelection,
    ) -> Result<(), DocumentError> {
        self.validate_selection(selection)?;

        self.schema.scope(|| {
            super::text_block::ensure_inline_formatting_allowed(
                &self.node,
                selection.from().utf16_offset(),
                selection.to().utf16_offset(),
            )
        })
    }

    pub(crate) fn same_text_container(
        &self,
        left: Position,
        right: Position,
    ) -> Result<bool, DocumentError> {
        self.schema.scope(|| {
            let relation =
                text_block_relation(&self.node, left.utf16_offset(), right.utf16_offset())?;

            Ok(matches!(
                relation,
                TextBlockRelation::SameBlock | TextBlockRelation::SiblingBlocks
            ))
        })
    }

    /// Keeps quoted composition preview and commit on the same support boundary.
    ///
    /// Top-level mixed-kind composition retains its existing behavior.
    pub(crate) fn ensure_composition_allowed(
        &self,
        selection: TextSelection,
    ) -> Result<(), DocumentError> {
        self.validate_selection(selection)?;
        let first_list = self.list_item_context(selection.from())?;

        let last_list = self.list_item_context(selection.to())?;

        if first_list.is_some() || last_list.is_some() {
            if first_list.is_some() != last_list.is_some() {
                return Err(DocumentError::TransformFailed(
                    "composition across list and non-list containers is not supported yet"
                        .to_owned(),
                ));
            }

            self.ensure_text_edit_allowed(selection)?;
            return self.schema.scope(|| {
                let first = ListItemSource::resolve(&self.node, selection.from().utf16_offset())?;

                // Preview and commit require the complete projected list
                // to stay within the currently supported item shape.
                for index in 0..first.list.node.child_count() {
                    let item = first.list.node.maybe_child(index).ok_or_else(|| {
                        DocumentError::InvalidDocument("list item is missing".to_owned())
                    })?;

                    ensure_supported_item(item)?;
                }

                Ok(())
            });
        }
        if selection.is_empty() {
            self.schema.scope(|| {
                TextBlockSource::resolve(&self.node, selection.head().utf16_offset())?
                    .editing_context()
                    .map(|_| ())
            })?;

            return Ok(());
        }

        let from = selection.from().utf16_offset();
        let to = selection.to().utf16_offset();

        self.schema.scope(|| {
               let first = TextBlockSource::resolve(&self.node, from)?
                   .editing_context()?;

               let last = TextBlockSource::resolve(&self.node, to)?
                   .editing_context()?;

               if first.blockquote.is_none() && last.blockquote.is_none() {
                   return Ok(());
               }

               if first.blockquote != last.blockquote {
                   return Err(DocumentError::InvalidDocument(
                       "composition across blockquote boundaries is not supported yet"
                           .to_owned(),
                   ));
               }

               let mixed_kind_error = || {
                   DocumentError::InvalidDocument(
                       "composition across different text block kinds inside a blockquote is not supported yet"
                           .to_owned(),
                   )
               };

               if first.kind != last.kind {
                   return Err(mixed_kind_error());
               }

               for source in text_blocks(&self.node)? {
                   if !source.is_touched_by(from, to) {
                       continue;
                   }

                   let context = source.editing_context()?;

                   if context.blockquote != first.blockquote {
                       return Err(DocumentError::InvalidDocument(
                           "composition across blockquote boundaries is not supported yet"
                               .to_owned(),
                       ));
                   }

                   if context.kind != first.kind {
                       return Err(mixed_kind_error());
                   }
               }

               Ok(())
           })
    }

    /// Resolves local list editing facts without enabling generic
    /// paragraph joins or cross-item replacement.
    pub(crate) fn list_item_context(
        &self,
        position: Position,
    ) -> Result<Option<ListItemContext>, DocumentError> {
        self.schema.scope(|| {
            let offset = position.utf16_offset();
            let source = TextBlockSource::resolve(&self.node, offset)?;

            if source.depth != 3 {
                return Ok(None);
            }

            let item = ListItemSource::resolve(&self.node, offset)?;

            Ok(Some(ListItemContext {
                start: Position::from_utf16_offset(item.content_start()),
                end: Position::from_utf16_offset(item.content_end()),
                previous_boundary: (item.index > 0)
                    .then_some(Position::from_utf16_offset(item.before)),
                next_boundary: (item.index + 1 < item.list.node.child_count()).then_some(
                    Position::from_utf16_offset(item.before + item.item.node_size()),
                ),
            }))
        })
    }

    /// Applies the same composition support boundary to preview and commit.
    pub(crate) fn ensure_composition_text_allowed(
        &self,
        selection: TextSelection,
        text: &str,
    ) -> Result<(), DocumentError> {
        self.ensure_composition_allowed(selection)?;

        if self.list_item_context(selection.from())?.is_none() {
            return Ok(());
        }

        self.schema.scope(|| {
            let first = ListItemSource::resolve(&self.node, selection.from().utf16_offset())?;

            let last = ListItemSource::resolve(&self.node, selection.to().utf16_offset())?;

            let removed_items = last.index - first.index;

            let remaining_count = first.list.node.child_count() - removed_items;

            let added_items = super::view::list_preedit_items(text).len() - 1;

            let projected_count = remaining_count.checked_add(added_items).ok_or_else(|| {
                DocumentError::InvalidDocument("projected list item count overflowed".to_owned())
            })?;

            if let super::list::ListKind::Ordered { order } = first.list.kind {
                super::schema::validate_ordered_list_numbering(order, projected_count)?;
            }

            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::document::{DocumentError, Mark, Position, TextSelection};

    use super::Document;

    #[test]
    fn empty_document_starts_with_cursor_in_first_paragraph() {
        let document = Document::empty().expect("empty document must be valid");
        let selection = document
            .initial_selection()
            .expect("empty document must have an initial selection");
        assert_eq!(selection.anchor(), super::Position::from_utf16_offset(1));
        assert_eq!(selection.head(), super::Position::from_utf16_offset(1));
    }
    #[test]
    fn initial_selection_stays_in_first_empty_paragraph() {
        let document = Document::from_json(
            r#"{
                "type": "doc",
                "content": [
                    { "type": "paragraph" },
                    {
                        "type": "paragraph",
                        "content": [{
                            "type": "text",
                            "text": "Hello"
                        }]
                    }
                ]
            }"#,
        )
        .expect("document must be valid");

        let selection = document
            .initial_selection()
            .expect("document must have an initial selection");
        assert_eq!(selection.anchor(), super::Position::from_utf16_offset(1));
        assert_eq!(selection.head(), super::Position::from_utf16_offset(1));
    }
    #[test]
    fn validate_selection_rejects_block_boundary() {
        let document = Document::from_json(
            r#"{
                "type": "doc",
                "content": [{
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "Hello"
                    }]
                }]
            }"#,
        )
        .expect("document must be valid");

        let selection = super::TextSelection::new(
            super::Position::from_utf16_offset(0),
            super::Position::from_utf16_offset(5),
        );

        assert!(matches!(
            document.validate_selection(selection),
            Err(DocumentError::InvalidPosition { position: 0 })
        ));
    }
    #[test]
    fn validate_selection_rejects_out_of_bounds_head() {
        let document = Document::from_json(
            r#"{
                "type": "doc",
                "content": [{
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "Hello"
                    }]
                }]
            }"#,
        )
        .expect("document must be valid");

        let selection = super::TextSelection::new(
            super::Position::from_utf16_offset(1),
            super::Position::from_utf16_offset(10),
        );

        assert!(matches!(
            document.validate_selection(selection),
            Err(DocumentError::InvalidPosition { position: 10 })
        ));
    }

    #[test]
    fn marks_at_returns_strong_inside_marked_text() {
        let document = Document::from_json(
            r#"{
                "type": "doc",
                "content": [{
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "Hello",
                        "marks": [{ "type": "strong" }]
                    }]
                }]
            }"#,
        )
        .expect("document must be valid");

        let marks = document
            .marks_at(Position::from_utf16_offset(2))
            .expect("marks_at must succeed");

        assert_eq!(marks, vec![Mark::Strong]);
    }

    #[test]
    fn marks_at_preserves_link_attrs_and_excludes_non_inclusive_end() {
        let document = Document::from_json(
            r#"{
                "type": "doc",
                "content": [{
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "Hello",
                        "marks": [{
                            "type": "link",
                            "attrs": { "href": "https://example.com", "title": null }
                        }]
                    }]
                }]
            }"#,
        )
        .expect("document must be valid");

        let marks = document
            .marks_at(Position::from_utf16_offset(5))
            .expect("marks_at must succeed");
        assert!(
            document
                .marks_at(Position::from_utf16_offset(6))
                .expect("link end position must be valid")
                .is_empty()
        );
        assert_eq!(
            marks,
            vec![Mark::Link {
                href: "https://example.com".to_owned(),
                title: None
            }]
        );
    }

    #[test]
    fn validate_selection_rejects_positions_inside_graphemes() {
        for text in ["😀", "e\u{301}"] {
            let json = serde_json::json!({
                "type": "doc",
                "content": [{
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": text
                    }]
                }]
            });

            let document = Document::from_json(&json.to_string()).expect("document must be valid");

            let start = super::Position::from_utf16_offset(1);
            let inside = super::Position::from_utf16_offset(2);
            let end = super::Position::from_utf16_offset(3);

            document
                .validate_selection(super::TextSelection::cursor(start))
                .expect("grapheme start must be valid");

            document
                .validate_selection(super::TextSelection::cursor(end))
                .expect("grapheme end must be valid");

            for selection in [
                super::TextSelection::cursor(inside),
                super::TextSelection::new(start, inside),
                super::TextSelection::new(inside, end),
            ] {
                assert!(matches!(
                    document.validate_selection(selection),
                    Err(DocumentError::InvalidPosition { position: 2 })
                ));
            }
        }
    }

    #[test]
    fn code_composition_projection_ignores_requested_marks_without_mutating_document() {
        use crate::document::{TextBlockKind, TextPosition, TextSelection};

        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "code_block",
                        "content": [
                            {
                                "type": "text",
                                "text": "AB"
                            }
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid document");

        let original = document.to_json().expect("serialize document");

        let selection = TextSelection::new(
            Position::from_utf16_offset(3),
            Position::from_utf16_offset(2),
        );

        let views = document
            .composition_paragraph_views(selection, "中", Some(3), Some(&[Mark::Strong]))
            .expect("composition projection");

        assert_eq!(views.len(), 1);
        assert_eq!(views[0].kind(), TextBlockKind::CodeBlock);
        assert_eq!(views[0].text(), "A中");

        assert!(
            views[0]
                .marked_fragments()
                .all(|(_, marks)| marks.is_empty())
        );

        assert_eq!(
            views[0].text_position(selection.head()),
            Some(TextPosition { line: 0, byte: 4 })
        );

        assert_eq!(document.to_json().expect("serialize document"), original);
    }

    #[test]
    fn quoted_heading_composition_preview_uses_the_commit_support_boundary() {
        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [{
                    "type": "blockquote",
                    "content": [
                        {
                            "type": "heading",
                            "attrs": {"level": 2},
                            "content": [{"type": "text", "text": "AB"}]
                        },
                        {
                            "type": "paragraph",
                            "content": [{"type": "text", "text": "CD"}]
                        }
                    ]
                }]
            })
            .to_string(),
        )
        .expect("valid document");

        let mixed = TextSelection::new(
            Position::from_utf16_offset(7),
            Position::from_utf16_offset(3),
        );

        assert!(
            document
                .composition_paragraph_views(mixed, "X", Some(1), None,)
                .is_err()
        );

        let single = TextSelection::new(
            Position::from_utf16_offset(4),
            Position::from_utf16_offset(2),
        );

        let views = document
            .composition_paragraph_views(single, "中", Some(3), None)
            .expect("preview inside heading");

        assert_eq!(views[0].text(), "中");
        assert_eq!(
            views[0].kind(),
            crate::document::TextBlockKind::Heading { level: 2 },
        );
        assert!(views[0].container().is_some());
    }
}
