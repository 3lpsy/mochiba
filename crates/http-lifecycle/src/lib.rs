mod lifecycle;
mod serve;
pub use lifecycle::HttpLifecycle;
pub use serve::serve_http;
#[cfg(test)]
mod tests;
