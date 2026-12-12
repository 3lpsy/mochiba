//! Language-aware lightweight syntax tokenizer for code blocks and workspace viewers.

mod config;
mod keywords;
mod markup;
#[cfg(test)]
mod tests;
mod tokenize;

pub use tokenize::{tokens, tokens_for_language};
