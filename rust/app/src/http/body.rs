//! Global JSON body parsing. Express reports decoding failures via the final
//! error middleware, before applying route validation or authentication.
use async_compression::tokio::bufread::{BrotliDecoder, GzipDecoder, ZlibDecoder};
use axum::{
    body::Body,
    http::{HeaderMap, header},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::io::StreamReader;

pub(super) fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|ty| ty.trim().eq_ignore_ascii_case("application/json"))
}

pub(super) async fn parse(body: Body, headers: &HeaderMap) -> Result<Value, u16> {
    const MAX: usize = 100 * 1024;
    if !is_json(headers) {
        return Err(400);
    }
    let ty = headers[header::CONTENT_TYPE].to_str().map_err(|_| 500u16)?;
    let charset = ty
        .split(';')
        .skip(1)
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("charset"))
        .map_or("utf-8", |(_, v)| v.trim().trim_matches('"'))
        .to_ascii_lowercase();
    let encoding = headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("identity")
        .to_ascii_lowercase();
    // Apply the 100 KiB limit after decoding. Read at most one surplus byte
    // so both identity and compressed transfers have the same memory bound.
    let source = StreamReader::new(body.map_err(std::io::Error::other).into_data_stream());
    let decoder: Box<dyn AsyncRead + Unpin + Send> = match encoding.as_str() {
        "identity" => Box::new(source),
        "gzip" => {
            let mut gzip = GzipDecoder::new(source);
            gzip.multiple_members(true);
            Box::new(gzip)
        }
        "deflate" => Box::new(ZlibDecoder::new(source)),
        "br" => Box::new(BrotliDecoder::new(source)),
        _ => return Err(500),
    };
    let mut data = Vec::new();
    // The original Node HTTP server limits the time to receive a request.
    // Scope the deadline to input so long-lived SSE responses stay open.
    tokio::time::timeout(
        std::time::Duration::from_secs(300),
        decoder.take(MAX as u64 + 1).read_to_end(&mut data),
    )
    .await
    .map_err(|_| 408u16)?
    .map_err(|_| 500u16)?;
    if data.len() > MAX {
        return Err(413);
    }
    let text = match charset.as_str() {
        "utf-8" => String::from_utf8_lossy(&data),
        "utf-16" | "utf-16le" | "utf-16be" => {
            let be =
                charset == "utf-16be" || charset == "utf-16" && data.starts_with(&[0xfe, 0xff]);
            let units = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| {
                    if be {
                        u16::from_be_bytes([b[0], b[1]])
                    } else {
                        u16::from_le_bytes([b[0], b[1]])
                    }
                })
                .collect::<Vec<_>>();
            String::from_utf16_lossy(&units).into()
        }
        _ => return Err(500),
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.is_empty() {
        return Err(400);
    }
    let v = serde_json::from_str::<Value>(text).map_err(|_| 500u16)?;
    match &v {
        Value::Object(m) if !m.is_empty() => Ok(v),
        Value::Array(a) if !a.is_empty() => Ok(v),
        Value::Object(_) | Value::Array(_) => Err(400),
        _ => Err(500),
    }
}
