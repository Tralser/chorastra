//! Sending a question to a model: which client to call and how, the checks before spending, the attempt itself and what
//! is kept of it.

pub mod antigravity;
pub mod checks;
pub mod client;
pub mod codex;
mod failure;
pub mod fake;
pub mod files;
pub mod guard;
pub mod hash;
pub mod helper;
pub mod history;
pub mod images;
pub mod launcher;
pub mod local;
pub mod lookup;
pub mod process;
pub mod progress;
pub mod project;
mod proposals;
pub mod quota;
pub mod rounds;
pub mod route;
pub mod run;
pub mod store;
pub mod web;

pub use proposals::keep as keep_proposals;
