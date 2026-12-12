//! Unified diffs and bounded line statistics for file content, computed in process.

mod diff;

pub use diff::{LineStats, line_stats, unified};

#[cfg(test)]
mod tests;
