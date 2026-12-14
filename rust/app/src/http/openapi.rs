//! Valetudo's generated OpenAPI 3.0 request vocabulary. Preserve AJV's
//! validation order, JSON paths and error shape, including nested oneOf.
use super::{LazyLock, Value};
use serde_json::json;
use valetudo_robot::ValetudoRobot;
static SPEC: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../openapi.json")).expect("validated OpenAPI document")
});
pub(super) static ENABLED: LazyLock<bool> =
    LazyLock::new(|| match std::env::var("VALETUDO_OPENAPI") {
        Ok(value) => value == "1",
        Err(_) => option_env!("VALETUDO_EMBED_UI") == Some("1"),
    });

pub(super) fn asset(path: &str) -> Option<super::Response> {
    use axum::{http::header, response::IntoResponse};
    let (mime, data): (&str, &'static [u8]) = match path {
        "/swagger" | "/swagger/index.html" => (
            "text/html; charset=utf-8",
            include_bytes!("../../swagger/index.html"),
        ),
        "/swagger/swagger-ui.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../swagger/swagger-ui.css"),
        ),
        "/swagger/swagger-ui-bundle.js" => (
            "application/javascript; charset=utf-8",
            include_bytes!("../../swagger/swagger-ui-bundle.js"),
        ),
        "/swagger/LICENSE" => (
            "text/plain; charset=utf-8",
            include_bytes!("../../swagger/LICENSE"),
        ),
        "/swagger/NOTICE" => (
            "text/plain; charset=utf-8",
            include_bytes!("../../swagger/NOTICE"),
        ),
        _ => return None,
    };
    Some(([(header::CONTENT_TYPE, mime)], data).into_response())
}

pub(super) async fn document(server: &crate::Shared) -> Value {
    let caps = match &server.backend {
        crate::Backend::Live(robot) => robot.capabilities().to_vec(),
        #[cfg(feature = "simulator")]
        crate::Backend::Simulator(sim) => sim.lock().await.robot.0.capabilities().to_vec(),
    };
    let mut doc = SPEC.clone();
    doc["paths"].as_object_mut().unwrap().retain(|path, _| {
        path.strip_prefix("/api/v2/robot/capabilities/")
            .is_none_or(|suffix| caps.contains(&suffix.split('/').next().unwrap_or("")))
    });
    doc["tags"].as_array_mut().unwrap().retain(|tag| {
        tag["name"]
            .as_str()
            .is_none_or(|name| !name.ends_with("Capability") || caps.contains(&name))
    });
    doc
}

fn schema(method: &str, path: &str) -> Option<&'static Value> {
    let method = match method {
        "PUT" => "put",
        "POST" => "post",
        _ => return None,
    };
    let paths = SPEC["paths"].as_object()?;
    let op = paths.get(path).or_else(|| {
        paths.iter().find_map(|(template, op)| {
            let mut parts = path.split('/');
            (template.split('/').all(|s| {
                parts
                    .next()
                    .is_some_and(|p| s.starts_with('{') || s.eq_ignore_ascii_case(p))
            }) && parts.next().is_none())
            .then_some(op)
        })
    })?;
    op[method].pointer("/requestBody/content/application~1json/schema")
}

pub(super) fn validate(method: &str, path: &str, input: &Value) -> Option<Value> {
    let schema = schema(method, path)?;
    let mut errors = Vec::new();
    check(schema, input, "", "#", &mut errors);
    (!errors.is_empty()).then(|| json!({"message":"Request payload is invalid.","error":errors}))
}

fn diagnostic(keyword: &str, data: &str, rule: &str, params: Value, message: &str) -> Value {
    json!({"keyword":keyword,"dataPath":data,"schemaPath":format!("{rule}/{keyword}"),"params":params,"message":message})
}

fn check(s: &Value, v: &Value, data: &str, rule: &str, errors: &mut Vec<Value>) {
    let error = |keyword, params, message| diagnostic(keyword, data, rule, params, message);
    if let Some(kind) = s["type"].as_str() {
        let valid = match kind {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "boolean" => v.is_boolean(),
            "number" => v.is_number(),
            "integer" => v.as_f64().is_some_and(|n| n.fract() == 0.0),
            _ => false,
        };
        if !valid {
            errors.push(diagnostic(
                "type",
                data,
                rule,
                json!({"type":kind}),
                &format!("should be {kind}"),
            ));
        }
    }
    if let Some(n) = v.as_f64() {
        for (key, cmp) in [("maximum", "<="), ("minimum", ">=")] {
            if let Some(limit) = s[key].as_f64()
                && (if key == "maximum" {
                    n > limit
                } else {
                    n < limit
                })
            {
                errors.push(diagnostic(
                    key,
                    data,
                    rule,
                    json!({"comparison":cmp,"limit":s[key],"exclusive":false}),
                    &format!("should be {cmp} {limit}"),
                ));
            }
        }
    }
    if let (Some(text), Some(pattern)) = (v.as_str(), s["pattern"].as_str()) {
        let valid = match pattern {
            "^.{0,24}$" => {
                text.encode_utf16().count() <= 24
                    && !text.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
            }
            "^[a-zA-Z0-9 -]{0,24}$" => {
                text.len() <= 24
                    && text
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-'))
            }
            _ => false,
        };
        if !valid {
            errors.push(diagnostic(
                "pattern",
                data,
                rule,
                json!({"pattern":pattern}),
                &format!("should match pattern \"{pattern}\""),
            ));
        }
    }
    if let (Some(array), Some(item)) = (v.as_array(), s.get("items")) {
        for (i, x) in array.iter().enumerate() {
            check(
                item,
                x,
                &format!("{data}[{i}]"),
                &format!("{rule}/items"),
                errors,
            );
        }
    }
    if let Some(obj) = v.as_object() {
        if s["additionalProperties"] == false {
            for name in obj.keys().filter(|k| s["properties"].get(*k).is_none()) {
                errors.push(error(
                    "additionalProperties",
                    json!({"additionalProperty":name}),
                    "should NOT have additional properties",
                ));
            }
        }
        if let Some(properties) = s["properties"].as_object() {
            for (key, property) in properties {
                if let Some(child) = obj.get(key) {
                    check(
                        property,
                        child,
                        &format!("{data}.{key}"),
                        &format!("{rule}/properties/{key}"),
                        errors,
                    );
                } else if s["required"]
                    .as_array()
                    .is_some_and(|keys| keys.iter().any(|k| k == key))
                {
                    errors.push(diagnostic(
                        "required",
                        data,
                        rule,
                        json!({"missingProperty":key}),
                        &format!("should have required property '{key}'"),
                    ));
                }
            }
        }
    }
    if let Some(allowed) = s["enum"].as_array()
        && !allowed.contains(v)
    {
        errors.push(error(
            "enum",
            json!({"allowedValues":allowed}),
            "should be equal to one of the allowed values",
        ));
    }
    for kind in ["allOf", "oneOf"] {
        if let Some(options) = s[kind].as_array() {
            let start = errors.len();
            let mut passed = Vec::new();
            for (i, option) in options.iter().enumerate() {
                let before = errors.len();
                check(option, v, data, &format!("{rule}/{kind}/{i}"), errors);
                if before == errors.len() {
                    passed.push(i);
                }
            }
            if kind == "oneOf" {
                if passed.len() == 1 {
                    errors.truncate(start);
                } else {
                    errors.push(error(
                        "oneOf",
                        json!({"passingSchemas":(!passed.is_empty()).then_some(passed)}),
                        "should match exactly one schema in oneOf",
                    ));
                }
            }
        }
    }
}

#[test]
fn generated_operations() {
    let mut count = 0;
    for (path, ops) in SPEC["paths"].as_object().unwrap() {
        for method in ["put", "post"] {
            if ops[method].get("requestBody").is_some() {
                count += 1;
                let method = method.to_uppercase();
                assert!(schema(&method, path).is_some(), "{path}");
            }
        }
    }
    assert_eq!(count, 63);
    let path = "/api/v2/robot/capabilities/BasicControlCapability";
    assert!(validate("PUT", path, &json!({"action":"start"})).is_none());
    let result = validate("PUT", path, &json!({"action":42})).unwrap();
    assert_eq!(result["error"][1]["keyword"], "enum");
    assert_eq!(
        validate("PUT", "/api/v2/timers/abc", &json!({})).unwrap()["error"][0]["params"]["missingProperty"],
        "enabled"
    );
    if let Some(file) = std::env::var_os("VALETUDO_SCHEMA_CASES") {
        let cases: Vec<Value> = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        for case in cases {
            let result = validate(
                case["method"].as_str().unwrap(),
                case["path"].as_str().unwrap(),
                &case["input"],
            )
            .unwrap_or_default();
            assert_eq!(
                result["error"], case["errors"],
                "{} {}",
                case["path"], case["input"]
            );
        }
    }
}
