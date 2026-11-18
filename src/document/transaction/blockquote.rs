use std::sync::Arc;

use prosemirror::{
    dynamic::DynamicNode,
    model::{Fragment, Node, NodeType, Slice},
    transform::{ReplaceStep, Span, Step},
};

use super::Transaction;
use crate::document::{
    Document, DocumentError, Position, TextBlockKind, TextSelection,
    structure::selected_top_level_blocks, text_block::TextBlockSource,
    transaction::container::ContainerBoundaryChange,
};
struct QuotedTextBlock {
    before: usize,
    quote: DynamicNode,
    index: usize,
    kind: TextBlockKind,
    content_start: usize,
    content_end: usize,
}
impl Transaction {
    pub(crate) fn wrap_in_blockquote(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextSelection, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let blocks = self.selected_top_level_blocks(selection)?;

            let mut children = Vec::with_capacity(blocks.len());

            for (_, node) in &blocks {
                ensure_quoted_text_block(node)?;
                children.push(node.clone());
            }

            let (before, first) = blocks.first().ok_or_else(|| {
                DocumentError::TransformFailed(
                    "blockquote wrapping requires at least one text block".to_owned(),
                )
            })?;

            let (last_before, last) = blocks.last().ok_or_else(|| {
                DocumentError::TransformFailed(
                    "blockquote wrapping requires at least one text block".to_owned(),
                )
            })?;

            let before = *before;
            let after = *last_before + last.node_size();

            // Keep the original paragraph nodes and their inline content.
            let content = Fragment::from(children);
            let quote = schema.blockquote_node(&content)?;

            // The first selected node must begin at the replacement boundary.
            if before + first.node_size() > after {
                return Err(DocumentError::TransformFailed(
                    "blockquote replacement range is inconsistent".to_owned(),
                ));
            }

            self.replace_container_boundary(
                selection,
                before,
                after,
                Fragment::from(vec![quote]),
                ContainerBoundaryChange::Wrap,
            )
        })
    }

    pub(crate) fn unwrap_blockquote(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextSelection, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let blocks = self.selected_top_level_blocks(selection)?;

            if blocks.len() != 1 {
                return Err(DocumentError::TransformFailed(
                    "removing a blockquote requires a selection within one \
                        top-level blockquote"
                        .to_owned(),
                ));
            }

            let (before, quote) = &blocks[0];

            if quote.r#type().name() != "blockquote"
                || quote.is_textblock()
                || quote.is_atom()
                || quote.r#type().is_isolating()
            {
                return Err(DocumentError::TransformFailed(
                    "removing a blockquote requires a non-atomic, \
                        non-isolating top-level blockquote"
                        .to_owned(),
                ));
            }

            quote.check().map_err(DocumentError::InvalidDocument)?;

            let mut children = Vec::with_capacity(quote.child_count());

            for index in 0..quote.child_count() {
                let child = quote.maybe_child(index).ok_or_else(|| {
                    DocumentError::InvalidDocument("blockquote child is missing".to_owned())
                })?;

                ensure_quoted_text_block(child)?;
                children.push(child.clone());
            }

            if children.is_empty() {
                return Err(DocumentError::TransformFailed(
                    "removing a blockquote requires paragraph or heading content".to_owned(),
                ));
            }

            let before = *before;
            let after = before + quote.node_size();
            let content = Fragment::from(children);

            self.replace_container_boundary(
                selection,
                before,
                after,
                content,
                ContainerBoundaryChange::Unwrap,
            )
        })
    }

    // Called inside the transaction's schema scope.
    fn selected_top_level_blocks(
        &self,
        selection: TextSelection,
    ) -> Result<Vec<(usize, DynamicNode)>, DocumentError> {
        let document = Document::from_parts(Arc::clone(&self.schema), self.transform.doc.clone());

        document.validate_selection(selection)?;

        selected_top_level_blocks(
            &self.transform.doc,
            selection.from().utf16_offset(),
            selection.to().utf16_offset(),
        )
    }

    // Called inside the transaction's schema scope.
    fn quoted_text_block(
        &self,
        position: Position,
    ) -> Result<Option<QuotedTextBlock>, DocumentError> {
        let source = TextBlockSource::resolve(&self.transform.doc, position.utf16_offset())?;

        let context = source.editing_context()?;

        let Some(before) = context.blockquote else {
            return Ok(None);
        };

        Ok(Some(QuotedTextBlock {
            kind: context.kind,
            before,
            quote: source.parent.clone(),
            index: source.index_in_parent,
            content_start: source.content_start(),
            content_end: source.content_end(),
        }))
    }

    pub(crate) fn exit_blockquote_from_empty_tail(
        &mut self,
        position: Position,
    ) -> Result<Option<Position>, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let Some(info) = self.quoted_text_block(position)? else {
                return Ok(None);
            };

            if info.kind != TextBlockKind::Paragraph
                || info.content_start != info.content_end
                || info.index + 1 != info.quote.child_count()
            {
                return Ok(None);
            }

            info.quote.check().map_err(DocumentError::InvalidDocument)?;

            let mut retained = Vec::with_capacity(info.index);
            let mut tail = None;

            for index in 0..info.quote.child_count() {
                let child = info.quote.maybe_child(index).ok_or_else(|| {
                    DocumentError::InvalidDocument("blockquote child is missing".to_owned())
                })?;

                ensure_quoted_text_block(child)?;

                if index == info.index {
                    tail = Some(child.clone());
                } else {
                    retained.push(child.clone());
                }
            }

            let tail = tail.ok_or_else(|| {
                DocumentError::InvalidDocument("blockquote tail paragraph is missing".to_owned())
            })?;

            let mut replacement = Vec::with_capacity(2);

            let cursor = if retained.is_empty() {
                Position::from_utf16_offset(info.before + 1)
            } else {
                // Copy the existing quote so its attrs and node marks survive.
                let quote = info.quote.copy(|_| Fragment::from(retained));

                quote.check().map_err(DocumentError::InvalidDocument)?;

                let cursor = Position::from_utf16_offset(info.before + quote.node_size() + 1);

                replacement.push(quote);
                cursor
            };

            replacement.push(tail);

            let step = Step::Replace(ReplaceStep {
                span: Span {
                    from: info.before,
                    to: info.before + info.quote.node_size(),
                },
                slice: Slice::new(Fragment::from(replacement), 0, 0),
                structure: false,
            });

            self.apply_steps(&[step])?;

            Ok(Some(cursor))
        })
    }

    pub(crate) fn unwrap_blockquote_at_start(
        &mut self,
        position: Position,
    ) -> Result<Option<Position>, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let Some(info) = self.quoted_text_block(position)? else {
                return Ok(None);
            };

            if info.index != 0 || position.utf16_offset() != info.content_start {
                return Ok(None);
            }

            let selection = self.unwrap_blockquote(TextSelection::cursor(position))?;

            Ok(Some(selection.head()))
        })
    }
}

fn ensure_quoted_text_block(node: &DynamicNode) -> Result<(), DocumentError> {
    if !node.is_textblock() || node.is_atom() || node.r#type().is_isolating() {
        return Err(DocumentError::TransformFailed(
            "blockquote commands require non-atomic, non-isolating text blocks".to_owned(),
        ));
    }

    let kind = TextBlockKind::from_node(node)?;

    if !kind.is_quoted_text() {
        return Err(DocumentError::TransformFailed(
            "blockquote commands currently require paragraphs or headings".to_owned(),
        ));
    }

    node.check().map_err(DocumentError::InvalidDocument)?;

    Ok(())
}
