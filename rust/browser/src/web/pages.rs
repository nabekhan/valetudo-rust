//! Route composition. Each async render owns its original mount, so delayed
//! responses cannot populate a different page after a hash change.
use super::{admin, device, heading, icon, link, live, route, row, settings, setup, visible};
use crate::shell::{PAGES, Page};

use web_sys::Element;

fn connectivity() -> String {
    let mut html = heading(
        "Connectivity Options",
        "Configure how Valetudo and your robot communicate with the outside world",
    );
    for (path, description) in [
        (
            "wifi",
            "Check connection details and modify the configuration",
        ),
        ("mqtt", "Connect Valetudo to your MQTT Broker"),
        (
            "ntp",
            "Configure the integrated Network Time Protocol (NTP) client",
        ),
        (
            "networkadvertisement",
            "Control Bonjour/mDNS and SSDP/UPnP discoverability",
        ),
        ("auth", "Restrict access to Valetudo"),
    ] {
        let page = route(&format!("/options/connectivity/{path}"));
        if visible(page) {
            html.push_str(&link(page, description));
            if path == "wifi" {
                html.push_str("<br>")
            }
        }
    }
    html
}
fn maps() -> String {
    let section = |topic: &str, title: &str, detail: &str| {
        format!(
            r#"<button class="round section-help" data-action="map-{topic}" title="{title} help">{}</button>{}"#,
            icon("Help"),
            heading(title, detail)
        )
    };
    let mut html = section(
        "info",
        "Robot-managed Map Features",
        "These features are managed and provided by the robot's firmware",
    );
    html.push_str(&setup::map_controls(false));
    html.push_str(&device::saved_maps());
    for page in PAGES
        .iter()
        .filter(|p| p.parent() == Some("/options/map_management") && visible(p))
    {
        let subtitle = match page.path.rsplit('/').next() {
            Some("segments") => "Modify the maps segments",
            Some("virtual_restrictions") => {
                "Create, modify and delete various virtual restrictions"
            }
            Some("annotations") => "Create, modify and delete various other map stuff",
            Some("robot_coverage") => {
                html.push_str(&section(
                    "utilities",
                    "Map Utilities",
                    "Do neat things with the map",
                ));
                "Check the robots coverage"
            }
            _ => "Watch it clean",
        };
        html.push_str(&link(page, subtitle));
    }
    html.push_str(&row(
        "Download",
        "Export ValetudoMap",
        "Download a ValetudoMap data export to use with other tools",
        "<button class=outlined id=map-export data-action=map-export disabled>Go</button>",
    ));
    html
}
fn details(page: &Page) -> Result<String, String> {
    let mut html = format!("<h2>{}{}</h2>", icon(page.icon), page.title);
    match page.path {
        "/valetudo/help" => html.push_str(concat!(
            "<div class=general-help>",
            include_str!("copy/help.html"),
            "</div>"
        )),
        "/valetudo/about" => {
            html.push_str("<img class=brand src=valetudo_logo_with_name.svg alt=Valetudo>");
            html.push_str(concat!(
                "<div class=about-copy>",
                include_str!("copy/about.html"),
                "</div>"
            ));
        }
        "/options/valetudo/analytics" => {
            html.push_str(include_str!("copy/analytics.html"));
        }
        "/valetudo/ai" => return Ok(super::chat::mount()),
        _ => return Err(format!("Unknown page {}", page.path)),
    }
    Ok(html)
}
pub async fn render(page: &Page, host: &Element) -> Result<(), String> {
    if page.path == "/options/valetudo/analytics" {
        host.set_class_name("paper analytics");
    }
    let html = match page.path {
        "/" => {
            host.set_class_name("dashboard");
            super::dashboard::html()
        }
        "/robot/manual_control" => super::manual::html(),
        "/options/connectivity" => connectivity(),
        "/options/valetudo" => {
            settings::options(host).await;
            return Ok(());
        }
        "/options/map_management" => maps(),
        "/options/robot" => device::robot(),
        "/options/robot/system" => device::system_options(),
        "/options/robot/quirks" => device::quirks(),
        "/robot/total_statistics" => device::totals(),
        "/robot/consumables" => device::consumables(),
        "/robot/camera" => {
            host.set_class_name("paper camera-view");
            super::video::viewer().into()
        }
        "/options/map_management/spectator" => {
            host.set_class_name("map-view spectator");
            format!("{}{}", live::MAP, super::video::viewer())
        }
        "/valetudo/timers" => {
            host.set_inner_html("<div class='skeleton timer-loading' role=progressbar></div>");
            super::timers::page().await?
        }
        "/valetudo/system_information" => admin::system_page(),
        "/valetudo/updater" => admin::updater_page(),
        "/valetudo/log" => live::log_page(),
        path if path.starts_with("/options/map_management/") => {
            host.set_class_name("map-view");
            if path.ends_with("/robot_coverage") {
                format!(
                    r#"{}<button class="round map-help" data-action="coverage-help" title="Help" aria-label="Help">{}</button>"#,
                    live::MAP,
                    icon("Help")
                )
            } else {
                live::MAP.into()
            }
        }
        _ => {
            if let Some(endpoint) = settings::endpoint() {
                return settings::render(host, endpoint).await;
            } else {
                details(page)?
            }
        }
    };
    if host.is_connected() {
        host.set_inner_html(&html);
        if page.path == "/" {
            super::dashboard::mount();
        }
        if page.path == "/robot/manual_control" {
            super::manual::mount();
        }
        admin::mount(page.path);
        device::mount();
        super::canvas::mount();
        super::video::mount_viewer();
        live::repaint();
    }
    Ok(())
}
