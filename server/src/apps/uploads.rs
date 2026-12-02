//! Resumable uploads over tus 1.0 (ADR 0168). Reference files, Reference
//! Documents, Thread Attachments and direct Drive uploads all arrive this
//! way; each consumer then takes a finished upload by its id.
pub(crate) mod maintenance;
pub mod models;
mod repository;
pub(crate) mod service;
pub mod urls;
pub(crate) mod views;
