use iced_richedit::document::{Document, DocumentError, Mark, Position};

#[test]
fn empty_transaction_preserves_document() {
    let document = Document::from_json(
        r#"{
            "type": "doc",
            "content": [{
                "type": "paragraph",
                "content": [{
                    "type": "text",
                    "text": "Hello"
                }]
            }]
        }"#,
    )
    .expect("document must be valid");

    let updated = document.transaction().commit();

    assert_eq!(updated.text(), "Hello");
    assert_eq!(document.text(), "Hello");
}

#[test]
fn transaction_inserts_text() {
    let document = Document::empty().expect("empty document must be valid");

    let mut transaction = document.transaction();

    transaction
        .insert_text(Position::from_utf16_offset(1), "Hello")
        .expect("text insertion must succeed");

    let updated = transaction.commit();

    assert_eq!(updated.text(), "Hello");
    assert_eq!(document.text(), "");
}

#[test]
fn transaction_deletes_text() {
    let document = Document::from_json(
        r#"{
            "type": "doc",
            "content": [{
                "type": "paragraph",
                "content": [{
                    "type": "text",
                    "text": "Hello"
                }]
            }]
        }"#,
    )
    .expect("document must be valid");

    let mut transaction = document.transaction();

    transaction
        .delete_range(
            Position::from_utf16_offset(2),
            Position::from_utf16_offset(4),
        )
        .expect("deletion must succeed");

    let updated = transaction.commit();

    assert_eq!(updated.text(), "Hlo");
}
#[test]
fn transaction_adds_strong_mark() {
    let document = Document::from_json(
           r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Hello"}]}]}"#,
       )
       .expect("document must be valid");

    let mut transaction = document.transaction();

    transaction
        .add_mark(
            Position::from_utf16_offset(1),
            Position::from_utf16_offset(6),
            Mark::Strong,
        )
        .expect("mark must be added");

    let updated = transaction.commit();
    let json: serde_json::Value =
        serde_json::from_str(&updated.to_json().expect("document must serialize"))
            .expect("output must be valid JSON");

    assert_eq!(
        json["content"][0]["content"][0]["marks"],
        serde_json::json!([{ "type": "strong" }])
    );
}
#[test]
fn transaction_adds_link_mark() {
    let document = Document::from_json(
           r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Hello"}]}]}"#,
       )
       .expect("document must be valid");

    let mut transaction = document.transaction();

    transaction
        .add_mark(
            Position::from_utf16_offset(1),
            Position::from_utf16_offset(6),
            Mark::Link {
                href: "https://example.com".to_owned(),
                title: Some("Example".to_owned()),
            },
        )
        .expect("link must be added");

    let updated = transaction.commit();
    let json: serde_json::Value =
        serde_json::from_str(&updated.to_json().expect("document must serialize"))
            .expect("output must be valid JSON");

    assert_eq!(
        json["content"][0]["content"][0]["marks"],
        serde_json::json!([{
            "type": "link",
            "attrs": {
                "href": "https://example.com",
                "title": "Example"
            }
        }])
    );
}

#[test]
fn transaction_removes_strong_mark() {
    let document = Document::from_json(
        r#"{
            "type": "doc",
            "content": [{
                "type": "paragraph",
                "content": [{
                    "type": "text",
                    "text": "Hello",
                    "marks": [{ "type": "strong" }]
                }]
            }]
        }"#,
    )
    .expect("document must be valid");

    let mut transaction = document.transaction();

    transaction
        .remove_mark(
            Position::from_utf16_offset(1),
            Position::from_utf16_offset(6),
            Mark::Strong,
        )
        .expect("mark must be removed");

    let updated = transaction.commit();
    let json: serde_json::Value =
        serde_json::from_str(&updated.to_json().expect("document must serialize"))
            .expect("output must be valid JSON");

    assert!(json["content"][0]["content"][0].get("marks").is_none());
}
#[test]
fn transaction_add_strong_mark() {
    let document = Document::from_json(
        r#"{
            "type": "doc",
            "content": [{
                "type": "paragraph",
                "content": [{
                    "type": "text",
                    "text": "Hello"
                }]
            }]
        }"#,
    )
    .expect("document must be valid");

    let mut transaction = document.transaction();

    transaction
        .add_mark(
            Position::from_utf16_offset(1),
            Position::from_utf16_offset(6),
            Mark::Strong,
        )
        .expect("mark must be added");

    let updated = transaction.commit();
    let json: serde_json::Value =
        serde_json::from_str(&updated.to_json().expect("document must serialize"))
            .expect("output must be valid JSON");

    assert_eq!(
        json["content"][0]["content"][0]["marks"],
        serde_json::json!([{ "type": "strong" }])
    );
}
#[test]
fn transaction_invalid_position() {
    let document = Document::empty().expect("empty document must be valid");

    let mut transaction = document.transaction();

    let result = transaction.insert_text(Position::from_utf16_offset(100), "Hello");

    assert!(matches!(
        result,
        Err(DocumentError::InvalidPosition { position: 100 })
    ));
}
#[test]
fn transaction_delete_emoji() {
    let document = Document::from_json(
        r#"{
            "type": "doc",
            "content": [{
                "type": "paragraph",
                "content": [{
                    "type": "text",
                    "text": "a😊b"
                }]
            }]
        }"#,
    )
    .expect("document must be valid");

    let mut transaction = document.transaction();

    transaction
        .delete_range(
            Position::from_utf16_offset(2),
            Position::from_utf16_offset(4),
        )
        .expect("deletion must succeed");

    let updated = transaction.commit();

    assert_eq!(updated.text(), "ab");
}

#[test]
fn dependency_cross_block_range_operations_report_shape_and_mapping() {
    use prosemirror::{
        dynamic::{DynamicNode, DynamicSchema, types::Dyn},
        model::{Node, Slice},
        transform::{Transform, map::Mappable},
    };
    use serde_json::{Value, json};

    fn paragraph(text: &str) -> Value {
        json!({
            "type": "paragraph",
            "content": [{"type": "text", "text": text}],
        })
    }

    fn list(texts: &[&str]) -> Value {
        json!({
            "type": "bullet_list",
            "content": texts.iter().map(|text| json!({
                "type": "list_item",
                "content": [paragraph(text)],
            })).collect::<Vec<_>>(),
        })
    }

    fn ordered_list(order: u32, texts: &[&str]) -> Value {
        let mut value = list(texts);
        value["type"] = json!("ordered_list");
        value["attrs"] = json!({"order": order});
        value
    }

    fn quote(text: &str) -> Value {
        json!({"type": "blockquote", "content": [paragraph(text)]})
    }

    fn code(text: &str) -> Value {
        json!({
            "type": "code_block",
            "content": [{"type": "text", "text": text}],
        })
    }

    let schema = DynamicSchema::from_json(&json!({
        "nodes": {
            "doc": {"content": "block+"},
            "paragraph": {"content": "inline*", "group": "block"},
            "blockquote": {"content": "block+", "group": "block"},
            "ordered_list": {
                "content": "list_item+",
                "group": "block",
                "attrs": {"order": {"default": 1}},
            },
            "bullet_list": {"content": "list_item+", "group": "block"},
            "list_item": {"content": "paragraph block*"},
            "code_block": {
                "content": "text*",
                "group": "block",
                "marks": "",
                "code": true,
            },
            "hard_break": {"inline": true, "group": "inline"},
            "text": {"group": "inline"},
        },
        "marks": {"em": {}},
    }))
    .expect("create probe schema");

    let mut marked_paragraph = paragraph("efgh");
    marked_paragraph["content"][0]["marks"] = json!([{"type": "em"}]);

    let cases = [
        (
            "code_to_paragraph",
            vec![code("abcd"), paragraph("efgh")],
            3,
            9,
        ),
        (
            "paragraph_to_code",
            vec![paragraph("abcd"), code("efgh\nij")],
            3,
            9,
        ),
        (
            "list_through_paragraph_to_code",
            vec![
                list(&["first", "abcd", "selected"]),
                paragraph("middle"),
                code("efgh\nij"),
                paragraph("tail"),
            ],
            14,
            42,
        ),
        (
            "paragraph_to_list",
            vec![paragraph("abcd"), list(&["efgh", "tail"])],
            3,
            11,
        ),
        (
            "between_lists",
            vec![list(&["first", "abcd"]), list(&["efgh", "tail"])],
            14,
            24,
        ),
        (
            "between_ordered_lists",
            vec![
                ordered_list(3, &["first", "abcd"]),
                ordered_list(20, &["efgh", "tail"]),
            ],
            14,
            24,
        ),
        (
            "code_to_marked_paragraph",
            vec![code("abcd"), marked_paragraph],
            3,
            9,
        ),
        (
            "end_at_paragraph_start",
            vec![paragraph("abcd"), paragraph("efgh")],
            3,
            7,
        ),
        (
            "empty_left_code",
            vec![code("abcd"), paragraph("efgh")],
            1,
            9,
        ),
        (
            "quote_to_paragraph",
            vec![quote("abcd"), paragraph("efgh")],
            4,
            11,
        ),
        (
            "paragraph_to_quote",
            vec![paragraph("abcd"), quote("efgh")],
            3,
            10,
        ),
        ("all_list_text", vec![list(&["ab", "cd"])], 3, 11),
    ];

    schema.with_types(|| {
        for (name, content, from, to) in cases {
            let original: DynamicNode = schema
                .node_from_json(&json!({"type": "doc", "content": content}))
                .expect("parse probe document");
            original.check().expect("source must satisfy schema");
            let start = original.resolve(from).expect("resolve source start");
            let end = original.resolve(to).expect("resolve source end");
            assert!(start.parent().is_textblock());
            assert!(end.parent().is_textblock());
            eprintln!(
                "source case={name} from={from} to={to} result={}",
                serde_json::to_string(&original).expect("serialize source"),
            );

            for operation in ["delete", "delete_range", "replace_range"] {
                let mut transform = Transform::<Dyn>::new(original.clone());

                match operation {
                    "delete" => { transform.delete(from, to); }
                    "delete_range" => { transform.delete_range(from, to); }
                    "replace_range" => {
                        transform.replace_range(from, to, Slice::default());
                    }
                    _ => unreachable!(),
                }

                transform.doc.check().expect("candidate must satisfy schema");

                let step_kinds = transform.steps.iter().map(|step| match step {
                    prosemirror::transform::Step::Replace(_) => "replace",
                    prosemirror::transform::Step::ReplaceAround(_) => "replace_around",
                    _ => "other",
                }).collect::<Vec<_>>();

                eprintln!(
                    "case={name} operation={operation} steps={step_kinds:?} from_left={} from_right={} result={}",
                    transform.mapping.map(from, -1),
                    transform.mapping.map(from, 1),
                    serde_json::to_string(&transform.doc).expect("serialize result"),
                );

                if transform.steps.is_empty() {
                    eprintln!("NO_CHANGE case={name} operation={operation}");
                }

                for (endpoint, source_position) in [("from", from), ("to", to)] {
                    for assoc in [-1, 1] {
                        let mapped = transform.mapping.map(source_position, assoc);
                        let resolved = transform.doc.resolve(mapped)
                            .expect("mapped position must resolve in candidate");
                        eprintln!(
                            "mapping case={name} operation={operation} endpoint={endpoint} assoc={assoc} position={mapped} textblock={} resolved={resolved:?}",
                            resolved.parent().is_textblock(),
                        );
                    }
                }

                let mut restored = transform.doc.clone();
                for (step, before) in transform.steps.iter().zip(&transform.docs).rev() {
                    restored = step
                        .invert(before)
                        .apply(&restored)
                        .expect("apply inverse step");
                }

                assert_eq!(
                    serde_json::to_value(&restored).expect("serialize restored document"),
                    serde_json::to_value(&original).expect("serialize original document"),
                    "inverse round trip failed for {name}: {operation}",
                );
            }
        }
    });
}
