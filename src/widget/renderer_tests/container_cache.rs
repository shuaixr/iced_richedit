use super::super::{BLOCKQUOTE_INDENT, PADDING, RichEdit, State};
use super::support::new_tree;
use crate::{
    document::{Document, Position, TextSelection},
    editor::EditorState,
};
use iced::advanced::text::Paragraph as _;
use iced::{
    Length, Size,
    advanced::{Widget, input_method, layout, widget::Tree},
};
use serde_json::{Value, json};

const WIDTH: f32 = 220.0;
const HEIGHT: f32 = 300.0;

fn position(offset: usize) -> Position {
    Position::from_utf16_offset(offset)
}

fn editor_with(content: Value) -> EditorState {
    let document = Document::from_json(
        &json!({
            "type": "doc",
            "content": content
        })
        .to_string(),
    )
    .expect("valid document");

    EditorState::new(document).expect("valid editor")
}

fn quoted_editor() -> EditorState {
    editor_with(json!([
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
    ]))
}

fn layout_editor(editor: &EditorState, tree: &mut Tree, renderer: &iced::Renderer) {
    let mut widget = RichEdit::<()>::new(editor)
        .width(Length::Fixed(WIDTH))
        .height(Length::Fixed(HEIGHT))
        .on_action(|_| ());

    <RichEdit<'_, ()> as Widget<(), iced::Theme, iced::Renderer>>::layout(
        &mut widget,
        tree,
        renderer,
        &layout::Limits::new(Size::ZERO, Size::new(WIDTH, HEIGHT)),
    );

    assert!(!tree.state.downcast_ref::<State>().has_error);
}

/// Compares reused layout against a fresh layout without composition.
fn assert_matches_fresh(editor: &EditorState, tree: &Tree, renderer: &iced::Renderer) {
    let mut fresh_tree = new_tree(editor);
    layout_editor(editor, &mut fresh_tree, renderer);

    let cached = tree.state.downcast_ref::<State>();
    let fresh = fresh_tree.state.downcast_ref::<State>();

    assert_eq!(cached.paragraphs.len(), fresh.paragraphs.len());

    for (cached, fresh) in cached.paragraphs.iter().zip(&fresh.paragraphs) {
        assert_eq!(cached.origin, fresh.origin);
        assert_eq!(cached.height, fresh.height);
        assert_eq!(cached.paragraph.bounds(), fresh.paragraph.bounds());
        assert_eq!(cached.paragraph.min_bounds(), fresh.paragraph.min_bounds(),);
    }

    assert_eq!(cached.blockquote_bounds(), fresh.blockquote_bounds(),);
    assert_eq!(
        cached.caret_bounds(editor.selection().head()),
        fresh.caret_bounds(editor.selection().head()),
    );
}

#[test]
fn document_offset_changes_reuse_quoted_text_and_update_position_mapping() {
    let renderer = iced::Renderer::new(Default::default());
    let mut editor = quoted_editor();
    let mut tree = new_tree(&editor);

    layout_editor(&editor, &mut tree, &renderer);

    let (previous, old_start, old_range) = {
        let state = tree.state.downcast_ref::<State>();
        let item = &state.paragraphs[1];
        let view = item.view.as_ref().expect("quoted view");

        (
            item.paragraph.clone(),
            view.start(),
            view.container().expect("quote metadata").range().clone(),
        )
    };

    // Change only the preceding root paragraph.
    editor
        .set_selection(TextSelection::cursor(position(1)))
        .expect("root cursor");
    editor.insert_text("x").expect("insert preceding text");

    layout_editor(&editor, &mut tree, &renderer);

    let state = tree.state.downcast_ref::<State>();
    let item = &state.paragraphs[1];
    let view = item.view.as_ref().expect("updated quoted view");

    assert!(std::ptr::eq(previous.buffer(), item.paragraph.buffer(),));

    assert_eq!(view.start(), position(old_start.utf16_offset() + 1),);

    let range = view.container().expect("updated quote metadata").range();

    assert_eq!(range, &(old_range.start + 1..old_range.end + 1),);

    let caret = state
        .caret_bounds(view.start())
        .expect("caret at updated document position");

    assert_eq!(caret.y, item.origin.y);

    assert_matches_fresh(&editor, &tree, &renderer);
}

#[test]
fn quote_width_changes_match_fresh_layout_after_wrap_and_unwrap() {
    let renderer = iced::Renderer::new(Default::default());

    let mut editor = editor_with(json!([
        {
            "type": "paragraph",
            "content": [
                {
                    "type": "text",
                    "text": "MMMM iii ".repeat(24)
                }
            ]
        }
    ]));

    let mut tree = new_tree(&editor);

    layout_editor(&editor, &mut tree, &renderer);

    {
        let state = tree.state.downcast_ref::<State>();

        assert_eq!(
            state.paragraphs[0].paragraph.bounds().width,
            WIDTH - PADDING * 2.0,
        );
        assert_eq!(state.paragraphs[0].origin.x, PADDING);
        assert!(state.blockquote_bounds().is_empty());
    }

    editor.set_blockquote().expect("wrap paragraph");
    layout_editor(&editor, &mut tree, &renderer);

    {
        let state = tree.state.downcast_ref::<State>();

        assert_eq!(
            state.paragraphs[0].paragraph.bounds().width,
            WIDTH - PADDING * 2.0 - BLOCKQUOTE_INDENT,
        );
        assert_eq!(state.paragraphs[0].origin.x, PADDING + BLOCKQUOTE_INDENT,);
        assert_eq!(state.blockquote_bounds().len(), 1);
    }

    assert_matches_fresh(&editor, &tree, &renderer);

    editor.remove_blockquote().expect("unwrap paragraph");
    layout_editor(&editor, &mut tree, &renderer);

    {
        let state = tree.state.downcast_ref::<State>();

        assert_eq!(
            state.paragraphs[0].paragraph.bounds().width,
            WIDTH - PADDING * 2.0,
        );
        assert_eq!(state.paragraphs[0].origin.x, PADDING);
        assert!(state.blockquote_bounds().is_empty());
    }

    assert_matches_fresh(&editor, &tree, &renderer);
}

#[test]
fn selection_changes_reuse_quoted_paragraph_buffers() {
    let renderer = iced::Renderer::new(Default::default());
    let mut editor = quoted_editor();

    editor
        .set_selection(TextSelection::cursor(position(5)))
        .expect("quoted cursor");

    let mut tree = new_tree(&editor);
    layout_editor(&editor, &mut tree, &renderer);

    let previous = tree.state.downcast_ref::<State>().paragraphs[1]
        .paragraph
        .clone();

    editor
        .set_selection(TextSelection::cursor(position(6)))
        .expect("move selection");

    layout_editor(&editor, &mut tree, &renderer);

    let state = tree.state.downcast_ref::<State>();

    assert!(std::ptr::eq(
        previous.buffer(),
        state.paragraphs[1].paragraph.buffer(),
    ));

    assert_matches_fresh(&editor, &tree, &renderer);
}

#[test]
fn quote_preedit_cursor_changes_reuse_text_and_cancellation_restores_geometry() {
    let renderer = iced::Renderer::new(Default::default());
    let mut editor = quoted_editor();

    editor
        .set_selection(TextSelection::new(position(9), position(5)))
        .expect("reverse selection inside quote");

    let original = editor.document().to_json().expect("serialize original");

    let mut tree = new_tree(&editor);
    layout_editor(&editor, &mut tree, &renderer);

    {
        let state = tree.state.downcast_mut::<State>();

        assert!(
            state
                .ime
                .handle(&input_method::Event::Opened, &editor)
                .is_none()
        );

        assert!(
            state
                .ime
                .handle(
                    &input_method::Event::Preedit("XY".to_owned(), Some(0..0),),
                    &editor,
                )
                .is_none()
        );
    }

    layout_editor(&editor, &mut tree, &renderer);

    let (previous, previous_caret, container_range) = {
        let state = tree.state.downcast_ref::<State>();

        assert_eq!(state.paragraphs.len(), 3);

        let item = &state.paragraphs[1];
        let view = item.view.as_ref().expect("composed view");

        assert_eq!(view.text(), "XY");

        (
            item.paragraph.clone(),
            state
                .caret_bounds(editor.selection().head())
                .expect("preedit start caret"),
            view.container()
                .expect("composed container")
                .range()
                .clone(),
        )
    };

    {
        let state = tree.state.downcast_mut::<State>();

        assert!(
            state
                .ime
                .handle(
                    &input_method::Event::Preedit("XY".to_owned(), Some(2..2),),
                    &editor,
                )
                .is_none()
        );
    }

    layout_editor(&editor, &mut tree, &renderer);

    {
        let state = tree.state.downcast_ref::<State>();
        let item = &state.paragraphs[1];
        let view = item.view.as_ref().expect("updated composed view");

        assert!(std::ptr::eq(previous.buffer(), item.paragraph.buffer(),));

        assert_eq!(
            view.container().expect("container metadata").range(),
            &container_range,
        );

        let caret = state
            .caret_bounds(editor.selection().head())
            .expect("preedit end caret");

        assert_ne!(caret, previous_caret);
    }

    tree.state.downcast_mut::<State>().ime.close();
    layout_editor(&editor, &mut tree, &renderer);

    assert_eq!(tree.state.downcast_ref::<State>().paragraphs.len(), 4,);

    assert_eq!(
        editor.document().to_json().expect("serialize source"),
        original,
    );

    assert_matches_fresh(&editor, &tree, &renderer);
}
