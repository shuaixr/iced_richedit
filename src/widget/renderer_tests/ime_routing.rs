use super::super::{RichEdit, State};
use super::support::{TestRenderer, new_renderer, new_tree};

use crate::{
    document::{Document, Position, TextSelection},
    editor::{EditorAction, EditorState},
};

use iced::{
    Event, Length, Point, Rectangle, Size,
    advanced::{Layout, Shell, Widget, input_method, layout, mouse, shell, widget::Tree},
    window,
};

use serde_json::json;

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 180.0;

fn editor_with_paragraph() -> EditorState {
    let document = Document::from_json(
        &json!({
            "type": "doc",
            "content": [{
                "type": "paragraph",
                "content": [{
                    "type": "text",
                    "text": "ab"
                }]
            }]
        })
        .to_string(),
    )
    .expect("valid document");

    EditorState::new(document).expect("valid editor")
}

fn layout_editor(editor: &EditorState, tree: &mut Tree, renderer: &TestRenderer) {
    let mut widget = RichEdit::<()>::new(editor)
        .width(Length::Fixed(WIDTH))
        .height(Length::Fixed(HEIGHT));

    <RichEdit<'_, ()> as Widget<(), iced::Theme, TestRenderer>>::layout(
        &mut widget,
        tree,
        renderer,
        &layout::Limits::new(Size::ZERO, Size::new(WIDTH, HEIGHT)),
    );

    assert!(!tree.state.downcast_ref::<State>().has_error);
}

fn send_ime_event(
    editor: &EditorState,
    tree: &mut Tree,
    renderer: &TestRenderer,
    event: input_method::Event,
    captured: bool,
) -> (Option<EditorAction>, bool) {
    layout_editor(editor, tree, renderer);

    let mut widget = RichEdit::<EditorAction>::new(editor)
        .width(Length::Fixed(WIDTH))
        .height(Length::Fixed(HEIGHT))
        .on_action(std::convert::identity);

    let window = window::Headless;
    let mut bus = shell::Bus::<EditorAction>::new();

    let widget_layout = Layout::new(tree.size);
    let viewport = Rectangle::new(Point::ORIGIN, tree.size);
    let event = Event::InputMethod(event);

    let event_captured = {
        let mut shell = Shell::new(&window, shell::Waker::noop(), &mut bus);

        if captured {
            shell.capture_event();
        }

        <RichEdit<'_, EditorAction> as Widget<EditorAction, iced::Theme, TestRenderer>>::update(
            &mut widget,
            tree,
            &event,
            widget_layout,
            mouse::Cursor::Unavailable,
            renderer,
            &mut shell,
            &viewport,
        );

        shell.is_event_captured()
    };

    let mut actions = bus.drain().map(|(action, _)| action);

    let action = actions.next();

    assert!(
        actions.next().is_none(),
        "one IME event must publish at most one action",
    );

    (action, event_captured)
}

#[test]
fn lifecycle_notifications_support_composition_even_when_already_captured() {
    let renderer = new_renderer();

    for captured in [false, true] {
        let mut editor = editor_with_paragraph();

        editor
            .set_selection(TextSelection::cursor(Position::from_utf16_offset(3)))
            .expect("paragraph end");

        editor
            .apply(EditorAction::SplitParagraph)
            .expect("create empty paragraph");

        let original = editor.document().to_json().expect("serialize");

        let selection = editor.selection();

        let mut tree = new_tree(&editor);

        tree.state.downcast_mut::<State>().is_focused = true;

        let (action, event_captured) = send_ime_event(
            &editor,
            &mut tree,
            &renderer,
            input_method::Event::Opened,
            captured,
        );

        assert!(action.is_none());

        assert_eq!(
            event_captured, captured,
            "lifecycle notifications must not be newly captured",
        );

        assert!(
            send_ime_event(
                &editor,
                &mut tree,
                &renderer,
                input_method::Event::Preedit("zhong".to_owned(), Some(5..5),),
                false,
            )
            .0
            .is_none()
        );

        layout_editor(&editor, &mut tree, &renderer);

        {
            let state = tree.state.downcast_ref::<State>();

            assert!(state.ime.preedit().is_some());

            assert_eq!(
                state.paragraphs[1]
                    .view
                    .as_ref()
                    .expect("preedit view")
                    .text(),
                "zhong",
            );
        }

        assert_eq!(
            editor.document().to_json().expect("source unchanged"),
            original,
        );

        assert_eq!(editor.selection(), selection);

        let (action, event_captured) = send_ime_event(
            &editor,
            &mut tree,
            &renderer,
            input_method::Event::Closed,
            captured,
        );

        assert!(action.is_none());
        assert_eq!(event_captured, captured);

        assert!(tree.state.downcast_ref::<State>().ime.preedit().is_none());

        assert!(
            send_ime_event(
                &editor,
                &mut tree,
                &renderer,
                input_method::Event::Commit("late".to_owned(),),
                false,
            )
            .0
            .is_none(),
            "closing must reject a late commit",
        );

        assert!(
            send_ime_event(
                &editor,
                &mut tree,
                &renderer,
                input_method::Event::Opened,
                captured,
            )
            .0
            .is_none()
        );

        assert!(
            send_ime_event(
                &editor,
                &mut tree,
                &renderer,
                input_method::Event::Preedit("zhong".to_owned(), Some(5..5),),
                false,
            )
            .0
            .is_none()
        );

        let action = send_ime_event(
            &editor,
            &mut tree,
            &renderer,
            input_method::Event::Commit("\u{4e2d}".to_owned()),
            false,
        )
        .0
        .expect("composition commit action");

        editor.apply(action).expect("commit");

        layout_editor(&editor, &mut tree, &renderer);

        assert_eq!(
            tree.state.downcast_ref::<State>().paragraphs[1]
                .view
                .as_ref()
                .expect("committed view")
                .text(),
            "\u{4e2d}",
        );

        editor.undo().expect("undo composition commit");

        assert_eq!(editor.document().to_json().expect("serialize"), original,);

        assert_eq!(editor.selection(), selection);
    }
}

#[test]
fn captured_text_events_do_not_preview_or_commit_content() {
    let renderer = new_renderer();
    let editor = editor_with_paragraph();

    let original = editor.document().to_json().expect("serialize");

    let selection = editor.selection();
    let context = editor.composition_context();

    let mut tree = new_tree(&editor);

    tree.state.downcast_mut::<State>().is_focused = true;

    assert!(
        send_ime_event(
            &editor,
            &mut tree,
            &renderer,
            input_method::Event::Opened,
            true,
        )
        .0
        .is_none()
    );

    for event in [
        input_method::Event::Preedit("blocked preview".to_owned(), Some(0..0)),
        input_method::Event::Commit("blocked commit".to_owned()),
    ] {
        assert!(
            send_ime_event(&editor, &mut tree, &renderer, event, true,)
                .0
                .is_none()
        );

        assert!(tree.state.downcast_ref::<State>().ime.preedit().is_none());
    }

    assert!(
        send_ime_event(
            &editor,
            &mut tree,
            &renderer,
            input_method::Event::Preedit("zhong".to_owned(), Some(5..5),),
            false,
        )
        .0
        .is_none()
    );

    assert!(tree.state.downcast_ref::<State>().ime.preedit().is_some());

    assert!(
        send_ime_event(
            &editor,
            &mut tree,
            &renderer,
            input_method::Event::Commit("captured commit".to_owned(),),
            true,
        )
        .0
        .is_none()
    );

    assert!(tree.state.downcast_ref::<State>().ime.preedit().is_none());

    assert!(
        send_ime_event(
            &editor,
            &mut tree,
            &renderer,
            input_method::Event::Commit("late commit".to_owned(),),
            false,
        )
        .0
        .is_none(),
        "canceling active composition must discard late commits",
    );

    assert_eq!(
        editor.document().to_json().expect("source unchanged"),
        original,
    );

    assert_eq!(editor.selection(), selection);
    assert!(editor.is_composition_context_current(&context));
    assert!(!editor.can_undo());
}
