use iced_richedit::{
    document::{Document, Mark, Position, TextSelection},
    editor::EditorState,
};

use serde_json::{Value, json};

fn mixed_inline_content() -> Value {
    json!([
        {"type": "text", "text": "A"},
        {"type": "text", "text": "BC", "marks": [{"type": "strong"}]},
        {"type": "text", "text": "D", "marks": [{"type": "code"}]}
    ])
}

fn position(offset: usize) -> Position {
    Position::from_utf16_offset(offset)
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

fn list(kind: &str, order: u32, paragraphs: Vec<Value>) -> Value {
    let mut node = json!({
        "type": kind,
        "content": paragraphs
            .into_iter()
            .map(|paragraph| json!({
                "type": "list_item",
                "content": [paragraph]
            }))
            .collect::<Vec<_>>()
    });

    if kind == "ordered_list" {
        node["attrs"] = json!({"order": order});
    }

    node
}

fn document(content: Vec<Value>) -> Document {
    Document::from_json(
        &json!({
            "type": "doc",
            "content": content
        })
        .to_string(),
    )
    .expect("valid document")
}

fn editor_with(content: Vec<Value>) -> EditorState {
    EditorState::new(document(content)).expect("valid editor")
}

fn document_json(editor: &EditorState) -> Value {
    serde_json::from_str(&editor.document().to_json().expect("serialize document"))
        .expect("valid JSON")
}

fn assert_formatting_excludes_terminal_container(wrap: bool) {
    for text in ["B", ""] {
        let tail = paragraph(text);
        let quote = json!({
            "type": "blockquote",
            "content": [tail]
        });
        let bullets = list("bullet_list", 1, vec![tail]);

        // A starts at 1. The first paragraph inside the following
        // quote starts at 5; inside the following list it starts at 6.
        for (container, end) in [(quote, 5), (bullets, 6)] {
            for reverse in [false, true] {
                let mut editor = editor_with(vec![paragraph("A"), container.clone()]);
                let original = document_json(&editor);

                let directional_range = |start, end| {
                    if reverse {
                        TextSelection::new(position(end), position(start))
                    } else {
                        TextSelection::new(position(start), position(end))
                    }
                };

                let selection = directional_range(1, end);
                editor.set_selection(selection).expect("select only A");

                let (first, mapped) = if wrap {
                    editor.set_bullet_list().expect("wrap only A");

                    // The list and item add two opening and two closing
                    // positions. The endpoint in the untouched block moves too.
                    (
                        list("bullet_list", 1, vec![paragraph("A")]),
                        directional_range(3, end + 4),
                    )
                } else {
                    editor.set_heading(1).expect("convert only A to a heading");

                    let heading = json!({
                                              "type": "heading",
                                              "attrs": {"level": 1},
                                              "content": [{"type": "text", "text":
                    "A"}]
                                          });

                    (heading, selection)
                };

                assert_eq!(
                    document_json(&editor)["content"],
                    json!([first, container]),
                    "wrap={wrap}, text={text:?}, reverse={reverse}",
                );
                assert_eq!(editor.selection(), mapped);

                editor.undo().expect("undo formatting");
                assert_eq!(document_json(&editor), original);
                assert_eq!(editor.selection(), selection);
                assert!(!editor.can_undo());
            }
        }
    }
}

#[test]
fn creating_lists_preserves_direction_and_is_one_history_event() {
    for ordered in [false, true] {
        for reverse in [false, true] {
            let first = json!({
                "type": "paragraph",
                "content": [{
                    "type": "text",
                    "text": "A😀",
                    "marks": [{"type": "strong"}]
                }]
            });

            let second = paragraph("B");

            let mut editor = editor_with(vec![first.clone(), second.clone()]);

            let selection = if reverse {
                TextSelection::new(position(7), position(2))
            } else {
                TextSelection::new(position(2), position(7))
            };

            editor
                .set_selection(selection)
                .expect("directional selection");

            let original = document_json(&editor);
            let context = editor.composition_context();

            if ordered {
                editor.set_ordered_list().expect("create ordered list");
            } else {
                editor.set_bullet_list().expect("create bullet list");
            }

            let expected_selection = if reverse {
                TextSelection::new(position(11), position(4))
            } else {
                TextSelection::new(position(4), position(11))
            };

            assert_eq!(editor.selection(), expected_selection);
            assert!(!editor.is_composition_context_current(&context));

            assert_eq!(
                document_json(&editor),
                json!({
                    "type": "doc",
                    "content": [
                        list(
                            if ordered {
                                "ordered_list"
                            } else {
                                "bullet_list"
                            },
                            1,
                            vec![first, second],
                        )
                    ]
                }),
            );

            let changed = document_json(&editor);

            editor.undo().expect("undo creation");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
            assert!(!editor.can_undo());
            assert!(editor.can_redo());

            editor.redo().expect("redo creation");

            assert_eq!(document_json(&editor), changed);
            assert_eq!(editor.selection(), expected_selection);
        }
    }
}

#[test]
fn block_formatting_preserves_inline_marks_in_body_heading_and_quote() {
    let content = mixed_inline_content();
    let body = json!({"type": "paragraph", "content": content});
    let heading = json!({
        "type": "heading",
        "attrs": {"level": 1},
        "content": content
    });

    let mut editor = editor_with(vec![body.clone()]);
    let original = document_json(&editor);

    editor.set_heading(1).expect("convert body to heading");
    assert_eq!(document_json(&editor)["content"], json!([heading]));

    editor.set_blockquote().expect("quote the heading");
    assert_eq!(
        document_json(&editor)["content"],
        json!([{"type": "blockquote", "content": [heading]}]),
    );

    editor
        .set_paragraph()
        .expect("convert quoted heading to body");
    assert_eq!(
        document_json(&editor)["content"],
        json!([{"type": "blockquote", "content": [body]}]),
    );

    editor.remove_blockquote().expect("remove quote");
    assert_eq!(document_json(&editor), original);
}

#[test]
fn heading_to_list_preserves_inline_marks_and_cursor_in_one_edit() {
    for kind in ["bullet_list", "ordered_list"] {
        let content = mixed_inline_content();
        let heading = json!({
            "type": "heading",
            "attrs": {"level": 1},
            "content": content
        });
        let body = json!({"type": "paragraph", "content": content});
        let mut editor = editor_with(vec![heading]);

        // A B|C D: keep the cursor inside the strong text.
        let cursor = TextSelection::cursor(position(3));
        editor
            .set_selection(cursor)
            .expect("place cursor in heading");
        let original = document_json(&editor);

        if kind == "ordered_list" {
            editor.set_ordered_list().expect("number the heading");
        } else {
            editor
                .set_bullet_list()
                .expect("add a bullet to the heading");
        }

        let changed = document_json(&editor);
        let wrapped_cursor = TextSelection::cursor(position(5));

        assert_eq!(changed["content"], json!([list(kind, 1, vec![body])]));
        assert_eq!(editor.selection(), wrapped_cursor);

        editor.undo().expect("undo list creation");
        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), cursor);
        assert!(!editor.can_undo());

        editor.redo().expect("redo list creation");
        assert_eq!(document_json(&editor), changed);
        assert_eq!(editor.selection(), wrapped_cursor);
    }
}
#[test]
fn list_conversion_and_order_changes_use_the_whole_list() {
    let mut editor = editor_with(vec![list(
        "ordered_list",
        7,
        vec![paragraph("A"), paragraph("B"), paragraph("C")],
    )]);

    editor
        .set_selection(TextSelection::new(position(14), position(8)))
        .expect("reverse selection within the list");

    let selection = editor.selection();
    let original = document_json(&editor);

    editor.set_bullet_list().expect("convert whole list");

    assert_eq!(editor.selection(), selection);
    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                list(
                    "bullet_list",
                    1,
                    vec![
                        paragraph("A"),
                        paragraph("B"),
                        paragraph("C"),
                    ],
                )
            ]
        }),
    );

    editor.undo().expect("undo conversion");

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);

    editor
        .set_list_order(20)
        .expect("change whole-list numbering");

    assert_eq!(
        document_json(&editor)["content"][0]["attrs"]["order"],
        json!(20),
    );
    assert_eq!(editor.selection(), selection);

    editor.undo().expect("undo numbering");

    assert_eq!(document_json(&editor), original);

    editor.set_bullet_list().expect("convert to bullet");
    editor.set_ordered_list().expect("convert to ordered");

    assert_eq!(
        document_json(&editor)["content"][0]["attrs"]["order"],
        json!(1),
    );

    editor.set_list_order(11).expect("set explicit order");

    editor
        .set_ordered_list()
        .expect("repeating ordered preserves order");

    assert_eq!(
        document_json(&editor)["content"][0]["attrs"]["order"],
        json!(11),
    );
}

#[test]
fn removing_a_selected_item_preserves_remaining_numbering_and_history() {
    let mut editor = editor_with(vec![list(
        "ordered_list",
        7,
        vec![paragraph("A"), paragraph("B"), paragraph("C")],
    )]);

    editor
        .set_selection(TextSelection::cursor(position(8)))
        .expect("middle item cursor");

    let original = document_json(&editor);
    let selection = editor.selection();

    editor.remove_list().expect("lift middle item");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                list(
                    "ordered_list",
                    7,
                    vec![paragraph("A")],
                ),
                paragraph("B"),
                list(
                    "ordered_list",
                    9,
                    vec![paragraph("C")],
                )
            ]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(8)),);

    let changed = document_json(&editor);

    editor.undo().expect("undo lift");

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert!(!editor.can_undo());

    editor.redo().expect("redo lift");

    assert_eq!(document_json(&editor), changed);
}

#[test]
fn list_commands_preserve_stored_marks_through_undo_and_redo() {
    let mut editor = editor_with(vec![paragraph("")]);

    editor.toggle_mark(Mark::Strong).expect("set stored marks");

    for command in 0..4 {
        let before = document_json(&editor);
        let selection_before = editor.selection();

        match command {
            0 => editor.set_bullet_list(),
            1 => editor.set_ordered_list(),
            2 => editor.set_list_order(9),
            3 => editor.remove_list(),
            _ => unreachable!(),
        }
        .expect("list command");

        assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);

        let after = document_json(&editor);
        let selection_after = editor.selection();

        assert_ne!(before, after);

        editor.undo().expect("undo list command");

        assert_eq!(document_json(&editor), before);
        assert_eq!(editor.selection(), selection_before);
        assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);

        editor.redo().expect("redo list command");

        assert_eq!(document_json(&editor), after);
        assert_eq!(editor.selection(), selection_after);
        assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
    }
}

#[test]
fn matching_list_commands_preserve_redo_marks_and_composition_context() {
    for ordered in [false, true] {
        let mut editor = editor_with(vec![list(
            if ordered {
                "ordered_list"
            } else {
                "bullet_list"
            },
            7,
            vec![paragraph("A")],
        )]);

        editor.toggle_mark(Mark::Strong).expect("stored marks");

        if ordered {
            editor.set_list_order(8).expect("change order");
        } else {
            editor.set_ordered_list().expect("change list type");
        }

        let after = document_json(&editor);

        editor.undo().expect("create redo entry");

        let original = document_json(&editor);
        let selection = editor.selection();
        let context = editor.composition_context();

        if ordered {
            editor.set_ordered_list().expect("type no-op");
            editor.set_list_order(7).expect("order no-op");
        } else {
            editor.set_bullet_list().expect("type no-op");
        }

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
        assert!(editor.can_redo());
        assert!(editor.is_composition_context_current(&context));

        editor.redo().expect("redo remains available");

        assert_eq!(document_json(&editor), after);
    }
}

#[test]
fn invalid_numbering_preserves_state_and_existing_redo() {
    let mut editor = editor_with(vec![list(
        "ordered_list",
        u32::MAX - 1,
        vec![paragraph("A"), paragraph("B")],
    )]);

    editor.toggle_mark(Mark::Strong).expect("stored marks");

    editor.set_list_order(1).expect("valid change");
    editor.undo().expect("restore with redo");

    let original = document_json(&editor);
    let selection = editor.selection();
    let context = editor.composition_context();

    for order in [0, u32::MAX] {
        assert!(editor.set_list_order(order).is_err());

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
        assert!(editor.can_redo());
        assert!(editor.is_composition_context_current(&context));
    }

    editor.redo().expect("redo survives rejected commands");

    assert_eq!(
        document_json(&editor)["content"][0]["attrs"]["order"],
        json!(1),
    );
}

#[test]
fn mixed_container_commands_fail_without_changing_redo_or_context() {
    let mut editor = editor_with(vec![
        paragraph("A"),
        list("bullet_list", 1, vec![paragraph("B")]),
    ]);

    editor.set_heading(2).expect("format root paragraph");
    editor.undo().expect("create redo entry");

    editor
        .set_selection(TextSelection::new(position(1), position(7)))
        .expect("mixed selection");

    let original = document_json(&editor);
    let selection = editor.selection();
    let context = editor.composition_context();

    for command in 0..4 {
        let result = match command {
            0 => editor.set_bullet_list(),
            1 => editor.set_ordered_list(),
            2 => editor.set_list_order(1),
            3 => editor.remove_list(),
            _ => unreachable!(),
        };

        assert!(result.is_err());
        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(editor.stored_marks().is_none());
        assert!(editor.can_redo());
        assert!(editor.is_composition_context_current(&context));
    }

    editor.redo().expect("redo root formatting");

    assert_eq!(
        document_json(&editor)["content"][0]["type"],
        json!("heading"),
    );
}

#[test]
fn list_commands_remain_separate_history_events_between_text_inputs() {
    let mut editor = editor_with(vec![paragraph("")]);

    editor.insert_text("A").expect("first input");
    editor.set_bullet_list().expect("wrap");
    editor.remove_list().expect("lift");
    editor.insert_text("B").expect("second input");

    assert_eq!(editor.document().text(), "AB");

    editor.undo().expect("undo second input");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [paragraph("A")]
        }),
    );

    editor.undo().expect("undo lift");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                list(
                    "bullet_list",
                    1,
                    vec![paragraph("A")],
                )
            ]
        }),
    );

    editor.undo().expect("undo wrap");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [paragraph("A")]
        }),
    );

    editor.undo().expect("undo first input");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [paragraph("")]
        }),
    );

    assert!(!editor.can_undo());
}

#[test]
fn public_transaction_list_commands_use_the_current_candidate() {
    let original = document(vec![paragraph("A")]);
    let mut transaction = original.transaction();

    let wrapped = transaction
        .set_bullet_list(TextSelection::cursor(position(1)))
        .expect("wrap candidate");

    assert_eq!(wrapped, TextSelection::cursor(position(3)),);

    let ordered = transaction
        .set_ordered_list(wrapped)
        .expect("convert current candidate");

    let numbered = transaction
        .set_list_order(ordered, 9)
        .expect("number current candidate");

    let lifted = transaction
        .remove_list(numbered)
        .expect("lift current candidate");

    assert_eq!(lifted, TextSelection::cursor(position(1)),);

    assert_eq!(
        transaction.commit().to_json().expect("serialize result"),
        original.to_json().expect("serialize original"),
    );
}

#[test]
fn setting_a_heading_excludes_a_terminal_quote_or_list_at_its_text_start() {
    assert_formatting_excludes_terminal_container(false);
}

#[test]
fn wrapping_in_a_list_excludes_a_terminal_quote_or_list_at_its_text_start() {
    assert_formatting_excludes_terminal_container(true);
}

#[test]
fn setting_a_heading_includes_an_empty_paragraph_at_the_cursor_or_inside_the_range() {
    let empty_heading = json!({
        "type": "heading",
        "attrs": {"level": 2}
    });
    let first_heading = json!({
        "type": "heading",
        "attrs": {"level": 2},
        "content": [{"type": "text", "text": "A"}]
    });

    // A starts at 1, the empty paragraph at 4, and Z at 6.
    for (selection, expected_first) in [
        (TextSelection::cursor(position(4)), paragraph("A")),
        (
            TextSelection::new(position(1), position(6)),
            first_heading.clone(),
        ),
        (TextSelection::new(position(6), position(1)), first_heading),
    ] {
        let mut editor = editor_with(vec![paragraph("A"), paragraph(""), paragraph("Z")]);
        editor.set_selection(selection).expect("select blocks");

        editor.set_heading(2).expect("format the empty paragraph");

        assert_eq!(
            document_json(&editor)["content"],
            json!([expected_first, empty_heading, paragraph("Z")]),
        );
        assert_eq!(editor.selection(), selection);
    }
}

#[test]
fn setting_list_order_requires_one_touched_list_not_two_endpoints_in_one_list() {
    for reverse in [false, true] {
        for (end, touches_second) in [(10, false), (11, true)] {
            let mut editor = editor_with(vec![
                list("ordered_list", 3, vec![paragraph("A")]),
                list("ordered_list", 20, vec![paragraph("B")]),
            ]);

            // A occupies 3..4 and B occupies 10..11.
            let selection = if reverse {
                TextSelection::new(position(end), position(3))
            } else {
                TextSelection::new(position(3), position(end))
            };
            editor.set_selection(selection).expect("select list text");

            let original = document_json(&editor);
            let context = editor.composition_context();
            let result = editor.set_list_order(7);

            if touches_second {
                assert!(result.is_err());
                assert_eq!(document_json(&editor), original);
                assert_eq!(editor.selection(), selection);

                assert!(editor.is_composition_context_current(&context));
                assert!(!editor.can_undo());
            } else {
                result.expect("change only the first list's order");
                assert_eq!(
                    document_json(&editor)["content"],
                    json!([
                        list("ordered_list", 7, vec![paragraph("A")]),
                        list("ordered_list", 20, vec![paragraph("B")])
                    ]),
                );
                assert_eq!(editor.selection(), selection);

                editor.undo().expect("undo the order change");
                assert_eq!(document_json(&editor), original);
                assert_eq!(editor.selection(), selection);
            }
        }
    }
}

#[test]
fn wrapping_rejects_a_range_that_includes_the_first_item_of_a_later_list() {
    for reverse in [false, true] {
        let mut editor = editor_with(vec![
            paragraph("A"),
            list("bullet_list", 1, vec![paragraph("B"), paragraph("C")]),
        ]);

        // A starts at 1, B at 6, and C at 11. Stopping before C
        // excludes C, but B is still part of the selected range.
        let selection = if reverse {
            TextSelection::new(position(11), position(1))
        } else {
            TextSelection::new(position(1), position(11))
        };
        editor.set_selection(selection).expect("select A and B");

        let original = document_json(&editor);
        let context = editor.composition_context();

        assert!(editor.set_bullet_list().is_err());
        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(editor.is_composition_context_current(&context));
        assert!(!editor.can_undo());
    }
}
