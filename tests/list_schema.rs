use iced_richedit::document::{Document, DocumentError};
use serde_json::{Value, json};

fn paragraph(text: &str) -> Value {
    if text.is_empty() {
        json!({"type": "paragraph"})
    } else {
        json!({
            "type": "paragraph",
            "content": [{
                "type": "text",
                "text": text,
                "marks": [{"type": "strong"}]
            }]
        })
    }
}

fn item(text: &str) -> Value {
    json!({
        "type": "list_item",
        "content": [paragraph(text)]
    })
}

fn parse(children: Vec<Value>) -> Result<Document, DocumentError> {
    Document::from_json(
        &json!({
            "type": "doc",
            "content": children
        })
        .to_string(),
    )
}

fn document_json(document: &Document) -> Value {
    serde_json::from_str(&document.to_json().expect("serialize document")).expect("valid JSON")
}

#[test]
fn list_documents_preserve_items_text_and_marks() {
    let children = vec![
        json!({
            "type": "bullet_list",
            "content": [item("A😀"), item("")]
        }),
        json!({
            "type": "ordered_list",
            "attrs": {"order": 7},
            "content": [item("B"), item("C")]
        }),
    ];

    let document = parse(children.clone()).expect("valid lists");

    assert_eq!(
        document_json(&document),
        json!({
            "type": "doc",
            "content": children
        }),
    );
}

#[test]
fn ordered_list_defaults_are_materialized_without_overriding_order() {
    for attrs in [None, Some(Value::Null), Some(json!({}))] {
        let mut list = json!({
            "type": "ordered_list",
            "content": [item("A")]
        });

        if let Some(attrs) = attrs {
            list["attrs"] = attrs;
        }

        let document = parse(vec![list]).expect("default order");

        assert_eq!(
            document_json(&document)["content"][0]["attrs"]["order"],
            json!(1),
        );
    }

    let document = parse(vec![json!({
        "type": "ordered_list",
        "attrs": {"order": 12},
        "content": [item("A")]
    })])
    .expect("explicit order");

    assert_eq!(
        document_json(&document)["content"][0]["attrs"]["order"],
        json!(12),
    );
}

#[test]
fn ordered_list_rejects_invalid_explicit_order_values() {
    for order in [
        Value::Null,
        json!(0),
        json!(-1),
        json!(1.5),
        json!("1"),
        json!(true),
        json!(u64::from(u32::MAX) + 1),
    ] {
        let result = parse(vec![json!({
            "type": "ordered_list",
            "attrs": {"order": order},
            "content": [item("A")]
        })]);

        assert!(
            matches!(result, Err(DocumentError::InvalidDocument(_))),
            "invalid order must map to InvalidDocument",
        );
    }
}

#[test]
fn ordered_list_rejects_non_object_attributes() {
    for attrs in [json!([]), json!(1), json!("attrs"), json!(false)] {
        let result = parse(vec![json!({
            "type": "ordered_list",
            "attrs": attrs,
            "content": [item("A")]
        })]);

        assert!(
            matches!(result, Err(DocumentError::InvalidDocument(_))),
            "invalid attrs must map to InvalidDocument",
        );
    }
}

#[test]
fn ordered_list_validates_the_last_displayed_number() {
    for (order, count) in [(u32::MAX, 1), (u32::MAX - 1, 2)] {
        let items: Vec<Value> = (0..count).map(|_| item("A")).collect();

        let document = parse(vec![json!({
            "type": "ordered_list",
            "attrs": {"order": order},
            "content": items
        })])
        .expect("numbering fits u32");

        assert_eq!(
            document_json(&document)["content"][0]["attrs"]["order"],
            json!(order),
        );
    }

    let result = parse(vec![json!({
        "type": "ordered_list",
        "attrs": {"order": u32::MAX},
        "content": [item("A"), item("B")]
    })]);

    assert!(matches!(result, Err(DocumentError::InvalidDocument(_)),));
}

#[test]
fn schema_preserves_nested_and_multi_block_items_without_flattening() {
    let nested = json!({
        "type": "ordered_list",
        "content": [item("Nested")]
    });

    let mut children = vec![json!({
        "type": "bullet_list",
        "content": [{
            "type": "list_item",
            "content": [
                paragraph("First"),
                paragraph("Second"),
                {
                    "type": "heading",
                    "attrs": {"level": 2},
                    "content": [{
                        "type": "text",
                        "text": "Title"
                    }]
                },
                nested
            ]
        }]
    })];

    let document = parse(children.clone()).expect("schema permits nested and multi-block items");

    children[0]["content"][0]["content"][3]["attrs"] = json!({"order": 1});

    assert_eq!(
        document_json(&document),
        json!({
            "type": "doc",
            "content": children
        }),
    );

    let invalid_nested = json!({
        "type": "bullet_list",
        "content": [{
            "type": "list_item",
            "content": [
                paragraph("Outer"),
                {
                    "type": "ordered_list",
                    "attrs": {"order": 0},
                    "content": [item("Nested")]
                }
            ]
        }]
    });

    assert!(matches!(
        parse(vec![invalid_nested]),
        Err(DocumentError::InvalidDocument(_)),
    ));
}

#[test]
fn list_schema_boundaries_map_to_document_errors() {
    for children in [
        vec![json!({
            "type": "bullet_list",
            "content": []
        })],
        vec![json!({
            "type": "ordered_list",
            "content": [paragraph("A")]
        })],
        vec![json!({
            "type": "bullet_list",
            "content": [{
                "type": "list_item",
                "content": []
            }]
        })],
        vec![item("A")],
    ] {
        assert!(
            matches!(parse(children), Err(DocumentError::InvalidDocument(_)),),
            "unsupported schema shape must map to InvalidDocument",
        );
    }
}
