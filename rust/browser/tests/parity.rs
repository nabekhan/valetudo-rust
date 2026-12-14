use serde::Deserialize;
use valetudo_browser::{Map, Material, Palette, Point, edit, path::PathStyle};

#[derive(Deserialize)]
struct Reference {
    route: Vec<f64>,
    simplified: Vec<(f64, bool, Vec<f64>)>,
    polygon: Vec<Point>,
    crossings: Vec<bool>,
    viewports: Vec<Viewport>,
    conversions: Vec<[Point; 3]>,
    rooms: Vec<valetudo_browser::Layer>,
    graphs: Vec<Graph>,
    map: Map,
    cases: Vec<(Material, Palette, Vec<String>, u32, u32)>,
    colors: Vec<usize>,
    labels: Vec<Point>,
    hits: Vec<(f64, f64, Option<String>)>,
    paths: [String; 2],
    lines: Vec<([f64; 4], [f64; 4])>,
    ramps: Vec<([f64; 8], [f64; 8])>,
}

fn reference() -> Reference {
    serde_json::from_str(include_str!("reference.json")).unwrap()
}

fn digest(bytes: &[u8]) -> u32 {
    bytes.iter().fold(2166136261, |h, &byte| {
        (h ^ u32::from(byte)).wrapping_mul(16777619)
    })
}

#[test]
fn process_layers() {
    let mut r = reference();
    for (material, palette, ids, rgba, lookup) in r.cases {
        for layer in &mut r.map.layers {
            layer.meta_data.material = material;
        }
        let map = r.map.clone().prepare().unwrap();
        let frame = map.render(palette, &ids).unwrap();
        assert_eq!(
            digest(&frame.rgba),
            rgba,
            "{material:?} {palette:?} {ids:?}"
        );
        assert_eq!(digest(&frame.lookup), lookup);
        assert_eq!(
            (frame.left, frame.top, frame.width, frame.height),
            (4, 2, 46, 22)
        );
    }
}

#[test]
fn segment_graph_labels_and_hit_testing() {
    let r = reference();
    let map = r.map.prepare().unwrap();
    let frame = map.render(Palette::Light, &[]).unwrap();
    for (layer, color) in map.layers().iter().zip(r.colors) {
        assert_eq!(
            map.segment_color(layer.meta_data.segment_id.as_deref().unwrap_or_default()),
            color
        );
    }
    assert_eq!(
        map.labels().map(|l| l.position).collect::<Vec<_>>(),
        r.labels
    );
    for (x, y, id) in r.hits {
        assert_eq!(
            frame.segment_at(Point::new(x, y)),
            id.as_deref(),
            "at {x},{y}"
        );
    }
}

#[test]
fn path_drawer() {
    let r = reference();
    let map = r.map.prepare().unwrap();
    for (palette, expected) in [Palette::Light, Palette::Dark].into_iter().zip(r.paths) {
        assert_eq!(map.path_svg(palette, PathStyle::Normal).unwrap(), expected);
    }
}

#[test]
fn client_structure_post_process() {
    fn check<const N: usize>(actual: [Point; N], expected: &[f64]) {
        for (p, e) in actual.iter().zip(expected.as_chunks::<2>().0.iter()) {
            assert!(
                (p.x - e[0]).abs() < 1e-10 && (p.y - e[1]).abs() < 1e-10,
                "{p:?} != {e:?}"
            );
        }
    }
    let r = reference();
    for (input, expected) in r.lines {
        check(
            edit::snap_line(std::array::from_fn(|i| {
                Point::new(input[2 * i], input[2 * i + 1])
            })),
            &expected,
        );
    }
    for (input, expected) in r.ramps {
        check(
            edit::snap_ramp(std::array::from_fn(|i| {
                Point::new(input[2 * i], input[2 * i + 1])
            })),
            &expected,
        );
    }
}

#[derive(Deserialize)]
struct Viewport {
    ratio: Option<f64>,
    frames: Vec<[f64; 4]>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Graph {
    pixel_size: f64,
    colors: Vec<usize>,
    hashes: [u32; 2],
}

#[test]
fn base_map_fit_scroll_and_dpi() {
    use valetudo_browser::Dpi;
    let r = reference();
    let map = r.map.prepare().unwrap();
    for v in r.viewports {
        let dpi = v.ratio.map_or(Dpi::Unscaled, Dpi::Device);
        let canvas = Point::new(dpi.pixels(450.), dpi.pixels(270.));
        let mut matrix = map.fit(canvas).unwrap();
        for [delta, scale, x, y] in v.frames {
            if delta != 0. {
                matrix = matrix.wheel(Point::new(132.3, 78.5), delta, dpi).unwrap();
            }
            for (actual, expected) in matrix.0.into_iter().zip([scale, 0., 0., scale, x, y]) {
                assert!(
                    (actual - expected).abs() < 1e-9,
                    "dpi {dpi:?} delta {delta} got {actual} expected {expected}"
                );
            }
        }
    }
}

#[test]
fn structure_manager_coordinate_conversions() {
    let r = reference();
    let map = r.map.prepare().unwrap();
    for [input, pixels, cm] in r.conversions {
        assert_eq!(map.cm_to_pixels(input), pixels);
        assert_eq!(map.pixels_to_cm(input), cm);
    }
}

#[test]
fn sampled_graph_and_fifth_color() {
    let mut r = reference();
    r.map.layers = r.rooms;
    for graph in r.graphs {
        r.map.pixel_size = graph.pixel_size;
        let map = r.map.clone().prepare().unwrap();
        let colors: Vec<_> = map
            .layers()
            .iter()
            .map(|l| map.segment_color(l.meta_data.segment_id.as_deref().unwrap()))
            .collect();
        assert_eq!(colors, graph.colors);
        for (palette, expected) in [Palette::Light, Palette::Dark]
            .into_iter()
            .zip(graph.hashes)
        {
            assert_eq!(digest(&map.render(palette, &[]).unwrap().rgba), expected);
        }
    }
}

#[test]
fn simplify_js_both_quality_modes() {
    use valetudo_browser::path::{self, Quality};
    let r = reference();
    let points = |coords: &[f64]| {
        coords
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| Point::new(x, y))
            .collect::<Vec<_>>()
    };
    let input = points(&r.route);
    for (tolerance, highest, expected) in r.simplified {
        let quality = if highest {
            Quality::Highest
        } else {
            Quality::Fast
        };
        assert_eq!(
            path::simplify(&input, tolerance, quality),
            points(&expected),
            "{quality:?} {tolerance}"
        );
    }
}

#[test]
fn ramp_polygon_edges_and_interior() {
    let r = reference();
    let mut hits = Vec::new();
    for y in 0..=13 {
        for x in -3..=10 {
            hits.push(edit::polygon_hit(
                &r.polygon,
                Point::new(f64::from(x), f64::from(y)),
            ));
        }
    }
    assert_eq!(hits, r.crossings);
}
