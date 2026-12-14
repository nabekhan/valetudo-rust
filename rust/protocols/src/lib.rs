//! Local wire formats used by Valetudo's robot drivers.
#![forbid(unsafe_code)]
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
pub mod miio;
#[cfg(feature = "midea")]
pub mod msmart;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("truncated or oversized packet, or inconsistent declared length")]
    Length,
    #[error("invalid magic number")]
    Magic,
    #[error("checksum mismatch")]
    Checksum,
    #[error("invalid encrypted payload")]
    Cipher,
    #[error("invalid JSON payload")]
    Json,
    #[error("advertised map image block missing")]
    MissingImage,
    #[error("invalid map data")]
    Map,
    #[error("invalid compressed data")]
    Compression,
}
#[cfg(any(
    feature = "roborock",
    feature = "dreame",
    feature = "viomi",
    feature = "midea"
))]
pub mod maps;
