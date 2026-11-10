use super::super::{LINE_HEIGHT, RichEdit, State};
use super::support::new_tree;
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

fn layout_editor(editor: &EditorState, tree: &mut Tree, renderer: &iced::Renderer) {
    let mut widget = RichEdit::<()>::new(editor)
        .width(Length::Fixed(400.0))
        .height(Length::Fixed(240.0))
        .on_action(|_| ());

    <RichEdit<'_, ()> as Widget<(), iced::Theme, iced::Renderer>>::layout(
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
    let renderer = iced::Renderer::new(Default::default());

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
                format!("{PREFIX}中\n😀gh"),
                "after".to_owned(),
            ]
        );

        {
            let state = tree.state.downcast_ref::<State>();
            let item = &state.paragraphs[1];
            let view = item.view.as_ref().expect("composed view");

            assert_eq!(
                view.text_position(selection.head()),
                Some(TextPosition { line: 1, byte: 4 })
            );

            let caret = state
                .caret_bounds(selection.head())
                .expect("preedit cursor geometry");

            assert_eq!(caret.y, item.origin.y + LINE_HEIGHT);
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
    let renderer = iced::Renderer::new(Default::default());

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
    let renderer = iced::Renderer::new(Default::default());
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
