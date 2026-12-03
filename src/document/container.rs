use std::{ops::Range, sync::Arc};

use super::list::ListKind;

/// Container semantics represented by document projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContainerKind {
    Blockquote,
    ListItem,
}

/// Shared semantic metadata for one projected list.
///
/// This contains no renderer-dependent geometry or stable node identity.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ListView {
    kind: ListKind,
    range: Range<usize>,
    item_count: usize,
}

impl ListView {
    pub(super) fn new(kind: ListKind, range: Range<usize>, item_count: usize) -> Self {
        Self {
            kind,
            range,
            item_count,
        }
    }

    pub(crate) fn kind(&self) -> ListKind {
        self.kind
    }

    pub(crate) fn range(&self) -> &Range<usize> {
        &self.range
    }

    pub(crate) fn item_count(&self) -> usize {
        self.item_count
    }
}

/// One projected item's source span and relationship to its shared list.
///
/// The index belongs to the projected list. During composition, multiple
/// source items may become one projected item, while ranges continue to
/// refer to the unchanged source document.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ListItemView {
    range: Range<usize>,
    index: usize,
    list: Arc<ListView>,
}

impl ListItemView {
    pub(crate) fn range(&self) -> &Range<usize> {
        &self.range
    }

    pub(crate) fn index(&self) -> usize {
        self.index
    }

    pub(crate) fn list(&self) -> &ListView {
        &self.list
    }

    /// Decimal numbering is derived, never inserted into document text.
    pub(crate) fn number(&self) -> Option<u32> {
        match self.list.kind {
            ListKind::Bullet => None,
            ListKind::Ordered { order } => {
                let index =
                    u32::try_from(self.index).expect("projected ordered list index was validated");

                Some(
                    order
                        .checked_add(index)
                        .expect("projected list numbering was validated"),
                )
            }
        }
    }
}

/// Renderer-independent metadata associated with one text projection.
///
/// Ranges use source document positions, including boundary tokens.
/// Sharing is local to a projection snapshot, not stable node identity.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ContainerView {
    Blockquote { range: Range<usize> },
    ListItem(ListItemView),
}

impl ContainerView {
    pub(super) fn blockquote(range: Range<usize>) -> Self {
        Self::Blockquote { range }
    }

    pub(super) fn in_list(range: Range<usize>, index: usize, list: Arc<ListView>) -> Self {
        Self::ListItem(ListItemView { range, index, list })
    }

    pub(crate) fn kind(&self) -> ContainerKind {
        match self {
            Self::Blockquote { .. } => ContainerKind::Blockquote,
            Self::ListItem(_) => ContainerKind::ListItem,
        }
    }

    pub(crate) fn range(&self) -> &Range<usize> {
        match self {
            Self::Blockquote { range } => range,
            Self::ListItem(item) => item.range(),
        }
    }

    pub(crate) fn list_item(&self) -> Option<&ListItemView> {
        match self {
            Self::Blockquote { .. } => None,
            Self::ListItem(item) => Some(item),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, Position, TextSelection};

    fn document() -> Document {
        Document::from_json(
            &serde_json::json!({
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
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "D"}]
                            }
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid document")
    }

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    #[test]
    fn projection_shares_metadata_only_within_the_same_container() {
        let document = document();
        let views = document.paragraph_views().expect("projection");

        assert_eq!(views.len(), 4);
        assert!(views[0].container().is_none());

        let first = views[1].container().expect("first quote");
        let second = views[2].container().expect("same quote");
        let separate = views[3].container().expect("separate quote");

        assert!(std::ptr::eq(first, second));
        assert!(!std::ptr::eq(first, separate));

        assert_eq!(first.kind(), ContainerKind::Blockquote);
        assert_eq!(first.range(), &(3..11));
        assert_eq!(separate.range(), &(11..16));

        assert_eq!(views[1].start(), position(5));
        assert_eq!(views[2].start(), position(8));
        assert_eq!(views[3].start(), position(13));
    }

    #[test]
    fn composition_preserves_original_container_metadata() {
        let document = document();
        let original = document.to_json().expect("serialize original");

        let ordinary = document.paragraph_views().expect("projection");

        let composed = document
            .composition_paragraph_views(
                TextSelection::new(position(9), position(5)),
                "中",
                Some(3),
                None,
            )
            .expect("compose within quote");

        assert_eq!(composed.len(), 3);
        assert_eq!(composed[1].text(), "中");
        assert_eq!(composed[1].start(), position(5));

        // Compare values across snapshots, not allocation identities.
        assert_eq!(composed[1].container(), ordinary[1].container(),);
        assert_eq!(composed[2].container(), ordinary[3].container(),);

        assert_eq!(document.to_json().expect("serialize source"), original,);
    }
    #[test]
    fn composition_across_quotes_keeps_the_unselected_right_tail_separate() {
        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "blockquote",
                        "content": [{
                            "type": "paragraph",
                            "content": [{"type": "text", "text": "abcd"}]
                        }]
                    },
                    {
                        "type": "blockquote",
                        "content": [
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "efgh"}]
                            },
                            {
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "keep"}]
                            }
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid quotes");

        let original = document.to_json().expect("serialize");
        let ordinary = document.paragraph_views().expect("source views");

        for reverse in [false, true] {
            let selection = if reverse {
                TextSelection::new(position(12), position(4))
            } else {
                TextSelection::new(position(4), position(12))
            };

            let preview = document
                .composition_paragraph_views(selection, "中", Some(3), None)
                .expect("preview across quotes");

            assert_eq!(preview.len(), 2);
            assert_eq!(preview[0].text(), "ab中gh");
            assert_eq!(preview[1].text(), "keep");

            let left = preview[0].container().expect("left quote");
            let right = preview[1].container().expect("right quote");

            assert_eq!(left.kind(), ContainerKind::Blockquote);
            assert_eq!(right.kind(), ContainerKind::Blockquote);
            assert!(left.range().end <= right.range().start);

            assert_eq!(preview[1].start(), ordinary[2].start());
            assert_eq!(document.to_json().expect("unchanged document"), original);
        }
    }
    fn list_document() -> Document {
        Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [{"type": "text", "text": "P"}]
                    },
                    {
                        "type": "ordered_list",
                        "attrs": {"order": 9},
                        "content": [
                            {
                                "type": "list_item",
                                "content": [{
                                    "type": "paragraph",
                                    "content": [{"type": "text", "text": "A"}]
                                }]
                            },
                            {
                                "type": "list_item",
                                "content": [{
                                    "type": "paragraph",
                                    "content": [{"type": "text", "text": "B"}]
                                }]
                            }
                        ]
                    },
                    {
                        "type": "bullet_list",
                        "content": [{
                            "type": "list_item",
                            "content": [{
                                "type": "paragraph",
                                "content": [{"type": "text", "text": "C"}]
                            }]
                        }]
                    },
                    {
                        "type": "blockquote",
                        "content": [{
                            "type": "paragraph",
                            "content": [{"type": "text", "text": "Q"}]
                        }]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid list document")
    }

    #[test]
    fn list_projection_preserves_ranges_indices_and_shared_list_metadata() {
        let document = list_document();
        let original = document.to_json().expect("serialize source");
        let views = document.paragraph_views().expect("semantic projection");

        assert_eq!(views.len(), 5);

        assert!(views[0].container().is_none());

        let first_container = views[1].container().expect("first item");
        let first = first_container.list_item().expect("item metadata");
        let second = views[2]
            .container()
            .expect("second item")
            .list_item()
            .expect("item metadata");

        assert_eq!(first_container.kind(), ContainerKind::ListItem);
        assert_eq!(first_container.range(), &(4..9));
        assert_eq!(first.range(), &(4..9));
        assert_eq!(second.range(), &(9..14));

        assert_eq!(first.index(), 0);
        assert_eq!(second.index(), 1);

        assert_eq!(first.number(), Some(9));
        assert_eq!(second.number(), Some(10));

        assert_eq!(
            first.list().kind(),
            crate::document::list::ListKind::Ordered { order: 9 },
        );
        assert_eq!(first.list().range(), &(3..15));
        assert_eq!(first.list().item_count(), 2);

        assert!(std::ptr::eq(first.list(), second.list()));
        assert!(!std::ptr::eq(
            views[1].container().expect("first item"),
            views[2].container().expect("second item"),
        ));

        assert_eq!(views[1].start(), position(6));
        assert_eq!(views[2].start(), position(11));
        assert_eq!(views[1].text(), "A");
        assert_eq!(views[2].text(), "B");

        let bullet = views[3]
            .container()
            .expect("bullet item")
            .list_item()
            .expect("bullet metadata");

        assert_eq!(bullet.number(), None);
        assert_eq!(bullet.list().range(), &(15..22));
        assert_eq!(bullet.range(), &(16..21));
        assert_eq!(views[3].start(), position(18));

        assert!(!std::ptr::eq(first.list(), bullet.list()));

        let quote = views[4].container().expect("quote");
        assert_eq!(quote.kind(), ContainerKind::Blockquote);
        assert_eq!(quote.range(), &(22..27));
        assert!(quote.list_item().is_none());

        assert_eq!(
            document.to_json().expect("source remains unchanged"),
            original,
        );
    }

    #[test]
    fn list_metadata_compares_by_value_across_projection_snapshots() {
        let document = list_document();

        let first = document.paragraph_views().expect("first snapshot");
        let second = document.paragraph_views().expect("second snapshot");

        assert_eq!(first.len(), second.len());

        for (left, right) in first.iter().zip(&second) {
            assert_eq!(left.start(), right.start());
            assert_eq!(left.text(), right.text());
            assert_eq!(left.container(), right.container());
        }

        let left = first[1]
            .container()
            .expect("item")
            .list_item()
            .expect("list item");

        let right = second[1]
            .container()
            .expect("item")
            .list_item()
            .expect("list item");

        assert!(!std::ptr::eq(left.list(), right.list()));
    }

    #[test]
    fn list_composition_projects_supported_ranges_without_mutating_source() {
        let document = list_document();

        let original = document.to_json().expect("serialize source");

        for selection in [
            TextSelection::cursor(position(6)),
            TextSelection::new(position(6), position(12)),
        ] {
            let views = document
                .composition_paragraph_views(selection, "中", Some(3), None)
                .expect("list composition");

            let first = views[1]
                .container()
                .expect("container")
                .list_item()
                .expect("list item");

            assert_eq!(first.index(), 0);
            assert_eq!(first.number(), Some(9));

            let expected_count = if selection.is_empty() { 2 } else { 1 };

            assert_eq!(first.list().item_count(), expected_count,);

            assert!(document.ensure_text_edit_allowed(selection).is_ok());

            assert!(
                document
                    .composition_paragraph_views(selection, "中", Some(1), None,)
                    .is_err()
            );

            for text in ["中\n文", "中\r\n文", "中\r文"] {
                let multiline = document
                    .composition_paragraph_views(selection, text, Some(0), None)
                    .expect("multiline composition");

                let item = multiline[1]
                    .container()
                    .expect("container")
                    .list_item()
                    .expect("list item");

                assert_eq!(item.list().item_count(), expected_count + 1,);
            }
        }

        assert_eq!(document.to_json().expect("source unchanged"), original,);
    }

    #[test]
    fn multiline_list_preedit_maps_raw_cursors_and_separator_selections() {
        use crate::document::{Mark, TextPosition};

        let document = list_document();
        let original = document.to_json().expect("serialize source");

        let preedit = "中\r\n\r\n😀\r";

        for reverse in [false, true] {
            let selection = if reverse {
                TextSelection::new(position(12), position(6))
            } else {
                TextSelection::new(position(6), position(12))
            };

            for (cursor, active_item) in [
                (0, 0),
                (3, 0),
                (4, 1),
                (5, 1),
                (6, 2),
                (7, 2),
                (11, 2),
                (12, 3),
            ] {
                let views = document
                    .composition_paragraph_views(
                        selection,
                        preedit,
                        Some(cursor),
                        Some(&[Mark::Strong]),
                    )
                    .expect("multiline preview");

                assert_eq!(views.len(), 7);

                assert_eq!(
                    views[1..5]
                        .iter()
                        .map(|view| view.text())
                        .collect::<Vec<_>>(),
                    vec!["中", "", "😀", ""],
                );

                for (index, view) in views[1..5].iter().enumerate() {
                    let item = view
                        .container()
                        .expect("container")
                        .list_item()
                        .expect("list item");

                    assert_eq!(item.index(), index);
                    assert_eq!(item.number(), Some(9 + index as u32),);
                    assert_eq!(item.list().item_count(), 4);
                    assert_eq!(item.range(), &(4..14));

                    assert_eq!(
                        view.text_position(selection.head()).is_some(),
                        index == active_item,
                    );
                }

                assert_eq!(
                    views[2].document_position(TextPosition { line: 0, byte: 0 }),
                    Some(selection.from()),
                );

                // The raw range crosses two CRLF separators,
                // including the separator after an empty item.
                assert!(views[1].composition_break_selected(&(4..6)));
                assert!(views[2].composition_break_selected(&(4..6)));
                assert!(!views[3].composition_break_selected(&(4..6)));

                for view in &views[1..5] {
                    assert!(view.composition_selection_range(&(4..6)).is_none());
                }

                assert_eq!(
                    views[1]
                        .marked_fragments()
                        .map(|(text, marks)| { (text.to_owned(), marks.to_vec()) })
                        .collect::<Vec<_>>(),
                    vec![("中".to_owned(), vec![Mark::Strong])],
                );

                assert_eq!(
                    views[3]
                        .marked_fragments()
                        .map(|(text, marks)| { (text.to_owned(), marks.to_vec()) })
                        .collect::<Vec<_>>(),
                    vec![("😀".to_owned(), vec![Mark::Strong])],
                );
            }
        }

        assert_eq!(document.to_json().expect("source unchanged"), original,);
    }

    #[test]
    fn multiline_list_preedit_preserves_source_hard_breaks_and_marks() {
        use crate::{document::Mark, editor::EditorState};

        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [{
                    "type": "ordered_list",
                    "attrs": {"order": 7},
                    "content": [{
                        "type": "list_item",
                        "content": [{
                            "type": "paragraph",
                            "content": [
                                {"type": "text", "text": "😀a"},
                                {"type": "hard_break"},
                                {
                                    "type": "text",
                                    "text": "b",
                                    "marks": [{"type": "code"}]
                                }
                            ]
                        }]
                    }]
                }]
            })
            .to_string(),
        )
        .expect("document");

        let mut editor = EditorState::new(document).expect("editor");

        editor
            .set_selection(TextSelection::cursor(position(6)))
            .expect("cursor before source hard break");

        editor.toggle_mark(Mark::Strong).expect("stored mark");

        let original = editor.document().to_json().expect("serialize");

        let preview = editor
            .document()
            .composition_paragraph_views(
                editor.selection(),
                "中\n😀",
                Some(8),
                editor.stored_marks(),
            )
            .expect("preview");

        assert_eq!(
            preview.iter().map(|view| view.text()).collect::<Vec<_>>(),
            vec!["😀a中", "😀\nb"],
        );

        let fragments = |views: &[crate::document::ParagraphView]| {
            views
                .iter()
                .map(|view| {
                    view.marked_fragments()
                        .map(|(text, marks)| (text.to_owned(), marks.to_vec()))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };

        let preview_fragments = fragments(&preview);

        assert_eq!(
            preview_fragments[0],
            vec![
                ("😀a".to_owned(), vec![]),
                ("中".to_owned(), vec![Mark::Strong]),
            ],
        );

        assert_eq!(
            preview_fragments[1],
            vec![
                ("😀".to_owned(), vec![Mark::Strong]),
                ("\n".to_owned(), vec![]),
                ("b".to_owned(), vec![Mark::Code]),
            ],
        );

        assert_eq!(
            editor.document().to_json().expect("source unchanged"),
            original,
        );

        editor.commit_composition("中\n😀").expect("commit");

        let committed = editor
            .document()
            .paragraph_views()
            .expect("committed projection");

        assert_eq!(fragments(&committed), preview_fragments);

        assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);

        editor.undo().expect("undo");

        assert_eq!(editor.document().to_json().expect("serialize"), original,);
    }
}
