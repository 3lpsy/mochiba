use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Agent {
    name: String,
    mode: String,
    #[serde(default)]
    hidden: bool,
}

impl Agent {
    pub fn is_primary_plan(&self) -> bool {
        self.name == "plan" && matches!(self.mode.as_str(), "primary" | "all") && !self.hidden
    }
}
