//! Presentation of the six system information queries.
use super::esc;
use serde_json::Value;
use std::fmt::Write;

fn cell(value: &Value) -> String {
    match value {
        Value::String(s) => esc(s),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        _ => String::new(),
    }
}

fn grid(items: &[(&str, &Value)]) -> String {
    let mut html = String::from("<dl class=info-grid>");
    for (label, value) in items {
        if !value.is_null() {
            write!(html, "<div><dt>{label}</dt><dd>{}</dd></div>", cell(value)).unwrap();
        }
    }
    html.push_str("</dl>");
    html
}

pub(crate) fn robot(info: &Value, props: &Value) -> String {
    if info.is_null() && props.is_null() {
        return "<p class=error>No robot information</p>".into();
    }
    grid(&[
        ("Manufacturer", &info["manufacturer"]),
        ("Model", &info["modelName"]),
        ("Valetudo Implementation", &info["implementation"]),
        ("Firmware Version", &props["firmwareVersion"]),
    ])
}

pub(crate) fn valetudo(version: &Value, info: &Value) -> String {
    if version.is_null() && info.is_null() {
        return "<p class=error>No valetudo information</p>".into();
    }
    grid(&[
        ("Release", &version["release"]),
        ("Commit", &version["commit"]),
        ("Embedded", &Value::Bool(info["embedded"] == true)),
        ("System ID", &info["systemId"]),
    ])
}

fn uptime(data: &Value) -> Value {
    let Some(s) = data["uptime"].as_u64() else {
        return Value::Null;
    };
    Value::String(format!(
        "{}d {:02}h {:02}m {:02}s",
        s / 86400,
        s / 3600 % 24,
        s / 60 % 60,
        s % 60
    ))
}

fn arguments(value: &Value) -> Value {
    Value::String(
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

pub(crate) fn runtime(data: &Value) -> String {
    if !data.is_object() {
        return "<p class=error>No runtime information</p>".into();
    }
    let phoenix = &data["phoenix"];
    let possible = if phoenix["canReincarnate"] == true {
        "Possible"
    } else {
        "Impossible"
    };
    let mut html = grid(&[
        ("Valetudo uptime", &uptime(data)),
        ("UID", &data["uid"]),
        ("GID", &data["gid"]),
        ("PID", &data["pid"]),
        ("Reincarnation", &Value::from(possible)),
        ("Generation", &phoenix["generation"]),
        ("argv", &arguments(&data["argv"])),
    ]);
    html.push_str("<div class=runtime-actions><button class=outlined data-action=admin-node>Node</button><button class=outlined data-action=admin-env>Environment</button></div>");
    html
}

fn table(keys: &str, values: &str, rows: &Value, sorted: bool) -> String {
    let mut html = format!(
        "<table class=runtime-table><thead><tr><th>{keys}</th><th>{values}</th></tr></thead><tbody>"
    );
    if let Some(entries) = rows.as_object() {
        let mut rows: Vec<_> = entries.iter().collect();
        if sorted {
            rows.sort_unstable_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        }
        for (key, value) in rows {
            write!(
                html,
                "<tr><th scope=row>{}</th><td>{}</td></tr>",
                esc(key),
                cell(value)
            )
            .unwrap();
        }
    }
    html.push_str("</tbody></table>");
    html
}

pub(crate) fn node(data: &Value) -> String {
    let mut html = grid(&[
        ("execPath", &data["execPath"]),
        ("execArgv", &arguments(&data["execArgv"])),
    ]);
    html.push_str(&table("Dependency", "Version", &data["versions"], false));
    html
}
pub(crate) fn environment(data: &Value) -> String {
    table("Key", "Value", &data["env"], true)
}

struct Partition {
    name: &'static str,
    color: &'static str,
    value: f64,
    title: String,
}

fn bar(html: &mut String, total: f64, title: &str, parts: &[Partition], remaining: Option<&str>) {
    write!(html, "<div class=ratio title=\"{title}\">").unwrap();
    for p in parts {
        let width = if total > 0. {
            (100. * p.value / total).clamp(0., 100.)
        } else {
            0.
        };
        write!(
            html,
            r#"<span style="width:{width}%;background:var(--{})" title="{}"></span>"#,
            p.color, p.title
        )
        .unwrap();
    }
    html.push_str("</div>");
    if let Some(remaining) = remaining {
        html.push_str("<div class=ratio-legend>");
        for p in parts {
            write!(
                html,
                r#"<span><i style="color:var(--{})">●</i> {}</span>"#,
                p.color, p.name
            )
            .unwrap();
        }
        write!(
            html,
            r#"<span><i style="color:var(--unused)">●</i> {remaining}</span></div>"#
        )
        .unwrap();
    }
}

pub(crate) fn host(data: &Value) -> String {
    if !data.is_object() {
        return "<small>No system host information</small>".into();
    }
    let mut html = grid(&[
        ("Hostname", &data["hostname"]),
        ("Arch", &data["arch"]),
        ("Uptime", &uptime(data)),
    ]);
    let mem = &data["mem"];
    if mem.is_object() {
        let bytes = |key: &str| mem[key].as_f64().unwrap_or_default();
        let mib = |v: f64| format!("{:.2} MiB", v / 1048576.);
        let (total, free, current, peak) = (
            bytes("total"),
            bytes("free"),
            bytes("valetudo_current"),
            bytes("valetudo_max"),
        );
        let system = total - free - current;
        html.push_str("<small>System Memory (RAM)</small>");
        bar(
            &mut html,
            total,
            &mib(free),
            &[
                Partition {
                    name: "System",
                    color: "green",
                    value: system,
                    title: mib(system),
                },
                Partition {
                    name: "Valetudo",
                    color: "red",
                    value: current,
                    title: mib(current),
                },
                Partition {
                    name: "Valetudo (Max)",
                    color: "teal",
                    value: peak - current,
                    title: mib(peak),
                },
            ],
            Some("Free"),
        );
    }
    if let Some(cpus) = data["cpus"].as_array() {
        html.push_str("<small>CPU Usage</small>");
        for (i, cpu) in cpus.iter().enumerate() {
            let parts = [
                ("user", "green"),
                ("nice", "teal"),
                ("sys", "red"),
                ("irq", "purple"),
                // The portable Rust sampler may only expose busy and idle.
                ("busy", "green"),
            ]
            .into_iter()
            .filter_map(|(name, color)| {
                let raw = cpu["usage"].get(name)?;
                let value = raw.as_f64().unwrap_or_default();
                Some(Partition {
                    name,
                    color,
                    value,
                    title: format!("{value} %"),
                })
            })
            .collect::<Vec<_>>();
            bar(
                &mut html,
                100.,
                "",
                &parts,
                (i + 1 == cpus.len()).then_some("idle"),
            );
        }
    }
    html
}
