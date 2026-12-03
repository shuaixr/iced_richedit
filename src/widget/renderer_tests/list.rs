use super::super::{PADDING, RichEdit, State};
use super::support::{TestRenderer, new_renderer, new_tree};
use crate::document::TextPosition;
use crate::editor::EditorAction;
use crate::widget::state::CaretAffinity;
use crate::{
    document::{Document, Position, TextSelection},
    editor::EditorState,
};
use iced::Rectangle;
use iced::advanced::input_method;
use iced::{
    Font, Length, Point, Size,
    advanced::{Widget, layout, text::Paragraph as _, widget::Tree},
};
use serde_json::{Value, json};
use unicode_segmentation::UnicodeSegmentation;

const WIDTH: f32 = 220.0;
const HEIGHT: f32 = 180.0;
const BODY: &str = "A long list body that wraps across multiple lines and keeps its text aligned";

#[derive(Clone, Copy)]
struct ListNavigationCaret {
    position: Position,
    affinity: CaretAffinity,
    bounds: Rectangle,
}

struct ListNavigationRow {
    paragraph_index: usize,
    carets: Vec<ListNavigationCaret>,
}

fn list_navigation_editor() -> EditorState {
    editor_with(vec![
        paragraph(BODY),
        list("bullet_list", 1, &[BODY, "", BODY]),
        list("ordered_list", 99, &[BODY, "", BODY]),
        paragraph(BODY),
    ])
}

fn list_navigation_rows(state: &mut State) -> Vec<ListNavigationRow> {
    let positions = state
        .paragraphs
        .iter()
        .enumerate()
        .flat_map(|(paragraph_index, paragraph)| {
            let view = paragraph.view.as_ref().expect("view");
            let start = view.start().utf16_offset();

            let offsets = std::iter::once(0).chain(view.text().graphemes(true).scan(
                0,
                |offset, grapheme| {
                    *offset += grapheme.encode_utf16().count();
                    Some(*offset)
                },
            ));

            offsets
                .map(move |offset| (paragraph_index, Position::from_utf16_offset(start + offset)))
        })
        .collect::<Vec<_>>();

    let previous_hint = state.caret_hint;
    let mut carets = Vec::new();

    for (paragraph_index, position) in positions {
        for affinity in [CaretAffinity::Upstream, CaretAffinity::Downstream] {
            state.caret_hint = Some((position, affinity));

            let bounds = state.caret_bounds(position).expect("legal source caret");

            assert!(bounds.x.is_finite());
            assert!(bounds.y.is_finite());

            carets.push((
                paragraph_index,
                ListNavigationCaret {
                    position,
                    affinity,
                    bounds,
                },
            ));
        }
    }

    state.caret_hint = previous_hint;

    carets.sort_by(|(left_index, left), (right_index, right)| {
        left.bounds
            .y
            .total_cmp(&right.bounds.y)
            .then_with(|| left_index.cmp(right_index))
            .then_with(|| left.bounds.x.total_cmp(&right.bounds.x))
    });

    let mut rows: Vec<ListNavigationRow> = Vec::new();

    for (paragraph_index, caret) in carets {
        if let Some(row) = rows.last_mut()
            && row.carets[0].bounds.y == caret.bounds.y
        {
            assert_eq!(row.paragraph_index, paragraph_index);
            row.carets.push(caret);
        } else {
            rows.push(ListNavigationRow {
                paragraph_index,
                carets: vec![caret],
            });
        }
    }

    rows
}

fn assert_list_navigation_target(
    state: &mut State,
    row: &ListNavigationRow,
    target: (Position, CaretAffinity),
    preferred_x: f32,
) {
    state.caret_hint = Some(target);

    let bounds = state.caret_bounds(target.0).expect("target caret");

    assert_eq!(bounds.y, row.carets[0].bounds.y);

    assert!(
        row.carets
            .iter()
            .any(|caret| { caret.position == target.0 && caret.bounds == bounds }),
        "target must belong to the expected paragraph and visual row",
    );

    let nearest_distance = row
        .carets
        .iter()
        .map(|caret| (caret.bounds.x - preferred_x).abs())
        .fold(f32::INFINITY, f32::min);

    assert!(
        (bounds.x - preferred_x).abs() <= nearest_distance + 0.01,
        "target must be nearest to the global preferred x",
    );
}

fn assert_list_caret_visible(state: &State, position: Position) {
    let bounds = state.caret_bounds(position).expect("visible caret");

    let top = bounds.y - state.scroll_y;
    let bottom = top + bounds.height;

    assert!(
        top >= PADDING - 0.01,
        "caret must not be above the padded viewport",
    );

    assert!(
        bottom <= HEIGHT - PADDING + 0.01,
        "caret must not be below the padded viewport",
    );
}

fn press_list_vertical_key(
    editor: &EditorState,
    tree: &mut Tree,
    renderer: &TestRenderer,
    width: f32,
    down: bool,
    extend: bool,
) -> Option<EditorAction> {
    use iced::{
        Event,
        advanced::{Layout, Shell, mouse, shell},
        keyboard, window,
    };

    layout_editor(editor, tree, renderer, width);

    {
        let state = tree.state.downcast_mut::<State>();
        state.is_focused = true;
        state.window_unfocused = false;
    }

    let mut widget = RichEdit::<EditorAction>::new(editor)
        .width(Length::Fixed(width))
        .height(Length::Fixed(HEIGHT))
        .on_action(std::convert::identity);

    let named = if down {
        keyboard::key::Named::ArrowDown
    } else {
        keyboard::key::Named::ArrowUp
    };

    let code = if down {
        keyboard::key::Code::ArrowDown
    } else {
        keyboard::key::Code::ArrowUp
    };

    let key = keyboard::Key::Named(named);

    let event = Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers: if extend {
            keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::empty()
        },
        text: None,
        repeat: false,
    });

    let window = window::Headless;
    let mut bus = shell::Bus::<EditorAction>::new();

    let widget_layout = Layout::new(tree.size);
    let viewport = Rectangle::new(Point::ORIGIN, tree.size);

    {
        let mut shell = Shell::new(&window, shell::Waker::noop(), &mut bus);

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

        assert!(shell.is_event_captured());
    }

    let mut actions = bus.drain().map(|(action, _)| action);

    let action = actions.next();

    assert!(
        actions.next().is_none(),
        "one navigation event must publish at most one action",
    );

    action
}
fn update_list_preedit(
    tree: &mut Tree,
    editor: &EditorState,
    content: &str,
    selection: std::ops::Range<usize>,
) {
    assert!(
        tree.state
            .downcast_mut::<State>()
            .ime
            .handle(
                &input_method::Event::Preedit(content.to_owned(), Some(selection),),
                editor,
            )
            .is_none()
    );
}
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

fn list(kind: &str, order: u32, texts: &[&str]) -> Value {
    let mut node = json!({
        "type": kind,
        "content": texts
            .iter()
            .map(|text| json!({
                "type": "list_item",
                "content": [paragraph(text)]
            }))
            .collect::<Vec<_>>()
    });

    if kind == "ordered_list" {
        node["attrs"] = json!({"order": order});
    }

    node
}

fn editor_with(content: Vec<Value>) -> EditorState {
    let document = Document::from_json(
        &json!({
            "type": "doc",
            "content": content
        })
        .to_string(),
    )
    .expect("valid model");

    EditorState::new(document).expect("initial selection")
}

fn layout_editor(editor: &EditorState, tree: &mut Tree, renderer: &TestRenderer, width: f32) {
    let mut widget = RichEdit::<()>::new(editor)
        .width(Length::Fixed(width))
        .height(Length::Fixed(HEIGHT));

    <RichEdit<'_, ()> as Widget<(), iced::Theme, TestRenderer>>::layout(
        &mut widget,
        tree,
        renderer,
        &layout::Limits::new(Size::ZERO, Size::new(width, HEIGHT)),
    );

    assert!(!tree.state.downcast_ref::<State>().has_error);
}

fn assert_matches_fresh(editor: &EditorState, tree: &Tree, renderer: &TestRenderer, width: f32) {
    let mut fresh_tree = new_tree(editor);
    layout_editor(editor, &mut fresh_tree, renderer, width);

    let cached = tree.state.downcast_ref::<State>();
    let fresh = fresh_tree.state.downcast_ref::<State>();

    assert_eq!(cached.paragraphs.len(), fresh.paragraphs.len(),);

    for (cached_item, fresh_item) in cached.paragraphs.iter().zip(&fresh.paragraphs) {
        assert_eq!(cached_item.origin, fresh_item.origin);
        assert_eq!(cached_item.height, fresh_item.height);

        assert_eq!(
            cached_item.paragraph.bounds(),
            fresh_item.paragraph.bounds(),
        );

        assert_eq!(
            cached_item.paragraph.min_bounds(),
            fresh_item.paragraph.min_bounds(),
        );

        match (&cached_item.marker, &fresh_item.marker) {
            (Some(cached), Some(fresh)) => {
                assert_eq!(cached.origin, fresh.origin);

                assert_eq!(cached.paragraph.bounds(), fresh.paragraph.bounds(),);

                assert_eq!(cached.paragraph.min_bounds(), fresh.paragraph.min_bounds(),);
            }
            (None, None) => {}
            _ => panic!("marker presence differs from fresh layout"),
        }

        if let Some(view) = &cached_item.view {
            assert_eq!(
                cached.caret_bounds(view.start()),
                fresh.caret_bounds(view.start()),
            );
        }
    }

    assert_eq!(cached.blockquote_bounds(), fresh.blockquote_bounds(),);
}

#[test]
fn wrapped_list_items_share_body_origin_and_marker_clicks_select_item_start() {
    let renderer = new_renderer();

    let editor = editor_with(vec![list("ordered_list", 9, &[BODY, BODY])]);

    let mut tree = new_tree(&editor);
    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    let state = tree.state.downcast_mut::<State>();

    assert_eq!(state.paragraphs.len(), 2);

    assert_eq!(state.paragraphs[0].origin.x, state.paragraphs[1].origin.x,);

    assert!(state.blockquote_bounds().is_empty());

    let hits = state
        .paragraphs
        .iter()
        .map(|item| {
            let marker = item.marker.as_ref().expect("marker");
            let view = item.view.as_ref().expect("view");

            assert!(item.height > super::super::LINE_HEIGHT);
            assert_eq!(marker.origin.y, item.origin.y);
            assert!(marker.origin.x < item.origin.x);

            (
                Point::new(item.origin.x - 1.0, item.origin.y + item.height - 1.0),
                view.start(),
            )
        })
        .collect::<Vec<_>>();

    for (point, start) in hits {
        assert_eq!(state.hit_test(point), Some(start));
    }
}

#[test]
fn selection_only_layout_reuses_marker_and_body_buffers() {
    let renderer = new_renderer();

    let mut editor = editor_with(vec![list("ordered_list", 9, &[BODY, BODY])]);

    let mut tree = new_tree(&editor);
    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    let (body, marker, start) = {
        let state = tree.state.downcast_ref::<State>();
        let item = &state.paragraphs[0];

        (
            item.paragraph.clone(),
            item.marker.as_ref().expect("marker").paragraph.clone(),
            item.view.as_ref().expect("view").start(),
        )
    };

    editor
        .set_selection(TextSelection::new(
            start,
            Position::from_utf16_offset(start.utf16_offset() + 4),
        ))
        .expect("list selection");

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    let state = tree.state.downcast_ref::<State>();
    let item = &state.paragraphs[0];

    assert!(std::ptr::eq(body.buffer(), item.paragraph.buffer(),));

    assert!(std::ptr::eq(
        marker.buffer(),
        item.marker.as_ref().expect("marker").paragraph.buffer(),
    ));

    let rectangles = state.selection_bounds(editor.selection());

    assert!(!rectangles.is_empty());

    for rectangle in rectangles {
        assert!(rectangle.x >= item.origin.x - 0.01);
    }

    assert_matches_fresh(&editor, &tree, &renderer, WIDTH);
}

#[test]
fn numbering_container_and_position_changes_match_fresh_layout() {
    let renderer = new_renderer();

    let initial = editor_with(vec![list("ordered_list", 9, &[BODY, BODY])]);

    let mut tree = new_tree(&initial);

    layout_editor(&initial, &mut tree, &renderer, WIDTH);

    for content in [
        vec![list("ordered_list", 99, &[BODY, BODY])],
        vec![list("bullet_list", 1, &[BODY, BODY])],
        vec![paragraph("Prefix"), list("ordered_list", 9, &[BODY, BODY])],
        vec![paragraph(BODY), paragraph(BODY)],
        vec![list("ordered_list", 9, &[BODY, BODY])],
    ] {
        let editor = editor_with(content);

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        assert_matches_fresh(&editor, &tree, &renderer, WIDTH);
    }
}

#[test]
fn viewport_width_changes_resize_body_without_reshaping_markers() {
    let renderer = new_renderer();

    let editor = editor_with(vec![list("ordered_list", 99, &[BODY, BODY])]);

    let mut tree = new_tree(&editor);

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    let marker = tree.state.downcast_ref::<State>().paragraphs[0]
        .marker
        .as_ref()
        .expect("marker")
        .paragraph
        .clone();

    for width in [140.0, 360.0, WIDTH] {
        layout_editor(&editor, &mut tree, &renderer, width);

        let state = tree.state.downcast_ref::<State>();

        assert!(std::ptr::eq(
            marker.buffer(),
            state.paragraphs[0]
                .marker
                .as_ref()
                .expect("marker")
                .paragraph
                .buffer(),
        ));

        assert_matches_fresh(&editor, &tree, &renderer, width);
    }
}

#[test]
fn empty_items_keep_markers_and_valid_caret_geometry() {
    let renderer = new_renderer();

    let editor = editor_with(vec![list("bullet_list", 1, &["", "A", ""])]);

    let mut tree = new_tree(&editor);

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    let state = tree.state.downcast_mut::<State>();

    let hits = state
        .paragraphs
        .iter()
        .map(|item| {
            let view = item.view.as_ref().expect("view");

            assert!(item.marker.is_some());
            assert!(state.caret_bounds(view.start()).is_some());

            (
                Point::new(PADDING, item.origin.y + item.height * 0.5),
                view.start(),
            )
        })
        .collect::<Vec<_>>();

    for (point, start) in hits {
        assert_eq!(state.hit_test(point), Some(start));
    }
}

#[test]
fn scrolled_window_coordinates_still_hit_the_marker_item() {
    let renderer = new_renderer();

    let editor = editor_with(vec![list("ordered_list", 9, &[BODY, BODY, BODY])]);

    let mut tree = new_tree(&editor);

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    let state = tree.state.downcast_mut::<State>();

    state.scroll_y = 12.0;
    state.clamp_scroll(HEIGHT);

    assert!(state.scroll_y > 0.0);

    let item = &state.paragraphs[1];
    let start = item.view.as_ref().expect("view").start();

    let content_point = Point::new(item.origin.x - 1.0, item.origin.y + 1.0);

    let widget_origin = Point::new(30.0, 50.0);

    let window_point = Point::new(
        widget_origin.x + content_point.x,
        widget_origin.y + content_point.y - state.scroll_y,
    );

    let restored = state.content_position(window_point, widget_origin);

    assert_eq!(restored, content_point);
    assert_eq!(state.hit_test(restored), Some(start));
}

#[test]
fn marker_font_changes_rebuild_instead_of_reusing_old_shapes() {
    let renderer = new_renderer();

    let editor = editor_with(vec![list("ordered_list", 9, &["A", "B"])]);

    let mut tree = new_tree(&editor);

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    let state = tree.state.downcast_ref::<State>();

    let views = editor.document().paragraph_views().expect("projection");

    let changed = super::super::list::list_layouts(&views, Font::MONOSPACE, &state.paragraphs);

    let fresh = super::super::list::list_layouts(&views, Font::MONOSPACE, &[]);

    assert_eq!(changed.len(), 1);

    assert!(!std::ptr::eq(
        state.paragraphs[0]
            .marker
            .as_ref()
            .expect("old marker")
            .paragraph
            .buffer(),
        changed[0].marker(0).buffer(),
    ));

    assert_eq!(changed[0].marker_width(), fresh[0].marker_width(),);

    assert_eq!(
        changed[0].marker(0).min_bounds(),
        fresh[0].marker(0).min_bounds(),
    );
}

#[test]
fn list_preedit_updates_markers_mapping_and_cursor_then_cancels_cleanly() {
    let renderer = new_renderer();

    for reverse in [false, true] {
        let mut editor = editor_with(vec![list("ordered_list", 7, &["A", "ab", "cd", "Z"])]);

        let selection = if reverse {
            TextSelection::new(
                Position::from_utf16_offset(15),
                Position::from_utf16_offset(9),
            )
        } else {
            TextSelection::new(
                Position::from_utf16_offset(9),
                Position::from_utf16_offset(15),
            )
        };

        editor.set_selection(selection).expect("selection");

        let original = editor.document().to_json().expect("serialize source");

        let mut tree = new_tree(&editor);

        tree.state
            .downcast_mut::<State>()
            .ime
            .handle(&input_method::Event::Opened, &editor);

        update_list_preedit(&mut tree, &editor, "中😀", 3..7);

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        let (body, marker, previous_caret) = {
            let state = tree.state.downcast_ref::<State>();

            assert_eq!(state.paragraphs.len(), 3);

            let texts = state
                .paragraphs
                .iter()
                .map(|item| item.view.as_ref().expect("view").text())
                .collect::<Vec<_>>();

            assert_eq!(texts, vec!["A", "a中😀d", "Z"]);

            for (index, paragraph) in state.paragraphs.iter().enumerate() {
                let item = paragraph
                    .view
                    .as_ref()
                    .expect("view")
                    .container()
                    .expect("container")
                    .list_item()
                    .expect("list item");

                assert_eq!(item.index(), index);
                assert_eq!(item.number(), Some(7 + index as u32));
                assert_eq!(item.list().item_count(), 3);
            }

            let composed = state.paragraphs[1].view.as_ref().expect("composed view");

            assert_eq!(composed.start(), Position::from_utf16_offset(8),);

            assert_eq!(composed.container().expect("container").range(), &(6..18),);

            assert_eq!(
                composed.document_position(TextPosition { line: 0, byte: 0 }),
                Some(Position::from_utf16_offset(8)),
            );

            assert_eq!(
                composed.document_position(TextPosition { line: 0, byte: 1 }),
                Some(Position::from_utf16_offset(9)),
            );

            // a=1, Chinese=3, emoji=4: suffix starts at byte 8.
            assert_eq!(
                composed.document_position(TextPosition { line: 0, byte: 8 }),
                Some(Position::from_utf16_offset(15)),
            );

            assert_eq!(
                state.paragraphs[2]
                    .view
                    .as_ref()
                    .expect("source suffix view")
                    .start(),
                Position::from_utf16_offset(20),
            );

            assert!(!state.composition_bounds().is_empty());
            assert!(!state.composition_selection_bounds().is_empty());

            (
                state.paragraphs[1].paragraph.clone(),
                state.paragraphs[1]
                    .marker
                    .as_ref()
                    .expect("marker")
                    .paragraph
                    .clone(),
                state
                    .caret_bounds(editor.selection().head())
                    .expect("IME caret"),
            )
        };

        assert_eq!(
            editor.document().to_json().expect("source unchanged"),
            original,
        );

        update_list_preedit(&mut tree, &editor, "中😀", 0..0);

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        {
            let state = tree.state.downcast_ref::<State>();

            assert!(std::ptr::eq(
                body.buffer(),
                state.paragraphs[1].paragraph.buffer(),
            ));

            assert!(std::ptr::eq(
                marker.buffer(),
                state.paragraphs[1]
                    .marker
                    .as_ref()
                    .expect("marker")
                    .paragraph
                    .buffer(),
            ));

            assert_ne!(
                previous_caret,
                state
                    .caret_bounds(editor.selection().head())
                    .expect("updated IME caret"),
            );
        }

        {
            let state = tree.state.downcast_mut::<State>();

            state.ime.cancel();

            assert!(
                state
                    .ime
                    .handle(&input_method::Event::Commit("迟到".to_owned(),), &editor,)
                    .is_none()
            );
        }

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        assert_matches_fresh(&editor, &tree, &renderer, WIDTH);

        assert_eq!(tree.state.downcast_ref::<State>().paragraphs.len(), 4,);

        assert_eq!(
            editor.document().to_json().expect("source unchanged"),
            original,
        );

        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());
    }
}

#[test]
fn native_list_composition_commit_matches_preview_and_undo_redo() {
    let renderer = new_renderer();

    let snapshot = |tree: &Tree| {
        tree.state
            .downcast_ref::<State>()
            .paragraphs
            .iter()
            .map(|paragraph| {
                let view = paragraph.view.as_ref().expect("view");

                let item = view
                    .container()
                    .expect("container")
                    .list_item()
                    .expect("list item");

                (
                    view.text().to_owned(),
                    view.marked_fragments()
                        .map(|(text, marks)| (text.to_owned(), marks.to_vec()))
                        .collect::<Vec<_>>(),
                    item.index(),
                    item.number(),
                    item.list().item_count(),
                )
            })
            .collect::<Vec<_>>()
    };

    for kind in ["bullet_list", "ordered_list"] {
        for reverse in [false, true] {
            for preedit in ["中😀", "中\n😀", "\n", "\n\n", "\r\n", "中\r\n\r\n😀\r"] {
                let mut editor = editor_with(vec![list(kind, 7, &["A", "ab", "cd", "Z"])]);

                let selection = if reverse {
                    TextSelection::new(
                        Position::from_utf16_offset(15),
                        Position::from_utf16_offset(9),
                    )
                } else {
                    TextSelection::new(
                        Position::from_utf16_offset(9),
                        Position::from_utf16_offset(15),
                    )
                };

                editor.set_selection(selection).expect("selection");

                let original = editor.document().to_json().expect("serialize");

                let mut tree = new_tree(&editor);

                tree.state
                    .downcast_mut::<State>()
                    .ime
                    .handle(&input_method::Event::Opened, &editor);

                update_list_preedit(&mut tree, &editor, preedit, preedit.len()..preedit.len());

                layout_editor(&editor, &mut tree, &renderer, WIDTH);

                let preview = snapshot(&tree);

                let preview_caret = tree
                    .state
                    .downcast_ref::<State>()
                    .caret_bounds(selection.head())
                    .expect("preview caret");

                let action = tree
                    .state
                    .downcast_mut::<State>()
                    .ime
                    .handle(&input_method::Event::Commit(preedit.to_owned()), &editor)
                    .expect("contextual commit action");

                editor.apply(action).expect("commit");

                layout_editor(&editor, &mut tree, &renderer, WIDTH);

                assert_eq!(snapshot(&tree), preview);

                let state = tree.state.downcast_ref::<State>();

                assert!(state.ime.preedit().is_none());

                assert_eq!(
                    state
                        .caret_bounds(editor.selection().head())
                        .expect("committed caret"),
                    preview_caret,
                );

                let normalized = preedit.replace("\r\n", "\n").replace('\r', "\n");

                let mut expected_cursor = 9;

                for (index, part) in normalized.split('\n').enumerate() {
                    if index > 0 {
                        expected_cursor += 4;
                    }

                    expected_cursor += part.encode_utf16().count();
                }

                assert_eq!(
                    editor.selection(),
                    TextSelection::cursor(Position::from_utf16_offset(expected_cursor,),),
                );

                assert_matches_fresh(&editor, &tree, &renderer, WIDTH);

                let changed = editor.document().to_json().expect("serialize");

                editor.undo().expect("undo IME commit");

                assert_eq!(editor.document().to_json().expect("serialize"), original,);

                assert_eq!(editor.selection(), selection);
                assert!(!editor.can_undo());

                editor.redo().expect("redo");

                assert_eq!(editor.document().to_json().expect("serialize"), changed,);
            }
        }
    }
}

#[test]
fn cross_list_preedit_preserves_the_right_tail_marker_and_column() {
    let renderer = new_renderer();
    let raw = "中\n😀";

    // Read the text used to shape the marker, not the document's list metadata.
    let row = |tree: &Tree, index: usize| {
        let state = tree.state.downcast_ref::<State>();
        let paragraph = &state.paragraphs[index];
        let view = paragraph.view.as_ref().expect("paragraph view");
        let marker = paragraph.marker.as_ref().expect("ordered list marker");

        assert_eq!(marker.origin.y, paragraph.origin.y);

        (
            view.text().to_owned(),
            marker.paragraph.buffer().lines[0].text().to_owned(),
            marker.origin.x,
            paragraph.origin.x,
        )
    };

    for reverse in [false, true] {
        let mut editor = editor_with(vec![
            list("ordered_list", 3, &["abcd"]),
            list("ordered_list", 998, &["efgh", "tail"]),
        ]);

        let from = Position::from_utf16_offset(5);
        let to = Position::from_utf16_offset(15);
        let selection = if reverse {
            TextSelection::new(to, from)
        } else {
            TextSelection::new(from, to)
        };
        editor
            .set_selection(selection)
            .expect("select across lists");

        let mut tree = new_tree(&editor);
        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        let (_, _, _, left_body_x) = row(&tree, 0);
        let tail_before = row(&tree, 2);

        assert_eq!(tail_before.0, "tail");
        assert_eq!(tail_before.1, "999.");
        assert!(left_body_x < tail_before.3);

        tree.state
            .downcast_mut::<State>()
            .ime
            .handle(&input_method::Event::Opened, &editor);
        update_list_preedit(&mut tree, &editor, raw, raw.len()..raw.len());
        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        let assert_split_layout = |tree: &Tree| {
            assert_eq!(tree.state.downcast_ref::<State>().paragraphs.len(), 3);

            for (index, text, label) in [(0, "ab中", "3."), (1, "😀gh", "4.")] {
                let (actual_text, actual_label, _, body_x) = row(tree, index);
                assert_eq!(actual_text, text);
                assert_eq!(actual_label, label);
                assert_eq!(body_x, left_body_x);
            }

            // The right tail keeps both its marker origin and its body origin.
            assert_eq!(row(tree, 2), tail_before);
        };

        assert_split_layout(&tree);

        let action = tree
            .state
            .downcast_mut::<State>()
            .ime
            .handle(&input_method::Event::Commit(raw.to_owned()), &editor)
            .expect("contextual commit action");
        editor.apply(action).expect("commit across lists");
        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        assert_split_layout(&tree);
    }
}

#[test]
fn multiline_list_preedit_handles_empty_item_geometry_and_cancellation() {
    let renderer = new_renderer();

    let mut editor = editor_with(vec![list("ordered_list", 7, &["A", "ab", "cd", "Z"])]);

    let selection = TextSelection::new(
        Position::from_utf16_offset(9),
        Position::from_utf16_offset(15),
    );

    editor.set_selection(selection).expect("selection");

    let original = editor.document().to_json().expect("serialize");

    let mut tree = new_tree(&editor);

    tree.state
        .downcast_mut::<State>()
        .ime
        .handle(&input_method::Event::Opened, &editor);

    let preedit = "中\r\n\r\n😀\r";

    update_list_preedit(&mut tree, &editor, preedit, 4..6);

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    let (buffers, previous_caret) = {
        let state = tree.state.downcast_ref::<State>();

        assert_eq!(state.paragraphs.len(), 6);

        assert_eq!(
            state
                .paragraphs
                .iter()
                .map(|paragraph| { paragraph.view.as_ref().expect("view").text() })
                .collect::<Vec<_>>(),
            vec!["A", "a中", "", "😀", "d", "Z"],
        );

        let bounds = state.composition_selection_bounds();

        assert_eq!(bounds.len(), 2);

        for (bounds, index) in bounds.iter().zip([1, 2]) {
            let paragraph = &state.paragraphs[index];

            assert_eq!(bounds.width, 3.0);
            assert!(bounds.x >= paragraph.origin.x);
            assert!(bounds.y >= paragraph.origin.y);
            assert!(bounds.y < paragraph.origin.y + paragraph.height);
        }

        let empty = state.paragraphs[2].view.as_ref().expect("empty item");

        assert_eq!(
            empty.document_position(TextPosition { line: 0, byte: 0 }),
            Some(selection.from()),
        );

        let caret = state
            .caret_bounds(selection.head())
            .expect("cursor after second CR");

        assert!(caret.y >= state.paragraphs[3].origin.y);

        let buffers = state
            .paragraphs
            .iter()
            .map(|paragraph| {
                (
                    paragraph.paragraph.clone(),
                    paragraph.marker.as_ref().expect("marker").paragraph.clone(),
                )
            })
            .collect::<Vec<_>>();

        (buffers, caret)
    };

    update_list_preedit(&mut tree, &editor, preedit, 4..4);

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    {
        let state = tree.state.downcast_ref::<State>();

        for ((body, marker), paragraph) in buffers.iter().zip(&state.paragraphs) {
            assert!(std::ptr::eq(body.buffer(), paragraph.paragraph.buffer(),));

            assert!(std::ptr::eq(
                marker.buffer(),
                paragraph
                    .marker
                    .as_ref()
                    .expect("marker")
                    .paragraph
                    .buffer(),
            ));
        }

        let caret = state
            .caret_bounds(selection.head())
            .expect("cursor inside first CRLF");

        assert_ne!(caret, previous_caret);
        assert!(caret.y >= state.paragraphs[2].origin.y);
        assert!(caret.y < state.paragraphs[2].origin.y + state.paragraphs[2].height);
    }

    update_list_preedit(&mut tree, &editor, "\n\n", 1..2);

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    {
        let state = tree.state.downcast_ref::<State>();

        assert_eq!(state.paragraphs.len(), 5);
        assert_eq!(
            state.paragraphs[2]
                .view
                .as_ref()
                .expect("empty item")
                .text(),
            "",
        );

        assert_eq!(state.composition_selection_bounds().len(), 1,);
    }

    {
        let state = tree.state.downcast_mut::<State>();

        state.ime.cancel();

        assert!(
            state
                .ime
                .handle(
                    &input_method::Event::Commit("迟到\n提交".to_owned(),),
                    &editor,
                )
                .is_none()
        );
    }

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    assert_matches_fresh(&editor, &tree, &renderer, WIDTH);

    assert_eq!(editor.document().to_json().expect("serialize"), original,);

    assert_eq!(editor.selection(), selection);
    assert!(!editor.can_undo());
}

#[test]
fn list_vertical_navigation_uses_adjacent_rows_and_global_coordinates() {
    let renderer = new_renderer();
    let editor = list_navigation_editor();

    let original = editor.document().to_json().expect("serialize");

    let mut tree = new_tree(&editor);

    for width in [WIDTH, 340.0] {
        layout_editor(&editor, &mut tree, &renderer, width);

        assert_matches_fresh(&editor, &tree, &renderer, width);

        let state = tree.state.downcast_mut::<State>();

        assert_eq!(state.paragraphs.len(), 8);

        let root_x = state.paragraphs[0].origin.x;
        let bullet_x = state.paragraphs[1].origin.x;
        let ordered_x = state.paragraphs[4].origin.x;

        assert!(bullet_x > root_x);
        assert!(ordered_x > bullet_x);

        let rows = list_navigation_rows(state);

        for paragraph_index in 0..8 {
            let count = rows
                .iter()
                .filter(|row| row.paragraph_index == paragraph_index)
                .count();

            if matches!(paragraph_index, 2 | 5) {
                assert_eq!(count, 1, "empty item has one row");
            } else {
                assert!(count > 1, "long text must exercise soft wrapping",);
            }
        }

        for preferred_x in [PADDING + 40.0, PADDING + 100.0, PADDING + 160.0] {
            for (row_index, row) in rows.iter().enumerate() {
                let source = row
                    .carets
                    .iter()
                    .min_by(|left, right| {
                        (left.bounds.x - preferred_x)
                            .abs()
                            .total_cmp(&(right.bounds.x - preferred_x).abs())
                    })
                    .expect("source caret");

                for down in [false, true] {
                    state.caret_hint = Some((source.position, source.affinity));

                    let target = state.vertical_target(source.position, down, preferred_x);

                    let expected_row = if down {
                        rows.get(row_index + 1)
                    } else {
                        row_index.checked_sub(1).and_then(|index| rows.get(index))
                    };

                    match (target, expected_row) {
                        (Some(target), Some(expected_row)) => {
                            assert_list_navigation_target(state, expected_row, target, preferred_x);
                        }
                        (None, None) => {}
                        _ => panic!("navigation must visit the adjacent visual row"),
                    }
                }
            }
        }
    }

    assert_eq!(
        editor.document().to_json().expect("source unchanged"),
        original,
    );

    assert!(!editor.can_undo());
}

#[test]
fn list_arrow_keys_keep_preferred_x_and_directional_selection_anchors() {
    let renderer = new_renderer();

    for width in [WIDTH, 340.0] {
        for down in [false, true] {
            for extend in [false, true] {
                let mut editor = list_navigation_editor();

                let original = editor.document().to_json().expect("serialize");

                let mut tree = new_tree(&editor);

                layout_editor(&editor, &mut tree, &renderer, width);

                let rows = list_navigation_rows(tree.state.downcast_mut::<State>());

                let initial_row = if down {
                    &rows[0]
                } else {
                    rows.last().expect("last row")
                };

                let initial = *initial_row
                    .carets
                    .iter()
                    .min_by(|left, right| {
                        (left.bounds.x - (PADDING + 140.0))
                            .abs()
                            .total_cmp(&(right.bounds.x - (PADDING + 140.0)).abs())
                    })
                    .expect("initial caret");

                let anchor = initial.position;
                let preferred_x = initial.bounds.x;

                editor
                    .set_selection(TextSelection::cursor(anchor))
                    .expect("initial selection");

                {
                    let state = tree.state.downcast_mut::<State>();

                    state.caret_hint = Some((initial.position, initial.affinity));

                    state.preferred_x = None;
                }

                layout_editor(&editor, &mut tree, &renderer, width);

                let target_rows = if down {
                    (1..rows.len()).collect::<Vec<_>>()
                } else {
                    (0..rows.len() - 1).rev().collect::<Vec<_>>()
                };

                for row_index in target_rows {
                    let action =
                        press_list_vertical_key(&editor, &mut tree, &renderer, width, down, extend)
                            .expect("navigation action");

                    let selection = match &action {
                        EditorAction::SetSelection(selection) => *selection,
                        _ => panic!("vertical navigation must publish a selection"),
                    };

                    if extend {
                        assert_eq!(selection.anchor(), anchor);

                        if down {
                            assert!(selection.head() >= anchor);
                        } else {
                            assert!(selection.head() <= anchor);
                        }
                    } else {
                        assert!(selection.is_empty());
                    }

                    {
                        let state = tree.state.downcast_mut::<State>();

                        assert_eq!(state.preferred_x, Some(preferred_x),);

                        let target = state.caret_hint.expect("navigation affinity");

                        assert_eq!(target.0, selection.head(),);

                        assert_list_navigation_target(state, &rows[row_index], target, preferred_x);
                    }

                    editor.apply(action).expect("apply selection");

                    layout_editor(&editor, &mut tree, &renderer, width);

                    let state = tree.state.downcast_ref::<State>();

                    assert_eq!(editor.selection(), selection,);

                    assert_eq!(state.preferred_x, Some(preferred_x),);

                    assert_list_caret_visible(state, editor.selection().head());
                }

                let selection = editor.selection();

                assert!(
                    press_list_vertical_key(&editor, &mut tree, &renderer, width, down, extend,)
                        .is_none(),
                    "navigation beyond the document must not dispatch",
                );

                assert_eq!(editor.selection(), selection);

                assert_eq!(
                    editor.document().to_json().expect("source unchanged"),
                    original,
                );

                assert!(!editor.can_undo());
                assert!(!editor.can_redo());
            }
        }
    }
}

#[test]
fn final_list_empty_row_supports_navigation_and_direct_or_automatic_reveal() {
    let renderer = new_renderer();

    let mut ordered = list("ordered_list", 99, &[BODY, "", "tail"]);

    ordered["content"][2]["content"][0]["content"] = json!([
        {"type": "text", "text": "tail"},
        {"type": "hard_break"},
        {"type": "hard_break"}
    ]);

    let mut editor = editor_with(vec![
        paragraph(BODY),
        list("bullet_list", 1, &[BODY, ""]),
        ordered,
    ]);

    let original = editor.document().to_json().expect("serialize");

    let first = editor.selection().head();
    let mut tree = new_tree(&editor);

    for width in [WIDTH, 340.0] {
        editor
            .set_selection(TextSelection::cursor(first))
            .expect("first caret");

        layout_editor(&editor, &mut tree, &renderer, width);

        let end = {
            let state = tree.state.downcast_mut::<State>();

            assert_eq!(state.paragraphs.len(), 6);

            let last = state.paragraphs.last().expect("last item");

            let view = last.view.as_ref().expect("view");

            assert_eq!(view.text(), "tail\n\n");

            let end = Position::from_utf16_offset(
                view.start().utf16_offset() + view.text().encode_utf16().count(),
            );

            let caret = state.caret_bounds(end).expect("last empty row caret");

            assert!(caret.y > last.origin.y);
            assert!(caret.y + caret.height <= last.origin.y + last.height + 0.01);

            let previous = Position::from_utf16_offset(end.utf16_offset() - 1);

            assert_eq!(
                state
                    .vertical_target(previous, true, caret.x,)
                    .expect("down to final empty row")
                    .0,
                end,
            );

            for boundary_end in [false, true] {
                assert_eq!(
                    state
                        .visual_line_boundary(end, boundary_end)
                        .expect("empty visual line boundary")
                        .0,
                    end,
                );
            }

            state.scroll_y = 0.0;

            state.reveal_head(end, HEIGHT, PADDING);

            assert!(state.scroll_y > 0.0);

            assert_list_caret_visible(state, end);

            end
        };

        // Selection changes trigger reveal during Widget layout.
        editor
            .set_selection(TextSelection::cursor(end))
            .expect("move to final empty row");

        layout_editor(&editor, &mut tree, &renderer, width);

        {
            let state = tree.state.downcast_ref::<State>();

            assert!(state.scroll_y > 0.0);
            assert_list_caret_visible(state, end);
        }

        editor
            .set_selection(TextSelection::new(end, first))
            .expect("reverse selection with head at document start");

        layout_editor(&editor, &mut tree, &renderer, width);

        {
            let state = tree.state.downcast_ref::<State>();

            assert_list_caret_visible(state, first);
            assert!(state.scroll_y.abs() <= 0.01);
        }

        editor
            .set_selection(TextSelection::new(first, end))
            .expect("forward selection with head at document end");

        layout_editor(&editor, &mut tree, &renderer, width);

        {
            let state = tree.state.downcast_ref::<State>();

            assert!(state.scroll_y > 0.0);
            assert_list_caret_visible(state, end);
        }

        assert_matches_fresh(&editor, &tree, &renderer, width);
    }

    assert_eq!(
        editor.document().to_json().expect("source unchanged"),
        original,
    );

    assert!(!editor.can_undo());
}
#[test]
fn rich_list_tail_rows_preserve_utf16_geometry_and_exclude_markers_from_selection() {
    use crate::document::Mark;

    let renderer = new_renderer();

    let text = format!("😀 {}", BODY.repeat(3));

    let mut editor = editor_with(vec![json!({
        "type": "ordered_list",
        "attrs": {"order": 99},
        "content": [{
            "type": "list_item",
            "content": [{
                "type": "paragraph",
                "content": [
                    {
                        "type": "text",
                        "text": text,
                        "marks": [
                            {"type": "strong"},
                            {"type": "em"}
                        ]
                    },
                    {"type": "hard_break"},
                    {"type": "hard_break"}
                ]
            }]
        }]
    })]);

    let original = editor.document().to_json().expect("serialize");

    let views = editor.document().paragraph_views().expect("views");

    let start = views[0].start();

    let end =
        Position::from_utf16_offset(start.utf16_offset() + views[0].text().encode_utf16().count());

    editor
        .set_selection(TextSelection::cursor(end))
        .expect("tail cursor");

    let mut tree = new_tree(&editor);

    for width in [340.0, WIDTH, 140.0, 340.0] {
        layout_editor(&editor, &mut tree, &renderer, width);

        assert_matches_fresh(&editor, &tree, &renderer, width);

        let state = tree.state.downcast_mut::<State>();

        let (body_origin, body_height, marker_right) = {
            let item = &state.paragraphs[0];
            let view = item.view.as_ref().expect("view");
            let marker = item.marker.as_ref().expect("marker");

            assert!(
                item.paragraph.buffer().layout_runs().count() > 2,
                "rich text must exercise soft wrapping",
            );

            assert!(view.marked_fragments().any(|(_, marks)| {
                marks.contains(&Mark::Strong) && marks.contains(&Mark::Emphasis)
            }),);

            // The leading emoji occupies four UTF-8 bytes and
            // two UTF-16 code units.
            assert_eq!(
                view.document_position(TextPosition { line: 0, byte: 4 }),
                Some(Position::from_utf16_offset(start.utf16_offset() + 2,)),
            );

            (
                item.origin,
                item.height,
                marker.origin.x + marker.paragraph.min_width(),
            )
        };

        assert!(marker_right < body_origin.x);

        let caret = state.caret_bounds(end).expect("final empty row caret");

        assert!(caret.y > body_origin.y);
        assert!(caret.height > 0.0);

        assert!(caret.y + caret.height <= body_origin.y + body_height + 0.01);

        let previous = Position::from_utf16_offset(end.utf16_offset() - 1);

        let previous_caret = state.caret_bounds(previous).expect("preceding empty row");

        assert!(previous_caret.y < caret.y);

        assert_eq!(
            state
                .vertical_target(previous, true, caret.x)
                .expect("down to final row")
                .0,
            end,
        );

        let up = state
            .vertical_target(end, false, caret.x)
            .expect("up from final row");

        state.caret_hint = Some(up);

        assert_eq!(
            state.caret_bounds(up.0).expect("up caret").y,
            previous_caret.y,
        );

        state.caret_hint = None;

        assert_eq!(
            state.hit_test(Point::new(caret.x + 2.0, caret.y + caret.height / 2.0,)),
            Some(end),
        );

        let selection = state.selection_bounds(TextSelection::new(start, end));

        assert!(!selection.is_empty());

        for bounds in selection {
            assert!(
                bounds.x >= body_origin.x - 0.01,
                "selection must not enter the marker column",
            );

            assert!(bounds.width > 0.0);
            assert!(bounds.y >= body_origin.y - 0.01);

            assert!(bounds.y + bounds.height <= body_origin.y + body_height + 0.01);
        }

        state.reveal_head(end, HEIGHT, PADDING);

        assert_list_caret_visible(state, end);
    }

    assert_eq!(
        editor.document().to_json().expect("source unchanged"),
        original,
    );

    assert!(!editor.can_undo());
}

#[test]
fn mixed_quotes_and_lists_keep_independent_decorations_after_edits() {
    let renderer = new_renderer();

    let mut editor = editor_with(vec![
        paragraph("Before"),
        json!({
            "type": "blockquote",
            "content": [
                paragraph(BODY),
                paragraph("Quote tail")
            ]
        }),
        list("ordered_list", 9, &[BODY, "Ordered tail"]),
        list("bullet_list", 1, &[BODY, "Bullet tail"]),
        paragraph("After"),
    ]);

    let mut tree = new_tree(&editor);
    let mut original_bullet_x = None;

    for stage in 0..=3 {
        match stage {
            0 => {}
            1 => {
                let views = editor.document().paragraph_views().expect("views");

                let quote_end = Position::from_utf16_offset(
                    views[1].start().utf16_offset() + views[1].text().encode_utf16().count(),
                );

                editor
                    .set_selection(TextSelection::cursor(quote_end))
                    .expect("quote cursor");

                editor
                    .insert_text(" Additional quoted text changes the following layout.")
                    .expect("edit quote");
            }
            2 => {
                let start = editor.document().paragraph_views().expect("views")[3].start();

                editor
                    .set_selection(TextSelection::cursor(start))
                    .expect("ordered cursor");

                editor.set_list_order(99).expect("change ordered numbering");
            }
            3 => {
                let start = editor.document().paragraph_views().expect("views")[5].start();

                editor
                    .set_selection(TextSelection::cursor(start))
                    .expect("bullet cursor");

                editor.set_ordered_list().expect("convert second list");
            }
            _ => unreachable!(),
        }

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        assert_matches_fresh(&editor, &tree, &renderer, WIDTH);

        let state = tree.state.downcast_ref::<State>();

        assert_eq!(state.paragraphs.len(), 8);

        for (index, item) in state.paragraphs.iter().enumerate() {
            assert_eq!(
                item.marker.is_some(),
                matches!(index, 3..=6),
                "only list paragraphs have markers",
            );

            if let Some(marker) = &item.marker {
                assert_eq!(marker.origin.y, item.origin.y);
            }
        }

        assert_eq!(state.paragraphs[0].origin.x, PADDING);
        assert_eq!(state.paragraphs[7].origin.x, PADDING);

        assert!(state.paragraphs[1].origin.x > PADDING);

        assert_eq!(state.paragraphs[1].origin.x, state.paragraphs[2].origin.x,);

        let rules = state.blockquote_bounds();

        assert_eq!(rules.len(), 1);

        let quote_first = &state.paragraphs[1];
        let quote_last = &state.paragraphs[2];

        assert_eq!(rules[0].y, quote_first.origin.y);

        assert!(
            (rules[0].y + rules[0].height - quote_last.origin.y - quote_last.height).abs() <= 0.01
        );

        assert!(
            rules[0].y + rules[0].height < state.paragraphs[3].origin.y,
            "quote decoration must stop before the list",
        );

        let first_order = if stage >= 2 { 99 } else { 9 };

        for (offset, index) in [3, 4].into_iter().enumerate() {
            let item = state.paragraphs[index]
                .view
                .as_ref()
                .expect("view")
                .container()
                .expect("container")
                .list_item()
                .expect("list item");

            assert_eq!(item.index(), offset);
            assert_eq!(item.number(), Some(first_order + offset as u32),);
        }

        for (offset, index) in [5, 6].into_iter().enumerate() {
            let item = state.paragraphs[index]
                .view
                .as_ref()
                .expect("view")
                .container()
                .expect("container")
                .list_item()
                .expect("list item");

            assert_eq!(item.index(), offset);

            assert_eq!(
                item.number(),
                if stage == 3 {
                    Some(1 + offset as u32)
                } else {
                    None
                },
            );
        }

        for indices in [[3, 4], [5, 6]] {
            let first = &state.paragraphs[indices[0]];
            let second = &state.paragraphs[indices[1]];

            assert_eq!(first.origin.x, second.origin.x);

            let first_marker = first.marker.as_ref().expect("marker");

            let second_marker = second.marker.as_ref().expect("marker");

            let first_right = first_marker.origin.x + first_marker.paragraph.min_width();

            let second_right = second_marker.origin.x + second_marker.paragraph.min_width();

            assert!(
                (first_right - second_right).abs() <= 0.01,
                "each list right-aligns its own markers",
            );
        }

        if stage == 0 {
            original_bullet_x = Some(state.paragraphs[5].origin.x);
        } else if stage < 3 {
            assert_eq!(
                Some(state.paragraphs[5].origin.x),
                original_bullet_x,
                "changing another list must not resize this marker column",
            );
        }
    }
}

#[test]
fn adding_and_removing_items_updates_the_shared_marker_column() {
    let renderer = new_renderer();

    for order in [9, 99] {
        let mut editor = editor_with(vec![list("ordered_list", order, &[BODY])]);

        let original = editor.document().to_json().expect("serialize");

        let mut tree = new_tree(&editor);

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        let (original_origin, original_width, marker) = {
            let state = tree.state.downcast_ref::<State>();
            let item = &state.paragraphs[0];

            (
                item.origin.x,
                item.paragraph.bounds().width,
                item.marker.as_ref().expect("marker").paragraph.clone(),
            )
        };

        let view = editor
            .document()
            .paragraph_views()
            .expect("views")
            .remove(0);

        let end = Position::from_utf16_offset(
            view.start().utf16_offset() + view.text().encode_utf16().count(),
        );

        editor
            .set_selection(TextSelection::cursor(end))
            .expect("item end");

        editor
            .apply(EditorAction::SplitParagraph)
            .expect("append empty item");

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        assert_matches_fresh(&editor, &tree, &renderer, WIDTH);

        {
            let state = tree.state.downcast_ref::<State>();

            assert_eq!(state.paragraphs.len(), 2);

            let first = &state.paragraphs[0];
            let second = &state.paragraphs[1];

            assert_eq!(first.view.as_ref().expect("view").text(), BODY,);

            assert_eq!(second.view.as_ref().expect("view").text(), "",);

            assert!(first.origin.x > original_origin);

            assert!(
                first.paragraph.bounds().width < original_width,
                "the existing body must receive the narrower width",
            );

            assert_eq!(first.origin.x, second.origin.x);

            assert!(
                (first.origin.x + first.paragraph.bounds().width
                    - original_origin
                    - original_width)
                    .abs()
                    <= 0.01,
                "the right content edge stays fixed",
            );

            assert!(std::ptr::eq(
                marker.buffer(),
                first
                    .marker
                    .as_ref()
                    .expect("unchanged first marker")
                    .paragraph
                    .buffer(),
            ));

            let second_view = second.view.as_ref().expect("view");

            let second_item = second_view
                .container()
                .expect("container")
                .list_item()
                .expect("list item");

            assert_eq!(second_item.number(), Some(order + 1));
            assert_eq!(second_item.list().item_count(), 2);

            assert_eq!(
                editor.selection(),
                TextSelection::cursor(second_view.start()),
            );
        }

        editor
            .apply(EditorAction::DeleteBackward)
            .expect("join empty item back into previous item");

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        assert_matches_fresh(&editor, &tree, &renderer, WIDTH);

        let state = tree.state.downcast_ref::<State>();

        assert_eq!(state.paragraphs.len(), 1);

        assert_eq!(state.paragraphs[0].origin.x, original_origin,);

        assert_eq!(state.paragraphs[0].paragraph.bounds().width, original_width,);

        assert_eq!(editor.document().to_json().expect("serialize"), original,);
    }
}
#[test]
fn extremely_narrow_list_widgets_keep_finite_geometry_and_recover() {
    let renderer = new_renderer();

    let editor = editor_with(vec![
        list("ordered_list", u32::MAX, &[BODY]),
        list("bullet_list", 1, &["", BODY]),
        paragraph(BODY),
    ]);

    let original = editor.document().to_json().expect("serialize");

    let mut tree = new_tree(&editor);

    layout_editor(&editor, &mut tree, &renderer, WIDTH);

    for width in [1.0, 0.0, 16.0, 40.0, WIDTH, 340.0, WIDTH] {
        layout_editor(&editor, &mut tree, &renderer, width);

        assert_matches_fresh(&editor, &tree, &renderer, width);

        let state = tree.state.downcast_ref::<State>();

        assert!(state.content_height.is_finite());
        assert!(state.content_height >= 0.0);
        assert!(state.scroll_y.is_finite());
        assert!(state.scroll_y >= 0.0);

        assert!(state.scroll_y <= (state.content_height - HEIGHT).max(0.0) + 0.01);

        let content_width = (width - PADDING * 2.0).max(0.0);

        if content_width == 0.0 {
            assert!(
                state.paragraphs.is_empty(),
                "a widget without a content area has no paragraph layouts",
            );

            assert_eq!(state.content_height, 0.0);
            assert_eq!(state.scroll_y, 0.0);

            assert!(state.caret_bounds(editor.selection().head()).is_none());

            continue;
        }

        assert_eq!(state.paragraphs.len(), 4);

        for (index, item) in state.paragraphs.iter().enumerate() {
            assert!(item.origin.x.is_finite());
            assert!(item.origin.y.is_finite());
            assert!(item.height.is_finite());
            assert!(item.height >= 0.0);

            let constraints = item.paragraph.bounds();

            assert!(constraints.width.is_finite());
            assert!(constraints.width >= 0.0);
            assert_eq!(constraints.height, f32::INFINITY);

            let measured = item.paragraph.min_bounds();

            assert!(measured.width.is_finite());
            assert!(measured.height.is_finite());
            assert!(measured.width >= 0.0);
            assert!(measured.height >= 0.0);

            let expected_body_width = (width - PADDING - item.origin.x).max(0.0);

            assert!(
                (item.paragraph.bounds().width - expected_body_width).abs() <= 0.01,
                "body width must respect its actual origin",
            );

            assert_eq!(item.marker.is_some(), index < 3,);

            if let Some(marker) = &item.marker {
                assert!(marker.origin.x.is_finite());
                assert!(marker.origin.y.is_finite());

                assert_eq!(marker.origin.y, item.origin.y);

                let bounds = marker.paragraph.min_bounds();

                assert!(bounds.width.is_finite());
                assert!(bounds.height.is_finite());
                assert!(bounds.width > 0.0);
                assert!(bounds.height > 0.0);
            }
        }

        let body_width = state.paragraphs[0].paragraph.bounds().width;

        if width >= WIDTH {
            assert!(
                body_width > 0.0,
                "restored viewport must provide positive body width",
            );
        }

        match state.caret_bounds(editor.selection().head()) {
            Some(caret) => {
                assert!(caret.x.is_finite());
                assert!(caret.y.is_finite());
                assert!(caret.height.is_finite());
                assert!(caret.height > 0.0);
            }
            None => {
                assert_eq!(
                    body_width, 0.0,
                    "caret must remain available for positive body width; viewport width: {width}",
                );
            }
        }
    }

    assert_eq!(
        editor.document().to_json().expect("source unchanged"),
        original,
    );

    assert!(!editor.can_undo());
}

#[test]
fn multiline_list_preedit_reveals_cursor_only_updates_across_the_viewport() {
    let renderer = new_renderer();

    for reverse in [false, true] {
        let mut editor = editor_with(vec![list("ordered_list", 7, &["A", "ab", "cd", "Z"])]);

        let selection = if reverse {
            TextSelection::new(
                Position::from_utf16_offset(15),
                Position::from_utf16_offset(9),
            )
        } else {
            TextSelection::new(
                Position::from_utf16_offset(9),
                Position::from_utf16_offset(15),
            )
        };

        editor.set_selection(selection).expect("selection");

        let original = editor.document().to_json().expect("serialize");

        let context = editor.composition_context();

        let mut tree = new_tree(&editor);

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        tree.state
            .downcast_mut::<State>()
            .ime
            .handle(&input_method::Event::Opened, &editor);

        let preedit = ["中"; 12].join("\r\n");

        update_list_preedit(&mut tree, &editor, &preedit, 0..0);

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        let buffers = {
            let state = tree.state.downcast_ref::<State>();

            assert_eq!(state.paragraphs.len(), 14);
            assert!(state.content_height > HEIGHT);

            assert_list_caret_visible(state, selection.head());

            assert!(
                state.scroll_y.abs() <= 0.01,
                "the first preedit item starts inside the viewport",
            );

            let last_preedit = &state.paragraphs[12];

            assert!(
                last_preedit.origin.y > HEIGHT - PADDING,
                "the final preedit item must initially be outside the viewport",
            );

            state
                .paragraphs
                .iter()
                .map(|paragraph| {
                    (
                        paragraph.paragraph.clone(),
                        paragraph.marker.as_ref().expect("marker").paragraph.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };

        for cursor in [preedit.len(), 0, preedit.len()] {
            update_list_preedit(&mut tree, &editor, &preedit, cursor..cursor);

            layout_editor(&editor, &mut tree, &renderer, WIDTH);

            let state = tree.state.downcast_ref::<State>();

            assert_eq!(state.paragraphs.len(), buffers.len());

            assert_eq!(
                state
                    .paragraphs
                    .iter()
                    .filter(|paragraph| {
                        paragraph
                            .view
                            .as_ref()
                            .expect("view")
                            .text_position(selection.head())
                            .is_some()
                    })
                    .count(),
                1,
                "only the active preedit item owns the source head",
            );

            let active_index = if cursor == 0 { 1 } else { 12 };

            let caret = state
                .caret_bounds(selection.head())
                .expect("active IME caret");

            assert_eq!(caret.y, state.paragraphs[active_index].origin.y,);

            assert_list_caret_visible(state, selection.head());

            if cursor == 0 {
                let expected_scroll = (caret.y - PADDING).max(0.0);

                assert!(
                    (state.scroll_y - expected_scroll).abs() <= 0.01,
                    "moving the IME cursor back must reveal it at the top padding",
                );
            } else {
                assert!(
                    state.scroll_y > 0.0,
                    "moving the IME cursor down must scroll the viewport",
                );
            }

            for ((body, marker), paragraph) in buffers.iter().zip(&state.paragraphs) {
                assert!(std::ptr::eq(body.buffer(), paragraph.paragraph.buffer(),));

                assert!(std::ptr::eq(
                    marker.buffer(),
                    paragraph
                        .marker
                        .as_ref()
                        .expect("marker")
                        .paragraph
                        .buffer(),
                ));
            }

            assert_eq!(
                editor.document().to_json().expect("source unchanged"),
                original,
            );

            assert_eq!(editor.selection(), selection);

            assert!(editor.is_composition_context_current(&context));

            assert!(!editor.can_undo());
        }

        {
            let state = tree.state.downcast_mut::<State>();

            state.ime.cancel();

            assert!(
                state
                    .ime
                    .handle(&input_method::Event::Commit(preedit.clone(),), &editor,)
                    .is_none(),
                "a canceled session must ignore a late commit",
            );
        }

        layout_editor(&editor, &mut tree, &renderer, WIDTH);

        assert_matches_fresh(&editor, &tree, &renderer, WIDTH);

        let state = tree.state.downcast_ref::<State>();

        assert_eq!(state.paragraphs.len(), 4);

        assert_list_caret_visible(state, selection.head());

        assert_eq!(editor.document().to_json().expect("serialize"), original,);

        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());
    }
}

#[test]
fn selecting_after_a_hard_break_does_not_highlight_previous_lines() {
    let renderer = new_renderer();

    let first = "Before the hard break.";
    let second = "After the hard break.";

    for kind in ["paragraph", "bullet_list", "ordered_list"] {
        for reverse in [false, true] {
            let body = json!({
                "type": "paragraph",
                "content": [
                    {
                        "type": "text",
                        "text": first
                    },
                    {
                        "type": "hard_break"
                    },
                    {
                        "type": "text",
                        "text": second,
                        "marks": [{"type": "underline"}]
                    }
                ]
            });

            let node = if kind == "paragraph" {
                body
            } else {
                let mut node = list(kind, 7, &[""]);

                node["content"][0]["content"][0] = body;

                node
            };

            let mut editor = editor_with(vec![node]);

            let original = editor.document().to_json().expect("serialize source");

            let start = editor.document().paragraph_views().expect("views")[0]
                .start()
                .utf16_offset();

            let byte = second.find("ard").expect("substring");

            let from = Position::from_utf16_offset(
                start + first.encode_utf16().count() + 1 + second[..byte].encode_utf16().count(),
            );

            let to = Position::from_utf16_offset(from.utf16_offset() + 3);

            let selection = if reverse {
                TextSelection::new(to, from)
            } else {
                TextSelection::new(from, to)
            };

            editor.set_selection(selection).expect("selection");

            assert_eq!(editor.selected_text().expect("selected text"), "ard",);

            let mut tree = new_tree(&editor);

            layout_editor(&editor, &mut tree, &renderer, 400.0);

            let state = tree.state.downcast_ref::<State>();

            let first_caret = state
                .caret_bounds(Position::from_utf16_offset(start))
                .expect("first line caret");

            let selected_caret = state.caret_bounds(from).expect("second line caret");

            assert!(selected_caret.y > first_caret.y);

            let rectangles = state.selection_bounds(selection);

            assert!(!rectangles.is_empty());

            for rectangle in rectangles {
                assert_eq!(
                    rectangle.y, selected_caret.y,
                    "selection must stay on the second logical line",
                );

                assert!(rectangle.width > 0.0);
            }

            let underlines = state.underline_bounds();

            assert!(!underlines.is_empty());

            for (rectangle, _) in underlines {
                assert!(
                    rectangle.y >= selected_caret.y,
                    "second-line underline must not appear on the first line",
                );

                assert!(rectangle.y < selected_caret.y + selected_caret.height,);
            }

            assert_eq!(
                editor.document().to_json().expect("source unchanged"),
                original,
            );
        }
    }
}
