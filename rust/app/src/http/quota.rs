//! Global fixed windows, shared across all clients of one server generation.
use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use std::{
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

#[derive(Default)]
pub(crate) struct Limits {
    pub log: Window<30, 30>,
    pub camera: Window<5, 60>,
    burst: Window<3, 1>,
    short: Window<10, 5>,
    long: Window<30, 20>,
}

impl Limits {
    // Middleware runs in order. Rejected requests don't reach later windows.
    pub fn image(&self) -> Quota {
        let burst = self.burst.take();
        if !burst.allowed {
            return burst;
        }
        let short = self.short.take();
        if !short.allowed {
            return short;
        }
        self.long.take()
    }
}

#[derive(Default)]
pub(crate) struct Window<const MAX: u8, const SECONDS: u64>(Mutex<Option<(Instant, u8)>>);
impl<const MAX: u8, const SECONDS: u64> Window<MAX, SECONDS> {
    pub fn take(&self) -> Quota {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let (until, count) = state.get_or_insert((now + Duration::from_secs(SECONDS), 0));
        if *until <= now {
            *until = now + Duration::from_secs(SECONDS);
            *count = 0;
        }
        *count = count.saturating_add(1);
        Quota {
            limit: MAX,
            remaining: MAX.saturating_sub(*count),
            wait: *until - now,
            allowed: *count <= MAX,
        }
    }
}

pub(crate) struct Quota {
    limit: u8,
    remaining: u8,
    wait: Duration,
    allowed: bool,
}
impl Quota {
    pub async fn respond(self, operation: impl Future<Output = Response>) -> Response {
        let reset = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            + self.wait;
        let mut response = if self.allowed {
            operation.await
        } else {
            (
                StatusCode::TOO_MANY_REQUESTS,
                [(
                    header::RETRY_AFTER,
                    self.wait.as_millis().div_ceil(1000).to_string(),
                )],
                Html("Too many requests, please try again later."),
            )
                .into_response()
        };
        let h = response.headers_mut();
        h.insert(
            "x-ratelimit-limit",
            HeaderValue::from(u16::from(self.limit)),
        );
        h.insert(
            "x-ratelimit-remaining",
            HeaderValue::from(u16::from(self.remaining)),
        );
        h.insert(
            "x-ratelimit-reset",
            (reset.as_millis().div_ceil(1000) as u64).into(),
        );
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn image_windows_count_only_requests_that_reach_them() {
        let limits = Limits::default();
        for i in 0..30 {
            if i > 0 && i % 10 == 0 {
                let q = limits.image();
                assert_eq!((q.allowed, q.limit), (false, 10));
                tokio::time::advance(Duration::from_secs(2)).await;
            } else if i % 10 != 0 && (i % 10) % 3 == 0 {
                let q = limits.image();
                assert_eq!((q.allowed, q.limit), (false, 3));
                tokio::time::advance(Duration::from_secs(1)).await;
            }
            assert_eq!(limits.image().remaining, 29 - i);
        }
        tokio::time::advance(Duration::from_secs(2)).await;
        let q = limits.image();
        assert_eq!((q.allowed, q.limit), (false, 30));
        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(limits.image().remaining, 29);
    }
}
