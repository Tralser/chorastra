//! What an agent changed in its copy of a folder, and how it reaches the real one: seen, applied, undone or discarded.
//!
//! Everything is checked before anything is written. With any doubt nothing is touched, and the engine explains why.

pub mod apply;
pub mod copy;
pub mod diff;
pub mod scope;
pub mod undo;
