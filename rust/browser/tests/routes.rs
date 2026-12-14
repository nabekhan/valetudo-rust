//! Compare the route table with the original menu without importing application code.
use valetudo_browser::shell::{PAGES, route};

#[test]
fn every_original_route_has_the_same_title_parent_and_drawer_order() {
    let source = include_str!("../../../frontend/src/components/ValetudoAppBar.tsx");
    let menu = source
        .split_once("const menuTree:")
        .unwrap()
        .1
        .split_once("];")
        .unwrap()
        .0;
    let mut drawer = Vec::new();
    let mut count = 0;
    for entry in menu.split("kind: ").skip(1) {
        let property = |name: &str| {
            entry
                .split_once(&format!("{name}: \""))
                .and_then(|(_, rest)| rest.split_once('"'))
                .map(|x| x.0)
        };
        if let Some(path) = property("route") {
            count += 1;
            let page = route(path);
            assert_eq!(page.path, path);
            assert_eq!(page.title, property("title").unwrap());
            assert_eq!(page.parent(), property("parentRoute"));
            if let Some(label) = property("menuText") {
                assert_eq!(
                    label,
                    page.title.strip_suffix(" Options").unwrap_or(page.title)
                );
                drawer.push(path);
            }
        }
    }
    assert_eq!(count, PAGES.len());
    assert_eq!(
        drawer,
        PAGES
            .iter()
            .filter(|p| p.parent().is_none())
            .map(|p| p.path)
            .collect::<Vec<_>>()
    );
}

#[test]
fn every_page_has_a_bundled_icon() {
    let sprite = include_str!("../web/icons.svg");
    for page in PAGES {
        assert!(
            sprite.contains(&format!("id=\"{}\"", page.icon)),
            "missing {}",
            page.icon
        );
    }
}

#[test]
fn nested_router_leaves_match_the_browser_in_both_directions() {
    use std::collections::BTreeSet;
    let routers = [
        ("", include_str!("../../../frontend/src/AppRouter.tsx")),
        (
            "/robot",
            include_str!("../../../frontend/src/robot/RobotRouter.tsx"),
        ),
        (
            "/valetudo",
            include_str!("../../../frontend/src/valetudo/ValetudoRouter.tsx"),
        ),
        (
            "/options",
            include_str!("../../../frontend/src/options/OptionsRouter.tsx"),
        ),
        (
            "/options/robot",
            include_str!("../../../frontend/src/options/RobotOptionsRouter.tsx"),
        ),
        (
            "/options/connectivity",
            include_str!("../../../frontend/src/options/ConnectivityOptionsRouter.tsx"),
        ),
        (
            "/options/map_management",
            include_str!("../../../frontend/src/options/MapManagementOptionsRouter.tsx"),
        ),
        (
            "/options/valetudo",
            include_str!("../../../frontend/src/options/ValetudoOptionsRouter.tsx"),
        ),
    ];
    let declaration = regex_lite::Regex::new(r#"<Route\s+(?:index|path=\{?"([^"]*)")"#).unwrap();
    let mut leaves = BTreeSet::new();
    let mut branches = BTreeSet::from([String::new()]);
    for (parent, source) in routers {
        assert!(branches.contains(parent));
        assert_eq!(
            source.matches("<Route").count() - source.matches("<Routes").count(),
            declaration.find_iter(source).count()
        );
        for entry in declaration.captures_iter(source) {
            let name = entry.get(1).map_or("", |m| m.as_str());
            if name == "*" {
                continue;
            }
            if let Some(branch) = name.strip_suffix("/*") {
                branches.insert(format!("{parent}/{branch}"));
            } else {
                let path = if name.is_empty() && !parent.is_empty() {
                    parent.to_owned()
                } else {
                    format!("{parent}/{name}")
                };
                assert!(leaves.insert(path));
            }
        }
    }
    assert_eq!(branches.len(), routers.len());
    assert_eq!(leaves, PAGES.iter().map(|p| p.path.to_owned()).collect());
}

#[test]
fn hash_router_accepts_relative_hashes_and_encoded_segments_without_bypassing_guards() {
    use valetudo_browser::shell::{Capabilities, resolve};
    let caps = Capabilities::default();
    for (hash, path) in [
        ("#valetudo/help", "/valetudo/help"),
        ("#/VaLetudo/%61bout?x", "/valetudo/about"),
        ("#/OPTIONS/VALETUDO/unknown", "/options/valetudo"),
        ("#/options/connectivity/%77ifi", "/"),
        ("#/robot%2Fmanual_control", "/"),
        ("#/valetudo/%zz", "/"),
    ] {
        assert_eq!(resolve(hash, &caps, None).path, path, "{hash}");
    }
}

#[test]
fn direct_links_require_only_the_guards_in_the_nested_routers() {
    use valetudo_browser::shell::{Capabilities, resolve};
    let empty = Capabilities::default();
    let caps: Capabilities = include_str!("../../../frontend/src/api/types.ts")
        .split_once("export enum Capability {")
        .unwrap()
        .1
        .split_once('}')
        .unwrap()
        .0
        .lines()
        .filter_map(|line| line.split('"').nth(1).map(str::to_owned))
        .collect();
    for page in PAGES {
        let hash = format!("#{}?source=test", page.path);
        assert_eq!(resolve(&hash, &caps, Some(true)).path, page.path);
        let camera = matches!(
            page.path,
            "/robot/camera" | "/options/map_management/spectator"
        );
        let conditional = matches!(
            page.path,
            "/options/connectivity/wifi"
                | "/options/map_management/segments"
                | "/options/map_management/virtual_restrictions"
                | "/options/map_management/annotations"
        );
        assert_eq!(
            resolve(&hash, &empty, None).path,
            if camera || conditional {
                "/"
            } else {
                page.path
            },
            "{hash}"
        );
        assert_eq!(
            resolve(&hash, &caps, Some(false)).path,
            if camera { "/" } else { page.path },
            "{hash}"
        );
        assert_eq!(resolve(&hash, &caps, None).path, page.path);
    }
}
