//! A project in one ZIP, without secrets or personal folders, to take it to another computer.

pub mod export;
pub mod import;

const FORMAT: &str = "chorastra-project-bundle";
const VERSION: i64 = 1;
const USED: [&str; 4] = ["input_total", "input_cached", "output", "reasoning"];
