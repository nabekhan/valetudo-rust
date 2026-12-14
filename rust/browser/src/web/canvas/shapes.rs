//! Geometry is projected first so stroke widths stay constant as the map zooms.
use super::{Context, offscreen};
use crate::{
    Dpi, EntityKind, Point, Transform,
    edit::{self, Shape},
    editor::{Client, Tool},
};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::CanvasPattern;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    Map,
    Inactive,
    Active,
}

fn dash(ctx: &Context, dpi: Dpi, length: f64, gap: f64) -> Result<(), JsValue> {
    ctx.set_line_dash(&js_sys::Array::of2(
        &dpi.pixels(length).into(),
        &dpi.pixels(gap).into(),
    ))
}

pub(super) struct Brushes {
    dpi: Dpi,
    carpet: Option<CanvasPattern>,
}

impl Brushes {
    pub fn new(dpi: Dpi) -> Self {
        Self { dpi, carpet: None }
    }

    pub fn client(
        &mut self,
        ctx: &Context,
        t: Transform,
        c: &Client,
        pixel_size: f64,
    ) -> Result<(), JsValue> {
        let dpi = self.dpi;
        let style = if c.active {
            Style::Active
        } else {
            Style::Inactive
        };
        let (kind, points): (_, &[Point]) = match (c.tool, &c.shape) {
            (Tool::Zone, Shape::Zone(r)) => {
                let a = t.apply(r.min);
                let size = t.apply(r.max) - a;
                ctx.save();
                if c.active {
                    dash(ctx, dpi, 15., 5.)?;
                }
                ctx.set_stroke_style_str("rgba(0,0,0,0.8)");
                ctx.set_line_width(dpi.pixels(2.) * 2.);
                ctx.stroke_rect(a.x, a.y, size.x, size.y);
                if !c.active {
                    ctx.set_fill_style_str("rgba(255,255,255,0.4)");
                    ctx.fill_rect(a.x, a.y, size.x, size.y);
                }
                ctx.set_line_width(dpi.pixels(2.));
                ctx.set_stroke_style_str("white");
                ctx.stroke_rect(a.x, a.y, size.x, size.y);
                ctx.restore();
                let scale = t.tracked_scale().x;
                let font = 4. * scale;
                if font >= 20. {
                    let m = r.metres(pixel_size);
                    let label = format!("{:.2} x {:.2}m", m.x, m.y);
                    let x =
                        a.x + dpi.control_size(Point::new(32., 32.), scale).x / 2. + dpi.pixels(5.);
                    let y = a.y - dpi.pixels(8.);
                    ctx.set_text_align("start");
                    ctx.set_fill_style_str("white");
                    ctx.set_stroke_style_str("rgb(18,18,18)");
                    ctx.set_font(&format!(
                        r#"{font}px "IBM Plex Sans", "Helvetica", sans-serif"#
                    ));
                    ctx.set_line_width(dpi.pixels(3.));
                    ctx.stroke_text(&label, x, y)?;
                    ctx.set_line_width(dpi.pixels(1.));
                    ctx.fill_text(&label, x, y)?;
                }
                return Ok(());
            }
            (Tool::Cut, Shape::Line([a, b])) => {
                let (a, b) = (t.apply(*a), t.apply(*b));
                if c.active {
                    dash(ctx, dpi, 15., 10.)?
                }
                ctx.set_line_cap("round");
                ctx.begin_path();
                ctx.move_to(a.x, a.y);
                ctx.line_to(b.x, b.y);
                outline(ctx, dpi);
                stroke(ctx, "white", dpi.pixels(5.));
                return Ok(());
            }
            (Tool::Wall, Shape::Line(l)) => (EntityKind::VirtualWall, l),
            (Tool::NoGo, Shape::Restriction(r)) => (EntityKind::NoGoArea, r),
            (Tool::NoMop, Shape::Restriction(r)) => (EntityKind::NoMopArea, r),
            (Tool::Ramp, Shape::Ramp(r)) => (EntityKind::Ramp, r),
            (Tool::Threshold, Shape::Line(l)) => (EntityKind::Threshold, l),
            (Tool::Curtain, Shape::Line(l)) => (EntityKind::Curtain, l),
            _ => return Err("Invalid editable geometry".into()),
        };
        self.draw(ctx, t, kind, points, style)
    }

    pub fn draw(
        &mut self,
        ctx: &Context,
        transform: Transform,
        kind: EntityKind,
        points: &[Point],
        style: Style,
    ) -> Result<(), JsValue> {
        use EntityKind::*;
        let editor = style != Style::Map;
        let active = style == Style::Active;
        if points.len() < 2 {
            return Ok(());
        }
        let dpi = self.dpi;
        let scale = transform.tracked_scale().x;
        let a = transform.apply(points[0]);
        let b = transform.apply(points[1]);
        ctx.begin_path();
        ctx.move_to(a.x, a.y);
        for p in &points[1..] {
            let screen = transform.apply(*p);
            ctx.line_to(screen.x, screen.y);
        }
        if points.len() >= 3 {
            ctx.close_path();
        }
        match kind {
            Carpet if points.len() >= 3 => {
                if self.carpet.is_none() {
                    self.carpet = carpet_pattern(ctx, dpi)?;
                }
                if let Some(pattern) = &self.carpet {
                    let matrix = web_sys::DomMatrix::new()?;
                    matrix.set_e(transform.0[4]);
                    matrix.set_f(transform.0[5]);
                    // web-sys names the DOMMatrix alias SVGMatrix for this call.
                    pattern.set_transform(matrix.unchecked_ref());
                    ctx.set_fill_style_canvas_pattern(pattern);
                    ctx.fill();
                }
            }
            Threshold | Curtain => {
                ctx.translate(a.x, a.y)?;
                ctx.rotate((b - a).angle())?;
                if kind == Threshold {
                    threshold(ctx, dpi, a.distance(b), scale, editor);
                } else {
                    curtain(ctx, dpi, a.distance(b), scale);
                }
            }
            VirtualWall => {
                if active {
                    dash(ctx, dpi, 15., 5.)?;
                }
                ctx.set_line_cap("round");
                if editor {
                    outline(ctx, dpi);
                    stroke(ctx, "rgb(239,68,68)", dpi.pixels(5.));
                } else {
                    stroke(ctx, "rgba(239,68,68,0.75)", dpi.pixels(5.));
                }
            }
            Ramp => {
                ctx.set_line_cap("round");
                ctx.set_line_join("round");
                if editor {
                    stroke(ctx, "rgba(0,0,0,0.6)", dpi.pixels(7.));
                } else {
                    ctx.set_line_dash(&js_sys::Array::of2(
                        &dpi.pixels(4.).into(),
                        &dpi.pixels(3.).into(),
                    ))?;
                }
                if active {
                    dash(ctx, dpi, 8., 6.)?;
                }
                ctx.set_fill_style_str(if active {
                    "rgba(6,182,212,0.15)"
                } else {
                    "rgba(6,182,212,0.1)"
                });
                ctx.fill();
                stroke(
                    ctx,
                    if active {
                        "rgb(6,182,212)"
                    } else {
                        "rgba(6,182,212,0.7)"
                    },
                    dpi.pixels(if editor { 5. } else { 2. }),
                );
                if editor {
                    ctx.set_line_dash(&js_sys::Array::new())?;
                    arrows(ctx, dpi, scale, a, b, transform.apply(points[3]));
                }
            }
            NoGoArea | NoMopArea if editor => {
                if active {
                    dash(ctx, dpi, 8., 6.)?;
                }
                ctx.set_line_cap("round");
                outline(ctx, dpi);
                let (edge, fill) = if kind == NoGoArea {
                    ("rgb(239,68,68)", "rgba(239,68,68,0.4)")
                } else {
                    ("rgb(217,70,239)", "rgba(217,70,239,0.4)")
                };
                ctx.set_fill_style_str(fill);
                ctx.fill();
                stroke(ctx, edge, dpi.pixels(5.));
            }
            NoGoArea | NoMopArea | ActiveZone => {
                let (edge, fill) = match kind {
                    NoGoArea => ("rgba(239,68,68,0.75)", "rgba(239,68,68,0.15)"),
                    NoMopArea => ("rgba(217,70,239,0.6)", "rgba(217,70,239,0.15)"),
                    _ => ("rgb(53,145,26)", "rgba(107,244,66,0.3)"),
                };
                stroke(ctx, edge, dpi.pixels(2.));
                ctx.set_fill_style_str(fill);
                ctx.fill();
            }
            _ => {}
        }
        Ok(())
    }
}

fn stroke(ctx: &Context, color: &str, width: f64) {
    ctx.set_stroke_style_str(color);
    ctx.set_line_width(width);
    ctx.stroke();
}

fn outline(ctx: &Context, dpi: Dpi) {
    stroke(ctx, "rgba(0,0,0,0.8)", dpi.pixels(5.) + dpi.pixels(2.));
}

fn carpet_pattern(ctx: &Context, dpi: Dpi) -> Result<Option<CanvasPattern>, JsValue> {
    // CarpetMapStructure retains the first tile across maps and DPR changes.
    thread_local! {
        static TILE: std::cell::OnceCell<web_sys::HtmlCanvasElement> = const { std::cell::OnceCell::new() };
    }
    if let Some(tile) = TILE.with(|t| t.get().cloned()) {
        return ctx.create_pattern_with_html_canvas_element(&tile, "repeat");
    }
    let size = dpi.pixels(10.).max(1.);
    let tile = offscreen(size as u32, size as u32)?;
    tile.begin_path();
    let mut i = -size;
    while i < size * 2. {
        tile.move_to(i, -size);
        tile.line_to(i + size, size * 2.);
        tile.move_to(-size, i + size);
        tile.line_to(size * 2., i - size);
        i += 4.;
    }
    stroke(&tile, "rgba(0,0,0,0.25)", 1.);
    let canvas = tile.canvas().ok_or("No carpet canvas")?;
    TILE.with(|t| {
        let _ = t.set(canvas.clone());
    });
    ctx.create_pattern_with_html_canvas_element(&canvas, "repeat")
}

fn threshold(ctx: &Context, dpi: Dpi, length: f64, width: f64, editor: bool) {
    let top = -width / 2.;
    ctx.set_fill_style_str(if editor {
        "rgba(16,185,129,0.6)"
    } else {
        "rgba(16,185,129,0.15)"
    });
    ctx.fill_rect(0., top, length, width);
    ctx.begin_path();
    for [a, b] in edit::threshold_grooves([Point::default(), Point::new(length, 0.)], width) {
        ctx.move_to(a.x, a.y);
        ctx.line_to(b.x, b.y);
    }
    stroke(
        ctx,
        if editor {
            "rgba(16,185,129,0.9)"
        } else {
            "rgba(16,185,129,0.5)"
        },
        dpi.pixels(0.5).max(0.5),
    );
    ctx.set_line_width(dpi.pixels(1.));
    ctx.set_stroke_style_str("rgb(16,185,129)");
    ctx.stroke_rect(0., top, length, width);
}

fn curtain(ctx: &Context, dpi: Dpi, length: f64, scale: f64) {
    ctx.set_line_cap("round");
    ctx.set_line_join("round");
    ctx.begin_path();
    ctx.move_to(0., 0.);
    // The axis transform is already on the context. Bound work on malformed lengths.
    for p in edit::curtain([Point::default(), Point::new(length, 0.)], scale, dpi).take(1_000_000) {
        ctx.line_to(p.x, p.y);
    }
    stroke(ctx, "rgba(0,0,0,0.6)", dpi.pixels(5.));
    stroke(ctx, "rgb(6,182,212)", dpi.pixels(3.));
}

fn arrows(ctx: &Context, dpi: Dpi, scale: f64, a: Point, b: Point, d: Point) {
    let width = a.distance(b);
    let height = a.distance(d);
    if width == 0. || height == 0. {
        return;
    }
    let h = (width * 0.75).min(50. * scale) * 0.5;
    let side = (b - a) / width * h;
    let direction = (d - a) / height;
    let spacing = h * 1.4;
    ctx.clip();
    ctx.set_line_width(dpi.pixels(3.));
    for i in 0..=(height / spacing).ceil().min(100_000.) as u32 {
        let center = (a + b) / 2. + direction * (h * 0.75 + f64::from(i) * spacing);
        let base = center + direction * (h / 2.);
        let tip = center - direction * (h / 2.);
        let left = base - side;
        let right = base + side;
        ctx.begin_path();
        ctx.move_to(left.x, left.y);
        ctx.line_to(tip.x, tip.y);
        ctx.line_to(right.x, right.y);
        ctx.stroke();
    }
}
