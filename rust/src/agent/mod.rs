//! An agent works on the files of a project in a copy of its own: what it is told, how its answer becomes changes, and the
//! tests of the project afterwards.

pub mod copy;
pub mod deal;
pub mod edits;
pub mod events;
pub mod message;
pub mod tests;
