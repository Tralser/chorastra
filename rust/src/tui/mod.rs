//! Interactive terminal building blocks: keyboard input, redrawable regions, multi-line editor, pickers, and live
//! streaming Markdown answers. Pure logic is separated from OS terminal calls so every piece is tested independently.

pub mod editor;
#[cfg(debug_assertions)]
pub mod harness;
pub mod keys;
mod keys_os;
pub mod live;
pub mod menu;
pub mod region;
