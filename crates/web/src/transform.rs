//! Axis-aligned 2D transforms resolved at layout/paint time.
//!
//! The paint layer can only draw axis-aligned rectangles, clipped masks and
//! horizontally laid-out glyphs, so the supported CSS transforms (`translate*`
//! and `scale*`) always compose to an axis-aligned map: `x' = sx * x + tx`,
//! `y' = sy * y + ty`. There are no rotation or shear terms (`b = c = 0` is
//! structural — the representation has no field for them). A `rotate`, `skew`,
//! `matrix` or 3D function is rejected at parse time with a named warning
//! rather than approximated.
//!
//! Transforms are resolved here instead of in [`crate::style::ComputedStyle`]
//! because percentage translations and the default `50% 50%` origin need the
//! element's own border box, which only layout provides. Transforms are paint
//! only: layout bounds and `offsetWidth`/`offsetHeight` stay untransformed.

use crate::layout::Rect;
use crate::style::{ComputedStyle, TransformOp};

/// An axis-aligned affine map `(x, y) -> (sx * x + tx, sy * y + ty)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine2D {
    pub scale_x: f32,
    pub scale_y: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

impl Default for Affine2D {
    fn default() -> Self {
        Self::identity()
    }
}

impl Affine2D {
    pub const fn identity() -> Self {
        Self {
            scale_x: 1.0,
            scale_y: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }

    pub const fn translate(offset_x: f32, offset_y: f32) -> Self {
        Self {
            scale_x: 1.0,
            scale_y: 1.0,
            offset_x,
            offset_y,
        }
    }

    pub const fn scale(scale_x: f32, scale_y: f32) -> Self {
        Self {
            scale_x,
            scale_y,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }

    /// `outer ∘ inner`: maps a point through `inner`, then `outer`
    /// (`x' = outer.sx * (inner.sx * x + inner.tx) + outer.tx`).
    pub fn compose(outer: Self, inner: Self) -> Self {
        Self {
            scale_x: outer.scale_x * inner.scale_x,
            scale_y: outer.scale_y * inner.scale_y,
            offset_x: outer.scale_x * inner.offset_x + outer.offset_x,
            offset_y: outer.scale_y * inner.offset_y + outer.offset_y,
        }
    }

    pub fn apply_point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.scale_x * x + self.offset_x, self.scale_y * y + self.offset_y)
    }

    /// The bounding box of `rect` after this map, normalized so a negative
    /// scale still yields a positive-extent rectangle. The extent is computed
    /// as `|scale| * size` rather than by subtracting mapped corners, so an
    /// identity or pure-translation map never loses a ulp on width/height.
    pub fn transform_rect(&self, rect: Rect) -> Rect {
        if self.is_identity() {
            return rect;
        }
        let x1 = self.scale_x * rect.x + self.offset_x;
        let x2 = x1 + self.scale_x * rect.width;
        let y1 = self.scale_y * rect.y + self.offset_y;
        let y2 = y1 + self.scale_y * rect.height;
        Rect {
            x: x1.min(x2),
            y: y1.min(y2),
            width: self.scale_x.abs() * rect.width,
            height: self.scale_y.abs() * rect.height,
        }
    }

    /// Whether the map is the identity.
    pub fn is_identity(&self) -> bool {
        self.scale_x == 1.0 && self.scale_y == 1.0 && self.offset_x == 0.0 && self.offset_y == 0.0
    }
}

/// Builds an element's own transform in effective layout coordinates (the
/// laid-out border box with scroll offsets applied): `translate(origin) ·
/// ops · translate(-origin)`, with the function list multiplied left to right
/// as CSS Transforms specifies. Percentages in `translate()` and in
/// `transform-origin` resolve against the element's own (untransformed) border
/// box width/height.
pub fn element_transform(style: &ComputedStyle, effective: Rect) -> Affine2D {
    if style.transform.is_none() {
        return Affine2D::identity();
    }
    let width = effective.width.max(0.0);
    let height = effective.height.max(0.0);
    let mut ops = Affine2D::identity();
    for op in &style.transform.ops {
        let next = match *op {
            TransformOp::Translate { x, y } => Affine2D::translate(x.resolve(width), y.resolve(height)),
            TransformOp::Scale { x, y } => Affine2D::scale(x, y),
        };
        ops = Affine2D::compose(ops, next);
    }
    let origin_x = effective.x + style.transform_origin.x.resolve(width);
    let origin_y = effective.y + style.transform_origin.y.resolve(height);
    let translated = Affine2D::compose(Affine2D::translate(origin_x, origin_y), ops);
    Affine2D::compose(translated, Affine2D::translate(-origin_x, -origin_y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{LengthValue, Transform, TransformOrigin};

    fn approx(actual: f32, expected: f32) {
        assert!((actual - expected).abs() <= 0.001, "expected {expected}, got {actual}");
    }

    fn box_(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect { x, y, width, height }
    }

    fn style_with(ops: Vec<TransformOp>, origin: TransformOrigin) -> ComputedStyle {
        let mut style = ComputedStyle::initial();
        style.transform = Transform { ops };
        style.transform_origin = origin;
        style
    }

    #[test]
    fn translate_and_scale_compose_left_to_right_like_css() {
        let style = style_with(
            vec![
                TransformOp::Translate {
                    x: LengthValue::Px(100.0),
                    y: LengthValue::Px(0.0),
                },
                TransformOp::Scale { x: 2.0, y: 2.0 },
            ],
            TransformOrigin {
                x: LengthValue::Percent(0.0),
                y: LengthValue::Percent(0.0),
            },
        );
        let matrix = element_transform(&style, box_(0.0, 0.0, 50.0, 20.0));
        // translate(100px) scale(2): M = T * S; a local point at x=10 maps to
        // 2*10 + 100 = 120 (the translation is not doubled).
        approx(matrix.scale_x, 2.0);
        approx(matrix.offset_x, 100.0);
        approx(matrix.apply_point(10.0, 0.0).0, 120.0);
    }

    #[test]
    fn scale_is_applied_around_the_transform_origin() {
        let style = style_with(
            vec![TransformOp::Scale { x: 2.0, y: 3.0 }],
            TransformOrigin {
                x: LengthValue::Percent(50.0),
                y: LengthValue::Percent(50.0),
            },
        );
        let matrix = element_transform(&style, box_(10.0, 20.0, 100.0, 40.0));
        // Origin is (60, 40): the box 10..110 x 20..60 maps to -40..160 x
        // -20..100.
        let mapped = matrix.transform_rect(box_(10.0, 20.0, 100.0, 40.0));
        approx(mapped.x, -40.0);
        approx(mapped.width, 200.0);
        approx(mapped.y, -20.0);
        approx(mapped.height, 120.0);
        let center = matrix.apply_point(60.0, 40.0);
        approx(center.0, 60.0);
        approx(center.1, 40.0);
    }

    #[test]
    fn percentage_translate_resolves_against_the_own_border_box() {
        let style = style_with(
            vec![TransformOp::Translate {
                x: LengthValue::Percent(50.0),
                y: LengthValue::Percent(25.0),
            }],
            TransformOrigin::default(),
        );
        let matrix = element_transform(&style, box_(0.0, 0.0, 80.0, 40.0));
        // translate(50%, 25%) = translate(40px, 10px); the origin cancels for
        // a pure translation.
        approx(matrix.offset_x, 40.0);
        approx(matrix.offset_y, 10.0);
    }

    #[test]
    fn parent_and_child_transforms_compose_with_the_parent_outermost() {
        let parent = style_with(
            vec![TransformOp::Scale { x: 2.0, y: 2.0 }],
            TransformOrigin {
                x: LengthValue::Percent(0.0),
                y: LengthValue::Percent(0.0),
            },
        );
        let child = style_with(
            vec![TransformOp::Translate {
                x: LengthValue::Px(5.0),
                y: LengthValue::Px(0.0),
            }],
            TransformOrigin::default(),
        );
        let parent_matrix = element_transform(&parent, box_(0.0, 0.0, 100.0, 100.0));
        let child_matrix = element_transform(&child, box_(10.0, 0.0, 20.0, 20.0));
        let accumulated = Affine2D::compose(parent_matrix, child_matrix);
        // Child box 10..30 translated by 5 -> 15..35, then scaled by 2 -> 30..70.
        let mapped = accumulated.transform_rect(box_(10.0, 0.0, 20.0, 20.0));
        approx(mapped.x, 30.0);
        approx(mapped.width, 40.0);
    }
}
