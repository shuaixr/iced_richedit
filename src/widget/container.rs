use iced::{Point, Rectangle};

use crate::document::ContainerKind;

/// Layout inputs for quote text and decoration.///
/// This is Widget-derived styling, not document metadata or cached geometry.
/// Text and decoration consumers use the same horizontal coordinate rules.
#[derive(Debug, Clone, Copy)]
pub(super) struct ContainerLayout {
    text_indent: f32,
    rule_offset: f32,
    rule_width: f32,
}

impl ContainerLayout {
    pub(super) fn for_kind(kind: ContainerKind) -> Option<Self> {
        match kind {
            ContainerKind::Blockquote => Some(Self {
                text_indent: super::BLOCKQUOTE_INDENT,
                rule_offset: super::BLOCKQUOTE_LINE_OFFSET,
                rule_width: super::BLOCKQUOTE_LINE_WIDTH,
            }),
            ContainerKind::ListItem => None,
        }
    }

    pub(super) fn text_width(self, content_width: f32) -> f32 {
        (content_width - self.text_indent).max(0.0)
    }

    pub(super) fn text_origin_x(self, content_left: f32) -> f32 {
        content_left + self.text_indent
    }

    /// Uses the actual text origin produced by the paragraph layout.
    ///
    /// The rule offset is relative to the container's unindented left edge.
    pub(super) fn rule_bounds(self, text_origin: Point, height: f32) -> Rectangle {
        Rectangle {
            x: text_origin.x - self.text_indent + self.rule_offset,
            y: text_origin.y,
            width: self.rule_width,
            height,
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn quote_layout_resolves_text_width_and_origin_consistently() {
        let layout =
            ContainerLayout::for_kind(ContainerKind::Blockquote).expect("blockquote layout");
        assert_eq!(layout.text_width(100.0), 80.0);
        assert_eq!(layout.text_width(20.0), 0.0);
        assert_eq!(layout.text_width(5.0), 0.0);

        assert_eq!(layout.text_origin_x(12.0), 32.0);
    }

    #[test]
    fn quote_rule_uses_the_same_horizontal_coordinate_system_as_text() {
        let layout =
            ContainerLayout::for_kind(ContainerKind::Blockquote).expect("blockquote layout");
        let text_origin = Point::new(layout.text_origin_x(12.0), 40.0);

        assert_eq!(
            layout.rule_bounds(text_origin, 72.0),
            Rectangle {
                x: 16.0,
                y: 40.0,
                width: 3.0,
                height: 72.0,
            },
        );
    }

    #[test]
    fn quote_container_layout_does_not_apply_to_list_items() {
        assert!(ContainerLayout::for_kind(ContainerKind::ListItem).is_none());
    }
}
