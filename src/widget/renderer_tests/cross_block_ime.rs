use super::super::{RichEdit, State};
use super::support::new_tree;
use crate::widget::renderer_tests::support::{TestRenderer, new_renderer};
use crate::{
    document::{Document, Mark, Position, TextPosition, TextSelection},
    editor::EditorState,
};
use iced::{
    Length, Size,
    advanced::{Widget, input_method, layout, widget::Tree},
};
use serde_json::json;

const PREFIX: &str = "a😀e\u{301}";

fn cross_block_editor(reverse: bool) -> EditorState {
    let document = Document::from_json(
        &json!({
            "type": "doc",
            "content": [
                {
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "before"
                    }]
                },
                {
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": format!("{PREFIX}CD"),
                        "marks": [{
                            "type": "strong"
                        }]
                    }]
                },
                {
                    "type": "paragraph"
                },
                {
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "selected middle"
                    }]
                },
                {
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "EFgh",
                        "marks": [{
                            "type": "em"
                        }]
                    }]
                },
                {
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "after"
                    }]
                }
            ]
        })
        .to_string(),
    )
    .expect("valid cross-block document");

    let views = document.paragraph_views().expect("ordinary projection");

    assert_eq!(views.len(), 6);

    let from = Position::from_utf16_offset(
        views[1].start().utf16_offset() + PREFIX.encode_utf16().count(),
    );

    let to = Position::from_utf16_offset(views[4].start().utf16_offset() + 2);

    let selection = if reverse {
        TextSelection::new(to, from)
    } else {
        TextSelection::new(from, to)
    };

    let mut editor = EditorState::new(document).expect("valid editor");

    editor
        .set_selection(selection)
        .expect("valid directional selection");

    editor
}

fn layout_editor(editor: &EditorState, tree: &mut Tree, renderer: &TestRenderer) {
    let mut widget = RichEdit::<()>::new(editor)
        .width(Length::Fixed(400.0))
        .height(Length::Fixed(240.0))
        .on_action(|_| ());

    <RichEdit<'_, ()> as Widget<(), iced::Theme, TestRenderer>>::layout(
        &mut widget,
        tree,
        renderer,
        &layout::Limits::new(Size::ZERO, Size::new(400.0, 240.0)),
    );

    assert!(!tree.state.downcast_ref::<State>().has_error);
}

fn displayed_texts(tree: &Tree) -> Vec<String> {
    tree.state
        .downcast_ref::<State>()
        .paragraphs
        .iter()
        .map(|item| item.view.as_ref().expect("document view").text().to_owned())
        .collect()
}

fn open_composition(tree: &mut Tree, editor: &EditorState) {
    let state = tree.state.downcast_mut::<State>();

    assert!(
        state
            .ime
            .handle(&input_method::Event::Opened, editor)
            .is_none()
    );
}

fn update_preedit(
    tree: &mut Tree,
    editor: &EditorState,
    text: &str,
    selection: std::ops::Range<usize>,
) {
    let state = tree.state.downcast_mut::<State>();

    assert!(
        state
            .ime
            .handle(
                &input_method::Event::Preedit(text.to_owned(), Some(selection),),
                editor,
            )
            .is_none()
    );
}

#[test]
fn cross_block_projection_preserves_marks_and_original_position_mapping() {
    for reverse in [false, true] {
        let editor = cross_block_editor(reverse);
        let selection = editor.selection();

        let original = editor.document().to_json().expect("serialize original");

        let original_views = editor
            .document()
            .paragraph_views()
            .expect("ordinary projection");

        let original_prefix =
            Position::from_utf16_offset(original_views[1].start().utf16_offset() + 1);

        let original_suffix =
            Position::from_utf16_offset(original_views[4].start().utf16_offset() + 3);

        let preedit = "中😀";

        let views = editor
            .document()
            .composition_paragraph_views(
                selection,
                preedit,
                Some("中".len()),
                Some(&[Mark::Underline]),
            )
            .expect("cross-block composition projection");

        assert_eq!(views.len(), 3);
        assert_eq!(views[0].text(), "before");
        assert_eq!(views[1].text(), format!("{PREFIX}{preedit}gh"));
        assert_eq!(views[2].text(), "after");

        let fragments: Vec<_> = views[1]
            .marked_fragments()
            .map(|(text, marks)| (text.to_owned(), marks.to_vec()))
            .collect();

        assert_eq!(
            fragments,
            vec![
                (PREFIX.to_owned(), vec![Mark::Strong]),
                (preedit.to_owned(), vec![Mark::Underline]),
                ("gh".to_owned(), vec![Mark::Emphasis]),
            ]
        );

        // The active head maps to the IME cursor in either direction.
        assert_eq!(
            views[1].text_position(selection.head()),
            Some(TextPosition {
                line: 0,
                byte: PREFIX.len() + "中".len(),
            })
        );

        // Retained prefix and suffix positions keep their original sources.
        assert_eq!(
            views[1].text_position(original_prefix),
            Some(TextPosition { line: 0, byte: 1 })
        );

        let suffix_byte = PREFIX.len() + preedit.len() + 1;

        assert_eq!(
            views[1].text_position(original_suffix),
            Some(TextPosition {
                line: 0,
                byte: suffix_byte,
            })
        );

        assert_eq!(
            views[1].document_position(TextPosition {
                line: 0,
                byte: suffix_byte,
            }),
            Some(original_suffix)
        );

        // A hit inside the temporary text maps to the replacement start.
        assert_eq!(
            views[1].document_position(TextPosition {
                line: 0,
                byte: PREFIX.len(),
            }),
            Some(selection.from())
        );

        assert_eq!(
            editor
                .document()
                .to_json()
                .expect("serialize after projection"),
            original
        );
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());
    }
}

#[test]
fn cross_block_projection_rejects_invalid_preedit_cursor_boundaries() {
    let editor = cross_block_editor(false);

    let original = editor.document().to_json().expect("serialize original");

    // "中😀" occupies seven UTF-8 bytes.
    for cursor in [1, 4, 8] {
        assert!(
            editor
                .document()
                .composition_paragraph_views(editor.selection(), "中😀", Some(cursor), None,)
                .is_err(),
            "cursor {cursor} must be rejected"
        );
    }

    assert_eq!(
        editor
            .document()
            .to_json()
            .expect("serialize after rejection"),
        original
    );
    assert!(!editor.can_undo());
}

#[test]
fn cross_block_preedit_updates_layout_and_cancellation_restores_original_views() {
    let renderer = new_renderer();

    for reverse in [false, true] {
        let editor = cross_block_editor(reverse);
        let selection = editor.selection();

        let original = editor.document().to_json().expect("serialize original");

        let mut tree = new_tree(&editor);

        layout_editor(&editor, &mut tree, &renderer);
        let original_texts = displayed_texts(&tree);

        assert_eq!(original_texts.len(), 6);

        open_composition(&mut tree, &editor);
        update_preedit(&mut tree, &editor, "中", 3..3);
        layout_editor(&editor, &mut tree, &renderer);

        assert_eq!(
            displayed_texts(&tree),
            vec![
                "before".to_owned(),
                format!("{PREFIX}中gh"),
                "after".to_owned(),
            ]
        );

        // Select the emoji inside a multiline preedit.
        update_preedit(&mut tree, &editor, "中\n😀", 4..8);
        layout_editor(&editor, &mut tree, &renderer);

        assert_eq!(
            displayed_texts(&tree),
            vec![
                "before".to_owned(),
                format!("{PREFIX}中"),
                "😀gh".to_owned(),
                "after".to_owned(),
            ]
        );

        {
            let state = tree.state.downcast_ref::<State>();
            let first = state.paragraphs[1]
                .view
                .as_ref()
                .expect("first preedit paragraph");
            let second = &state.paragraphs[2];
            let view = second.view.as_ref().expect("second preedit paragraph");

            assert_eq!(first.text_position(selection.head()), None);
            assert_eq!(
                view.text_position(selection.head()),
                Some(TextPosition { line: 0, byte: 4 }),
            );

            let caret = state
                .caret_bounds(selection.head())
                .expect("preedit cursor geometry");

            assert_eq!(caret.y, second.origin.y);
            assert!(!state.composition_bounds().is_empty());

            assert!(!state.composition_selection_bounds().is_empty());
        }
        assert_eq!(
            editor
                .document()
                .to_json()
                .expect("serialize during preedit"),
            original
        );
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        {
            let state = tree.state.downcast_mut::<State>();

            state.ime.cancel();

            assert!(
                state
                    .ime
                    .handle(&input_method::Event::Commit("迟到".to_owned()), &editor,)
                    .is_none()
            );

            state.ime.handle(&input_method::Event::Closed, &editor);
        }

        layout_editor(&editor, &mut tree, &renderer);

        assert_eq!(displayed_texts(&tree), original_texts);
        assert_eq!(
            editor
                .document()
                .to_json()
                .expect("serialize after cancellation"),
            original
        );
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());
    }
}

#[test]
fn cross_block_composition_commit_matches_preview_and_is_one_history_event() {
    let renderer = new_renderer();

    for reverse in [false, true] {
        let mut editor = cross_block_editor(reverse);
        let original_selection = editor.selection();

        let original = editor.document().to_json().expect("serialize original");

        let mut tree = new_tree(&editor);

        open_composition(&mut tree, &editor);
        update_preedit(&mut tree, &editor, "中😀", 7..7);
        layout_editor(&editor, &mut tree, &renderer);

        let preview = displayed_texts(&tree);

        let action = tree
            .state
            .downcast_mut::<State>()
            .ime
            .handle(&input_method::Event::Commit("中😀".to_owned()), &editor)
            .expect("one contextual commit action");

        editor.apply(action).expect("commit composition");
        layout_editor(&editor, &mut tree, &renderer);

        assert_eq!(displayed_texts(&tree), preview);
        assert!(tree.state.downcast_ref::<State>().ime.preedit().is_none());

        let cursor = Position::from_utf16_offset(
            original_selection.from().utf16_offset() + "中😀".encode_utf16().count(),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(cursor));

        let committed = editor
            .document()
            .to_json()
            .expect("serialize committed document");

        assert_ne!(committed, original);
        assert!(editor.can_undo());

        editor.undo().expect("undo composition");

        assert_eq!(
            editor.document().to_json().expect("serialize after undo"),
            original
        );
        assert_eq!(editor.selection(), original_selection);
        assert!(!editor.can_undo());
        assert!(editor.can_redo());

        editor.redo().expect("redo composition");

        assert_eq!(
            editor.document().to_json().expect("serialize after redo"),
            committed
        );
        assert_eq!(editor.selection(), TextSelection::cursor(cursor));

        layout_editor(&editor, &mut tree, &renderer);
        assert_eq!(displayed_texts(&tree), preview);
    }
}

#[test]
fn changing_selection_discards_cross_block_preedit_and_stale_commit() {
    let renderer = new_renderer();
    let mut editor = cross_block_editor(false);

    let original = editor.document().to_json().expect("serialize original");

    let replacement_start = editor.selection().from();
    let mut tree = new_tree(&editor);

    open_composition(&mut tree, &editor);
    update_preedit(&mut tree, &editor, "中", 3..3);
    layout_editor(&editor, &mut tree, &renderer);

    assert_eq!(displayed_texts(&tree).len(), 3);

    let new_selection = TextSelection::cursor(replacement_start);

    editor
        .set_selection(new_selection)
        .expect("move selection outside composition context");

    let action = tree
        .state
        .downcast_mut::<State>()
        .ime
        .handle(&input_method::Event::Commit("迟到".to_owned()), &editor);

    assert!(action.is_none());

    layout_editor(&editor, &mut tree, &renderer);

    assert_eq!(displayed_texts(&tree).len(), 6);
    assert!(tree.state.downcast_ref::<State>().ime.preedit().is_none());
    assert_eq!(editor.selection(), new_selection);
    assert_eq!(
        editor
            .document()
            .to_json()
            .expect("serialize after stale commit"),
        original
    );
    assert!(!editor.can_undo());
}

#[test]
fn mixed_code_preedit_keeps_the_marked_suffix_in_its_own_paragraph() {
    let pos = Position::from_utf16_offset;

    for reverse in [false, true] {
        let document = Document::from_json(
            &json!({
                "type": "doc",
                "content": [
                    {
                        "type": "code_block",
                        "content": [{"type": "text", "text": "abcd"}]
                    },
                    {
                        "type": "paragraph",
                        "content": [{
                            "type": "text",
                            "text": "efgh",
                            "marks": [{"type": "strong"}]
                        }]
                    },
                    {
                        "type": "paragraph",
                        "content": [{"type": "text", "text": "tail"}]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid mixed document");

        let mut editor = EditorState::new(document).expect("editor");

        let selection = if reverse {
            TextSelection::new(pos(9), pos(3))
        } else {
            TextSelection::new(pos(3), pos(9))
        };

        editor.set_selection(selection).expect("select range");

        let original = editor.document().to_json().expect("serialize source");
        let context = editor.composition_context();

        let preview = editor
            .document()
            .composition_paragraph_views(selection, "中", Some(3), None)
            .expect("project mixed selection");

        assert_eq!(
            preview.iter().map(|view| view.text()).collect::<Vec<_>>(),
            ["ab中", "gh", "tail"],
        );

        assert_eq!(
            preview[1].marked_fragments().collect::<Vec<_>>(),
            vec![("gh", &[Mark::Strong][..])],
        );

        assert_eq!(
            preview[0].text_position(selection.head()),
            Some(TextPosition { line: 0, byte: 5 }),
        );
        assert_eq!(preview[1].text_position(selection.head()), None);

        // Hit testing uses source positions even though these blocks have
        // moved in the temporary candidate.
        assert_eq!(
            preview[1].document_position(TextPosition { line: 0, byte: 2 }),
            Some(pos(11)),
        );
        assert_eq!(
            preview[2].document_position(TextPosition { line: 0, byte: 0 }),
            Some(pos(13)),
        );

        assert_eq!(
            editor.document().to_json().expect("unchanged source"),
            original
        );
        assert_eq!(editor.selection(), selection);
        assert!(editor.is_composition_context_current(&context));
        assert!(!editor.can_undo());

        editor
            .commit_composition_in_context(&context, "中")
            .expect("commit mixed selection");

        let committed = editor
            .document()
            .paragraph_views()
            .expect("committed views");

        assert_eq!(preview.len(), committed.len());
        for (temporary, installed) in preview.iter().zip(&committed) {
            assert!(temporary.has_same_content(installed));
        }

        editor.undo().expect("undo composition");
        assert_eq!(
            editor.document().to_json().expect("restored source"),
            original
        );
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());
    }
}

#[test]
fn list_through_paragraph_to_code_preedit_matches_commit_and_cancels_cleanly() {
    let renderer = new_renderer();
    let pos = Position::from_utf16_offset;

    let item = |text: &str| {
        json!({
            "type": "list_item",
            "content": [{
                "type": "paragraph",
                "content": [{"type": "text", "text": text}],
            }],
        })
    };

    for reverse in [false, true] {
        let document = Document::from_json(
            &json!({
                "type": "doc",
                "content": [
                    {
                        "type": "ordered_list",
                        "attrs": {"order": 9},
                        "content": [item("first"), item("abcd"), item("selected")],
                    },
                    {
                        "type": "paragraph",
                        "content": [{"type": "text", "text": "middle"}],
                    },
                    {
                        "type": "code_block",
                        "content": [{"type": "text", "text": "efgh\nij"}],
                    },
                    {
                        "type": "paragraph",
                        "content": [{"type": "text", "text": "outside"}],
                    }
                ],
            })
            .to_string(),
        )
        .expect("valid document");

        let mut editor = EditorState::new(document).expect("editor");

        let selection = if reverse {
            TextSelection::new(pos(42), pos(14))
        } else {
            TextSelection::new(pos(14), pos(42))
        };

        editor.set_selection(selection).expect("select range");

        let original = editor.document().to_json().expect("serialize");
        let source = editor.document().paragraph_views().expect("source views");
        let outside = source.last().expect("outside paragraph").start();
        let raw = "中\r\n😀";

        let mut tree = new_tree(&editor);

        open_composition(&mut tree, &editor);
        update_preedit(&mut tree, &editor, raw, 4..4);
        layout_editor(&editor, &mut tree, &renderer);

        let expected = ["first", "ab中", "😀gh\nij", "outside"];

        assert_eq!(displayed_texts(&tree), expected);

        {
            let state = tree.state.downcast_ref::<State>();
            assert!(!state.has_error);

            for (index, number) in [9, 10, 11].into_iter().enumerate() {
                let view = state.paragraphs[index].view.as_ref().expect("list view");
                let item = view
                    .container()
                    .and_then(|container| container.list_item())
                    .expect("projected list item");

                assert_eq!(item.index(), index);
                assert_eq!(item.number(), Some(number));
                assert_eq!(item.list().item_count(), 3);
            }

            let second = state.paragraphs[2].view.as_ref().expect("active item");

            // Raw offset 4 lies between CR and LF. Its owner is the
            // downstream item, before the emoji.
            assert_eq!(
                second.text_position(selection.head()),
                Some(TextPosition { line: 0, byte: 0 }),
            );

            assert_eq!(
                state.paragraphs[1]
                    .view
                    .as_ref()
                    .expect("first replacement item")
                    .text_position(selection.head()),
                None,
            );

            assert!(state.caret_bounds(selection.head()).is_some());

            assert_eq!(
                state.paragraphs[3]
                    .view
                    .as_ref()
                    .expect("outside paragraph")
                    .document_position(TextPosition { line: 0, byte: 0 }),
                Some(outside),
            );
        }

        assert_eq!(editor.document().to_json().expect("unchanged"), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        {
            let state = tree.state.downcast_mut::<State>();
            state.ime.cancel();
            assert!(
                state
                    .ime
                    .handle(&input_method::Event::Commit("迟到".to_owned()), &editor)
                    .is_none()
            );
            state.ime.handle(&input_method::Event::Closed, &editor);
        }

        layout_editor(&editor, &mut tree, &renderer);
        assert_eq!(displayed_texts(&tree).len(), source.len());
        assert_eq!(editor.document().to_json().expect("after cancel"), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        open_composition(&mut tree, &editor);
        update_preedit(&mut tree, &editor, raw, 9..9);
        layout_editor(&editor, &mut tree, &renderer);

        let action = tree
            .state
            .downcast_mut::<State>()
            .ime
            .handle(&input_method::Event::Commit(raw.to_owned()), &editor)
            .expect("contextual commit");

        editor.apply(action).expect("apply composition");
        layout_editor(&editor, &mut tree, &renderer);

        assert_eq!(displayed_texts(&tree), expected);

        let committed: serde_json::Value =
            serde_json::from_str(&editor.document().to_json().expect("serialize commit"))
                .expect("committed JSON");

        assert_eq!(
            committed["content"][0]["content"][2]["content"][0]["content"][1]["type"],
            "hard_break",
        );

        editor.undo().expect("undo one composition");
        assert_eq!(editor.document().to_json().expect("after undo"), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        editor.redo().expect("redo composition");
        layout_editor(&editor, &mut tree, &renderer);
        assert_eq!(displayed_texts(&tree), expected);
    }
}
