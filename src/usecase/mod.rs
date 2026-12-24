//! Business logic mirroring GOWA `usecase/` (validation, JID resolution,
//! message building). HTTP handlers stay thin and call into here.

pub mod app;
pub mod blast;
pub mod call;
pub mod chat;
pub mod chat_manage;
pub mod device;
pub mod group;
pub mod label;
pub mod message;
pub mod names;
pub mod newsletter;
pub mod schedule;
pub mod send;
pub mod user;
pub mod voip;
