use std::{ops::Range, sync::Arc};

use super::{ContainerKind, ContainerView, DocumentError, ParagraphView, container::ListView};

/// Inclusive source-view indices represented by a projected row.
#[derive(Clone, Copy)]
struct SourceRows {
    first: usize,
    last: usize,
}

fn invalid_projection() -> DocumentError {
    DocumentError::InvalidDocument(
        "composition container does not match its source projection".to_owned(),
    )
}

/// The source structural span of one row, excluding its outer list/quote
/// boundaries. List items include their own opening and closing tokens.
fn member_span(view: &ParagraphView) -> Range<usize> {
    if let Some(item) = view.container().and_then(ContainerView::list_item) {
        return item.range().clone();
    }

    let start = view.start().utf16_offset();
    let end = start + view.text().encode_utf16().count();

    start - 1..end + 1
}

/// Includes the outer tokens only when this row actually borders them.
/// Thus two independent surviving groups do not receive the same range
/// simply because their source rows once shared a container.
fn covered_span(view: &ParagraphView) -> Range<usize> {
    let mut span = member_span(view);

    if let Some(container) = view.container() {
        let outer = match container.list_item() {
            Some(item) => item.list().range(),
            None => container.range(),
        };

        if span.start == outer.start + 1 {
            span.start = outer.start;
        }

        if span.end + 1 == outer.end {
            span.end = outer.end;
        }
    }

    span
}

fn candidate_group(view: &ParagraphView) -> Option<(ContainerKind, &Range<usize>)> {
    let container = view.container()?;

    let range = match container.list_item() {
        Some(item) => item.list().range(),
        None => container.range(),
    };

    Some((container.kind(), range))
}

/// Rebuilds source-coordinate metadata using the candidate's real groups,
/// item indices, list orders and counts. Candidate positions are used only
/// to discover group membership, never exposed as source coordinates.
///
/// `source_range` and `replacement` are half-open ranges of paragraph views.
/// `inserted` covers the candidate views occupied by the preedit, including
/// empty views created by leading or trailing separators.
pub(super) fn projected_containers(
    source: &[ParagraphView],
    candidate: &[ParagraphView],
    source_range: Range<usize>,
    replacement: Range<usize>,
    inserted: Range<usize>,
) -> Result<Vec<Option<Arc<ContainerView>>>, DocumentError> {
    if source_range.is_empty()
        || replacement.is_empty()
        || inserted.is_empty()
        || source_range.start != replacement.start
        || source_range.end > source.len()
        || replacement.end > candidate.len()
        || inserted.start < replacement.start
        || inserted.end > replacement.end
        || source.len() - source_range.end != candidate.len() - replacement.end
    {
        return Err(invalid_projection());
    }

    let first = source_range.start;
    let last = source_range.end - 1;

    // The current supported shape can leave a separate prefix block or
    // suffix block, not arbitrary unconsumed blocks inside the selection.
    let prefix_rows = inserted.start - replacement.start;
    let suffix_rows = replacement.end - inserted.end;

    if prefix_rows > 1 || suffix_rows > 1 || (prefix_rows != 0 && suffix_rows != 0) {
        return Err(invalid_projection());
    }

    let origin = |index: usize| -> SourceRows {
        if index < replacement.start {
            return SourceRows {
                first: index,
                last: index,
            };
        }

        if index >= replacement.end {
            let original = source_range.end + (index - replacement.end);

            return SourceRows {
                first: original,
                last: original,
            };
        }

        if index < inserted.start || (index < inserted.end && suffix_rows != 0) {
            return SourceRows { first, last: first };
        }

        if index >= inserted.end || prefix_rows != 0 {
            return SourceRows { first: last, last };
        }

        SourceRows { first, last }
    };

    let mut output = Vec::with_capacity(candidate.len());
    let mut begin = 0;

    while begin < candidate.len() {
        let Some(group) = candidate_group(&candidate[begin]) else {
            output.push(None);
            begin += 1;
            continue;
        };

        let mut end = begin + 1;

        while end < candidate.len() && candidate_group(&candidate[end]) == Some(group) {
            end += 1;
        }

        let first_origin = origin(begin);
        let last_origin = origin(end - 1);

        // A projected group's range is the source span it represents.
        // In a cross-container replacement this can include deleted source
        // tokens. It is not a persistent ID for either original container.
        let span = covered_span(&source[first_origin.first]).start
            ..covered_span(&source[last_origin.last]).end;

        match group.0 {
            ContainerKind::Blockquote => {
                let container = Arc::new(ContainerView::blockquote(span));

                for _ in begin..end {
                    output.push(Some(Arc::clone(&container)));
                }
            }
            ContainerKind::ListItem => {
                let first_item = candidate[begin]
                    .container()
                    .and_then(ContainerView::list_item)
                    .ok_or_else(invalid_projection)?;

                let count = end - begin;

                if first_item.list().item_count() != count {
                    return Err(invalid_projection());
                }

                // In particular, an independent right suffix gets the
                // order of the candidate suffix, not the old list's order.
                let list = Arc::new(ListView::new(first_item.list().kind(), span, count));

                for index in begin..end {
                    let rows = origin(index);
                    let range =
                        member_span(&source[rows.first]).start..member_span(&source[rows.last]).end;

                    output.push(Some(Arc::new(ContainerView::in_list(
                        range,
                        index - begin,
                        Arc::clone(&list),
                    ))));
                }
            }
        }

        begin = end;
    }

    Ok(output)
}
