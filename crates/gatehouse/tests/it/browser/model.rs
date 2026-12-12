use super::fixture::Fixture;
use serde_json::Value;
use thirtyfour::WebDriver;

pub type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub struct Browser {
    pub page: Page,
    pub fixture: Fixture,
}
pub struct Page {
    pub driver: WebDriver,
    pub output: std::path::PathBuf,
}
impl std::ops::Deref for Browser {
    type Target = Page;
    fn deref(&self) -> &Self::Target {
        &self.page
    }
}

pub fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}
