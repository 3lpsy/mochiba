#![allow(non_snake_case)]

mod commit;
mod file;
mod forge;
mod lines;
mod patch;
mod picker;
mod presentation;
mod publish;
mod publish_model;
mod pull;
mod scopes;
#[cfg(test)]
mod tests;
mod turn_scope;
mod view;
mod words;

pub use view::Changes;
pub(crate) use view::operation;

pub const NAVIGATION_STYLE: &str = include_str!("navigation.css");
