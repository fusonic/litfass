//! Litfass: a social media wall served as a kiosk slideshow.
//!
//! The binary in `main.rs` only wires configuration and the HTTP server
//! together. Everything else lives in this library so the test suite in
//! `tests/` can use it directly.

pub mod assets;
pub mod config;
pub mod documents;
pub mod feed;
pub mod media;
pub mod model;
pub mod providers;
pub mod transcode;
pub mod web;

pub use web::{App, AppState, router};
