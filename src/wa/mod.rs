//! Thin adapter over whatsapp-rust. The only module allowed to import
//! `whatsapp_rust` directly; everything else goes through these re-exports.

pub mod business;
pub mod channel_query;
pub mod jid;
pub mod media;
pub mod message;
pub mod metadata;
pub mod newsletter;
pub mod proxy;
pub mod raw;
pub mod voip;

pub use whatsapp_rust as sdk;
pub use whatsapp_rust::waproto::whatsapp as proto;
pub use whatsapp_rust::{Jid, Server};
