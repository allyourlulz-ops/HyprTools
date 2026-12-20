//! What a `htlx` overlay draws.
//!
//! Modules describe their overlay as data — rectangles, lines, text — instead
//! of painting directly. That keeps cairo out of every module's signature and
//! makes the layout of a picker testable without a display.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const fn rgba(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: f64, g: f64, b: f64) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub fn with_alpha(self, alpha: f64) -> Self {
        Self {
            a: alpha.clamp(0.0, 1.0),
            ..self
        }
    }

    pub fn from_hex(text: &str) -> Option<Self> {
        let hex = text.trim().trim_start_matches('#');
        let digits: Vec<u8> = hex
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<Vec<u8>>>()?;
        match digits.len() {
            3 => Some(Rgba::rgb(
                (digits[0] * 17) as f64 / 255.0,
                (digits[1] * 17) as f64 / 255.0,
                (digits[2] * 17) as f64 / 255.0,
            )),
            6 | 8 => {
                let component = |i: usize| digits[i * 2] as f64 * 16.0 + digits[i * 2 + 1] as f64;
                let alpha = if digits.len() == 8 {
                    (component(3) / 255.0).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                Some(Rgba::rgba(
                    component(0) / 255.0,
                    component(1) / 255.0,
                    component(2) / 255.0,
                    alpha,
                ))
            }
            _ => None,
        }
    }

    pub fn to_hex(&self) -> String {
        let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", byte(self.r), byte(self.g), byte(self.b))
    }

    pub fn from_rgb8(rgb: [u8; 3]) -> Self {
        Rgba::rgb(
            rgb[0] as f64 / 255.0,
            rgb[1] as f64 / 255.0,
            rgb[2] as f64 / 255.0,
        )
    }

    pub const WHITE: Rgba = Rgba::rgb(1.0, 1.0, 1.0);
    pub const BLACK: Rgba = Rgba::rgb(0.0, 0.0, 0.0);
    pub const CLEAR: Rgba = Rgba::rgba(0.0, 0.0, 0.0, 0.0);
    /// The suite's accent colour, matching the dashboard.
    pub const ACCENT: Rgba = Rgba::rgb(0.36, 0.78, 0.98);
    pub const DANGER: Rgba = Rgba::rgb(0.86, 0.33, 0.33);
    pub const PANEL: Rgba = Rgba::rgba(0.08, 0.09, 0.11, 0.88);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone)]
pub enum Shape {
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f64)>,
    },
    Line {
        points: Vec<(f64, f64)>,
        color: Rgba,
        width: f64,
    },
    Circle {
        cx: f64,
        cy: f64,
        r: f64,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f64)>,
    },
    Text {
        x: f64,
        y: f64,
        text: String,
        color: Rgba,
        size: f64,
        align: Align,
    },
    Arrow {
        from: (f64, f64),
        to: (f64, f64),
        color: Rgba,
        width: f64,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub shapes: Vec<Shape>,
    /// The monitor's top-left in Hyprland's global coordinates. Overlays paint
    /// and report events in global coordinates; this is where the window starts.
    pub origin: (f64, f64),
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.shapes.clear();
    }

    pub fn rect(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f64)>,
    ) {
        self.shapes.push(Shape::Rect {
            x,
            y,
            w,
            h,
            fill,
            stroke,
        });
    }

    pub fn filled(&mut self, x: f64, y: f64, w: f64, h: f64, fill: Rgba) {
        self.rect(x, y, w, h, Some(fill), None);
    }

    pub fn outlined(&mut self, x: f64, y: f64, w: f64, h: f64, color: Rgba, width: f64) {
        self.rect(x, y, w, h, None, Some((color, width)));
    }

    pub fn line(&mut self, points: Vec<(f64, f64)>, color: Rgba, width: f64) {
        self.shapes.push(Shape::Line {
            points,
            color,
            width,
        });
    }

    pub fn circle(
        &mut self,
        cx: f64,
        cy: f64,
        r: f64,
        fill: Option<Rgba>,
        stroke: Option<(Rgba, f64)>,
    ) {
        self.shapes.push(Shape::Circle {
            cx,
            cy,
            r,
            fill,
            stroke,
        });
    }

    pub fn text(
        &mut self,
        x: f64,
        y: f64,
        text: impl Into<String>,
        color: Rgba,
        size: f64,
        align: Align,
    ) {
        self.shapes.push(Shape::Text {
            x,
            y,
            text: text.into(),
            color,
            size,
            align,
        });
    }

    pub fn arrow(&mut self, from: (f64, f64), to: (f64, f64), color: Rgba, width: f64) {
        self.shapes.push(Shape::Arrow {
            from,
            to,
            color,
            width,
        });
    }

    /// A filled label box with text inside, anchored top-left.
    pub fn badge(&mut self, x: f64, y: f64, text: impl Into<String>, size: f64) {
        let text = text.into();
        let padding = size * 0.5;
        let width = size * 0.62 * text.chars().count() as f64 + padding * 2.0;
        let height = size + padding * 2.0;
        self.filled(x, y, width, height, Rgba::PANEL);
        self.text(
            x + padding,
            y + padding + size * 0.8,
            text,
            Rgba::WHITE,
            size,
            Align::Left,
        );
    }

    /// The magnifier used by the colour picker: a grid of solid squares, which
    /// needs no image blitting and stays crisp at any zoom.
    pub fn pixel_magnifier(
        &mut self,
        pixels: &[(f64, f64, Rgba)],
        x: f64,
        y: f64,
        zoom: f64,
        centre: (f64, f64),
    ) {
        for (px, py, colour) in pixels {
            self.filled(
                x + (px - centre.0) * zoom,
                y + (py - centre.1) * zoom,
                zoom + 0.5,
                zoom + 0.5,
                *colour,
            );
        }
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips() {
        for hex in ["#000000", "#ffffff", "#3c9ff9", "#a1b2c3", "a1b2c3"] {
            let colour = Rgba::from_hex(hex).unwrap();
            assert_eq!(colour.to_hex(), format!("#{}", hex.trim_start_matches('#').to_lowercase()));
        }
    }

    #[test]
    fn short_hex_and_alpha_are_understood() {
        assert_eq!(Rgba::from_hex("#fff").unwrap().to_hex(), "#ffffff");
        let half = Rgba::from_hex("#11223380").unwrap();
        assert!((half.a - 0.5).abs() < 0.01, "alpha was {}", half.a);
    }

    #[test]
    fn invalid_hex_is_rejected() {
        assert!(Rgba::from_hex("#12345").is_none());
        assert!(Rgba::from_hex("not a colour").is_none());
        assert!(Rgba::from_hex("").is_none());
    }

    #[test]
    fn scene_accumulates_shapes_in_order() {
        let mut scene = Scene::new();
        scene.filled(0.0, 0.0, 10.0, 10.0, Rgba::ACCENT);
        scene.text(4.0, 8.0, "hi", Rgba::WHITE, 12.0, Align::Left);
        assert_eq!(scene.shapes.len(), 2);
        assert!(!scene.is_empty());
        scene.clear();
        assert!(scene.is_empty());
    }

    #[test]
    fn badge_grows_with_the_text() {
        let mut small = Scene::new();
        small.badge(0.0, 0.0, "a", 12.0);
        let mut large = Scene::new();
        large.badge(0.0, 0.0, "a longer label", 12.0);
        let width = |scene: &Scene| match &scene.shapes[0] {
            Shape::Rect { w, .. } => *w,
            _ => 0.0,
        };
        assert!(width(&large) > width(&small));
    }

    #[test]
    fn magnifier_squares_scale_with_zoom() {
        let mut scene = Scene::new();
        scene.pixel_magnifier(&[(0.0, 0.0, Rgba::WHITE)], 0.0, 0.0, 8.0, (0.0, 0.0));
        match &scene.shapes[0] {
            Shape::Rect { w, h, .. } => {
                assert!((w - 8.5).abs() < 0.01 && (h - 8.5).abs() < 0.01);
            }
            _ => panic!("expected a rect"),
        }
    }
}
