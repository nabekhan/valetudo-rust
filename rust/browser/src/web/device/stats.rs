use crate::{
    controls::statistic,
    device::{Award, awards, latest},
    web::{esc, icon, modal, text},
};
use serde_json::Value;

fn ribbon(award: Option<&Award>, locked: &str) -> String {
    let title = award.map_or(locked, |a| a.title);
    let (size, y) = match title.chars().count() {
        14.. => (8, 52.5),
        12..=13 => (10, 53.),
        10..=11 => (12, 53.5),
        _ => (14, 54.),
    };
    let paths = include_str!("ribbon.svg.inc");
    let class = if award.is_some() { "earned" } else { "locked" };
    format!(
        r#"<svg class="award {class}" viewBox="0 0 100 120" role=img aria-label="{}">{paths}<text x="50" y="{y}" fill="var(--title)" font-size="{size}" text-anchor="middle">{}</text></svg>"#,
        esc(title),
        esc(title)
    )
}

pub fn render(data: &Value) -> Result<String, String> {
    let mut points: Vec<_> = data
        .as_array()
        .ok_or("Error loading statistics")?
        .iter()
        .collect();
    points.sort_by_key(|point| match text(&point["type"]) {
        "time" => 1,
        "area" => 2,
        "count" => 3,
        _ => 10,
    });
    let mut html = String::from(
        r##"<svg width="0" height="0" style="position:absolute" aria-hidden="true">
        <defs>
            <linearGradient id="ribbonGradient" x1="0%" y1="0%" x2="0%" y2="100%">
                <stop offset="0%" stop-color="#000934"/><stop offset="80%" stop-color="#000b67"/>
            </linearGradient>
            <linearGradient id="ribbonGradientDisabled" x1="0%" y1="-50%" x2="0%" y2="100%">
                <stop offset="0%" stop-color="#111"/><stop offset="80%" stop-color="#222"/>
            </linearGradient>
        </defs>
    </svg><div class=achievements>"##,
    );
    for point in points {
        let kind = text(&point["type"]);
        let value = point["value"].as_f64().ok_or("Invalid statistic value")?;
        let Some((name, formatted)) = statistic(kind, value) else {
            continue;
        };
        let award = latest(kind, value);
        let description = award.map_or("No achievement yet", |a| a.description);
        html.push_str(&format!(r#"<section class=device-card>{}<p>{}</p>
            <div class=total><div class=grow><small>Total {name}</small><strong>{formatted}</strong></div>
            <button class=round title="Achievement Overview" aria-label="{name} Achievement Overview" data-action=device-awards data-stat="{kind}">{}</button></div></section>"#,ribbon(award,""),esc(description),icon("History")));
    }
    html.push_str("</div>");
    Ok(html)
}

pub fn overview(kind: &str, data: &Value) -> Result<(), String> {
    let value = data
        .as_array()
        .and_then(|items| items.iter().find(|p| p["type"] == kind))
        .and_then(|p| p["value"].as_f64())
        .ok_or("Missing statistic")?;
    let (name, _) = statistic(kind, value).ok_or("Unknown statistic")?;
    let mut html = String::from("<div class=achievements>");
    for award in awards(kind).iter().rev() {
        let earned = (value >= award.value).then_some(award);
        let description = earned.map_or("Not yet achieved", |a| a.description);
        html.push_str(&format!(
            "<div class=device-card>{}<p>{}</p>",
            ribbon(earned, "?"),
            esc(description)
        ));
        if earned.is_some()
            && let Some((_, threshold)) = statistic(kind, award.value)
        {
            html.push_str(&format!("<small>Achieved at</small>{threshold}"));
        }
        html.push_str("</div>");
    }
    html.push_str("</div>");
    modal(
        &format!("{name} Achievements"),
        &html,
        "<button data-action=cancel>Close</button>",
    );
    Ok(())
}
