use valetudo_browser::{
    Dpi, EntityKind, EntityMetadata, Label, LayerMetadata, Overlay, Point, Rect, Transform,
    edit::{self, Drag, Handles, Shape, Tap},
    icons::{self, Platform, Source},
};

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
fn close(a: Point, b: Point) {
    assert!(a.distance(b) < 1e-9, "{a:?} differs from {b:?}");
}

#[test]
fn affine_composition_and_inversion() {
    let matrix = Transform::default()
        .translate(p(50., 70.))
        .rotate(std::f64::consts::FRAC_PI_2)
        .scale(2., 3.);
    close(matrix.apply(p(4., 5.)), p(35., 78.));
    close(matrix.inverse().unwrap().apply(p(35., 78.)), p(4., 5.));
    close(
        edit::drag_delta(matrix, p(35., 78.), p(32., 80.)).unwrap(),
        p(1., 1.),
    );
    close(matrix.tracked_scale(), p(2., 3.));
    assert!(Transform::default().scale(0., 5.).inverse().is_none());
    let skew = Transform([3., 2., 4., 5., 0., 0.]);
    close(skew.tracked_scale(), p(13f64.sqrt(), 41f64.sqrt()));
}

#[test]
fn pan_and_pinch_keep_original_map_anchor() {
    let matrix = Transform::default().translate(p(10., 20.)).scale(2., 2.);
    let anchor = p(14., 10.);
    let pan = matrix.pan(anchor, p(48., 40.)).unwrap();
    close(pan.apply(anchor), p(48., 40.));
    let zoom = pan
        .pinch(anchor, p(50., 45.), 1.5, Dpi::Device(2.))
        .unwrap();
    close(zoom.apply(anchor), p(50., 45.));
    close(zoom.tracked_scale(), p(3., 3.));
    close(
        zoom.zoom(p(50., 45.), 0.01, Dpi::Device(2.))
            .unwrap()
            .tracked_scale(),
        p(1., 1.),
    );
    assert_eq!(
        Dpi::Device(1.5).relative(p(1.5, 3.4), p(2.5, 2.4)),
        p(-1., 2.)
    );
}

#[test]
fn inclusive_box_and_oriented_line_endpoints() {
    let dpi = Dpi::Unscaled;
    let rect = dpi.hit_box(p(10., 12.), 4.);
    assert!(rect.contains(p(6., 16.)));
    assert!(!rect.contains(p(6., 16.01)));
    let line = [p(10., 10.), p(110., 110.)];
    assert!(edit::line_hit(line, p(65., 35.), dpi));
    assert!(!edit::line_hit(line, p(70., 30.), dpi));
    assert!(!edit::line_hit(line, p(9., 9.), dpi));
    assert!(edit::line_hit([line[1], line[0]], p(65., 35.), dpi));
    assert!(!dpi.obstacle_hit(p(0., 0.), 16., 5.99, p(0., 0.)));
    assert!(dpi.obstacle_hit(p(0., 0.), 16., 6., p(6., 6.)));
}

#[test]
fn client_handles_take_precedence_and_drag_in_map_units() {
    let dpi = Dpi::Unscaled;
    let view = Transform::default().scale(2., 2.);
    let handles = Handles {
        delete: p(22., 22.),
        resize: p(22., 22.),
        rotate: p(22., 22.),
    };
    let rect = Rect::new(p(55., 55.), p(5., 5.));
    let ramp = Shape::Ramp(rect.corners());
    assert_eq!(ramp.tap(view, dpi, p(10., 10.), Some(handles)), Tap::Delete);
    assert_eq!(ramp.tap(view, dpi, p(10., 10.), None), Tap::Body);
    assert_eq!(
        ramp.tap(view, dpi, p(110., 10.), Some(handles)),
        Tap::Handle
    );
    assert_eq!(
        ramp.drag_target(view, dpi, p(110., 10.), handles),
        Some(Drag::Rotate)
    );
    assert_eq!(
        ramp.drag_target(view, dpi, p(110., 110.), handles),
        Some(Drag::Resize)
    );
    assert_eq!(
        ramp.drag_target(view, dpi, p(60., 60.), handles),
        Some(Drag::Move)
    );
    assert_eq!(ramp.tap(view, dpi, p(5., 5.), Some(handles)), Tap::Outside);
    let rotated = ramp
        .drag(Drag::Rotate, view, p(110., 10.), p(110., 110.), 5.)
        .unwrap();
    let Shape::Ramp(points) = rotated.snap() else {
        panic!("expected ramp")
    };
    close(points[0], p(55., 5.));
    close(points[1], p(55., 55.));
    let resized = edit::resize_ramp(points, p(35., 4.));
    close(resized[2], p(35., 10.));
    let line = Shape::Line([p(1., 2.), p(4., 5.)]);
    assert_eq!(
        line.drag(Drag::Move, view, p(20., 20.), p(28., 18.), 5.),
        Some(Shape::Line([p(5., 1.), p(8., 4.)]))
    );
}

#[test]
fn zone_resize_constrains_each_axis_and_rounds_corners() {
    let mut rect = Rect::new(p(1.49, 2.49), p(10.51, 12.51));
    assert_eq!(rect.metres(5.), p(0.5, 0.55));
    let initial = rect;
    rect.resize(p(3., 15.), p(-7., 2.), 5.);
    assert_eq!(rect.max, p(10.51, 14.51));
    assert_eq!(
        edit::resize_restriction(initial.corners(), p(3., 15.), p(-7., 2.), 5.),
        rect.corners()
    );
    assert_eq!(
        Shape::Zone(rect).snap(),
        Shape::Zone(Rect::new(p(1., 2.), p(11., 15.)))
    );
}

#[test]
fn annotation_strokes_follow_direction() {
    let line = [p(1., 2.), p(1., 62.)];
    let grooves = edit::threshold_grooves(line, 9.);
    close(grooves[0][0], p(4.5, 2.));
    close(grooves[7][1], p(-2.5, 62.));
    let curtain = edit::curtain(line, 2., Dpi::Unscaled).collect::<Vec<_>>();
    close(curtain[0], line[0]);
    close(*curtain.last().unwrap(), line[1]);
    assert!(curtain[1].x < 1. && curtain[4].x > 1.);
}

#[test]
fn marker_anchors_rotation_and_mipmap_tiers() {
    let meta = EntityMetadata {
        angle: Some(90.),
        ..Default::default()
    };
    let robot = Overlay::Entity {
        kind: EntityKind::RobotPosition,
        points: vec![p(10., 10.)],
        metadata: &meta,
    };
    let view = Transform::default().scale(4.5, 4.5);
    let icon = robot.icon(view, Dpi::Unscaled, p(20., 20.)).unwrap();
    close(icon.transform.apply(p(0., 0.)), p(55., 35.));
    let room = LayerMetadata {
        name: Some("Dining room".into()),
        active: true,
        ..Default::default()
    };
    let label = Label {
        position: p(20., 20.),
        metadata: &room,
    };
    assert_eq!(label.display_name(2.).as_deref(), Some("Din..."));
    let view = Transform::default().scale(4., 4.);
    let icon = Overlay::Label(label)
        .icon(view, Dpi::Unscaled, p(12., 18.))
        .unwrap();
    close(icon.ordinal.unwrap(), p(80., 70.));
    close(icon.caption.unwrap(), p(80., 95.));
    close(icon.transform.apply(p(6., 12.)), p(80., 80.));
    let natural = p(10., 20.);
    assert_eq!(
        icons::source(natural, p(9., 18.), Platform::Desktop),
        Source::Raster(p(16., 32.))
    );
    assert_eq!(
        icons::source(natural, p(1200., 2400.), Platform::Mobile),
        Source::Raster(p(512., 1024.))
    );
    assert_eq!(
        icons::source(natural, p(1200., 2400.), Platform::Desktop),
        Source::Vector
    );
}

#[test]
fn fractional_robot_size_selects_tier_before_rounding_the_rotation_canvas() {
    let robot = Overlay::Entity {
        kind: EntityKind::RobotPosition,
        points: vec![p(210., 210.)],
        metadata: &EntityMetadata::default(),
    };
    // 390 CSS pixels at 2x, fitting the simulator's 600-pixel floor plus padding.
    let scale = 780. / 660.;
    let view = Transform::default().scale(scale, scale);
    let natural = p(32., 32.);
    let icon = robot.icon(view, Dpi::Device(2.), natural).unwrap();
    assert_eq!(icon.size, p(8., 8.));
    assert_eq!(
        icons::source(natural, icon.source_size, Platform::Mobile),
        Source::Raster(p(16., 16.))
    );
}
