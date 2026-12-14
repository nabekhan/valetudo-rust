//! Valetudo browser shell and map computations, shared by native tests and WebAssembly.
#[cfg(any(test, target_arch = "wasm32"))]
mod admin;
mod color;
#[cfg(any(test, target_arch = "wasm32"))]
mod connectivity;
#[cfg(any(test, target_arch = "wasm32"))]
mod controls;
#[cfg(any(test, target_arch = "wasm32"))]
mod device;
pub mod edit;
#[cfg(any(test, target_arch = "wasm32"))]
mod editor;
mod geometry;
#[cfg(any(test, target_arch = "wasm32"))]
mod gestures;
pub mod icons;
mod map;
#[cfg(any(test, target_arch = "wasm32"))]
mod markup;
pub mod path;
mod render;
mod structures;

pub use color::{Material, Palette, Rgb};
pub use geometry::{Dpi, Point, Rect, Transform};
pub use map::{
    Axis, Dimensions, Entity, EntityKind, EntityMetadata, Layer, LayerKind, LayerMetadata, Map,
    MapError, MapMetadata, PreparedMap,
};
pub use render::Frame;
pub use structures::{Label, Overlay, Selection, View};

#[cfg(any(test, target_arch = "wasm32"))]
mod schedule;
pub mod shell;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(any(test, target_arch = "wasm32"))]
mod video;

#[cfg(target_arch = "wasm32")]
mod xm;

#[cfg(any(test, target_arch = "wasm32"))]
mod eliza;
