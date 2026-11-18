use super::super::{
    BLOCKQUOTE_INDENT, BLOCKQUOTE_LINE_OFFSET, BLOCKQUOTE_LINE_WIDTH, PADDING, RichEdit, State,
};
use super::support::new_tree;
use crate::{document::Document, editor::EditorState};
use iced::{
    Length, Size,
    advanced::{Widget, layout},
};
use serde_json::json;

#[test]
fn blockquote_layout_indents_paragraphs_and_groups_each_quote_separately() {
    let renderer = iced::Renderer::new(Default::default());

    let document = Document::from_json(
        &json!({
            "type": "doc",
            "content": [
                {
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "Before"
                    }]
                },
                {
                    "type": "blockquote",
                    "content": [
                        {
                            "type": "paragraph",
                            "content": [{
                                "type": "text",
                                "text": "First quoted paragraph"
                            }]
                        },
                        {
                            "type": "paragraph"
                        }
                    ]
                },
                {
                    "type": "blockquote",
                    "content": [{
                        "type": "paragraph",
                        "content": [{
                            "type": "text",
                            "text": "Separate quote"
                        }]
                    }]
                },
                {
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "After"
                    }]
                }
            ]
        })
        .to_string(),
    )
    .expect("valid document");

    let editor = EditorState::new(document).expect("valid editor");
    let mut tree = new_tree(&editor);

    // No on_action: this batch supports read-only blockquote rendering.
    let mut widget = RichEdit::<()>::new(&editor)
        .width(Length::Fixed(400.0))
        .height(Length::Fixed(300.0));

    <RichEdit<'_, ()> as Widget<(), iced::Theme, iced::Renderer>>::layout(
        &mut widget,
        &mut tree,
        &renderer,
        &layout::Limits::new(Size::ZERO, Size::new(400.0, 300.0)),
    );

    let state = tree.state.downcast_ref::<State>();

    assert!(!state.has_error);
    assert_eq!(state.paragraphs.len(), 5);

    assert_eq!(state.paragraphs[0].origin.x, PADDING);
    assert_eq!(state.paragraphs[4].origin.x, PADDING);

    for item in &state.paragraphs[1..=3] {
        assert_eq!(item.origin.x, PADDING + BLOCKQUOTE_INDENT);

        let view = item.view.as_ref().expect("quoted paragraph");
        assert!(view.container().is_some());

        let caret = state
            .caret_bounds(view.start())
            .expect("caret uses the original document position");

        assert_eq!(caret.y, item.origin.y);
    }

    let first = state.paragraphs[1]
        .view
        .as_ref()
        .expect("first quote paragraph");

    let second = state.paragraphs[2]
        .view
        .as_ref()
        .expect("empty quote paragraph");

    let separate = state.paragraphs[3]
        .view
        .as_ref()
        .expect("separate quote paragraph");

    assert_eq!(first.container(), second.container());
    assert_ne!(first.container(), separate.container());

    let lines = state.blockquote_bounds();

    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].x, PADDING + BLOCKQUOTE_LINE_OFFSET);
    assert_eq!(lines[0].width, BLOCKQUOTE_LINE_WIDTH);
    assert_eq!(lines[0].y, state.paragraphs[1].origin.y);

    let expected_bottom = state.paragraphs[2].origin.y + state.paragraphs[2].height;

    assert_eq!(lines[0].y + lines[0].height, expected_bottom);

    assert_eq!(lines[1].y, state.paragraphs[3].origin.y);
    assert_eq!(lines[1].height, state.paragraphs[3].height);
}
#[test]
fn quoted_heading_combines_existing_title_style_with_container_layout() {
    use iced::advanced::text::Paragraph as _;

    fn run(
        editor: &EditorState,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
    ) {
        let mut widget = RichEdit::<()>::new(editor)
            .width(Length::Fixed(400.0))
            .height(Length::Fixed(300.0))
            .on_action(|_| ());

        <RichEdit<'_, ()> as Widget<(), iced::Theme, iced::Renderer>>::layout(
            &mut widget,
            tree,
            renderer,
            &layout::Limits::new(Size::ZERO, Size::new(400.0, 300.0)),
        );

        assert!(!tree.state.downcast_ref::<State>().has_error);
    }

    let renderer = iced::Renderer::new(Default::default());

    let document = Document::from_json(
        &json!({
            "type": "doc",
            "content": [{
                "type": "heading",
                "attrs": {"level": 1},
                "content": [{"type": "text", "text": "Title"}]
            }]
        })
        .to_string(),
    )
    .expect("valid document");

    let mut editor = EditorState::new(document).expect("valid editor");
    let mut tree = new_tree(&editor);

    run(&editor, &mut tree, &renderer);

    let (size, line_height, height) = {
        let state = tree.state.downcast_ref::<State>();
        let item = &state.paragraphs[0];

        (
            item.paragraph.size(),
            item.paragraph.line_height(),
            item.height,
        )
    };

    editor.set_blockquote().expect("quote heading");
    run(&editor, &mut tree, &renderer);

    let state = tree.state.downcast_ref::<State>();
    let item = &state.paragraphs[0];
    let view = item.view.as_ref().expect("heading view");

    assert_eq!(item.paragraph.size(), size);
    assert_eq!(item.paragraph.line_height(), line_height);
    assert_eq!(item.height, height);

    assert_eq!(item.origin.x, PADDING + BLOCKQUOTE_INDENT);
    assert_eq!(
        item.paragraph.bounds().width,
        400.0 - PADDING * 2.0 - BLOCKQUOTE_INDENT,
    );

    assert_eq!(
        view.kind(),
        crate::document::TextBlockKind::Heading { level: 1 },
    );

    let caret = state
        .caret_bounds(view.start())
        .expect("quoted heading caret");

    assert_eq!(caret.y, item.origin.y);

    let lines = state.blockquote_bounds();

    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].height, item.height);
    assert_eq!(lines[0].x, PADDING + BLOCKQUOTE_LINE_OFFSET);
}
