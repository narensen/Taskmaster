//! Native Rust interactive terminal UI (`tm-tui`) for Taskmaster.
//!
//! Renders a sub-10ms double-buffered ANSI/VT100 interface over the Taskmaster daemon's
//! HTTP + SSE API with zero additional external terminal dependencies.

pub mod app;
pub mod client;
pub mod render;
pub mod terminal;
