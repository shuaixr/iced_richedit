use std::sync::Arc;

use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Fragment, Node, NodeType, ResolvedPos, Slice},
    transform::{ReplaceStep, Span, Step},
};

use super::Transaction;
use crate::document::{
    Document, DocumentError, Position, TextSelection, text_block::editing_context_at,
};
struct QuotedParagraph {
    before: usize,
    quote: DynamicNode,
    index: usize,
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
                ensure_paragraph(node)?;
                children.push(node.clone());
            }

            let (before, first) = blocks.first().ok_or_else(|| {
                DocumentError::TransformFailed(
                    "blockquote wrapping requires at least one paragraph".to_owned(),
                )
            })?;

            let (last_before, last) = blocks.last().ok_or_else(|| {
                DocumentError::TransformFailed(
                    "blockquote wrapping requires at least one paragraph".to_owned(),
                )
            })?;

            let before = *before;
            let after = *last_before + last.node_size();

            // Keep the original paragraph nodes and their inline content.
            let content = Fragment::from(children);
            let quote = schema.blockquote_node(&content)?;

            if quote.node_size() != after - before + 2 {
                return Err(DocumentError::TransformFailed(
                    "blockquote wrapping must add exactly two container positions".to_owned(),
                ));
            }

            // The first selected node must begin at the replacement boundary.
            if before + first.node_size() > after {
                return Err(DocumentError::TransformFailed(
                    "blockquote replacement range is inconsistent".to_owned(),
                ));
            }

            let mapped = map_selection(selection, before, after, true);

            let step = Step::Replace(ReplaceStep {
                span: Span {
                    from: before,
                    to: after,
                },
                slice: Slice::new(Fragment::from(vec![quote]), 0, 0),
                structure: false,
            });

            // An exact replacement does not fit or flatten unsupported content.
            self.apply_steps(&[step])?;

            Ok(mapped)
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

                ensure_paragraph(child)?;
                children.push(child.clone());
            }

            if children.is_empty() {
                return Err(DocumentError::TransformFailed(
                    "removing a blockquote requires paragraph content".to_owned(),
                ));
            }

            let before = *before;
            let after = before + quote.node_size();
            let content = Fragment::from(children);

            if content.size() + 2 != quote.node_size() {
                return Err(DocumentError::TransformFailed(
                    "removing a blockquote must remove exactly two \
                        container positions"
                        .to_owned(),
                ));
            }

            let mapped = map_selection(selection, before, after, false);

            let step = Step::Replace(ReplaceStep {
                span: Span {
                    from: before,
                    to: after,
                },
                slice: Slice::new(content, 0, 0),
                structure: false,
            });

            self.apply_steps(&[step])?;

            Ok(mapped)
        })
    }

    // Called inside the transaction's schema scope.
    fn selected_top_level_blocks(
        &self,
        selection: TextSelection,
    ) -> Result<Vec<(usize, DynamicNode)>, DocumentError> {
        let document = Document::from_parts(Arc::clone(&self.schema), self.transform.doc.clone());

        document.validate_selection(selection)?;

        let from = selection.from().utf16_offset();
        let to = selection.to().utf16_offset();

        let mut blocks = Vec::new();
        let mut before = 0;

        for index in 0..self.transform.doc.child_count() {
            let node = self.transform.doc.maybe_child(index).ok_or_else(|| {
                DocumentError::InvalidDocument("top-level block is missing".to_owned())
            })?;

            let after = before + node.node_size();

            // Top-level block content lies between its boundary tokens.
            let content_start = before + 1;
            let content_end = after - 1;

            let touched = if from == to {
                content_start <= from && from <= content_end
            } else {
                content_end >= from && content_start < to
            };

            if touched {
                blocks.push((before, node.clone()));
            }

            before = after;
        }

        Ok(blocks)
    }

    // Called inside the transaction's schema scope.
    fn quoted_paragraph(
        &self,
        position: Position,
    ) -> Result<Option<QuotedParagraph>, DocumentError> {
        let offset = position.utf16_offset();
        let context = editing_context_at(&self.transform.doc, offset)?;

        let Some(before) = context.blockquote else {
            return Ok(None);
        };

        let resolved = ResolvedPos::<Dyn>::resolve(&self.transform.doc, offset)
            .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

        Ok(Some(QuotedParagraph {
            before,
            quote: resolved.node(1).clone(),
            index: resolved.index(1),
            content_start: resolved.start(resolved.depth),
            content_end: resolved.end(resolved.depth),
        }))
    }

    pub(crate) fn exit_blockquote_from_empty_tail(
        &mut self,
        position: Position,
    ) -> Result<Option<Position>, DocumentError> {
        let schema = Arc::clone(&self.schema);

        schema.scope(|| {
            let Some(info) = self.quoted_paragraph(position)? else {
                return Ok(None);
            };

            if info.content_start != info.content_end || info.index + 1 != info.quote.child_count()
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

                ensure_paragraph(child)?;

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
            let Some(info) = self.quoted_paragraph(position)? else {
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

fn ensure_paragraph(node: &DynamicNode) -> Result<(), DocumentError> {
    if node.r#type().name() != "paragraph"
        || !node.is_textblock()
        || node.is_atom()
        || node.r#type().is_isolating()
    {
        return Err(DocumentError::TransformFailed(
            "blockquote commands currently require non-atomic, \
                non-isolating paragraphs"
                .to_owned(),
        ));
    }

    node.check().map_err(DocumentError::InvalidDocument)?;

    Ok(())
}

fn map_selection(
    selection: TextSelection,
    before: usize,
    after: usize,
    wrapping: bool,
) -> TextSelection {
    let map_position = |position: Position| {
        let offset = position.utf16_offset();

        let shift = if offset <= before {
            0
        } else if offset < after {
            1
        } else {
            2
        };

        let mapped = if wrapping {
            offset + shift
        } else {
            offset - shift
        };

        Position::from_utf16_offset(mapped)
    };

    TextSelection::new(
        map_position(selection.anchor()),
        map_position(selection.head()),
    )
}
