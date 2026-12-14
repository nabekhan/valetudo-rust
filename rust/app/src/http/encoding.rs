//! Express flushes its compression stream after every SSE event and heartbeat.
//! Waiting for a conventional compressor's buffer to fill would stall live views.
use async_compression::{
    Level,
    tokio::write::{BrotliEncoder, GzipEncoder, ZlibEncoder},
};
use axum::{
    body::Body,
    http::{HeaderValue, header},
    response::Response,
};
use http_body_util::BodyExt;
use tokio::io::{AsyncWrite, AsyncWriteExt};

fn negotiate(accept: &str) -> Option<&'static str> {
    let mut choices = [
        ("br", None),
        ("gzip", None),
        ("deflate", None),
        ("identity", None),
    ];
    let mut wildcard = 0.0_f32;
    for item in accept.split(',') {
        let mut parts = item.split(';');
        let name = parts.next()?.trim();
        let quality = parts
            .find_map(|s| s.trim().strip_prefix("q="))
            .map_or(1.0, |v| v.parse::<f32>().unwrap_or(0.0));
        if name == "*" {
            wildcard = quality
        }
        if let Some(pair) = choices.iter_mut().find(|p| p.0.eq_ignore_ascii_case(name)) {
            pair.1 = Some(quality);
        }
    }
    let mut best = 0.0;
    let mut selected = None;
    for (name, q) in choices {
        let q = q.unwrap_or(wildcard);
        if q > best {
            best = q;
            selected = Some(name);
        }
    }
    selected
}

fn flushed<W: AsyncWrite + Send + Unpin + 'static>(
    mut body: Body,
    mut writer: W,
    buffer: fn(&mut W) -> &mut Vec<u8>,
) -> Body {
    let stream = async_stream::try_stream! {
        while let Some(frame)=body.frame().await{
            let frame=frame.map_err(std::io::Error::other)?;
            if let Ok(data)=frame.into_data(){
                writer.write_all(&data).await?;
                writer.flush().await?;
                yield std::mem::take(buffer(&mut writer));
            }
        }
        writer.shutdown().await?;
        yield std::mem::take(buffer(&mut writer));
    };
    fn typed(
        s: impl futures_core::Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static,
    ) -> Body {
        Body::from_stream(s)
    }
    typed(stream)
}

pub(super) fn events(mut response: Response, accept: &str) -> Response {
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    let Some(encoding) = negotiate(accept) else {
        return response;
    };
    let (mut parts, body) = response.into_parts();
    let body = match encoding {
        "gzip" => flushed(body, GzipEncoder::new(Vec::new()), GzipEncoder::get_mut),
        "deflate" => flushed(body, ZlibEncoder::new(Vec::new()), ZlibEncoder::get_mut),
        "br" => flushed(
            body,
            BrotliEncoder::with_quality(Vec::new(), Level::Precise(4)),
            BrotliEncoder::get_mut,
        ),
        _ => return Response::from_parts(parts, body),
    };
    parts
        .headers
        .insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    Response::from_parts(parts, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn honors_client_weights_and_preferred_compressors() {
        assert_eq!(negotiate("gzip, br, deflate"), Some("br"));
        assert_eq!(negotiate("gzip, br;q=0.5"), Some("gzip"));
        assert_eq!(negotiate("gzip;q=0, br;q=0"), None);
        assert_eq!(negotiate("identity, gzip;q=0.2"), Some("identity"));
    }
}
