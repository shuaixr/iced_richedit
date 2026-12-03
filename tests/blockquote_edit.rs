use iced_richedit::{
    document::{Document, Mark, Position, TextSelection},
    editor::EditorState,
};
use serde_json::{Value, json};

fn position(offset: usize) -> Position {
    Position::from_utf16_offset(offset)
}

fn paragraph(text: &str) -> Value {
    json!({
        "type": "paragraph",
        "content": [{
            "type": "text",
            "text": text
        }]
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

    EditorState::new(document).expect("valid editor")
}

fn document_json(editor: &EditorState) -> Value {
    serde_json::from_str(&editor.document().to_json().expect("serialize document"))
        .expect("valid JSON")
}

#[test]
fn wrapping_paragraphs_preserves_content_direction_and_history() {
    for reverse in [false, true] {
        let first = json!({
            "type": "paragraph",
            "content": [{
                "type": "text",
                "text": "A😀",
                "marks": [{
                    "type": "strong"
                }]
            }]
        });

        let empty = json!({
            "type": "paragraph"
        });

        let third = paragraph("tail");
        let after = paragraph("end");

        let mut editor = editor_with(vec![
            first.clone(),
            empty.clone(),
            third.clone(),
            after.clone(),
        ]);

        // Paragraph content starts: 1, 6, 8, 14.
        let selection = if reverse {
            TextSelection::new(position(10), position(2))
        } else {
            TextSelection::new(position(2), position(10))
        };

        editor.set_selection(selection).expect("valid selection");
        let original = document_json(&editor);

        editor.set_blockquote().expect("wrap paragraphs");

        let mapped = TextSelection::new(
            position(selection.anchor().utf16_offset() + 1),
            position(selection.head().utf16_offset() + 1),
        );

        assert_eq!(editor.selection(), mapped);
        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [
                    {
                        "type": "blockquote",
                        "content": [first, empty, third]
                    },
                    after
                ]
            })
        );

        let wrapped = document_json(&editor);

        editor.undo().expect("undo wrapping");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(!editor.can_undo());

        editor.redo().expect("redo wrapping");

        assert_eq!(document_json(&editor), wrapped);
        assert_eq!(editor.selection(), mapped);
    }
}

#[test]
fn wrapping_excludes_the_terminal_paragraph_and_maps_its_endpoint() {
    for reverse in [false, true] {
        let mut editor = editor_with(vec![paragraph("A"), paragraph("B"), paragraph("C")]);

        let selection = if reverse {
            TextSelection::new(position(4), position(1))
        } else {
            TextSelection::new(position(1), position(4))
        };

        editor.set_selection(selection).expect("valid selection");
        let original = document_json(&editor);

        editor.set_blockquote().expect("wrap first paragraph");

        let mapped = if reverse {
            TextSelection::new(position(6), position(2))
        } else {
            TextSelection::new(position(2), position(6))
        };

        assert_eq!(editor.selection(), mapped);
        assert_eq!(
            document_json(&editor),
            json!({
                "type": "doc",
                "content": [
                    {
                        "type": "blockquote",
                        "content": [paragraph("A")]
                    },
                    paragraph("B"),
                    paragraph("C")
                ]
            })
        );

        editor
            .remove_blockquote()
            .expect("unwrap quote while excluding terminal paragraph");

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
    }
}

#[test]
fn removing_a_quote_unwraps_the_whole_container() {
    let mut editor = editor_with(vec![
        json!({
            "type": "blockquote",
            "content": [
                paragraph("A"),
                paragraph("B"),
                paragraph("C")
            ]
        }),
        paragraph("D"),
    ]);

    // Select only the middle quoted paragraph, in reverse.
    let selection = TextSelection::new(position(6), position(5));

    editor.set_selection(selection).expect("valid selection");
    let original = document_json(&editor);

    editor.remove_blockquote().expect("unwrap whole quote");

    let mapped = TextSelection::new(position(5), position(4));

    assert_eq!(editor.selection(), mapped);
    assert_eq!(
        document_json(&editor),
        json!({
            "type": "doc",
            "content": [
                paragraph("A"),
                paragraph("B"),
                paragraph("C"),
                paragraph("D")
            ]
        })
    );

    editor.undo().expect("undo unwrapping");

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);

    editor.redo().expect("redo unwrapping");
    assert_eq!(editor.selection(), mapped);
}

#[test]
fn empty_paragraph_wrapping_preserves_stored_marks() {
    let mut editor =
        EditorState::new(Document::empty().expect("empty document")).expect("valid editor");

    editor.toggle_mark(Mark::Strong).expect("set stored mark");

    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]));
    assert!(!editor.can_undo());

    editor.set_blockquote().expect("wrap empty paragraph");

    assert_eq!(editor.selection(), TextSelection::cursor(position(2)));
    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]));

    editor.remove_blockquote().expect("unwrap empty paragraph");

    assert_eq!(editor.selection(), TextSelection::cursor(position(1)));
    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]));

    editor.undo().expect("undo unwrapping");

    assert_eq!(editor.selection(), TextSelection::cursor(position(2)));
    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]));

    editor.undo().expect("undo wrapping");

    assert_eq!(editor.selection(), TextSelection::cursor(position(1)));
    assert_eq!(editor.stored_marks(), Some(&[Mark::Strong][..]));
    assert!(!editor.can_undo());
}

#[test]
fn wrapping_mixed_blocks_is_atomic_and_preserves_redo_and_context() {
    let unsupported = [
        (
            json!({
                "type": "code_block",
                "content": [{
                    "type": "text",
                    "text": "B"
                }]
            }),
            5,
        ),
        (
            json!({
                "type": "blockquote",
                "content": [paragraph("B")]
            }),
            6,
        ),
    ];

    for (block, end) in unsupported {
        let mut editor = editor_with(vec![paragraph("A"), block]);

        editor.insert_text("x").expect("create history");
        editor.undo().expect("create redo entry");

        let selection = TextSelection::new(position(1), position(end));

        editor.set_selection(selection).expect("valid selection");

        let original = document_json(&editor);
        let context = editor.composition_context();

        assert!(editor.can_redo());
        assert!(editor.set_blockquote().is_err());

        assert_eq!(document_json(&editor), original);
        assert_eq!(editor.selection(), selection);
        assert!(editor.can_redo());
        assert!(!editor.can_undo());
        assert!(editor.is_composition_context_current(&context));
    }
}

#[test]
fn removing_a_quote_rejects_a_selection_touching_outside_content() {
    let mut editor = editor_with(vec![
        json!({
            "type": "blockquote",
            "content": [paragraph("A")]
        }),
        paragraph("B"),
    ]);

    // Quote A starts at 2; outside B occupies positions 6..7.
    let selection = TextSelection::new(position(2), position(7));

    editor.set_selection(selection).expect("valid selection");

    let original = document_json(&editor);
    let context = editor.composition_context();

    assert!(editor.remove_blockquote().is_err());

    assert_eq!(document_json(&editor), original);
    assert_eq!(editor.selection(), selection);
    assert!(!editor.can_undo());
    assert!(editor.is_composition_context_current(&context));
}

#[test]
fn cross_container_deletion_preserves_unselected_quote_content() {
    let quote = |content: Vec<Value>| {
        json!({
            "type": "blockquote",
            "content": content,
        })
    };

    let cases = vec![
        (
            vec![
                quote(vec![paragraph("before"), paragraph("abcd")]),
                paragraph("efgh"),
                paragraph("outside"),
            ],
            vec![
                quote(vec![paragraph("before"), paragraph("abgh")]),
                paragraph("outside"),
            ],
            12,
            19,
            12,
        ),
        (
            vec![
                paragraph("abcd"),
                quote(vec![paragraph("efgh"), paragraph("keep")]),
                paragraph("outside"),
            ],
            vec![
                paragraph("abgh"),
                quote(vec![paragraph("keep")]),
                paragraph("outside"),
            ],
            3,
            10,
            3,
        ),
        (
            vec![
                quote(vec![paragraph("abcd")]),
                quote(vec![paragraph("efgh"), paragraph("keep")]),
                paragraph("outside"),
            ],
            vec![
                quote(vec![paragraph("abgh")]),
                quote(vec![paragraph("keep")]),
                paragraph("outside"),
            ],
            4,
            12,
            4,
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

            editor
                .set_selection(selection)
                .expect("select cross-container range");

            let original = document_json(&editor);

            editor
                .delete_selection()
                .expect("delete cross-container range");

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
