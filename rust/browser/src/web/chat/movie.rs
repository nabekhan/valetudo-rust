//! The logo travels one viewport diagonal in twelve seconds.
use super::super::{document, el, window};
use js_sys::Math::random;
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::Element;

struct Bounce {
    logo: Element,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    last: Option<f64>,
}
impl Bounce {
    fn frame(mut self, now: f64) {
        if !self.logo.is_connected() {
            return;
        }
        let width = window()
            .inner_width()
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.);
        let height = window()
            .inner_height()
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.);
        let rect = self.logo.get_bounding_client_rect();
        let right = (width - rect.width()).max(0.);
        let bottom = (height - rect.height()).max(0.);
        if let Some(last) = self.last {
            let distance = (now - last) * width.hypot(height) / 12000.;
            self.x += distance * self.dx;
            self.y += distance * self.dy;
            if self.x <= 0. || self.x >= right {
                self.dx = -self.dx;
            }
            if self.y <= 0. || self.y >= bottom {
                self.dy = -self.dy;
            }
            self.x = self.x.clamp(0., right);
            self.y = self.y.clamp(0., bottom);
        } else {
            self.x = random() * right;
            self.y = random() * bottom;
        }
        self.last = Some(now);
        let _ = self.logo.set_attribute(
            "style",
            &format!("transform:translate({}px,{}px)", self.x, self.y),
        );
        self.schedule();
    }
    fn schedule(self) {
        let callback = Closure::once_into_js(move |now: f64| self.frame(now));
        let _ = window().request_animation_frame(callback.unchecked_ref());
    }
}
pub(super) fn start() {
    if el("movie").is_some() {
        return;
    }
    let Some(body) = document().body() else {
        return;
    };
    let Ok(overlay) = document().create_element("div") else {
        return;
    };
    overlay.set_id("movie");
    let _ = overlay.set_attribute("data-action", "movie-close");
    overlay.set_inner_html("<img src=valetudo_splash.svg alt='Valetudo'>");
    let Some(logo) = overlay.first_element_child() else {
        return;
    };
    let _ = body.append_child(&overlay);
    let (dy, dx) = (std::f64::consts::TAU * random()).sin_cos();
    Bounce {
        logo,
        x: 0.,
        y: 0.,
        dx,
        dy,
        last: None,
    }
    .schedule();
}
pub(crate) fn close() {
    if let Some(movie) = el("movie") {
        movie.remove();
    }
}
