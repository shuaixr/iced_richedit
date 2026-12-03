use iced_richedit::{
    document::{Document, Mark, Position, TextSelection},
    editor::EditorState,
};

use serde_json::{Value, json};

fn list(ordered: bool, paragraphs: Vec<Value>) -> Value {
    let mut node = json!({
        "type": if ordered {
            "ordered_list"
        } else {
            "bullet_list"
        },
        "content": paragraphs
            .into_iter()
            .map(|paragraph| json!({
                "type": "list_item",
                "content": [paragraph]
            }))
            .collect::<Vec<_>>()
    });

    if ordered {
        node["attrs"] = json!({"order": 7});
    }

    node
}

fn delete(editor: &mut EditorState, forward: bool, by_word: bool) {
    match (forward, by_word) {
        (false, false) => editor.delete_backward(),
        (true, false) => editor.delete_forward(),
        (false, true) => editor.delete_word_backward(),
        (true, true) => editor.delete_word_forward(),
    }
    .expect("boundary deletion");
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

fn ordered_list(order: u32, texts: &[&str]) -> Value {
    json!({
        "type": "ordered_list",
        "attrs": {"order": order},
        "content": texts
            .iter()
            .map(|text| json!({
                "type": "list_item",
                "content": [paragraph(text)]
            }))
            .collect::<Vec<_>>()
    })
}

fn editor_with(content: Vec<Value>) -> EditorState {
    let document = Document::from_json(
        &json!({
            "type": "doc",
            "content": content
        })
        .to_string(),
    )
    .expect("valid document");

    EditorState::new(document).expect("initial selection")
}

fn document_json(editor: &EditorState) -> Value {
    serde_json::from_str(&editor.document().to_json().expect("serialize")).expect("JSON")
}

fn cursor(editor: &mut EditorState, offset: usize) {
    editor
        .set_selection(TextSelection::cursor(position(offset)))
        .expect("cursor");
}

#[test]
fn single_item_input_and_single_line_paste_preserve_structure() {
    let mut editor = editor_with(vec![ordered_list(7, &["😀A", "B"])]);

    cursor(&mut editor, 5);

    editor.toggle_mark(Mark::Strong).expect("stored mark");
    editor.insert_text("X").expect("inline input");

    assert_eq!(editor.selection(), TextSelection::cursor(position(6)),);

    let node = document_json(&editor);

    assert_eq!(node["content"][0]["attrs"]["order"], json!(7));
    assert_eq!(node["content"][0]["content"].as_array().unwrap().len(), 2);

    assert_eq!(
        node["content"][0]["content"][0]["content"][0]["content"],
        json!([
            {"type": "text", "text": "😀"},
            {
                "type": "text",
                "text": "X",
                "marks": [{"type": "strong"}]
            },
            {"type": "text", "text": "A"}
        ]),
    );

    editor.undo().expect("undo input");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [ordered_list(7, &["😀A", "B"])]
        }),
    );

    editor
        .set_selection(TextSelection::new(position(6), position(5)))
        .expect("reverse same-item range");

    editor.paste_text("Z").expect("single-line paste");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [ordered_list(7, &["😀Z", "B"])]
        }),
    );

    editor.delete_backward().expect("delete Z");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [ordered_list(7, &["😀", "B"])]
        }),
    );
}

#[test]
fn enter_splits_nonempty_items_at_start_middle_and_end() {
    for (offset, left, right, expected_cursor) in
        [(3, "", "AB", 7), (4, "A", "B", 8), (5, "AB", "", 9)]
    {
        let mut editor = editor_with(vec![ordered_list(7, &["AB"])]);

        cursor(&mut editor, offset);

        let original = document_json(&editor);
        let selection = editor.selection();

        editor.split_paragraph().expect("split item");

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [ordered_list(7, &[left, right])]
            }),
        );

        assert_eq!(
            editor.selection(),
            TextSelection::cursor(position(expected_cursor)),
        );

        let changed = document_json(&editor);

        editor.undo().expect("undo Enter");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        editor.redo().expect("redo Enter");

        assert_eq!(document_json(&editor), changed);
    }
}

#[test]
fn enter_lifts_empty_first_middle_last_and_only_items() {
    for (texts, index, offset, expected_cursor) in [
        (vec!["", "B", "C"], 0, 3, 1),
        (vec!["A", "", "C"], 1, 8, 8),
        (vec!["A", "B", ""], 2, 13, 13),
        (vec![""], 0, 3, 1),
    ] {
        let mut editor = editor_with(vec![ordered_list(7, &texts)]);

        cursor(&mut editor, offset);

        editor.toggle_mark(Mark::Strong).expect("stored mark");

        let original = document_json(&editor);

        editor.split_paragraph().expect("lift empty item");

        let mut expected = Vec::new();

        if index > 0 {
            expected.push(ordered_list(7, &texts[..index]));
        }

        expected.push(paragraph(""));

        if index + 1 < texts.len() {
            expected.push(ordered_list(7 + index as u32 + 1, &texts[index + 1..]));
        }

        assert_eq!(
            document_json(&editor),
            json!({"type": "doc", "content": expected}),
        );

        assert_eq!(
            editor.selection(),
            TextSelection::cursor(position(expected_cursor)),
        );
        assert!(editor.stored_marks().is_none());

        editor.undo().expect("undo empty Enter");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
    }
}

#[test]
fn backspace_lifts_the_first_item_and_joins_other_items() {
    for by_word in [false, true] {
        let mut editor = editor_with(vec![ordered_list(7, &["A", "B"])]);

        cursor(&mut editor, 3);

        if by_word {
            editor.delete_word_backward().expect("lift");
        } else {
            editor.delete_backward().expect("lift");
        }

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [
                    paragraph("A"),
                    ordered_list(8, &["B"])
                ]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(position(1)),);

        editor.undo().expect("undo lift");

        cursor(&mut editor, 8);

        if by_word {
            editor.delete_word_backward().expect("join");
        } else {
            editor.delete_backward().expect("join");
        }

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [ordered_list(7, &["AB"])]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);
    }
}

#[test]
fn delete_at_item_end_joins_the_next_item() {
    for by_word in [false, true] {
        let mut editor = editor_with(vec![ordered_list(7, &["A", "B"])]);

        cursor(&mut editor, 4);

        let original = document_json(&editor);

        if by_word {
            editor.delete_word_forward().expect("join");
        } else {
            editor.delete_forward().expect("join");
        }

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [ordered_list(7, &["AB"])]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);

        editor.undo().expect("undo join");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);
    }
}

#[test]
fn item_join_snaps_a_new_combined_grapheme_forward() {
    let mut editor = editor_with(vec![ordered_list(1, &["a", "\u{0301}"])]);

    cursor(&mut editor, 8);
    editor.delete_backward().expect("join");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [ordered_list(1, &["a\u{0301}"])]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);
}

#[test]
fn blocked_container_boundary_deletion_preserves_redo_and_context() {
    for by_word in [false, true] {
        for (offset, forward) in [(1, false), (2, true), (17, true)] {
            let mut editor = editor_with(vec![
                paragraph("P"),
                ordered_list(7, &["A", "B"]),
                paragraph("Z"),
            ]);

            cursor(&mut editor, 6);
            editor.set_list_order(2).expect("change order");
            editor.undo().expect("create redo");

            cursor(&mut editor, offset);
            editor.toggle_mark(Mark::Strong).expect("stored mark");

            let original = document_json(&editor);
            let selection = editor.selection();
            let context = editor.composition_context();

            match (forward, by_word) {
                (false, false) => editor.delete_backward(),
                (true, false) => editor.delete_forward(),
                (false, true) => editor.delete_word_backward(),
                (true, true) => editor.delete_word_forward(),
            }
            .expect("blocked deletion");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
            assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
            assert!(editor.can_redo());
            assert!(editor.is_composition_context_current(&context));
        }
    }
}

#[test]
fn hard_break_preserves_item_structure_marks_and_history() {
    let mut editor = editor_with(vec![ordered_list(7, &["AB"])]);

    cursor(&mut editor, 4);
    editor.toggle_mark(Mark::Strong).expect("stored mark");

    let original = document_json(&editor);

    editor.insert_hard_break().expect("hard break");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [{
                "type": "ordered_list",
                "attrs": {"order": 7},
                "content": [{
                    "type": "list_item",
                    "content": [{
                        "type": "paragraph",
                        "content": [
                            {"type": "text", "text": "A"},
                            {
                                "type": "hard_break",
                                "marks": [{"type": "strong"}]
                            },
                            {"type": "text", "text": "B"}
                        ]
                    }]
                }]
            }]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);

    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);

    editor.undo().expect("undo hard break");

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);

    editor.redo().expect("redo hard break");

    assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);
}

#[test]
fn hard_break_preserves_existing_root_heading_quote_and_code_shapes() {
    for content in [
        vec![paragraph("")],
        vec![json!({
            "type": "heading",
            "attrs": {"level": 2}
        })],
        vec![json!({
            "type": "blockquote",
            "content": [paragraph("")]
        })],
        vec![json!({"type": "code_block"})],
    ] {
        let mut editor = editor_with(content);
        let original = document_json(&editor);

        editor.insert_hard_break().expect("insert break");

        let changed = document_json(&editor);
        let mut expected = original.clone();

        let node = &mut expected["content"][0];

        if node["type"] == "code_block" {
            node["content"] = json!([
                {"type": "text", "text": "\n"}
            ]);
        } else if node["type"] == "blockquote" {
            node["content"][0]["content"] = json!([
                {"type": "hard_break"}
            ]);
        } else {
            node["content"] = json!([
                {"type": "hard_break"}
            ]);
        }

        assert_eq!(changed, expected);

        editor.undo().expect("undo break");

        assert_eq!(document_json(&editor), original);
    }
}

#[test]
fn multiline_direct_list_input_stays_protected() {
    let mut editor = editor_with(vec![ordered_list(7, &["A"])]);

    let original = document_json(&editor);
    let selection = editor.selection();
    let context = editor.composition_context();

    for text in ["X\nY", "X\r\nY", "X\rY"] {
        assert!(editor.insert_text(text).is_err());
    }

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert!(!editor.can_undo());
    assert!(editor.is_composition_context_current(&context));
}

#[test]
fn both_deletion_directions_merge_following_paragraphs_as_one_history_event() {
    for ordered in [false, true] {
        for (left, right) in [("A", "B"), ("A", ""), ("", "B"), ("", "")] {
            for forward in [false, true] {
                for by_word in [false, true] {
                    let mut editor = editor_with(vec![
                        paragraph("P"),
                        list(ordered, vec![paragraph("Earlier"), paragraph(left)]),
                        paragraph(right),
                        paragraph("Z"),
                        list(ordered, vec![paragraph("Separate")]),
                    ]);

                    // Root prefix: 3.
                    // List: outer 2 + first item 11 + last item 4+n.
                    let boundary = 20 + left.encode_utf16().count();

                    let junction = boundary - 3;

                    // Create redo before the boundary operation.
                    cursor(&mut editor, junction);

                    if ordered {
                        editor.set_bullet_list().expect("change type");
                    } else {
                        editor.set_ordered_list().expect("change type");
                    }

                    editor.undo().expect("create redo");

                    cursor(&mut editor, if forward { junction } else { boundary + 1 });

                    editor.toggle_mark(Mark::Strong).expect("stored marks");

                    let original = document_json(&editor);
                    let selection = editor.selection();
                    let context = editor.composition_context();

                    assert!(editor.can_redo());

                    delete(&mut editor, forward, by_word);

                    assert_eq!(
                        document_json(&editor),
                        json!({
                            "type": "doc",
                            "content": [
                                paragraph("P"),
                                list(
                                    ordered,
                                    vec![
                                        paragraph("Earlier"),
                                        paragraph(&format!("{left}{right}")),
                                    ],
                                ),
                                paragraph("Z"),
                                list(
                                    ordered,
                                    vec![paragraph("Separate")],
                                )
                            ]
                        }),
                    );

                    assert_eq!(
                        editor.selection(),
                        TextSelection::cursor(position(junction)),
                    );

                    assert!(editor.stored_marks().is_none());
                    assert!(!editor.can_redo());
                    assert!(!editor.is_composition_context_current(&context));

                    let changed = document_json(&editor);

                    editor.undo().expect("undo merge");

                    assert_eq!(document_json(&editor), original);
                    assert_eq!(editor.selection(), selection);
                    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
                    assert!(!editor.can_undo());

                    editor.redo().expect("redo merge");

                    assert_eq!(document_json(&editor), changed);
                    assert_eq!(
                        editor.selection(),
                        TextSelection::cursor(position(junction)),
                    );
                    assert!(editor.stored_marks().is_none());
                }
            }
        }
    }
}

#[test]
fn boundary_merges_preserve_marks_unicode_and_hard_breaks() {
    let left_content = vec![
        json!({
            "type": "text",
            "text": "A",
            "marks": [{"type": "strong"}]
        }),
        json!({"type": "hard_break"}),
        json!({"type": "text", "text": "😀"}),
    ];

    let right_content = vec![
        json!({
            "type": "text",
            "text": "B",
            "marks": [{"type": "em"}]
        }),
        json!({"type": "hard_break"}),
        json!({
            "type": "text",
            "text": "C",
            "marks": [{"type": "underline"}]
        }),
    ];

    for forward in [false, true] {
        let mut editor = editor_with(vec![
            list(
                true,
                vec![json!({
                    "type": "paragraph",
                    "content": left_content
                })],
            ),
            json!({
                "type": "paragraph",
                "content": right_content
            }),
        ]);

        // Left content length: A=1, hard_break=1, emoji=2.
        // Content starts at 3, ends at 7; list ends at 10.
        cursor(&mut editor, if forward { 7 } else { 11 });

        let original = document_json(&editor);

        delete(&mut editor, forward, false);

        let mut merged = left_content.clone();
        merged.extend(right_content.clone());

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [
                    list(
                        true,
                        vec![json!({
                            "type": "paragraph",
                            "content": merged
                        })],
                    )
                ]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(position(7)),);

        editor.undo().expect("undo rich merge");

        assert_eq!(document_json(&editor), original);
    }
}

#[test]
fn boundary_merge_snaps_the_junction_after_a_combined_grapheme() {
    for forward in [false, true] {
        let mut editor = editor_with(vec![
            list(true, vec![paragraph("a")]),
            paragraph("\u{0301}"),
        ]);

        cursor(&mut editor, if forward { 4 } else { 8 });

        delete(&mut editor, forward, false);

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [
                    list(true, vec![paragraph("a\u{0301}")])
                ]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);
    }
}

#[test]
fn delete_does_not_convert_other_following_root_nodes() {
    for following in [
        json!({
            "type": "heading",
            "attrs": {"level": 2},
            "content": [{"type": "text", "text": "H"}]
        }),
        json!({
            "type": "code_block",
            "content": [{"type": "text", "text": "code"}]
        }),
        json!({
            "type": "blockquote",
            "content": [paragraph("Q")]
        }),
        list(false, vec![paragraph("Other")]),
    ] {
        let mut editor = editor_with(vec![list(true, vec![paragraph("A")]), following]);

        editor.set_list_order(8).expect("change order");
        editor.undo().expect("create redo");

        cursor(&mut editor, 4);
        editor.toggle_mark(Mark::Strong).expect("stored marks");

        let original = document_json(&editor);
        let context = editor.composition_context();

        editor.delete_forward().expect("protected boundary");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);
        assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
        assert!(editor.can_redo());
        assert!(editor.is_composition_context_current(&context));
    }
}

#[test]
fn unsupported_preceding_lists_fail_without_committing_the_candidate() {
    let unsupported = json!({
        "type": "ordered_list",
        "attrs": {"order": 7},
        "content": [{
            "type": "list_item",
            "content": [
                paragraph("A"),
                paragraph("B")
            ]
        }]
    });

    let mut editor = editor_with(vec![unsupported, paragraph("C")]);

    // Multi-paragraph item: list size 10; root C starts at 11.
    cursor(&mut editor, 11);

    editor.set_heading(2).expect("format root C");
    editor.undo().expect("create redo");

    editor.toggle_mark(Mark::Strong).expect("stored marks");

    let original = document_json(&editor);
    let selection = editor.selection();
    let context = editor.composition_context();

    assert!(editor.delete_backward().is_err());

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
    assert!(editor.can_redo());
    assert!(editor.is_composition_context_current(&context));
}

#[test]
fn same_list_cross_item_replacement_preserves_directional_history() {
    for reverse in [false, true] {
        for command in 0..7 {
            let mut editor = editor_with(vec![ordered_list(7, &["A", "ab", "cd", "Z"])]);

            editor.set_list_order(8).expect("change order");
            editor.undo().expect("create redo");

            // Content starts: 3, 8, 14, 20.
            // Preserve 'a' from the second item and 'd' from the third.
            let selection = if reverse {
                TextSelection::new(position(15), position(9))
            } else {
                TextSelection::new(position(9), position(15))
            };

            editor.set_selection(selection).expect("selection");

            let original = document_json(&editor);
            let context = editor.composition_context();

            let replacement = match command {
                0 => {
                    editor.delete_selection().expect("delete range");
                    ""
                }
                1 => {
                    editor.delete_backward().expect("Backspace range");
                    ""
                }
                2 => {
                    editor.delete_forward().expect("Delete range");
                    ""
                }
                3 => {
                    editor.delete_word_backward().expect("word Backspace range");
                    ""
                }
                4 => {
                    editor.delete_word_forward().expect("word Delete range");
                    ""
                }
                5 => {
                    editor.insert_text("X").expect("replace input");
                    "X"
                }
                6 => {
                    editor.paste_text("X").expect("replace paste");
                    "X"
                }
                _ => unreachable!(),
            };

            let middle = format!("a{replacement}d");

            assert_eq!(
                document_json(&editor),
                json!({
                    "type": "doc",
                    "content": [
                        ordered_list(7, &["A", &middle, "Z"])
                    ]
                }),
            );

            let expected_cursor = position(9 + replacement.encode_utf16().count());

            assert_eq!(editor.selection(), TextSelection::cursor(expected_cursor),);

            assert!(!editor.can_redo());

            assert!(!editor.is_composition_context_current(&context));

            let changed = document_json(&editor);

            editor.undo().expect("undo replacement");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
            assert!(!editor.can_undo());

            editor.redo().expect("redo replacement");

            assert_eq!(document_json(&editor), changed);
            assert_eq!(editor.selection(), TextSelection::cursor(expected_cursor),);
        }
    }
}

#[test]
fn cross_item_deletion_includes_a_boundary_ending_at_next_content_start() {
    let mut editor = editor_with(vec![ordered_list(7, &["A", "B"])]);

    editor
        .set_selection(TextSelection::new(position(4), position(8)))
        .expect("select only the structural item boundary");

    editor.delete_selection().expect("join selected boundary");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [ordered_list(7, &["AB"])]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);
}

#[test]
fn deleting_all_selected_item_content_retains_one_empty_item() {
    for (texts, end) in [
        (vec!["A", "B"], 9),
        (vec!["", "A", ""], 12),
        (vec!["😀", "Z"], 10),
    ] {
        let mut editor = editor_with(vec![ordered_list(7, &texts)]);

        editor
            .set_selection(TextSelection::new(position(end), position(3)))
            .expect("select list content");

        let original = document_json(&editor);

        editor.delete_selection().expect("delete content");

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [ordered_list(7, &[""])]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(position(3)),);

        editor.undo().expect("undo");

        assert_eq!(document_json(&editor), original);
    }
}

#[test]
fn cross_item_deletion_preserves_prefix_suffix_marks_and_hard_breaks() {
    let mut editor = editor_with(vec![list(
        true,
        vec![
            json!({
                "type": "paragraph",
                "content": [
                    {
                        "type": "text",
                        "text": "A",
                        "marks": [{"type": "strong"}]
                    },
                    {"type": "hard_break"},
                    {"type": "text", "text": "😀"}
                ]
            }),
            json!({
                "type": "paragraph",
                "content": [
                    {
                        "type": "text",
                        "text": "B",
                        "marks": [{"type": "em"}]
                    },
                    {"type": "hard_break"},
                    {
                        "type": "text",
                        "text": "C",
                        "marks": [{"type": "underline"}]
                    }
                ]
            }),
        ],
    )]);

    // First content: 3..7. Second content: 11..14.
    editor
        .set_selection(TextSelection::new(position(4), position(12)))
        .expect("rich range");

    let original = document_json(&editor);

    editor.delete_selection().expect("delete rich range");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                list(
                    true,
                    vec![json!({
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "A",
                                "marks": [{"type": "strong"}]
                            },
                            {"type": "hard_break"},
                            {
                                "type": "text",
                                "text": "C",
                                "marks": [{"type": "underline"}]
                            }
                        ]
                    })],
                )
            ]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(4)),);

    editor.undo().expect("undo");

    assert_eq!(document_json(&editor), original);
}

#[test]
fn cross_item_deletion_snaps_a_new_combined_grapheme() {
    let mut editor = editor_with(vec![ordered_list(7, &["aX", "\u{0301}"])]);

    editor
        .set_selection(TextSelection::new(position(4), position(9)))
        .expect("range ending before the combining mark");

    editor.delete_selection().expect("delete and merge");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [ordered_list(7, &["a\u{0301}"])]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);
}

#[test]
fn cross_item_enter_and_hard_break_resolve_the_updated_candidate() {
    for hard_break in [false, true] {
        let mut editor = editor_with(vec![ordered_list(7, &["ab", "cd"])]);

        let selection = TextSelection::new(position(10), position(4));

        editor.set_selection(selection).expect("reverse range");

        let original = document_json(&editor);

        if hard_break {
            editor.insert_hard_break().expect("replace with break");

            assert_eq!(
                document_json(&editor),
                json!({
                    "type": "doc",
                    "content": [
                        list(
                            true,
                            vec![json!({
                                "type": "paragraph",
                                "content": [
                                    {"type": "text", "text": "a"},
                                    {"type": "hard_break"},
                                    {"type": "text", "text": "d"}
                                ]
                            })],
                        )
                    ]
                }),
            );

            assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);
        } else {
            editor.split_paragraph().expect("replace and split");

            assert_eq!(
                document_json(&editor),
                json!({
                    "type": "doc",
                    "content": [ordered_list(7, &["a", "d"])]
                }),
            );

            assert_eq!(editor.selection(), TextSelection::cursor(position(8)),);
        }

        editor.undo().expect("undo structural replacement");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());
    }
}

#[test]
fn cross_item_replacement_rejects_unsupported_intermediate_items_atomically() {
    let mut editor = editor_with(vec![
        json!({
            "type": "ordered_list",
            "attrs": {"order": 7},
            "content": [
                {
                    "type": "list_item",
                    "content": [paragraph("A")]
                },
                {
                    "type": "list_item",
                    "content": [
                        paragraph("B"),
                        paragraph("C")
                    ]
                },
                {
                    "type": "list_item",
                    "content": [paragraph("D")]
                }
            ]
        }),
        paragraph("Z"),
    ]);

    cursor(&mut editor, 21);

    editor.set_heading(2).expect("format root Z");
    editor.undo().expect("create redo");

    editor
        .set_selection(TextSelection::new(position(3), position(17)))
        .expect("range across unsupported middle item");

    let original = document_json(&editor);
    let selection = editor.selection();
    let context = editor.composition_context();

    for command in 0..8 {
        let result = match command {
            0 => editor.delete_selection(),
            1 => editor.insert_text("X"),
            2 => editor.paste_text("X"),
            3 => editor.split_paragraph(),
            4 => editor.insert_hard_break(),
            5 => editor.paste_text("X\nY"),
            6 => editor.commit_composition("中"),
            7 => editor.commit_composition("中\r\n文"),
            _ => unreachable!(),
        };

        assert!(
            result.is_err(),
            "unsupported intermediate item must reject command {command}",
        );

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(editor.can_redo());
        assert!(editor.is_composition_context_current(&context));
    }
}

#[test]
fn multiline_list_paste_normalizes_separators_and_is_one_history_event() {
    for text in ["x\ny", "x\r\ny", "x\ry"] {
        let mut editor = editor_with(vec![ordered_list(9, &["AB", "Z"])]);

        cursor(&mut editor, 4);

        let original = document_json(&editor);
        let selection = editor.selection();

        editor.paste_text(text).expect("multiline paste");

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [
                    ordered_list(9, &["Ax", "yB", "Z"])
                ]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(position(10)),);

        let changed = document_json(&editor);

        editor.undo().expect("undo paste");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        editor.redo().expect("redo paste");

        assert_eq!(document_json(&editor), changed);
        assert_eq!(editor.selection(), TextSelection::cursor(position(10)),);
    }
}

#[test]
fn multiline_list_paste_preserves_empty_and_trailing_lines() {
    for (text, expected, expected_cursor) in [
        ("\n", vec!["A", "B", "Z"], 8),
        ("\n\n", vec!["A", "", "B", "Z"], 12),
        ("x\n\n", vec!["Ax", "", "B", "Z"], 13),
        ("\nx\n", vec!["A", "x", "B", "Z"], 13),
    ] {
        let mut editor = editor_with(vec![ordered_list(7, &["AB", "Z"])]);

        cursor(&mut editor, 4);

        editor.paste_text(text).expect("paste empty lines");

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [ordered_list(7, &expected)]
            }),
        );

        assert_eq!(
            editor.selection(),
            TextSelection::cursor(position(expected_cursor)),
        );
    }
}

#[test]
fn multiline_list_paste_replaces_directional_cross_item_selections() {
    for reverse in [false, true] {
        let mut editor = editor_with(vec![ordered_list(7, &["A", "ab", "cd", "Z"])]);

        let selection = if reverse {
            TextSelection::new(position(15), position(9))
        } else {
            TextSelection::new(position(9), position(15))
        };

        editor.set_selection(selection).expect("selection");

        let original = document_json(&editor);
        let context = editor.composition_context();

        editor.paste_text("x\ny").expect("cross-item paste");

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [
                    ordered_list(7, &["A", "ax", "yd", "Z"])
                ]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(position(15)),);

        assert!(!editor.is_composition_context_current(&context));

        let changed = document_json(&editor);

        editor.undo().expect("undo");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        editor.redo().expect("redo");

        assert_eq!(document_json(&editor), changed);
    }
}

#[test]
fn multiline_list_paste_preserves_marks_unicode_suffix_and_stored_marks() {
    let mut editor = editor_with(vec![ordered_list(7, &["😀B"])]);

    cursor(&mut editor, 5);

    editor.toggle_mark(Mark::Strong).expect("stored mark");

    let original = document_json(&editor);

    editor.paste_text("X\nY").expect("marked paste");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                list(
                    true,
                    vec![
                        json!({
                            "type": "paragraph",
                            "content": [
                                {"type": "text", "text": "😀"},
                                {
                                    "type": "text",
                                    "text": "X",
                                    "marks": [{"type": "strong"}]
                                }
                            ]
                        }),
                        json!({
                            "type": "paragraph",
                            "content": [
                                {
                                    "type": "text",
                                    "text": "Y",
                                    "marks": [{"type": "strong"}]
                                },
                                {"type": "text", "text": "B"}
                            ]
                        }),
                    ],
                )
            ]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(11)),);

    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);

    editor.undo().expect("undo");

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]),);
}

#[test]
fn multiline_list_paste_handles_temporary_combined_grapheme_boundaries() {
    let mut editor = editor_with(vec![ordered_list(7, &["\u{0301}"])]);

    // Inserting 'a' first temporarily forms a combined grapheme with
    // the existing suffix. The LF must still split after the inserted a.
    editor
        .paste_text("a\nb")
        .expect("paste before combining mark");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                ordered_list(7, &["a", "b\u{0301}"])
            ]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(10)),);

    let mut editor = editor_with(vec![ordered_list(7, &["aX", "\u{0301}"])]);

    editor
        .set_selection(TextSelection::new(position(4), position(9)))
        .expect("cross-item range");

    // Deletion temporarily forms a combined grapheme. The pasted LF
    // separates the retained prefix and suffix again.
    editor.paste_text("\n").expect("replace with item boundary");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                ordered_list(7, &["a", "\u{0301}"])
            ]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(8)),);
}

#[test]
fn multiline_list_paste_checks_numbering_after_replacement_atomically() {
    let mut editor = editor_with(vec![ordered_list(u32::MAX, &["AB"])]);

    editor.set_list_order(1).expect("valid change");
    editor.undo().expect("create redo");

    editor
        .set_selection(TextSelection::new(position(4), position(5)))
        .expect("select B");

    let original = document_json(&editor);
    let selection = editor.selection();
    let context = editor.composition_context();

    assert!(editor.paste_text("X\nY").is_err());

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert!(editor.can_redo());
    assert!(editor.is_composition_context_current(&context));

    editor.redo().expect("redo remains available");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [ordered_list(1, &["AB"])]
        }),
    );

    let mut editor = editor_with(vec![ordered_list(u32::MAX - 1, &["A", "B"])]);

    editor
        .set_selection(TextSelection::new(position(3), position(9)))
        .expect("select both items");

    let original = document_json(&editor);

    // Replacement reduces the source to one item before the LF creates
    // the second. The final two-item numbering still fits.
    editor.paste_text("X\nY").expect("final numbering fits");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                ordered_list(u32::MAX - 1, &["X", "Y"])
            ]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(9)),);

    editor.undo().expect("undo paste");

    assert_eq!(document_json(&editor), original);
}
#[test]
fn list_composition_commits_once_and_protects_context() {
    let mut editor = editor_with(vec![ordered_list(7, &["ab", "cd"])]);

    editor.set_list_order(8).expect("change order");
    editor.undo().expect("create redo");

    let selection = TextSelection::new(position(10), position(4));

    editor.set_selection(selection).expect("reverse range");

    let original = document_json(&editor);
    let context = editor.composition_context();

    editor
        .commit_composition_in_context(&context, "中")
        .expect("commit same-list composition");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [ordered_list(7, &["a中d"])]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);

    assert!(!editor.can_redo());
    assert!(!editor.is_composition_context_current(&context));

    let changed = document_json(&editor);

    assert!(
        editor
            .commit_composition_in_context(&context, "重复")
            .is_err()
    );

    assert_eq!(document_json(&editor), changed);

    editor.undo().expect("undo one IME commit");

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert!(!editor.can_undo());

    editor.redo().expect("redo");

    assert_eq!(document_json(&editor), changed);
}
#[test]
fn multiline_list_composition_checks_final_numbering_atomically() {
    let mut editor = editor_with(vec![ordered_list(u32::MAX, &["ab"])]);

    editor.set_list_order(1).expect("change order");
    editor.undo().expect("create redo");

    editor
        .set_selection(TextSelection::cursor(position(4)))
        .expect("cursor");

    let original = document_json(&editor);
    let selection = editor.selection();
    let context = editor.composition_context();

    for text in ["中\n文", "中\r\n文", "中\r文", "\n\n"] {
        assert!(
            editor
                .commit_composition_in_context(&context, text)
                .is_err()
        );

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(editor.can_redo());
        assert!(!editor.can_undo());
        assert!(editor.is_composition_context_current(&context));
    }

    let mut replacement = editor_with(vec![ordered_list(u32::MAX - 1, &["ab", "cd"])]);

    replacement
        .set_selection(TextSelection::new(position(10), position(4)))
        .expect("reverse range");

    let original = document_json(&replacement);
    let selection = replacement.selection();

    replacement
        .commit_composition("X\r\nY")
        .expect("two final items fit numbering");

    assert_eq!(
        document_json(&replacement),
        json!({
            "type": "doc",
            "content": [
                ordered_list(
                    u32::MAX - 1,
                    &["aX", "Yd"],
                )
            ]
        }),
    );

    assert_eq!(replacement.selection(), TextSelection::cursor(position(10)),);

    replacement.undo().expect("undo one commit");

    assert_eq!(document_json(&replacement), original);
    assert_eq!(replacement.selection(), selection);
    assert!(!replacement.can_undo());
}

#[test]
fn list_to_following_paragraph_replacement_preserves_history_and_other_blocks() {
    for ordered in [false, true] {
        for reverse in [false, true] {
            for command in 0..7 {
                let tail = json!({
                    "type": "code_block",
                    "content": [{
                        "type": "text",
                        "text": "tail"
                    }]
                });

                let mut editor = editor_with(vec![
                    list(ordered, vec![paragraph("ab"), paragraph("cd")]),
                    paragraph("ef"),
                    tail.clone(),
                ]);

                // Item content starts: 3 and 9.
                // The following root paragraph starts at 15.
                // Keep "a" from the first item and "f" from the paragraph.
                let selection = if reverse {
                    TextSelection::new(position(16), position(4))
                } else {
                    TextSelection::new(position(4), position(16))
                };

                editor
                    .set_selection(selection)
                    .expect("select across blocks");

                let original = document_json(&editor);

                let replacement = match command {
                    0 => {
                        editor.delete_selection().expect("delete selection");
                        ""
                    }
                    1 => {
                        editor.delete_backward().expect("delete backward");
                        ""
                    }
                    2 => {
                        editor.delete_forward().expect("delete forward");
                        ""
                    }
                    3 => {
                        editor.delete_word_backward().expect("delete word backward");
                        ""
                    }
                    4 => {
                        editor.delete_word_forward().expect("delete word forward");
                        ""
                    }
                    5 => {
                        editor.insert_text("X").expect("replace with text");
                        "X"
                    }
                    6 => {
                        editor.paste_text("X").expect("replace with paste");
                        "X"
                    }
                    _ => unreachable!(),
                };

                assert_eq!(
                    document_json(&editor),
                    json!({
                        "type": "doc",
                        "content": [
                            list(
                                ordered,
                                vec![paragraph(&format!("a{replacement}f"))],
                            ),
                            tail,
                        ]
                    }),
                );

                let expected_selection =
                    TextSelection::cursor(position(4 + replacement.encode_utf16().count()));

                assert_eq!(editor.selection(), expected_selection);

                let changed = document_json(&editor);

                editor.undo().expect("undo replacement");

                assert_eq!(document_json(&editor), original);
                assert_eq!(editor.selection(), selection);
                assert!(!editor.can_undo());

                editor.redo().expect("redo replacement");

                assert_eq!(document_json(&editor), changed);
                assert_eq!(editor.selection(), expected_selection);
            }
        }
    }
}

#[test]
fn list_to_following_paragraph_replacement_supports_structural_input() {
    for command in 0..3 {
        let mut editor = editor_with(vec![ordered_list(7, &["ab", "cd"]), paragraph("ef")]);

        let selection = TextSelection::new(position(16), position(4));

        editor
            .set_selection(selection)
            .expect("select across blocks");

        let original = document_json(&editor);

        let (expected_items, expected_cursor) = match command {
            0 => {
                editor.paste_text("X\nY").expect("paste multiple lines");
                (vec![paragraph("aX"), paragraph("Yf")], position(10))
            }
            1 => {
                editor.split_paragraph().expect("split replacement");
                (vec![paragraph("a"), paragraph("f")], position(8))
            }
            2 => {
                editor.insert_hard_break().expect("insert hard break");
                (
                    vec![json!({
                        "type": "paragraph",
                        "content": [
                            {"type": "text", "text": "a"},
                            {"type": "hard_break"},
                            {"type": "text", "text": "f"},
                        ]
                    })],
                    position(5),
                )
            }
            _ => unreachable!(),
        };

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [{
                    "type": "ordered_list",
                    "attrs": {"order": 7},
                    "content": expected_items
                        .into_iter()
                        .map(|paragraph| json!({
                            "type": "list_item",
                            "content": [paragraph],
                        }))
                        .collect::<Vec<_>>(),
                }]
            }),
        );

        assert_eq!(editor.selection(), TextSelection::cursor(expected_cursor),);

        let changed = document_json(&editor);

        editor.undo().expect("undo structural replacement");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        editor.redo().expect("redo structural replacement");

        assert_eq!(document_json(&editor), changed);
    }
}

#[test]
fn list_to_following_paragraph_replacement_preserves_marks_and_grapheme_boundaries() {
    let first = json!({
        "type": "paragraph",
        "content": [{
            "type": "text",
            "text": "ab",
            "marks": [{"type": "strong"}],
        }]
    });

    let following = json!({
        "type": "paragraph",
        "content": [{
            "type": "text",
            "text": "\u{0301}Z",
            "marks": [{"type": "em"}],
        }]
    });

    let mut editor = editor_with(vec![list(true, vec![first]), following]);

    // Remove "b" and the container boundary, retaining the combining
    // mark at the beginning of the following paragraph.
    editor
        .set_selection(TextSelection::new(position(4), position(9)))
        .expect("select across the paragraph boundary");

    editor.delete_selection().expect("join selected range");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                list(true, vec![json!({
                    "type": "paragraph",
                    "content": [
                        {
                            "type": "text",
                            "text": "a",
                            "marks": [{"type": "strong"}],
                        },
                        {
                            "type": "text",
                            "text": "\u{0301}Z",
                            "marks": [{"type": "em"}],
                        },
                    ]
                })]),
            ]
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(5)),);
}

#[test]
fn supported_cross_block_deletion_preserves_structure_cursor_and_history() {
    let code = |text: &str| {
        json!({
            "type": "code_block",
            "content": [{"type": "text", "text": text}],
        })
    };

    let rich_suffix = json!({
        "type": "paragraph",
        "content": [
            {"type": "text", "text": "abgh"},
            {"type": "hard_break"},
            {"type": "text", "text": "ij"},
        ],
    });

    let cases = vec![
        (
            vec![code("abcd"), paragraph("efgh")],
            vec![code("abgh")],
            3,
            9,
            3,
        ),
        (
            vec![paragraph("abcd"), code("efgh\nij")],
            vec![rich_suffix.clone()],
            3,
            9,
            3,
        ),
        (
            vec![
                ordered_list(7, &["first", "abcd", "selected"]),
                paragraph("middle"),
                code("efgh\nij"),
                paragraph("tail"),
            ],
            vec![
                list(true, vec![paragraph("first"), rich_suffix]),
                paragraph("tail"),
            ],
            14,
            42,
            14,
        ),
        (
            vec![paragraph("abcd"), ordered_list(20, &["efgh", "tail"])],
            vec![paragraph("abgh"), ordered_list(21, &["tail"])],
            3,
            11,
            3,
        ),
        (
            vec![
                ordered_list(3, &["first", "abcd"]),
                ordered_list(20, &["efgh", "tail"]),
            ],
            vec![
                ordered_list(3, &["first", "abgh"]),
                ordered_list(21, &["tail"]),
            ],
            14,
            24,
            14,
        ),
    ];

    for (source, expected, from, to, cursor) in cases {
        for reverse in [false, true] {
            let mut editor = editor_with(source.clone());

            let selection = if reverse {
                TextSelection::new(position(to), position(from))
            } else {
                TextSelection::new(position(from), position(to))
            };

            editor.set_selection(selection).expect("select range");

            let original = document_json(&editor);

            editor.delete_selection().expect("delete supported range");

            let expected = json!({
                "type": "doc",
                "content": expected,
            });

            assert_eq!(document_json(&editor), expected);
            assert_eq!(editor.selection(), TextSelection::cursor(position(cursor)),);

            editor.undo().expect("undo deletion");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
            assert!(!editor.can_undo());

            editor.redo().expect("redo deletion");

            assert_eq!(document_json(&editor), expected);
            assert_eq!(editor.selection(), TextSelection::cursor(position(cursor)),);
        }
    }
}

#[test]
fn cross_list_direct_commands_preserve_the_independent_suffix_numbering() {
    let with_break = json!({
        "type": "paragraph",
        "content": [
            {"type": "text", "text": "ab"},
            {"type": "hard_break"},
            {"type": "text", "text": "gh"},
        ],
    });

    for reverse in [false, true] {
        for command in 0..6 {
            let mut editor = editor_with(vec![
                ordered_list(3, &["abcd"]),
                ordered_list(20, &["efgh", "tail"]),
            ]);

            let selection = if reverse {
                TextSelection::new(position(15), position(5))
            } else {
                TextSelection::new(position(5), position(15))
            };

            editor
                .set_selection(selection)
                .expect("select cross-list range");

            let original = document_json(&editor);

            let (left, cursor) = match command {
                0 => {
                    editor.delete_selection().expect("delete");
                    (ordered_list(3, &["abgh"]), 5)
                }
                1 => {
                    editor.insert_text("X").expect("insert");
                    (ordered_list(3, &["abXgh"]), 6)
                }
                2 => {
                    editor.paste_text("X").expect("paste");
                    (ordered_list(3, &["abXgh"]), 6)
                }
                3 => {
                    editor.split_paragraph().expect("split");
                    (ordered_list(3, &["ab", "gh"]), 9)
                }
                4 => {
                    editor.insert_hard_break().expect("hard break");

                    let mut left = list(true, vec![with_break.clone()]);
                    left["attrs"]["order"] = json!(3);

                    (left, 6)
                }
                5 => {
                    editor.paste_text("X\nY").expect("multiline paste");

                    (ordered_list(3, &["abX", "Ygh"]), 11)
                }
                _ => unreachable!(),
            };

            let expected = json!({
                "type": "doc",
                "content": [
                    left,
                    ordered_list(21, &["tail"]),
                ],
            });

            assert_eq!(document_json(&editor), expected);
            assert_eq!(editor.selection(), TextSelection::cursor(position(cursor)),);

            editor.undo().expect("undo command");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
            assert!(!editor.can_undo());

            editor.redo().expect("redo command");

            assert_eq!(document_json(&editor), expected);
            assert_eq!(editor.selection(), TextSelection::cursor(position(cursor)),);
        }
    }
}

#[test]
fn incompatible_code_suffix_formatting_is_preserved_with_a_left_cursor() {
    let mut editor = editor_with(vec![
        json!({
            "type": "code_block",
            "content": [{"type": "text", "text": "abcd"}],
        }),
        json!({
            "type": "paragraph",
            "content": [{
                "type": "text",
                "text": "efgh",
                "marks": [{"type": "strong"}],
            }],
        }),
    ]);

    editor
        .set_selection(TextSelection::new(position(9), position(3)))
        .expect("select mixed range");

    let original = document_json(&editor);
    let selection = editor.selection();

    editor
        .delete_selection()
        .expect("delete without removing formatting");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                {
                    "type": "code_block",
                    "content": [{"type": "text", "text": "ab"}],
                },
                {
                    "type": "paragraph",
                    "content": [{
                        "type": "text",
                        "text": "gh",
                        "marks": [{"type": "strong"}],
                    }],
                },
            ],
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(3)),);

    editor.undo().expect("undo");

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
}

#[test]
fn deleting_an_empty_left_code_prefix_preserves_the_right_paragraph_type() {
    let mut editor = editor_with(vec![
        json!({
            "type": "code_block",
            "content": [{"type": "text", "text": "abcd"}],
        }),
        paragraph("efgh"),
    ]);

    editor
        .set_selection(TextSelection::new(position(1), position(9)))
        .expect("select empty left prefix");

    editor.delete_selection().expect("delete range");

    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [paragraph("gh")],
        }),
    );

    assert_eq!(editor.selection(), TextSelection::cursor(position(1)),);
}

#[test]
fn cross_list_deletion_snaps_combining_and_emoji_junctions_before_typing() {
    let cases = [("a", "\u{0301}Z", 5), ("👩", "\u{200d}👩Z", 8)];

    for (prefix, suffix, cursor_offset) in cases {
        for reverse in [false, true] {
            let left = format!("{prefix}X");
            let joined = format!("{prefix}{suffix}");

            let from = 3 + prefix.encode_utf16().count();
            let to = 10 + prefix.encode_utf16().count();

            let mut editor = editor_with(vec![
                ordered_list(3, &[left.as_str()]),
                ordered_list(20, &[suffix, "tail"]),
            ]);

            let selection = if reverse {
                TextSelection::new(position(to), position(from))
            } else {
                TextSelection::new(position(from), position(to))
            };

            editor
                .set_selection(selection)
                .expect("select cross-list Unicode range");

            let original = document_json(&editor);

            editor.delete_selection().expect("delete Unicode range");

            let deleted = json!({
                "type": "doc",
                "content": [
                    ordered_list(3, &[joined.as_str()]),
                    ordered_list(21, &["tail"]),
                ],
            });

            assert_eq!(document_json(&editor), deleted);
            assert_eq!(
                editor.selection(),
                TextSelection::cursor(position(cursor_offset)),
            );

            editor
                .insert_text("Q")
                .expect("type after combined grapheme");

            let cluster = joined.strip_suffix('Z').expect("unselected tail character");
            let typed = format!("{cluster}QZ");

            let inserted = json!({
                "type": "doc",
                "content": [
                    ordered_list(3, &[typed.as_str()]),
                    ordered_list(21, &["tail"]),
                ],
            });

            assert_eq!(document_json(&editor), inserted);
            assert_eq!(
                editor.selection(),
                TextSelection::cursor(position(cursor_offset + 1)),
            );

            editor.undo().expect("undo typing");

            assert_eq!(document_json(&editor), deleted);
            assert_eq!(
                editor.selection(),
                TextSelection::cursor(position(cursor_offset)),
            );

            editor.undo().expect("undo deletion");

            assert_eq!(document_json(&editor), original);
            assert_eq!(editor.selection(), selection);
            assert!(!editor.can_undo());

            editor.redo().expect("redo deletion");

            assert_eq!(document_json(&editor), deleted);
            assert_eq!(
                editor.selection(),
                TextSelection::cursor(position(cursor_offset)),
            );

            editor.redo().expect("redo typing");

            assert_eq!(document_json(&editor), inserted);
            assert_eq!(
                editor.selection(),
                TextSelection::cursor(position(cursor_offset + 1)),
            );
        }
    }
}

#[test]
fn failed_cross_list_multiline_paste_preserves_document_history_marks_and_context() {
    for reverse in [false, true] {
        let mut editor = editor_with(vec![
            ordered_list(u32::MAX, &["abcd"]),
            ordered_list(20, &["efgh", "tail"]),
        ]);

        editor.set_list_order(1).expect("create order change");
        editor.undo().expect("create redo");

        let selection = if reverse {
            TextSelection::new(position(15), position(5))
        } else {
            TextSelection::new(position(5), position(15))
        };

        editor
            .set_selection(selection)
            .expect("select cross-list range");

        let original = document_json(&editor);
        let stored_marks = editor.stored_marks().map(|marks| marks.to_vec());
        let context = editor.composition_context();

        assert!(!editor.can_undo());
        assert!(editor.can_redo());

        // Range deletion first separates the right list's tail and joins
        // the retained text. The pasted LF then requires a second item
        // in a list whose starting order is already u32::MAX.
        assert!(editor.paste_text("X\nY").is_err());

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert_eq!(editor.stored_marks(), stored_marks.as_deref());
        assert!(!editor.can_undo());
        assert!(editor.can_redo());
        assert!(editor.is_composition_context_current(&context));

        editor.redo().expect("redo survives failed paste");

        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [
                    ordered_list(1, &["abcd"]),
                    ordered_list(20, &["efgh", "tail"]),
                ],
            }),
        );

        editor.undo().expect("undo surviving redo");

        assert_eq!(document_json(&editor), original);
    }
}

#[test]
fn cross_container_composition_commits_once_and_preserves_right_list_numbering() {
    for right_is_list in [false, true] {
        for reverse in [false, true] {
            for raw in ["中", "中\r\n😀"] {
                let right = if right_is_list {
                    ordered_list(20, &["efgh", "tail"])
                } else {
                    paragraph("efgh")
                };

                let mut editor = editor_with(vec![ordered_list(3, &["abcd"]), right]);

                editor.set_list_order(1).expect("create order change");
                editor.undo().expect("prepare redo");

                let from = position(5);
                let to = position(if right_is_list { 15 } else { 13 });

                let selection = if reverse {
                    TextSelection::new(to, from)
                } else {
                    TextSelection::new(from, to)
                };

                editor.set_selection(selection).expect("select range");

                let original = document_json(&editor);
                let context = editor.composition_context();

                editor
                    .commit_composition_in_context(&context, raw)
                    .expect("commit cross-container composition");

                let first_list = if raw == "中" {
                    ordered_list(3, &["ab中gh"])
                } else {
                    ordered_list(3, &["ab中", "😀gh"])
                };

                let mut content = vec![first_list];

                if right_is_list {
                    content.push(ordered_list(21, &["tail"]));
                }

                let expected = json!({"type": "doc", "content": content});
                let cursor = TextSelection::cursor(position(if raw == "中" { 6 } else { 12 }));

                assert_eq!(document_json(&editor), expected);
                assert_eq!(editor.selection(), cursor);
                assert!(!editor.can_redo());

                assert!(!editor.is_composition_context_current(&context));

                assert!(
                    editor
                        .commit_composition_in_context(&context, "迟到")
                        .is_err()
                );
                assert_eq!(document_json(&editor), expected);

                editor.undo().expect("undo one commit");
                assert_eq!(document_json(&editor), original);
                assert_eq!(editor.selection(), selection);
                assert!(!editor.can_undo());

                editor.redo().expect("redo commit");
                assert_eq!(document_json(&editor), expected);
                assert_eq!(editor.selection(), cursor);
            }
        }
    }
}
