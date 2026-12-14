use serde::Deserialize;
use valetudo_browser::{
    EntityKind, Map, MapError, Overlay, Palette, Point, Rgb, Selection, Transform, View,
    edit::Shape,
    path::{self, PathStyle, Quality},
};

fn sample() -> Map {
    #[derive(Deserialize)]
    struct Snapshot {
        map: Map,
    }
    serde_json::from_str::<Snapshot>(include_str!("reference.json"))
        .unwrap()
        .map
}

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

#[test]
fn preprocessing_respects_version_and_explicit_pixels() {
    let mut map = sample();
    map.layers[0].pixels = vec![12, 10];
    let prepared = map.clone().prepare().unwrap();
    assert_eq!(prepared.layers()[0].pixels, [12, 10]);
    assert!(prepared.layers()[0].compressed_pixels.is_some());
    let left = &prepared.layers()[1];
    assert!(left.compressed_pixels.is_none());
    assert_eq!(left.pairs().count(), 120);
    assert_eq!(left.pairs().nth(8), Some((4, 9)));
    assert_eq!(prepared.canvas_size(), p(102., 102.));
    map.meta_data.version = 1;
    assert!(map.prepare().unwrap().layers()[1].pixels.is_empty());
}

#[test]
fn malformed_inputs_fail_before_rendering() {
    let invalid = |modify: fn(&mut Map), error| {
        let mut m = sample();
        modify(&mut m);
        assert_eq!(m.prepare().err(), Some(error));
    };
    invalid(
        |m| m.layers[0].compressed_pixels = Some(vec![1, 2]),
        MapError::IncompleteRun,
    );
    invalid(|m| m.layers[0].pixels = vec![12], MapError::IncompletePoint);
    invalid(
        |m| m.layers[0].pixels = vec![13, 10],
        MapError::InvalidBounds,
    );
    invalid(
        |m| m.layers[0].compressed_pixels = Some(vec![u32::MAX, 10, 2]),
        MapError::InvalidBounds,
    );
    invalid(
        |m| m.layers[0].dimensions.y.max = u32::MAX,
        MapError::TooLarge,
    );
    invalid(
        |m| {
            m.layers[0].dimensions.x.max = u32::MAX;
            m.layers[0].compressed_pixels = Some(vec![12, 10, 100_000_000]);
        },
        MapError::TooLarge,
    );
    invalid(
        |m| m.entities[0].points = vec![1.],
        MapError::IncompletePoint,
    );
    invalid(
        |m| m.entities[2].kind = EntityKind::Ramp,
        MapError::IncompletePoint,
    );
    invalid(|m| m.pixel_size = 0., MapError::InvalidSize);
}

#[test]
fn empty_snapshot_is_safe() {
    let mut data = sample();
    data.layers.clear();
    data.entities.clear();
    let map = data.prepare().unwrap();
    let frame = map.render(Palette::Light, &[]).unwrap();
    assert!(frame.rgba.is_empty());
    assert_eq!(frame.segment_at(p(0., 0.)), None);
    assert_eq!(map.fit(p(20., 20.)), None);
    assert_eq!(map.path_svg(Palette::Dark, PathStyle::Normal), None);
}

#[test]
fn opaque_room_ids_and_clamped_lookup() {
    let mut data = sample();
    let mut layer = data.layers[1].clone();
    layer.pixels = vec![5, 8];
    data.layers = (1..=256)
        .map(|i| {
            layer.meta_data.segment_id = Some(format!("room-{i}"));
            layer.clone()
        })
        .collect();
    data.pixel_size = 35.;
    let frame = data.prepare().unwrap().render(Palette::Light, &[]).unwrap();
    assert_eq!(frame.ids.len(), 256);
    assert_eq!(frame.segment_at(p(5., 8.)), Some("room-255"));
    assert_eq!(frame.segment_at(p(f64::NAN, 8.)), None);
    assert_eq!(frame.segment_at(p(4., 8.)), None);
    assert_eq!(&frame.rgba[..4], &[0; 4]);
}

#[test]
fn stable_overlay_order_and_editor_filters() {
    use EntityKind::*;
    let mut data = sample();
    data.entities = serde_json::from_str(
        r#"[
        {"type":"robot_position","points":[14,21],"metaData":{"angle":45}},
        {"type":"no_mop_area","points":[0,0,10,0,10,10,0,10]},
        {"type":"virtual_wall","points":[1,2,15,16]},
        {"type":"charger_location","points":[5,6]},
        {"type":"carpet","points":[0,0,11,0,12,15,10,15,1,13]},
        {"type":"ramp","points":[1,1,21,1,21,19,1,19]},
        {"type":"go_to_target","points":[101,32]},
        {"type":"obstacle","points":[25,35]},
        {"type":"future_entity","points":[]}
    ]"#,
    )
    .unwrap();
    let map = data.prepare().unwrap();
    let kinds = |view| {
        map.overlays(view)
            .into_iter()
            .map(|o| match o {
                Overlay::Label(_) => None,
                Overlay::Entity { kind, .. } => Some(kind),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds(View::Live),
        [
            Some(Carpet),
            Some(NoMopArea),
            Some(VirtualWall),
            Some(Ramp),
            Some(Obstacle),
            None,
            None,
            None,
            None,
            Some(GoToTarget),
            Some(ChargerLocation),
            Some(RobotPosition)
        ]
    );
    assert_eq!(kinds(View::Coverage).len(), 8);
    assert_eq!(
        kinds(View::Restrictions),
        [Some(Carpet), Some(ChargerLocation)]
    );
    assert_eq!(kinds(View::Segments).len(), 6);
    assert_eq!(
        map.editable(View::Restrictions).nth(1),
        Some((VirtualWall, Shape::Line([p(0., 0.), p(3., 3.)])))
    );
    assert!(matches!(
        map.editable(View::Annotations).next(),
        Some((Ramp, Shape::Ramp(_)))
    ));
    let live = map.overlays(View::Live);
    let Overlay::Entity { points, .. } = &live[0] else {
        panic!("carpet missing")
    };
    assert_eq!(points.len(), 5);
    assert_eq!(points[4], p(0., 2.));
}

#[test]
fn room_order_survives_redraw_and_editor_limits() {
    let mut data = sample();
    let map = data.clone().prepare().unwrap();
    let frame = map.render(Palette::Dark, &[]).unwrap();
    let matrix = Transform::default().translate(p(20., 5.)).scale(3., 3.);
    let mut selected = Selection::default();
    let tap = |s: &mut Selection, pt, view| s.tap(&frame, matrix, matrix.apply(pt), view);
    assert!(tap(&mut selected, p(45., 9.), View::Segments));
    assert!(tap(&mut selected, p(6., 9.), View::Segments));
    assert!(!tap(&mut selected, p(25., 10.), View::Segments));
    assert!(!tap(&mut selected, p(12., 10.), View::Live));
    assert!(tap(&mut selected, p(25., 10.), View::Live));
    assert_eq!(selected.ids(), ["right", "left", "middle"]);
    assert_eq!(selected.ordinal("left").as_deref(), Some("II"));
    assert!(tap(&mut selected, p(6., 9.), View::Segments));
    assert_eq!(selected.ids(), ["right", "middle"]);
    data.layers.reverse();
    data.layers
        .retain(|l| l.meta_data.segment_id.as_deref() != Some("right"));
    selected.reconcile(&data.prepare().unwrap());
    assert_eq!(selected.ids(), ["middle"]);
    assert_eq!(selected.ordinal("middle").as_deref(), Some("I"));
}

#[test]
fn coverage_and_restriction_passes_exclude_predictions() {
    let map = sample().prepare().unwrap();
    for (style, width, opacity) in [
        (PathStyle::Coverage, "5", "1"),
        (PathStyle::Restrictions, "0.5", "0.5"),
    ] {
        let svg = map.path_svg(Palette::Dark, style).unwrap();
        assert!(!svg.contains("dasharray"));
        assert!(svg.contains(&format!(
            "stroke-width=\"{width}\" stroke-opacity=\"{opacity}\""
        )));
    }
    let url = map
        .path_data_url(Palette::Light, PathStyle::Normal)
        .unwrap();
    assert!(url.starts_with("data:image/svg+xml;charset=utf-8,%3Csvg%20"));
    assert!(url.contains("%23ffffff"));
    assert!(url.ends_with("%3C%2Fsvg%3E"));
}

#[test]
fn radial_prefilter_compares_adjacent_original_points() {
    let points = [p(0., 0.), p(0., 0.6), p(0., 1.2), p(0., 1.8), p(2., 1.8)];
    assert_eq!(
        path::simplify(&points, 0.8, Quality::Fast),
        [points[0], points[4]]
    );
    assert_eq!(
        path::simplify(&points, 0.8, Quality::Highest),
        [points[0], points[3], points[4]]
    );
    assert_eq!(
        path::simplify(&[points[0]; 4], 1., Quality::Fast),
        [points[0]; 2]
    );
}

#[test]
fn brightness_rounds_and_saturates() {
    assert_eq!(Rgb(1, 51, 254).brightness(50.), Rgb(2, 77, 255));
    assert_eq!(Rgb(255, 77, 1).brightness(-200.), Rgb(0, 0, 0));
}

#[test]
fn route_stacking_matches_view() {
    assert_eq!(
        View::Coverage.path_styles(),
        [PathStyle::Coverage, PathStyle::Normal]
    );
    assert_eq!(View::Restrictions.path_styles(), [PathStyle::Restrictions]);
    assert!(View::Segments.path_styles().is_empty());
    assert_eq!(View::Live.path_styles(), [PathStyle::Normal]);
}
