mod send;
#[cfg(test)]
mod tests;

pub use send::{DynamicDeliveryResult, DynamicSendParams, send_dynamic};
