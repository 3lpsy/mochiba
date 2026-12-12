//! Pure-Rust bounded LaTeX-to-`MathML` converter for offline inline and display math.

mod parse;
mod symbols;

pub use parse::latex_to_mathml;
