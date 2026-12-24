//! Watch the AI agent working on your Mac from any browser, approve what matters, and take the
//! mouse whenever you want. Start with [`host`], then [`gate`].

pub mod agent;
mod auth;
mod awake;
mod card;
mod claude;
mod codex;
pub mod doctor;
pub mod gate;
pub mod hook;
pub mod host;
pub mod input;
mod keys;
pub mod launch;
pub mod log;
pub mod media;
mod process;
pub mod qr;
mod tailscale;
mod viewer;
