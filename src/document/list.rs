use prosemirror::{
    dynamic::{DynamicNode, types::Dyn},
    model::{Node, NodeType, ResolvedPos},
};

use crate::document::Position;

use super::{DocumentError, schema::ordered_list_order};

/// Local facts used by single-item editing rules.
///
/// These positions describe the current document snapshot only.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ListItemContext {
    pub(crate) start: Position,
    pub(crate) end: Position,
    pub(crate) previous_boundary: Option<Position>,
    pub(crate) next_boundary: Option<Position>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListKind {
    Bullet,
    Ordered { order: u32 },
}

/// Facts about one root-level list.
///
/// Create and consume inside the document's schema scope.
#[derive(Clone, Copy)]
pub(super) struct ListSource<'a> {
    pub(super) node: &'a DynamicNode,
    pub(super) before: usize,
    pub(super) kind: ListKind,
}

/// One supported single-paragraph item and its actual tree positions.
///
/// This is a local query result, not a whole-list capability guarantee.
pub(super) struct ListItemSource<'a> {
    pub(super) list: ListSource<'a>,
    pub(super) item: &'a DynamicNode,
    pub(super) index: usize,
    pub(super) before: usize,
    pub(super) paragraph: &'a DynamicNode,
    pub(super) paragraph_before: usize,
}

impl ListItemSource<'_> {
    pub(super) fn content_start(&self) -> usize {
        self.paragraph_before + 1
    }

    pub(super) fn content_end(&self) -> usize {
        self.content_start() + self.paragraph.content_size()
    }

    /// Resolves one text position without collecting all text blocks.
    ///
    /// Does not validate grapheme boundaries. The caller remains responsible
    /// for validating selections before editing.
    pub(super) fn resolve(
        root: &DynamicNode,
        offset: usize,
    ) -> Result<ListItemSource<'_>, DocumentError> {
        let resolved = ResolvedPos::<Dyn>::resolve(root, offset)
            .map_err(|_| DocumentError::InvalidPosition { position: offset })?;

        if resolved.depth == 0 || !resolved.node(resolved.depth).is_textblock() {
            return Err(DocumentError::InvalidPosition { position: offset });
        }

        if resolved.depth != 3 {
            return Err(unsupported_list_shape());
        }

        let list = resolved.node(1);
        let item = resolved.node(2);
        let paragraph = resolved.node(3);

        let list_before = resolved
            .before(1)
            .ok_or(DocumentError::InvalidPosition { position: offset })?;

        let item_before = resolved
            .before(2)
            .ok_or(DocumentError::InvalidPosition { position: offset })?;

        let paragraph_before = resolved
            .before(3)
            .ok_or(DocumentError::InvalidPosition { position: offset })?;

        let kind = list_kind(list)?;
        ensure_supported_item(item)?;

        if paragraph.r#type().name() != "paragraph" || paragraph_before != item_before + 1 {
            return Err(unsupported_list_shape());
        }

        Ok(ListItemSource {
            list: ListSource {
                node: list,
                before: list_before,
                kind,
            },
            item,
            index: resolved.index(1),
            before: item_before,
            paragraph,
            paragraph_before,
        })
    }
}

/// Item relationships do not change the existing direct-parent relationship
/// between text blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListItemRelation {
    SameItem,
    SiblingItems,
    DifferentLists,
}

pub(super) fn list_item_relation(
    root: &DynamicNode,
    left: usize,
    right: usize,
) -> Result<ListItemRelation, DocumentError> {
    let left = ListItemSource::resolve(root, left)?;
    let right = ListItemSource::resolve(root, right)?;

    if left.list.before != right.list.before {
        return Ok(ListItemRelation::DifferentLists);
    }

    if left.before == right.before {
        Ok(ListItemRelation::SameItem)
    } else {
        Ok(ListItemRelation::SiblingItems)
    }
}

/// Selects consecutive supported items touched by ordered text endpoints.
///
/// Both endpoints must belong to the same root-level list. For a nonempty
/// range ending at another item's text start, that ending item is excluded.
///
/// This is a formatting/lifting range query, not text-replacement semantics.
/// Call inside the schema scope after selection/grapheme validation.
pub(super) fn selected_list_items(
    root: &DynamicNode,
    from: usize,
    to: usize,
) -> Result<Vec<ListItemSource<'_>>, DocumentError> {
    if from > to {
        return Err(DocumentError::InvalidPosition { position: to });
    }

    let first = ListItemSource::resolve(root, from)?;
    let last = ListItemSource::resolve(root, to)?;

    if first.list.before != last.list.before {
        return Err(DocumentError::TransformFailed(
            "list item selection must stay within one list".to_owned(),
        ));
    }

    let end_index = if from != to && to == last.content_start() {
        last.index
    } else {
        last.index + 1
    };

    let list = first.list;
    let mut before = first.before;
    let mut items = Vec::new();

    for index in first.index..end_index {
        let item = list.node.maybe_child(index).ok_or_else(|| {
            DocumentError::InvalidDocument("selected list item is missing".to_owned())
        })?;

        let paragraph = ensure_supported_item(item)?;

        items.push(ListItemSource {
            list,
            item,
            index,
            before,
            paragraph,
            paragraph_before: before + 1,
        });

        before += item.node_size();
    }

    if items.is_empty() {
        return Err(DocumentError::TransformFailed(
            "list item selection must touch at least one item".to_owned(),
        ));
    }

    Ok(items)
}

fn list_kind(node: &DynamicNode) -> Result<ListKind, DocumentError> {
    if !node.is_block() || node.is_atom() || node.r#type().is_isolating() {
        return Err(unsupported_list_shape());
    }

    match node.r#type().name() {
        "bullet_list" => Ok(ListKind::Bullet),
        "ordered_list" => Ok(ListKind::Ordered {
            order: ordered_list_order(node)?,
        }),
        _ => Err(unsupported_list_shape()),
    }
}

pub(super) fn ensure_supported_item(item: &DynamicNode) -> Result<&DynamicNode, DocumentError> {
    if item.r#type().name() != "list_item"
        || !item.is_block()
        || item.is_atom()
        || item.r#type().is_isolating()
        || item.child_count() != 1
    {
        return Err(unsupported_list_shape());
    }

    let paragraph = item.maybe_child(0).ok_or_else(unsupported_list_shape)?;

    if paragraph.r#type().name() != "paragraph"
        || !paragraph.is_textblock()
        || paragraph.is_atom()
        || paragraph.r#type().is_isolating()
    {
        return Err(unsupported_list_shape());
    }

    Ok(paragraph)
}

fn unsupported_list_shape() -> DocumentError {
    DocumentError::InvalidDocument(
        "list queries require root-level lists with single-paragraph items".to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::document::{
        Position, TextSelection,
        schema::DocumentSchema,
        structure::{TextBlockRelation, text_block_relation},
    };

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

    fn item(text: &str) -> Value {
        json!({
            "type": "list_item",
            "content": [paragraph(text)]
        })
    }

    fn with_root(children: Vec<Value>, inspect: impl FnOnce(&DynamicNode)) {
        let schema = DocumentSchema::new().expect("valid schema");

        let root = schema
            .parse_node(&json!({
                "type": "doc",
                "content": children
            }))
            .expect("valid document");

        schema.scope(|| inspect(&root));
    }

    fn fixture() -> Vec<Value> {
        vec![
            paragraph("A"),
            json!({
                "type": "ordered_list",
                "attrs": {"order": 7},
                "content": [
                    item("😀"),
                    item(""),
                    item("BC")
                ]
            }),
            paragraph("Z"),
        ]
    }

    #[test]
    fn resolves_real_list_item_positions_with_unicode_and_empty_items() {
        with_root(fixture(), |root| {
            for (offset, index, item_before, paragraph_before, start, end, text) in [
                (6, 0, 4, 5, 6, 8, "😀"),
                (8, 0, 4, 5, 6, 8, "😀"),
                (12, 1, 10, 11, 12, 12, ""),
                (16, 2, 14, 15, 16, 18, "BC"),
                (18, 2, 14, 15, 16, 18, "BC"),
            ] {
                let source = ListItemSource::resolve(root, offset).expect("list item");

                assert_eq!(source.list.before, 3);
                assert_eq!(source.list.kind, ListKind::Ordered { order: 7 },);
                assert_eq!(source.list.node.child_count(), 3);
                assert_eq!(source.list.node.node_size(), 18);

                assert_eq!(source.index, index);
                assert_eq!(source.before, item_before);
                assert_eq!(source.item.child_count(), 1);
                assert_eq!(source.paragraph_before, paragraph_before);
                assert_eq!(source.content_start(), start);
                assert_eq!(source.content_end(), end);
                assert_eq!(source.paragraph.text_content(), text);
            }
        });
    }

    #[test]
    fn distinguishes_same_item_siblings_and_separate_lists() {
        with_root(fixture(), |root| {
            assert_eq!(
                list_item_relation(root, 6, 8).expect("same item"),
                ListItemRelation::SameItem,
            );
            assert_eq!(
                list_item_relation(root, 6, 16).expect("same list"),
                ListItemRelation::SiblingItems,
            );
            assert_eq!(
                list_item_relation(root, 16, 6).expect("reverse"),
                ListItemRelation::SiblingItems,
            );

            // Existing text queries still reject the unsupported editing
            // path instead of pretending the paragraphs share a parent.
            assert!(text_block_relation(root, 6, 16).is_err());

            assert_eq!(
                text_block_relation(root, 1, 22).expect("root paragraphs"),
                TextBlockRelation::SiblingBlocks,
            );
        });

        with_root(
            vec![
                json!({
                    "type": "bullet_list",
                    "content": [item("A")]
                }),
                json!({
                    "type": "bullet_list",
                    "content": [item("B")]
                }),
            ],
            |root| {
                assert_eq!(
                    list_item_relation(root, 3, 10).expect("different lists"),
                    ListItemRelation::DifferentLists,
                );

                let source = ListItemSource::resolve(root, 3).expect("bullet item");

                assert_eq!(source.list.kind, ListKind::Bullet);
            },
        );
    }

    #[test]
    fn item_ranges_preserve_text_endpoint_touching_rules() {
        with_root(fixture(), |root| {
            for (from, to, expected) in [
                (6, 6, vec![0]),
                (12, 12, vec![1]),
                (6, 12, vec![0]),
                (8, 16, vec![0, 1]),
                (12, 18, vec![1, 2]),
                (6, 18, vec![0, 1, 2]),
            ] {
                let selected = selected_list_items(root, from, to).expect("item range");

                let indices: Vec<_> = selected.iter().map(|source| source.index).collect();

                assert_eq!(indices, expected);

                for source in selected {
                    let resolved = ListItemSource::resolve(root, source.content_start())
                        .expect("resolve selected item");

                    assert_eq!(source.before, resolved.before);
                    assert_eq!(source.paragraph_before, resolved.paragraph_before,);
                    assert_eq!(source.content_end(), resolved.content_end(),);
                }
            }

            for selection in [
                TextSelection::new(
                    Position::from_utf16_offset(6),
                    Position::from_utf16_offset(18),
                ),
                TextSelection::new(
                    Position::from_utf16_offset(18),
                    Position::from_utf16_offset(6),
                ),
            ] {
                let selected = selected_list_items(
                    root,
                    selection.from().utf16_offset(),
                    selection.to().utf16_offset(),
                )
                .expect("direction-independent ordered range");

                assert_eq!(
                    selected
                        .iter()
                        .map(|source| source.index)
                        .collect::<Vec<_>>(),
                    vec![0, 1, 2],
                );
            }
        });
    }

    #[test]
    fn item_ranges_reject_different_lists_and_non_list_endpoints() {
        with_root(fixture(), |root| {
            assert!(selected_list_items(root, 1, 6).is_err());
            assert!(selected_list_items(root, 6, 22).is_err());

            assert!(matches!(
                selected_list_items(root, 18, 6),
                Err(DocumentError::InvalidPosition { position: 6 }),
            ));

            assert!(matches!(
                ListItemSource::resolve(root, 4),
                Err(DocumentError::InvalidPosition { position: 4 }),
            ));

            assert!(matches!(
                ListItemSource::resolve(root, 100),
                Err(DocumentError::InvalidPosition { position: 100 }),
            ));
        });

        with_root(
            vec![
                json!({
                    "type": "bullet_list",
                    "content": [item("A")]
                }),
                json!({
                    "type": "bullet_list",
                    "content": [item("B")]
                }),
            ],
            |root| {
                assert!(matches!(
                    selected_list_items(root, 3, 10),
                    Err(DocumentError::TransformFailed(_)),
                ));
            },
        );
    }

    #[test]
    fn local_resolution_does_not_validate_unrelated_sibling_items() {
        with_root(
            vec![json!({
                "type": "bullet_list",
                "content": [
                    item("A"),
                    {
                        "type": "list_item",
                        "content": [
                            paragraph("B"),
                            paragraph("C")
                        ]
                    },
                    item("D")
                ]
            })],
            |root| {
                let first = ListItemSource::resolve(root, 3).expect("first item");

                assert_eq!(first.index, 0);
                assert_eq!(first.paragraph.text_content(), "A");

                let last = ListItemSource::resolve(root, 16).expect("last item");

                assert_eq!(last.index, 2);
                assert_eq!(last.paragraph.text_content(), "D");

                assert!(ListItemSource::resolve(root, 8).is_err());
                assert!(selected_list_items(root, 3, 17).is_err());
            },
        );
    }

    #[test]
    fn queries_reject_nested_lists_and_lists_inside_quotes() {
        with_root(
            vec![json!({
                "type": "bullet_list",
                "content": [{
                    "type": "list_item",
                    "content": [
                        paragraph("A"),
                        {
                            "type": "bullet_list",
                            "content": [item("B")]
                        }
                    ]
                }]
            })],
            |root| {
                // The outer item has multiple blocks; the nested item has
                // an unsupported ancestor path.
                assert!(ListItemSource::resolve(root, 3).is_err());
                assert!(ListItemSource::resolve(root, 8).is_err());
            },
        );

        with_root(
            vec![json!({
                "type": "blockquote",
                "content": [{
                    "type": "bullet_list",
                    "content": [item("A")]
                }]
            })],
            |root| {
                assert!(ListItemSource::resolve(root, 4).is_err());
            },
        );
    }

    #[test]
    fn list_queries_do_not_enable_existing_editing_contexts() {
        use crate::document::text_block::editing_context_at;

        with_root(fixture(), |root| {
            assert!(ListItemSource::resolve(root, 6).is_ok());
            assert!(editing_context_at(root, 6).is_err());
            assert!(editing_context_at(root, 16).is_err());

            assert!(editing_context_at(root, 1).is_ok());
            assert!(editing_context_at(root, 22).is_ok());
        });
    }
}
