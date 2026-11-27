use std::ops::Range;

use iced::{
    Font, Point,
    advanced::{
        graphics::text::Paragraph,
        text::{self, Paragraph as _},
    },
};

use crate::document::ParagraphView;

/// Space between the unindented content edge and the marker column.
const MARKER_INSET: f32 = 4.0;

/// Space between the marker column and the paragraph text.
const MARKER_GAP: f32 = 8.0;

/// Widget-derived layout for one complete projected list.
///
/// Markers have real Paragraph geometry but no document positions.
/// Body text continues to use the existing rich Paragraph pipeline.
pub(super) struct ListLayout {
    range: Range<usize>,
    markers: Vec<Paragraph>,
    marker_width: f32,
}

impl ListLayout {
    pub(super) fn range(&self) -> &Range<usize> {
        &self.range
    }

    #[cfg(test)]
    pub(super) fn marker_width(&self) -> f32 {
        self.marker_width
    }

    /// The index is the zero-based projected item index.
    ///
    /// Ordinary and composition projections both provide contiguous
    /// indices matching the projected list's marker order.
    pub(super) fn marker(&self, index: usize) -> &Paragraph {
        &self.markers[index]
    }

    pub(super) fn text_indent(&self) -> f32 {
        MARKER_INSET + self.marker_width + MARKER_GAP
    }

    pub(super) fn text_width(&self, content_width: f32) -> f32 {
        (content_width - self.text_indent()).max(0.0)
    }

    pub(super) fn text_origin_x(&self, content_left: f32) -> f32 {
        content_left + self.text_indent()
    }

    /// Right-aligns the marker in the shared marker column.
    ///
    /// The vertical coordinate is the first body line's paragraph origin.
    /// Both marker and body use the normal paragraph typography.
    pub(super) fn marker_origin(&self, index: usize, content_left: f32, paragraph_y: f32) -> Point {
        Point::new(
            content_left + MARKER_INSET + self.marker_width - self.marker(index).min_width(),
            paragraph_y,
        )
    }
}

/// Measures every marker in paragraph views with complete list metadata.
///
/// Composition views retain source ranges while providing updated
/// projected item counts and contiguous display indices.
///
/// Source ranges identify list groups within one projection snapshot,
/// not stable node identity across document edits.
pub(super) fn list_layouts(
    views: &[ParagraphView],
    font: Font,
    previous: &[super::state::LaidOutParagraph],
) -> Vec<ListLayout> {
    let mut layouts: Vec<ListLayout> = Vec::new();

    for (view_index, view) in views.iter().enumerate() {
        let Some(item) = view.container().and_then(|container| container.list_item()) else {
            continue;
        };

        let range = item.list().range();

        if layouts.last().is_none_or(|layout| layout.range() != range) {
            layouts.push(ListLayout {
                range: range.clone(),
                markers: Vec::with_capacity(item.list().item_count()),
                marker_width: 0.0,
            });
        }

        let number = item.number();

        let label = match number {
            Some(number) => format!("{number}."),
            None => "•".to_owned(),
        };

        let desired = super::paragraph_text(&label, f32::INFINITY, font).with_content(());

        // Text equality is checked separately because Paragraph::compare
        // receives a descriptor without text content.
        let reusable = previous
            .get(view_index)
            .filter(|previous| {
                previous
                    .view
                    .as_ref()
                    .and_then(|view| view.container())
                    .and_then(|container| container.list_item())
                    .is_some_and(|item| item.number() == number)
            })
            .and_then(|previous| previous.marker.as_ref())
            .filter(|marker| marker.paragraph.compare(desired) == text::Difference::None);

        let marker = match reusable {
            Some(marker) => marker.paragraph.clone(),
            None => super::make_paragraph(&label, f32::INFINITY, font),
        };

        let layout = layouts.last_mut().expect("current list layout was created");

        layout.marker_width = layout.marker_width.max(marker.min_width());

        layout.markers.push(marker);
    }

    layouts
}

#[cfg(all(test, feature = "renderer-tests"))]
mod tests {
    use super::*;

    use crate::{
        document::Document,
        widget::{LINE_HEIGHT, make_paragraph, make_rich_paragraph},
    };

    use iced::{Color, Size};
    use serde_json::{Value, json};

    fn paragraph(text: &str) -> Value {
        json!({
            "type": "paragraph",
            "content": [{"type": "text", "text": text}]
        })
    }

    fn ordered_list(order: u32, count: usize, text: &str) -> Value {
        json!({
            "type": "ordered_list",
            "attrs": {"order": order},
            "content": (0..count)
                .map(|_| json!({
                    "type": "list_item",
                    "content": [paragraph(text)]
                }))
                .collect::<Vec<_>>()
        })
    }

    fn bullet_list(count: usize, text: &str) -> Value {
        json!({
            "type": "bullet_list",
            "content": (0..count)
                .map(|_| json!({
                    "type": "list_item",
                    "content": [paragraph(text)]
                }))
                .collect::<Vec<_>>()
        })
    }

    fn document(content: Vec<Value>) -> Document {
        Document::from_json(
            &json!({
                "type": "doc",
                "content": content
            })
            .to_string(),
        )
        .expect("valid list document")
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= 0.01,
            "actual {actual}, expected {expected}",
        );
    }

    #[test]
    fn ordered_lists_share_the_widest_measured_marker_column() {
        let font = Font::DEFAULT;

        for order in [9, 99, u32::MAX - 1] {
            let document = document(vec![ordered_list(order, 2, "Body")]);

            let views = document.paragraph_views().expect("projection");

            let layouts = list_layouts(&views, font, &[]);

            assert_eq!(layouts.len(), 1);

            let layout = &layouts[0];

            let first = make_paragraph(&format!("{order}."), f32::INFINITY, font);

            let second = make_paragraph(&format!("{}.", order + 1), f32::INFINITY, font);

            assert_close(
                layout.marker_width(),
                first.min_width().max(second.min_width()),
            );

            assert_close(layout.marker(0).min_width(), first.min_width());

            assert_close(layout.marker(1).min_width(), second.min_width());

            let content_left = 12.0;
            let paragraph_y = 40.0;

            for index in 0..2 {
                let origin = layout.marker_origin(index, content_left, paragraph_y);

                assert_close(
                    origin.x + layout.marker(index).min_width(),
                    content_left + MARKER_INSET + layout.marker_width(),
                );

                assert_eq!(origin.y, paragraph_y);

                assert_close(
                    layout.text_origin_x(content_left)
                        - origin.x
                        - layout.marker(index).min_width(),
                    MARKER_GAP,
                );
            }
        }
    }

    #[test]
    fn adjacent_lists_have_independent_marker_columns() {
        let font = Font::DEFAULT;

        let document = document(vec![
            ordered_list(99, 2, "A"),
            bullet_list(2, "B"),
            ordered_list(1, 2, "C"),
        ]);

        let views = document.paragraph_views().expect("projection");

        let layouts = list_layouts(&views, font, &[]);

        assert_eq!(layouts.len(), 3);

        for (layout, view_index) in layouts.iter().zip([0, 2, 4]) {
            let item = views[view_index]
                .container()
                .expect("container")
                .list_item()
                .expect("list item");

            assert_eq!(layout.range(), item.list().range());
            assert_eq!(layout.markers.len(), 2);
        }

        let bullet = make_paragraph("•", f32::INFINITY, font);

        assert_close(layouts[1].marker_width(), bullet.min_width());

        let first = make_paragraph("1.", f32::INFINITY, font);

        let second = make_paragraph("2.", f32::INFINITY, font);

        assert_close(
            layouts[2].marker_width(),
            first.min_width().max(second.min_width()),
        );

        assert_ne!(layouts[0].range(), layouts[1].range());
        assert_ne!(layouts[1].range(), layouts[2].range());
    }

    #[test]
    fn list_body_width_uses_the_shared_indent_and_real_paragraph_geometry() {
        let font = Font::DEFAULT;

        let document = document(vec![ordered_list(
            9,
            2,
            "A long body paragraph that wraps across several lines",
        )]);

        let views = document.paragraph_views().expect("projection");

        let layouts = list_layouts(&views, font, &[]);
        let layout = &layouts[0];

        let content_left = 12.0;
        let content_width = 120.0;

        let body_width = layout.text_width(content_width);

        assert!(body_width > 0.0);

        assert_close(
            layout.text_origin_x(content_left) + body_width,
            content_left + content_width,
        );

        assert_eq!(layout.text_width(layout.text_indent()), 0.0,);

        assert_eq!(layout.text_width(layout.text_indent() / 2.0), 0.0,);

        for view in &views {
            let body = make_rich_paragraph(view, body_width, font, Color::BLACK);

            assert!(body.min_height() > LINE_HEIGHT);
        }

        // Resizing still uses the existing Paragraph implementation.
        // Marker measurements do not become a second body geometry source.
        let mut resized = make_rich_paragraph(&views[0], body_width, font, Color::BLACK);

        let wider_width = layout.text_width(content_width + 80.0);

        resized.resize(Size::new(wider_width, f32::INFINITY));

        let fresh = make_rich_paragraph(&views[0], wider_width, font, Color::BLACK);

        assert_close(resized.min_width(), fresh.min_width());

        assert_close(resized.min_height(), fresh.min_height());
    }

    #[test]
    fn marker_layout_does_not_modify_source_text_or_document_positions() {
        let document = document(vec![
            paragraph("Before"),
            ordered_list(9, 2, "😀Body"),
            paragraph("After"),
        ]);

        let original = document.to_json().expect("serialize original");

        let views = document.paragraph_views().expect("projection");

        let positions = views.iter().map(|view| view.start()).collect::<Vec<_>>();

        let layouts = list_layouts(&views, Font::DEFAULT, &[]);

        assert_eq!(layouts.len(), 1);
        assert_eq!(views[1].text(), "😀Body");
        assert_eq!(views[2].text(), "😀Body");

        assert_eq!(
            views.iter().map(|view| view.start()).collect::<Vec<_>>(),
            positions,
        );

        assert_eq!(document.to_json().expect("source unchanged"), original,);
    }
}
