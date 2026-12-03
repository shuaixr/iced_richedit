use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Node, NodeType, ResolvedPos},
};

use crate::document::list::ListItemSource;

use super::DocumentError;

/// Built-in text block semantics currently supported by the projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextBlockKind {
    Paragraph,
    Heading { level: u8 },
    CodeBlock,
}

impl TextBlockKind {
    pub(crate) fn heading(level: u8) -> Result<Self, DocumentError> {
        if !(1..=6).contains(&level) {
            return Err(DocumentError::InvalidDocument(
                "heading level must be an integer from 1 to 6".to_owned(),
            ));
        }

        Ok(Self::Heading { level })
    }

    pub(super) fn from_node(node: &DynamicNode) -> Result<Self, DocumentError> {
        match node.r#type().name() {
            "paragraph" => Ok(Self::Paragraph),
            "code_block" => Ok(Self::CodeBlock),
            "heading" => {
                let level = node
                    .attrs_json()
                    .get("level")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|value| u8::try_from(value).ok())
                    .ok_or_else(|| {
                        DocumentError::InvalidDocument(
                            "heading level must be an integer from 1 to 6".to_owned(),
                        )
                    })?;

                Self::heading(level)
            }
            _ => Err(DocumentError::InvalidDocument(
                "projection encountered an unsupported text block type".to_owned(),
            )),
        }
    }

    pub(super) fn is_quoted_text(self) -> bool {
        matches!(self, Self::Paragraph | Self::Heading { .. })
    }
}

pub(super) fn ensure_inline_formatting_allowed(
    root: &DynamicNode,
    from: usize,
    to: usize,
) -> Result<(), DocumentError> {
    for source in text_blocks(root)? {
        if source.is_touched_by(from, to)
            && TextBlockKind::from_node(source.node)? == TextBlockKind::CodeBlock
        {
            return Err(DocumentError::TransformFailed(
                "inline formatting is not allowed in code blocks".to_owned(),
            ));
        }
    }

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EditingContext {
    pub(super) kind: TextBlockKind,
    pub(super) blockquote: Option<usize>,
}

/// A borrowed text block and its actual location in the document tree.
///
/// Create and consume these records inside the document's schema scope.
pub(super) struct TextBlockSource<'a> {
    pub(super) node: &'a DynamicNode,
    pub(super) parent: &'a DynamicNode,
    pub(super) parent_content_start: usize,
    pub(super) depth: usize,
    pub(super) index_in_parent: usize,
    before: usize,
}

impl TextBlockSource<'_> {
    pub(super) fn content_start(&self) -> usize {
        self.before + 1
    }

    pub(super) fn content_end(&self) -> usize {
        self.content_start() + self.node.content_size()
    }

    pub(super) fn before(&self) -> usize {
        self.before
    }

    /// Includes a cursor, but excludes a block starting at a nonempty range's end.
    pub(super) fn is_touched_by(&self, from: usize, to: usize) -> bool {
        if from == to {
            self.content_start() <= from && from <= self.content_end()
        } else {
            self.content_end() >= from && self.content_start() < to
        }
    }

    pub(super) fn editing_context(&self) -> Result<EditingContext, DocumentError> {
        let kind = TextBlockKind::from_node(self.node)?;

        let blockquote = match self.depth {
            1 => None,
            2 if self.parent.r#type().name() == "blockquote"
                && !self.parent.is_atom()
                && !self.parent.r#type().is_isolating()
                && kind.is_quoted_text() =>
            {
                Some(self.parent_content_start - 1)
            }
            _ => {
                return Err(DocumentError::InvalidDocument(
                    "editing supports top-level text blocks and single-level quoted paragraphs or headings"
                        .to_owned(),
                ));
            }
        };

        Ok(EditingContext { kind, blockquote })
    }

    /// Resolves one text block without collecting the document's text blocks.
    ///
    /// Call inside the document's schema scope. This is a local structural
    /// query, not a whole-document support or grapheme-boundary validation.
    pub(super) fn resolve(
        root: &DynamicNode,
        offset: usize,
    ) -> Result<TextBlockSource<'_>, DocumentError> {
        let resolved = ResolvedPos::<Dyn>::resolve(root, offset)
            .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

        let depth = resolved.depth;

        if depth == 0 || !resolved.node(depth).is_textblock() {
            return Err(DocumentError::InvalidPosition { position: offset });
        }

        // Apply the discovery rules to this path, not unrelated siblings.
        for ancestor_depth in 1..=depth {
            let node = resolved.node(ancestor_depth);

            if !node.is_block() || node.is_atom() {
                return Err(DocumentError::InvalidDocument(
                    "text block discovery encountered unsupported structural content".to_owned(),
                ));
            }
        }

        let before = resolved
            .before(depth)
            .ok_or(DocumentError::InvalidPosition { position: offset })?;

        Ok(TextBlockSource {
            node: resolved.node(depth),
            parent: resolved.node(depth - 1),
            parent_content_start: resolved.start(depth - 1),
            depth,
            index_in_parent: resolved.index(depth - 1),
            before,
        })
    }
}

/// Visits text blocks in document order without flattening their positions.
pub(super) fn text_blocks(root: &DynamicNode) -> Result<Vec<TextBlockSource<'_>>, DocumentError> {
    let mut blocks = Vec::new();
    collect_children(root, 0, 1, &mut blocks)?;
    Ok(blocks)
}

pub(super) fn editing_context_at(
    root: &DynamicNode,
    offset: usize,
) -> Result<EditingContext, DocumentError> {
    TextBlockSource::resolve(root, offset)?.editing_context()
}

/// Returns the kind supported for inline editing and text navigation.
///
/// This deliberately does not extend editing_context_at: generic block
/// conversion, paragraph joins, and composition have separate boundaries.
pub(super) fn inline_kind_at(
    root: &DynamicNode,
    offset: usize,
) -> Result<TextBlockKind, DocumentError> {
    let source = TextBlockSource::resolve(root, offset)?;

    if source.depth == 3 {
        ListItemSource::resolve(root, offset)?;
        return Ok(TextBlockKind::Paragraph);
    }

    Ok(source.editing_context()?.kind)
}

pub(super) fn ensure_supported_edit_range(
    root: &DynamicNode,
    from: usize,
    to: usize,
) -> Result<(), DocumentError> {
    if from > to {
        return Err(DocumentError::TransformFailed(
            "text range start is after range end".to_owned(),
        ));
    }

    let first = TextBlockSource::resolve(root, from)?;
    let last = TextBlockSource::resolve(root, to)?;

    inline_kind_at(root, from)?;
    inline_kind_at(root, to)?;

    if first.before() == last.before() {
        return ensure_supported_edit_leaf(first.node, false);
    }

    let mut before = 0;

    for index in 0..root.child_count() {
        let node = root.maybe_child(index).ok_or_else(|| {
            DocumentError::InvalidDocument("document block is missing".to_owned())
        })?;
        let after = before + node.node_size();

        if before <= to && from < after {
            ensure_supported_edit_root(node)?;
        }

        before = after;
    }

    Ok(())
}

fn ensure_supported_edit_root(node: &DynamicNode) -> Result<(), DocumentError> {
    if !node.is_block() || node.is_atom() || node.r#type().is_isolating() {
        return Err(DocumentError::TransformFailed(
            "range editing requires non-atomic, non-isolating blocks".to_owned(),
        ));
    }

    node.check().map_err(DocumentError::InvalidDocument)?;

    match node.r#type().name() {
        "paragraph" | "heading" | "code_block" => ensure_supported_edit_leaf(node, false),
        "blockquote" => {
            for index in 0..node.child_count() {
                let child = node.maybe_child(index).ok_or_else(|| {
                    DocumentError::InvalidDocument("quoted block is missing".to_owned())
                })?;

                ensure_supported_edit_leaf(child, true)?;
            }

            Ok(())
        }
        "bullet_list" | "ordered_list" => {
            if node.r#type().name() == "ordered_list" {
                super::schema::ordered_list_order(node)?;
            }

            for index in 0..node.child_count() {
                let item = node.maybe_child(index).ok_or_else(|| {
                    DocumentError::InvalidDocument("list item is missing".to_owned())
                })?;

                let paragraph = super::list::ensure_supported_item(item)?;

                ensure_supported_edit_leaf(paragraph, false)?;
            }

            Ok(())
        }
        _ => Err(DocumentError::TransformFailed(
            "range editing encountered an unsupported container".to_owned(),
        )),
    }
}

fn ensure_supported_edit_leaf(node: &DynamicNode, quoted: bool) -> Result<(), DocumentError> {
    if !node.is_textblock() || node.is_atom() || node.r#type().is_isolating() {
        return Err(DocumentError::TransformFailed(
            "range editing requires a supported text block".to_owned(),
        ));
    }

    let kind = TextBlockKind::from_node(node)?;

    if quoted && !kind.is_quoted_text() {
        return Err(DocumentError::TransformFailed(
            "quoted range editing supports paragraphs and headings".to_owned(),
        ));
    }

    node.check().map_err(DocumentError::InvalidDocument)?;

    for index in 0..node.child_count() {
        let child = node.maybe_child(index).ok_or_else(|| {
            DocumentError::InvalidDocument("inline content is missing".to_owned())
        })?;

        if !child.is_text() && child.r#type().name() != "hard_break" {
            return Err(DocumentError::TransformFailed(
                "range editing encountered unsupported inline content".to_owned(),
            ));
        }
    }

    Ok(())
}
fn collect_children<'a>(
    parent: &'a DynamicNode,
    content_start: usize,
    depth: usize,
    blocks: &mut Vec<TextBlockSource<'a>>,
) -> Result<(), DocumentError> {
    let mut before = content_start;

    for index in 0..parent.child_count() {
        let node = parent.maybe_child(index).ok_or_else(|| {
            DocumentError::InvalidDocument("document block is missing".to_owned())
        })?;

        if !node.is_block() || node.is_atom() {
            return Err(DocumentError::InvalidDocument(
                "text block discovery encountered unsupported structural content".to_owned(),
            ));
        }

        if node.is_textblock() {
            blocks.push(TextBlockSource {
                node,
                parent,
                parent_content_start: content_start,
                depth,
                index_in_parent: index,
                before,
            });
        } else {
            collect_children(node, before + 1, depth + 1, blocks)?;
        }

        before += node.node_size();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

    use prosemirror::dynamic::DynamicSchema;

    use super::*;

    fn with_document(value: serde_json::Value, inspect: impl FnOnce(&DynamicNode)) {
        let schema = DynamicSchema::from_json(&serde_json::json!({
            "nodes": {
                "doc": {
                    "content": "block+"
                },
                "paragraph": {
                    "content": "text*",
                    "group": "block"
                },
                "blockquote": {
                    "content": "block+",
                    "group": "block"
                },
                "horizontal_rule": {
                    "group": "block"
                },
                "text": {}
            },
            "marks": {}
        }))
        .expect("valid test schema");

        let outcome = schema.with_types(|| {
            catch_unwind(AssertUnwindSafe(|| {
                let node = schema.node_from_json(&value).expect("valid test document");

                node.check().expect("document must satisfy its schema");

                inspect(&node);
            }))
        });

        if let Err(payload) = outcome {
            resume_unwind(payload);
        }
    }

    #[test]
    fn discovers_top_level_text_blocks_including_empty_blocks() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph"
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "A😀"
                            }
                        ]
                    }
                ]
            }),
            |node| {
                let blocks = text_blocks(node).expect("text blocks must be discoverable");

                let positions: Vec<_> = blocks
                    .iter()
                    .map(|block| (block.content_start(), block.content_end(), block.depth))
                    .collect();

                assert_eq!(positions, vec![(1, 1, 1), (3, 6, 1)]);
                assert_eq!(blocks[1].node.text_content(), "A😀");
            },
        );
    }

    #[test]
    fn discovers_nested_text_blocks_without_losing_structural_offsets() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [
                                    {
                                        "type": "text",
                                        "text": "A😀"
                                    }
                                ]
                            },
                            {
                                "type": "blockquote",
                                "content": [
                                    {
                                        "type": "paragraph"
                                    }
                                ]
                            }
                        ]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "B"
                            }
                        ]
                    }
                ]
            }),
            |node| {
                let blocks = text_blocks(node).expect("text blocks must be discoverable");

                let positions: Vec<_> = blocks
                    .iter()
                    .map(|block| (block.content_start(), block.content_end(), block.depth))
                    .collect();

                assert_eq!(positions, vec![(2, 5, 2), (8, 8, 3), (12, 13, 1)],);
            },
        );
    }

    #[test]
    fn rejects_unsupported_block_atoms_instead_of_skipping_them() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph"
                    },
                    {
                        "type": "horizontal_rule"
                    }
                ]
            }),
            |node| {
                assert!(matches!(
                    text_blocks(node),
                    Err(DocumentError::InvalidDocument(_))
                ));
            },
        );
    }

    #[test]
    fn local_text_block_query_does_not_enable_nested_quote_editing() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "blockquote",
                                "content": [
                                    {
                                        "type": "paragraph",
                                        "content": [
                                            {
                                                "type": "text",
                                                "text": "A"
                                            }
                                        ]
                                    }
                                ]
                            }
                        ]
                    }
                ]
            }),
            |node| {
                let source = TextBlockSource::resolve(node, 3).expect("resolve nested paragraph");

                assert_eq!(source.depth, 3);
                assert_eq!(source.before(), 2);
                assert_eq!(source.content_start(), 3);
                assert_eq!(source.content_end(), 4);

                assert!(source.editing_context().is_err());
                assert!(editing_context_at(node, 3).is_err());
            },
        );
    }

    #[test]
    fn local_text_block_query_matches_discovered_structure() {
        with_document(
            serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph"
                    },
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [
                                    {
                                        "type": "text",
                                        "text": "A😀"
                                    }
                                ]
                            },
                            {
                                "type": "paragraph"
                            }
                        ]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "Z"
                            }
                        ]
                    }
                ]
            }),
            |node| {
                let blocks = text_blocks(node).expect("discover text blocks");

                for expected in &blocks {
                    for offset in expected.content_start()..=expected.content_end() {
                        let actual =
                            TextBlockSource::resolve(node, offset).expect("resolve text block");

                        assert!(std::ptr::eq(actual.node, expected.node));
                        assert!(std::ptr::eq(actual.parent, expected.parent));

                        assert_eq!(actual.depth, expected.depth);
                        assert_eq!(actual.index_in_parent, expected.index_in_parent,);
                        assert_eq!(actual.before(), expected.before());

                        assert_eq!(actual.parent_content_start, expected.parent_content_start,);

                        assert_eq!(actual.content_start(), expected.content_start(),);

                        assert_eq!(actual.content_end(), expected.content_end(),);

                        assert_eq!(
                            actual.editing_context().expect("supported context"),
                            expected.editing_context().expect("supported context"),
                        );
                    }
                }

                for offset in 0..=node.content_size() {
                    let is_text_position = blocks.iter().any(|block| {
                        block.content_start() <= offset && offset <= block.content_end()
                    });

                    if !is_text_position {
                        assert!(
                            TextBlockSource::resolve(node, offset).is_err(),
                            "structural boundary {offset}",
                        );
                    }
                }

                assert!(TextBlockSource::resolve(node, node.content_size() + 1,).is_err());
            },
        );
    }
}
