//! Static and log responses use weak size/mtime validators like Express sendFile.
use super::{answer, not_found, routes::parameter};
use axum::{
    body::Bytes,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use httpdate::HttpDate;
use serde_json::Value;
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

fn etag(len: u64, modified: SystemTime) -> String {
    let stamp = modified
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stamp = (stamp + 500_000) / 1_000_000;
    format!("W/\"{len:x}-{stamp:x}\"")
}

// Express send checks for the full weak tag as a substring and compares
// dates at Last-Modified precision, before rejecting unsatisfiable ranges.
fn range_fresh(headers: &HeaderMap, len: u64, modified: SystemTime) -> bool {
    let Some(value) = headers.get(header::IF_RANGE) else {
        return true;
    };
    let Ok(value) = value.to_str() else {
        return false;
    };
    if value.contains('"') {
        return value.contains(&etag(len, modified));
    }
    value.is_empty()
        || value
            .parse::<HttpDate>()
            .is_ok_and(|date| HttpDate::from(modified) <= date)
}

// send evaluates preconditions, then freshness, then Range. Each tag
// condition takes precedence over its corresponding date condition.
fn conditional(headers: &HeaderMap, len: u64, modified: SystemTime) -> Option<Response> {
    let value = |name| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
    };
    let date = |name| value(name).and_then(|s| s.parse::<HttpDate>().ok());
    let failed = match value(header::IF_MATCH) {
        Some(tags) => !super::matches_tag(tags, &etag(len, modified)),
        None => date(header::IF_UNMODIFIED_SINCE).is_some_and(|d| HttpDate::from(modified) > d),
    };
    let mut result = if failed {
        // WebServer.js maps send's 412 error to its generic 500 response.
        answer(500, Value::Null)
    } else {
        let fresh = match value(header::IF_NONE_MATCH) {
            Some(tags) => super::matches_tag(tags, &etag(len, modified)),
            None => date(header::IF_MODIFIED_SINCE).is_some_and(|d| HttpDate::from(modified) <= d),
        };
        if !fresh || super::no_cache(headers) {
            return None;
        }
        StatusCode::NOT_MODIFIED.into_response()
    };
    metadata(&mut result, len, modified);
    Some(result)
}

pub(super) fn metadata(response: &mut Response, len: u64, modified: SystemTime) {
    let h = response.headers_mut();
    if let Ok(tag) = HeaderValue::from_str(&etag(len, modified)) {
        h.insert(header::ETAG, tag);
    }
    if let Ok(date) = HeaderValue::from_str(&httpdate::fmt_http_date(modified)) {
        h.insert(header::LAST_MODIFIED, date);
    }
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=0"),
    );
}

fn unsatisfied(len: u64) -> Response {
    let mut result = answer(500, Value::Null);
    if let Ok(range) = HeaderValue::from_str(&format!("bytes */{len}")) {
        result.headers_mut().insert(header::CONTENT_RANGE, range);
    }
    result
}

// Express send uses range-parser with combine enabled. It drops invalid
// members, coalesces overlaps and sends the full file for disjoint ranges.
#[derive(Debug, PartialEq)]
enum Selection {
    Full,
    Single(u64, u64),
    Unsatisfied,
}
fn select(headers: &HeaderMap, len: u64, time: SystemTime) -> Selection {
    let Some(series) = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim_start_matches(' ').strip_prefix("bytes="))
    else {
        return Selection::Full;
    };
    if !range_fresh(headers, len, time) {
        return Selection::Full;
    }
    let Some(last) = len.checked_sub(1) else {
        return Selection::Unsatisfied;
    };
    let mut ranges: Vec<_> = series
        .split(',')
        .filter_map(|part| {
            let (start, end) = part.trim().split_once('-')?;
            let (start, end) = if start.trim().is_empty() {
                (len.checked_sub(end.trim().parse().ok()?)?, last)
            } else {
                let start = start.trim().parse::<u64>().ok()?;
                let end = if end.trim().is_empty() {
                    last
                } else {
                    end.trim().parse::<u64>().ok()?.min(last)
                };
                (start, end)
            };
            (start <= end).then_some((start, end))
        })
        .collect();
    ranges.sort_unstable();
    let mut iter = ranges.into_iter();
    let Some((first, mut end)) = iter.next() else {
        return Selection::Unsatisfied;
    };
    for (next, upper) in iter {
        if next > end + 1 {
            return Selection::Full;
        }
        end = end.max(upper);
    }
    Selection::Single(first, end)
}

pub(super) fn log(data: String, modified: Option<SystemTime>, headers: &HeaderMap) -> Response {
    let data = Bytes::from(data);
    let len = data.len() as u64;
    let modified = modified.unwrap_or_else(SystemTime::now);
    if let Some(response) = conditional(headers, len, modified) {
        return response;
    }
    let mut response = match select(headers, len, modified) {
        Selection::Single(start, end) => {
            let (start, end) = (start as usize, end as usize);
            (
                StatusCode::PARTIAL_CONTENT,
                [(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))],
                data.slice(start..=end),
            )
                .into_response()
        }
        Selection::Unsatisfied => unsatisfied(len),
        _ => data.into_response(),
    };
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    metadata(&mut response, len, modified);
    response
}

pub(super) async fn static_headers(
    State(root): State<PathBuf>,
    mut req: Request,
    next: Next,
) -> Response {
    let Ok(path) = parameter(req.uri().path()) else {
        return not_found().await;
    };
    if path.split('/').any(|s| s.starts_with('.') && s != ".") {
        return not_found().await;
    }
    let mut file = root.join(path.trim_start_matches('/'));
    if req.uri().path().ends_with('/') {
        file.push("index.html");
    }
    // ServeDir rejects traversal but follows filesystem links. A public
    // asset must resolve inside the selected tree, including index files.
    let read = matches!(
        *req.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    );
    if read
        && !tokio::fs::canonicalize(&file)
            .await
            .is_ok_and(|target| target.starts_with(&root))
    {
        return not_found().await;
    }
    let info = if read {
        tokio::fs::metadata(&file)
            .await
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| Some((m.len(), m.modified().ok()?)))
    } else {
        None
    };
    if let Some((len, time)) = info {
        if let Some(response) = conditional(req.headers(), len, time) {
            return response;
        }
        // ServeDir would independently check dates without the tag precedence.
        req.headers_mut().remove(header::IF_MODIFIED_SINCE);
        req.headers_mut().remove(header::IF_UNMODIFIED_SINCE);
        match select(req.headers(), len, time) {
            Selection::Unsatisfied => {
                let mut response = unsatisfied(len);
                metadata(&mut response, len, time);
                return response;
            }
            Selection::Full => {
                req.headers_mut().remove(header::RANGE);
            }
            Selection::Single(start, end) => {
                if let Ok(value) = HeaderValue::from_str(&format!("bytes={start}-{end}")) {
                    req.headers_mut().insert(header::RANGE, value);
                }
            }
        }
    }
    let mut response = next.run(req).await;
    if response.status() == StatusCode::TEMPORARY_REDIRECT
        && let Some(location) = response.headers().get(header::LOCATION).cloned()
    {
        let target = super::escape_html(location.to_str().unwrap_or_default());
        let html = format!(
            r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Redirecting</title>
</head>
<body>
<pre>Redirecting to {target}</pre>
</body>
</html>
"#
        );
        let mut redirect = (
            StatusCode::MOVED_PERMANENTLY,
            [
                ("content-type", "text/html; charset=UTF-8"),
                ("x-content-type-options", "nosniff"),
                ("content-security-policy", "default-src 'none'"),
            ],
            html,
        )
            .into_response();
        redirect.headers_mut().insert(header::LOCATION, location);
        return redirect;
    }
    if !matches!(
        response.status(),
        StatusCode::OK
            | StatusCode::PARTIAL_CONTENT
            | StatusCode::RANGE_NOT_SATISFIABLE
            | StatusCode::NOT_MODIFIED
    ) {
        return response;
    }
    if let Some((len, time)) = info {
        if response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
            response = unsatisfied(len);
        }
        metadata(&mut response, len, time);
    }
    if let Some(mime) = response.headers_mut().get_mut(header::CONTENT_TYPE) {
        let ty = mime.to_str().unwrap_or_default();
        let ty = if ty == "application/javascript" {
            "text/javascript"
        } else {
            ty
        };
        if (ty.starts_with("text/") || ty == "application/json")
            && !ty.contains(';')
            && let Ok(value) = HeaderValue::from_str(&format!("{ty}; charset=utf-8"))
        {
            *mime = value;
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn combined_byte_ranges_match_express_send() {
        use Selection::{Full, Single, Unsatisfied};
        for (value, expected) in [
            ("bytes=0-1,2-3", Single(0, 3)),
            ("bytes=3-6,0-4", Single(0, 6)),
            ("bytes=-3", Single(5, 7)),
            ("bytes=6-100", Single(6, 7)),
            ("bytes=0-1,4-5", Full),
            ("bytes=10-,2-3", Single(2, 3)),
            ("bytes=8-9,10-", Unsatisfied),
            ("bytes=-10", Unsatisfied),
            ("bytes=5-2", Unsatisfied),
            ("units=0-7", Full),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::RANGE, HeaderValue::from_static(value));
            assert_eq!(select(&headers, 8, UNIX_EPOCH), expected, "{value}");
        }
    }
    #[test]
    fn log_preconditions_precede_cache_and_range_checks() {
        let time = UNIX_EPOCH + Duration::from_secs(5);
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, HeaderValue::from_static("bytes=8-"));
        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        headers.insert(header::IF_MATCH, HeaderValue::from_static("\"old\""));
        let download = |headers: &HeaderMap| log("test".into(), Some(time), headers);
        let failed = download(&headers);
        assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!failed.headers().contains_key(header::CONTENT_RANGE));
        headers.remove(header::IF_MATCH);
        let unchanged = download(&headers);
        assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
        assert!(!unchanged.headers().contains_key(header::CONTENT_TYPE));
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        let reloaded = download(&headers);
        assert_eq!(reloaded.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(reloaded.headers()[header::CONTENT_RANGE], "bytes */4");
    }

    #[test]
    fn log_resume_checks_validator_before_byte_offsets() {
        let time = UNIX_EPOCH + Duration::from_millis(1_501);
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, HeaderValue::from_static("bytes=1-2"));
        for value in ["W/\"4-5dd\"", "Thu, 01 Jan 1970 00:00:01 GMT"] {
            headers.insert(header::IF_RANGE, HeaderValue::from_static(value));
            let response = log("test".into(), Some(time), &headers);
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 1-2/4");
        }
        headers.insert(header::RANGE, HeaderValue::from_static("bytes=8-"));
        for value in ["\"4-5dd\"", "Thu, 01 Jan 1970 00:00:00 GMT", "invalid"] {
            headers.insert(header::IF_RANGE, HeaderValue::from_static(value));
            let response = log("test".into(), Some(time), &headers);
            assert_eq!(response.status(), StatusCode::OK);
            assert!(!response.headers().contains_key(header::CONTENT_RANGE));
        }
    }
}
