//! WhatsApp REST API compatible with GOWA and WAHA. See `docs/SPEC.md`.

pub mod config;
pub mod device;
pub mod error;
pub mod events;
pub mod http;
pub mod media;
pub mod server;
pub mod storage;
pub mod sysmetrics;
pub mod telemetry;
pub mod ui;
pub mod usecase;
pub mod wa;
pub mod waha;
pub mod webhook;
