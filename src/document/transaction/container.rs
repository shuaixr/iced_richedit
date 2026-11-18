use prosemirror::{
    dynamic::types::Dyn,
    model::{Fragment, Slice},
    transform::{ReplaceStep, Span, Step},
};

use super::Transaction;
use crate::document::{DocumentError, Position, TextSelection};

#[derive(Debug, Clone, Copy)]
pub(super) enum ContainerBoundaryChange {
    Wrap,
    Unwrap,
}

impl Transaction {
    /// Replaces a range while adding or removing one container boundary pair.
    ///
    /// Call inside the transaction's schema scope, after validating the
    /// selection against the current candidate document.
    ///
    /// The caller validates node capabilities and prepares preserved children.
    /// This operation checks the size contract, applies an exact replacement,
    /// and maps the directional selection.
    pub(super) fn replace_container_boundary(
        &mut self,
        selection: TextSelection,
        before: usize,
        after: usize,
        content: Fragment<Dyn>,
        change: ContainerBoundaryChange,
    ) -> Result<TextSelection, DocumentError> {
        let removed_size = after
            .checked_sub(before)
            .ok_or(DocumentError::InvalidPosition { position: after })?;

        let valid_size = match change {
            ContainerBoundaryChange::Wrap => removed_size.checked_add(2) == Some(content.size()),
            ContainerBoundaryChange::Unwrap => content.size().checked_add(2) == Some(removed_size),
        };

        if !valid_size {
            let message = match change {
                ContainerBoundaryChange::Wrap => {
                    "blockquote wrapping must add exactly two container positions"
                }
                ContainerBoundaryChange::Unwrap => {
                    "removing a blockquote must remove exactly two container positions"
                }
            };

            return Err(DocumentError::TransformFailed(message.to_owned()));
        }

        let step = Step::Replace(ReplaceStep {
            span: Span {
                from: before,
                to: after,
            },
            slice: Slice::new(content, 0, 0),
            structure: false,
        });

        self.apply_steps(&[step])?;

        Ok(map_selection(selection, before, after, change))
    }
}

fn map_selection(
    selection: TextSelection,
    before: usize,
    after: usize,
    change: ContainerBoundaryChange,
) -> TextSelection {
    let map_position = |position: Position| {
        let offset = position.utf16_offset();

        let shift = if offset <= before {
            0
        } else if offset < after {
            1
        } else {
            2
        };

        let mapped = match change {
            ContainerBoundaryChange::Wrap => offset + shift,
            ContainerBoundaryChange::Unwrap => offset - shift,
        };

        Position::from_utf16_offset(mapped)
    };

    TextSelection::new(
        map_position(selection.anchor()),
        map_position(selection.head()),
    )
}
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use prosemirror::model::Node;

    use super::*;
    use crate::document::Document;

    fn position(offset: usize) -> Position {
        Position::from_utf16_offset(offset)
    }

    #[test]
    fn boundary_mapping_preserves_direction_and_outside_positions() {
        for (original, wrapped) in [(0, 0), (3, 3), (4, 5), (6, 7), (9, 10), (10, 12), (12, 14)] {
            let selection = TextSelection::new(position(original), position(0));

            let mapped = map_selection(selection, 3, 10, ContainerBoundaryChange::Wrap);

            assert_eq!(mapped.anchor(), position(wrapped));
            assert_eq!(mapped.head(), position(0));

            let restored = map_selection(mapped, 3, 12, ContainerBoundaryChange::Unwrap);

            assert_eq!(restored, selection);
        }
    }

    #[test]
    fn invalid_boundary_size_does_not_append_steps() {
        for change in [
            ContainerBoundaryChange::Wrap,
            ContainerBoundaryChange::Unwrap,
        ] {
            let document = Document::from_json(
                &serde_json::json!({
                    "type": "doc",
                    "content": [
                        {
                            "type": "paragraph",
                            "content": [
                                {"type": "text", "text": "A"}
                            ]
                        }
                    ]
                })
                .to_string(),
            )
            .expect("valid document");

            let original = document.to_json().expect("serialize original");

            let mut transaction = document.transaction();
            let schema = Arc::clone(&transaction.schema);

            let result = schema.scope(|| {
                transaction.replace_container_boundary(
                    TextSelection::cursor(position(1)),
                    0,
                    3,
                    Fragment::from(Vec::new()),
                    change,
                )
            });

            assert!(result.is_err());
            assert!(transaction.transform.steps.is_empty());

            let actual = transaction
                .commit()
                .to_json()
                .expect("serialize unchanged document");

            assert_eq!(actual, original);
        }
    }

    #[test]
    fn boundary_replacement_round_trip_preserves_content_and_selection() {
        let document = Document::from_json(
            &serde_json::json!({
                "type": "doc",
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "A😀",
                                "marks": [{"type": "strong"}]
                            }
                        ]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            {
                                "type": "text",
                                "text": "B",
                                "marks": [{"type": "em"}]
                            }
                        ]
                    }
                ]
            })
            .to_string(),
        )
        .expect("valid document");

        let original = document.to_json().expect("serialize original");
        let selection = TextSelection::new(position(7), position(1));

        let mut transaction = document.transaction();
        let schema = Arc::clone(&transaction.schema);

        schema.scope(|| {
            let mut children = Vec::new();

            for index in 0..transaction.transform.doc.child_count() {
                children.push(
                    transaction
                        .transform
                        .doc
                        .maybe_child(index)
                        .expect("root child")
                        .clone(),
                );
            }

            let quote = schema
                .blockquote_node(&Fragment::from(children))
                .expect("valid quote");

            let wrapped = transaction
                .replace_container_boundary(
                    selection,
                    0,
                    8,
                    Fragment::from(vec![quote]),
                    ContainerBoundaryChange::Wrap,
                )
                .expect("wrap blocks");

            assert_eq!(wrapped, TextSelection::new(position(8), position(2)),);

            let quote = transaction
                .transform
                .doc
                .maybe_child(0)
                .expect("wrapped quote")
                .clone();

            let mut children = Vec::new();

            for index in 0..quote.child_count() {
                children.push(quote.maybe_child(index).expect("quoted child").clone());
            }

            let restored = transaction
                .replace_container_boundary(
                    wrapped,
                    0,
                    10,
                    Fragment::from(children),
                    ContainerBoundaryChange::Unwrap,
                )
                .expect("unwrap blocks");

            assert_eq!(restored, selection);
        });

        let actual = transaction
            .commit()
            .to_json()
            .expect("serialize restored document");

        assert_eq!(actual, original);
    }
}
