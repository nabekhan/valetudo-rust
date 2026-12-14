//! Decoded SVGs, per-icon mipmaps and screen-space captions.
use super::{Context, decode, offscreen, set_transform};
use crate::{
    Dpi, EntityKind, Overlay, Point, Selection, Transform,
    icons::{self, Platform, Source},
};
use std::collections::HashMap;
use wasm_bindgen::JsValue;
use web_sys::{HtmlCanvasElement, HtmlImageElement};

#[derive(Debug, Clone, Copy, Eq, Hash, PartialEq)]
enum Marker {
    Robot,
    Charger,
    Target,
    Obstacle,
    Room,
    Selected,
    Destination,
    Delete,
    Move,
    Scale,
    Rotate,
}

macro_rules! svg {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../frontend/src/map/structures/icons/",
            $name,
            ".svg"
        ))
    };
}

struct Sprite {
    image: HtmlImageElement,
    tiers: HashMap<u32, HtmlCanvasElement>,
}
impl Sprite {
    fn size(&self) -> Point {
        Point::new(
            self.image.natural_width().into(),
            self.image.natural_height().into(),
        )
    }

    fn paint(
        &mut self,
        ctx: &Context,
        at: Point,
        size: Point,
        platform: Platform,
    ) -> Result<(), JsValue> {
        self.paint_source(ctx, at, size, icons::source(self.size(), size, platform))
    }

    fn paint_source(
        &mut self,
        ctx: &Context,
        at: Point,
        size: Point,
        source: Source,
    ) -> Result<(), JsValue> {
        let Source::Raster(tier) = source else {
            return ctx.draw_image_with_html_image_element_and_dw_and_dh(
                &self.image,
                at.x,
                at.y,
                size.x,
                size.y,
            );
        };
        let key = tier.x.max(tier.y) as u32;
        if let std::collections::hash_map::Entry::Vacant(entry) = self.tiers.entry(key) {
            let scaled = offscreen(tier.x as u32, tier.y as u32)?;
            scaled.set_image_smoothing_enabled(true);
            js_sys::Reflect::set(&scaled, &"imageSmoothingQuality".into(), &"high".into())?;
            scaled.draw_image_with_html_image_element_and_dw_and_dh(
                &self.image,
                0.,
                0.,
                tier.x,
                tier.y,
            )?;
            entry.insert(scaled.canvas().ok_or("No sprite canvas")?);
        }
        ctx.draw_image_with_html_canvas_element_and_dw_and_dh(
            &self.tiers[&key],
            at.x,
            at.y,
            size.x,
            size.y,
        )
    }
}

pub(super) struct Markers {
    sprites: HashMap<Marker, Sprite>,
    platform: Platform,
}

impl Markers {
    pub async fn load(platform: Platform) -> Result<Self, JsValue> {
        use Marker::*;
        let sources = [
            (Robot, svg!("robot")),
            (Charger, svg!("charger")),
            (Target, svg!("marker_active")),
            (Obstacle, svg!("obstacle")),
            (Room, svg!("segment")),
            (Selected, svg!("segment_selected")),
            (Destination, svg!("marker")),
            (Delete, svg!("delete_zone")),
            (Move, svg!("move_zone")),
            (Scale, svg!("scale_zone")),
            (Rotate, svg!("rotate_zone")),
        ];
        let sprites =
            futures_util::future::try_join_all(sources.into_iter().map(|(key, svg)| async move {
                let encoded = String::from(js_sys::encode_uri_component(svg));
                let image = decode(&format!("data:image/svg+xml;charset=utf-8,{encoded}")).await?;
                Ok::<_, JsValue>((
                    key,
                    Sprite {
                        image,
                        tiers: HashMap::new(),
                    },
                ))
            }))
            .await?
            .into_iter()
            .collect();
        Ok(Self { sprites, platform })
    }

    pub fn destination(
        &mut self,
        ctx: &Context,
        t: Transform,
        dpi: Dpi,
        target: Point,
    ) -> Result<(), JsValue> {
        let sprite = self
            .sprites
            .get_mut(&Marker::Destination)
            .ok_or("Missing destination icon")?;
        let scale = t.tracked_scale().x;
        let size = sprite.size();
        let size = Point::new(dpi.pixels(size.x), dpi.pixels(size.y)) / (dpi.pixels(7.) / scale);
        sprite.paint(
            ctx,
            t.apply(target) - Point::new(size.x / 2., size.y),
            size,
            self.platform,
        )
    }

    pub fn handles(
        &mut self,
        ctx: &Context,
        t: Transform,
        dpi: Dpi,
        shape: crate::edit::Shape,
    ) -> Result<(), JsValue> {
        use crate::edit::Shape;
        let mut paint = |key, at: Point, angle: Option<f64>| {
            let sprite = self.sprites.get_mut(&key).ok_or("Missing handle")?;
            let size = dpi.control_size(sprite.size(), t.tracked_scale().x);
            if let Some(angle) = angle {
                ctx.save();
                ctx.translate(at.x, at.y)?;
                ctx.rotate(angle)?;
                let result = sprite.paint(ctx, size / -2., size, self.platform);
                ctx.restore();
                result
            } else {
                sprite.paint(ctx, at - size / 2., size, self.platform)
            }
        };
        match shape {
            Shape::Line([a, b]) => {
                let (a, b) = (t.apply(a), t.apply(b));
                let angle = Some((b - a).angle());
                paint(Marker::Delete, a, angle)?;
                paint(Marker::Move, b, angle)
            }
            Shape::Ramp([a, b, c, _]) => {
                let (a, b, c) = (t.apply(a), t.apply(b), t.apply(c));
                let angle = Some((b - a).angle());
                paint(Marker::Delete, a, angle)?;
                paint(Marker::Rotate, b, angle)?;
                paint(Marker::Scale, c, angle)
            }
            Shape::Restriction([a, _, b, _]) | Shape::Zone(crate::Rect { min: a, max: b }) => {
                paint(Marker::Delete, t.apply(a), None)?;
                paint(Marker::Scale, t.apply(b), None)
            }
        }
    }

    pub fn obstacle_width(&self) -> f64 {
        self.sprites[&Marker::Obstacle].size().x
    }

    pub fn draw(
        &mut self,
        ctx: &Context,
        overlay: &Overlay<'_>,
        transform: Transform,
        dpi: Dpi,
        selection: &Selection,
        ordered: bool,
    ) -> Result<(), JsValue> {
        let key = match overlay {
            Overlay::Label(label) => {
                if label
                    .metadata
                    .segment_id
                    .as_ref()
                    .is_some_and(|id| selection.ids().contains(id))
                {
                    Marker::Selected
                } else {
                    Marker::Room
                }
            }
            Overlay::Entity { kind, .. } => match kind {
                EntityKind::ChargerLocation => Marker::Charger,
                EntityKind::GoToTarget => Marker::Target,
                EntityKind::Obstacle => Marker::Obstacle,
                EntityKind::RobotPosition => Marker::Robot,
                _ => return Ok(()),
            },
        };
        let sprite = self.sprites.get_mut(&key).ok_or("Unknown map marker")?;
        let Some(icon) = overlay.icon(transform, dpi, sprite.size()) else {
            return Ok(());
        };
        let size = icon.size;
        if key == Marker::Robot && size.x.max(size.y) <= 4096. {
            // Rotate into a local bitmap before compositing, just like RobotPositionMapStructure.
            let rotated = offscreen(size.x as u32, size.y as u32)?;
            let center = icon.transform.apply(size / 2.);
            let local = Transform::default()
                .translate(size / 2. - center)
                .multiply(icon.transform);
            set_transform(&rotated, local)?;
            let source = icons::source(sprite.size(), icon.source_size, self.platform);
            sprite.paint_source(&rotated, Point::default(), size, source)?;
            let at = center - size / 2.;
            ctx.draw_image_with_html_canvas_element(
                &rotated.canvas().ok_or("No robot canvas")?,
                at.x,
                at.y,
            )?;
        } else if let Overlay::Label(label) = overlay {
            // Keep the fractional image destination separate from the transform.
            // Canvas rounds these differently when sampling the mipmap.
            let pos = transform.apply(label.position);
            ctx.translate(pos.x, pos.y)?;
            if label.metadata.active {
                ctx.rotate(std::f64::consts::PI)?;
            }
            sprite.paint(
                ctx,
                Point::new(-size.x / 2., -size.y / 3. * 2.),
                size,
                self.platform,
            )?;
            ctx.reset_transform()?;
        } else if key == Marker::Robot {
            set_transform(ctx, icon.transform)?;
            sprite.paint(ctx, Point::default(), size, self.platform)?;
            ctx.reset_transform()?;
        } else {
            sprite.paint(
                ctx,
                icon.transform.apply(Point::default()),
                size,
                self.platform,
            )?;
        }
        let scale = transform.tracked_scale().x;
        if let Some(at) = icon.caption {
            match overlay {
                Overlay::Label(label) => {
                    let id = label.metadata.segment_id.as_deref().unwrap_or_default();
                    if ordered
                        && let Some(index) = selection.ordinal(id)
                        && let Some(pos) = icon.ordinal
                    {
                        ctx.set_text_align("center");
                        ctx.set_text_baseline("bottom");
                        font(ctx, 5. * scale);
                        ctx.set_line_width(dpi.pixels(2.5));
                        ctx.set_stroke_style_str("rgb(18,18,18)");
                        ctx.stroke_text(&index, pos.x, pos.y)?;
                        ctx.set_fill_style_str("white");
                        ctx.fill_text(&index, pos.x, pos.y)?;
                    }
                    let mut lines = Vec::with_capacity(2);
                    if let Some(name) = label.display_name(scale) {
                        lines.push((name, 2.75 * scale));
                    }
                    if scale >= dpi.pixels(11.) {
                        let area = String::from(
                            js_sys::Number::from(label.metadata.area / 10000.).to_precision(2)?,
                        );
                        lines.push((format!("{area} m² (id={id})"), 2.75 * scale - 5.));
                    }
                    pill(ctx, at, &lines)?;
                }
                Overlay::Entity { metadata, .. } => {
                    if let Some(text) = &metadata.label {
                        pill(ctx, at, &[(text.clone(), 0.8 * scale)])?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn font(ctx: &Context, size: f64) {
    ctx.set_font(&format!(
        r#"{size}px "IBM Plex Sans", "Helvetica", sans-serif"#
    ));
}

fn pill(ctx: &Context, at: Point, lines: &[(String, f64)]) -> Result<(), JsValue> {
    let Some(&(_, base)) = lines.first() else {
        return Ok(());
    };
    let gap = base * 0.15;
    let mut width = 0_f64;
    let mut height = base * 0.6 - gap;
    for (text, size) in lines {
        font(ctx, *size);
        width = width.max(ctx.measure_text(text)?.width());
        height += size + gap;
    }
    width += base * 1.2;
    ctx.set_fill_style_str("rgba(0,0,0,0.5)");
    ctx.begin_path();
    ctx.round_rect_with_f64(at.x - width / 2., at.y, width, height, height * 0.2)?;
    ctx.fill();
    ctx.set_fill_style_str("white");
    ctx.set_text_align("center");
    ctx.set_text_baseline("top");
    let mut y = at.y + base * 0.3;
    for (text, size) in lines {
        font(ctx, *size);
        ctx.fill_text(text, at.x, y)?;
        y += size + gap;
    }
    Ok(())
}
