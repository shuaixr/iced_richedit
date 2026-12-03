use iced_richedit::{
    document::{Document, Mark, Position, TextSelection},
    editor::EditorState,
};
use serde_json::{Value, json};

fn position(offset: usize) -> Position {
    Position::from_utf16_offset(offset)
}

fn paragraph(text: &str) -> Value {
    let mut value = json!({"type": "paragraph"});

    if !text.is_empty() {
        value["content"] = json!([{
            "type": "text",
            "text": text,
            "marks": [{"type": "strong"}]
        }]);
    }

    value
}

fn heading(level: u8, text: &str) -> Value {
    let mut value = paragraph(text);
    value["type"] = json!("heading");
    value["attrs"] = json!({"level": level});
    value
}

fn quote(children: Vec<Value>) -> Value {
    json!({
        "type": "blockquote",
        "content": children
    })
}

fn editor_with(children: Vec<Value>) -> EditorState {
    let document = Document::from_json(
        &json!({
            "type": "doc",
            "content": children
        })
        .to_string(),
    )
    .expect("valid document");

    EditorState::new(document).expect("valid editor")
}

fn document_json(editor: &EditorState) -> Value {
    serde_json::from_str(&editor.document().to_json().expect("serialize document"))
        .expect("valid JSON")
}

fn assert_round_trip(editor: &mut EditorState, original: Value, selection: TextSelection) {
    let committed = document_json(editor);
    let committed_selection = editor.selection();

    editor.undo().expect("undo operation");
    assert_eq!(document_json(editor), original);
    assert_eq!(editor.selection(), selection);

    editor.redo().expect("redo operation");
    assert_eq!(document_json(editor), committed);
    assert_eq!(editor.selection(), committed_selection);
}

#[test]
fn wrapping_and_unwrapping_preserve_heading_levels_marks_and_direction() {
    for level in 1..=6 {
        for reverse in [false, true] {
            let children = vec![heading(level, "😀"), paragraph("B")];
            let mut editor = editor_with(children.clone());

            let selection = if reverse {
                TextSelection::new(position(6), position(1))
            } else {
                TextSelection::new(position(1), position(6))
            };

            editor.set_selection(selection).expect("valid selection");
            let original = document_json(&editor);

            editor.set_blockquote().expect("wrap heading");

            assert_eq!(
                document_json(&editor),
                json!({
                    "type": "doc",
                    "content": [quote(children)]
                }),
            );

            let wrapped_selection = if reverse {
                TextSelection::new(position(7), position(2))
            } else {
                TextSelection::new(position(2), position(7))
            };

            assert_eq!(editor.selection(), wrapped_selection);
            assert_round_trip(&mut editor, original.clone(), selection);

            let wrapped = document_json(&editor);
            editor.remove_blockquote().expect("unwrap heading");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
            assert_round_trip(&mut editor, wrapped, wrapped_selection);
        }
    }
}

#[test]
fn quoted_conversion_preserves_the_container_and_rejects_code_atomically() {
    let children = vec![paragraph("A"), paragraph("B")];
    let mut editor = editor_with(vec![quote(children)]);

    let selection = TextSelection::new(position(6), position(2));
    editor.set_selection(selection).expect("quoted selection");

    let original = document_json(&editor);
    editor.set_heading(3).expect("convert quoted paragraphs");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [quote(vec![heading(3, "A"), heading(3, "B")])]
        }),
    );
    assert_eq!(editor.selection(), selection);
    assert_round_trip(&mut editor, original, selection);

    editor.set_paragraph().expect("restore paragraphs");

    let original = document_json(&editor);
    let context = editor.composition_context();
    let can_undo = editor.can_undo();
    let can_redo = editor.can_redo();

    assert!(editor.set_code_block().is_err());
    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert_eq!(editor.can_undo(), can_undo);
    assert_eq!(editor.can_redo(), can_redo);
    assert!(editor.is_composition_context_current(&context));

    let mut editor = editor_with(vec![paragraph("A"), quote(vec![heading(2, "B")])]);

    let selection = TextSelection::new(position(1), position(6));
    editor
        .set_selection(selection)
        .expect("cross-container selection");
    let original = document_json(&editor);

    assert!(editor.set_heading(1).is_err());
    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert!(!editor.can_undo());
}

#[test]
fn heading_enter_preserves_quote_and_exits_only_after_paragraph_demotion() {
    for (cursor, expected, new_cursor) in [
        (2, vec![paragraph(""), heading(2, "AB")], 4),
        (3, vec![heading(2, "A"), heading(2, "B")], 5),
        (4, vec![heading(2, "AB"), paragraph("")], 6),
    ] {
        let mut editor = editor_with(vec![quote(vec![heading(2, "AB")])]);

        let selection = TextSelection::cursor(position(cursor));
        editor.set_selection(selection).expect("heading cursor");
        let original = document_json(&editor);

        editor.split_paragraph().expect("Enter inside heading");

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [quote(expected)]
            }),
        );
        assert_eq!(
            editor.selection(),
            TextSelection::cursor(position(new_cursor)),
        );

        assert_round_trip(&mut editor, original, selection);
    }

    let mut editor = editor_with(vec![quote(vec![heading(2, "")])]);

    editor.split_paragraph().expect("demote empty heading");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [quote(vec![paragraph("")])]
        }),
    );
    assert_eq!(editor.selection(), TextSelection::cursor(position(2)),);

    let original = document_json(&editor);
    let selection = editor.selection();

    editor.split_paragraph().expect("exit empty paragraph");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [paragraph("")]
        }),
    );
    assert_eq!(editor.selection(), TextSelection::cursor(position(1)),);

    assert_round_trip(&mut editor, original, selection);
}

#[test]
fn quoted_join_keeps_left_type_and_first_heading_backspace_unwraps() {
    for left_heading in [false, true] {
        for right_heading in [false, true] {
            let left = if left_heading {
                heading(2, "A")
            } else {
                paragraph("A")
            };

            let right = if right_heading {
                heading(3, "B")
            } else {
                paragraph("B")
            };

            let mut editor = editor_with(vec![quote(vec![left, right])]);

            let selection = TextSelection::cursor(position(3));
            editor.set_selection(selection).expect("left paragraph end");
            let original = document_json(&editor);

            editor.delete_forward().expect("join quoted blocks");

            let merged = if left_heading {
                heading(2, "AB")
            } else {
                paragraph("AB")
            };

            assert_eq!(
                document_json(&editor),
                json!({
                    "type": "doc",
                    "content": [quote(vec![merged])]
                }),
            );
            assert_eq!(editor.selection(), selection);
            assert_round_trip(&mut editor, original, selection);
        }
    }

    let mut editor = editor_with(vec![quote(vec![heading(2, "AB")])]);

    let original = document_json(&editor);
    let selection = editor.selection();

    editor
        .delete_backward()
        .expect("unwrap first quoted heading");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [heading(2, "AB")]
        }),
    );
    assert_eq!(editor.selection(), TextSelection::cursor(position(1)),);

    assert_round_trip(&mut editor, original, selection);

    let mut editor = editor_with(vec![quote(vec![paragraph("A"), heading(2, "B")])]);

    editor
        .set_selection(TextSelection::cursor(position(5)))
        .expect("second heading start");

    editor.delete_backward().expect("demote non-first heading");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [quote(vec![paragraph("A"), paragraph("B")])]
        }),
    );
    assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);

    editor.delete_backward().expect("join after demotion");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [quote(vec![paragraph("AB")])]
        }),
    );
}

#[test]
fn quoted_composition_accepts_single_heading_and_mixed_blocks() {
    let mut editor = editor_with(vec![quote(vec![heading(2, "AB"), paragraph("CD")])]);

    let selection = TextSelection::new(position(7), position(3));
    editor
        .set_selection(selection)
        .expect("mixed quoted selection");

    let original = document_json(&editor);
    let context = editor.composition_context();

    editor
        .commit_composition_in_context(&context, "X")
        .expect("commit across quoted text blocks");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [quote(vec![heading(2, "AXD")])],
        }),
    );
    assert_eq!(editor.selection(), TextSelection::cursor(position(4)));
    assert!(!editor.is_composition_context_current(&context));

    editor.undo().expect("restore both quoted blocks");
    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert!(!editor.can_undo());
    let selection = TextSelection::new(position(4), position(2));
    editor
        .set_selection(selection)
        .expect("single heading selection");

    let original = document_json(&editor);
    editor
        .commit_composition("中")
        .expect("commit inside heading");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [quote(vec![heading(2, "中"), paragraph("CD")])]
        }),
    );

    assert_round_trip(&mut editor, original, selection);
}
#[test]
fn mixed_quoted_blocks_preserve_direction_and_history_when_toggling_marks() {
    for reverse in [false, true] {
        for partially_marked in [false, true] {
            let mut children = vec![paragraph("A"), heading(2, "B")];

            // Existing helpers create strong text. Start with either
            // unmarked text or only the first block marked.
            for (index, child) in children.iter_mut().enumerate() {
                if !partially_marked || index == 1 {
                    child["content"][0]
                        .as_object_mut()
                        .expect("text node")
                        .remove("marks");
                }
            }

            let mut editor = editor_with(vec![quote(children)]);

            let selection = if reverse {
                TextSelection::new(position(6), position(2))
            } else {
                TextSelection::new(position(2), position(6))
            };

            editor
                .set_selection(selection)
                .expect("mixed quoted selection");

            let original = document_json(&editor);

            editor
                .toggle_mark(Mark::Strong)
                .expect("mark mixed paragraph and heading");

            let fully_marked = json!({
                "type": "doc",
                "content": [quote(vec![
                    paragraph("A"),
                    heading(2, "B"),
                ])]
            });

            assert_eq!(document_json(&editor), fully_marked);
            assert_eq!(editor.selection(), selection);
            assert_round_trip(&mut editor, original, selection);

            editor
                .toggle_mark(Mark::Strong)
                .expect("remove mark from fully marked mixed selection");

            let mut unmarked_children = vec![paragraph("A"), heading(2, "B")];

            for child in &mut unmarked_children {
                child["content"][0]
                    .as_object_mut()
                    .expect("text node")
                    .remove("marks");
            }

            let unmarked = json!({
                "type": "doc",
                "content": [quote(unmarked_children)]
            });

            assert_eq!(document_json(&editor), unmarked);
            assert_eq!(editor.selection(), selection);

            assert_round_trip(&mut editor, fully_marked.clone(), selection);
            assert_eq!(document_json(&editor), unmarked);
            assert_eq!(editor.selection(), selection);

            assert_round_trip(&mut editor, fully_marked, selection);
        }
    }
}
#[test]
fn cross_container_deletion_preserves_heading_level_marks_and_list_order() {
    let ordered = |order: u32, paragraphs: Vec<Value>| {
        json!({
            "type": "ordered_list",
            "attrs": {"order": order},
            "content": paragraphs
                .into_iter()
                .map(|paragraph| json!({
                    "type": "list_item",
                    "content": [paragraph],
                }))
                .collect::<Vec<_>>(),
        })
    };

    for level in [1, 3, 6] {
        for reverse in [false, true] {
            let mut editor = editor_with(vec![
                quote(vec![heading(level, "abcd")]),
                ordered(20, vec![paragraph("efgh"), paragraph("keep")]),
                heading(2, "outside"),
            ]);

            let selection = if reverse {
                TextSelection::new(position(13), position(4))
            } else {
                TextSelection::new(position(4), position(13))
            };

            editor
                .set_selection(selection)
                .expect("select heading-to-list range");

            let original = document_json(&editor);

            editor
                .delete_selection()
                .expect("delete heading-to-list range");

            assert_eq!(
                document_json(&editor),
                json!({
                    "type": "doc",
                    "content": [
                        quote(vec![heading(level, "abgh")]),
                        ordered(21, vec![paragraph("keep")]),
                        heading(2, "outside"),
                    ],
                }),
            );

            assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);

            assert_round_trip(&mut editor, original, selection);
        }
    }
}
