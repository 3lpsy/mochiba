use crate::{WireError, identifier};
use serde_json::Value;
#[derive(Clone, Copy, Debug)]
pub enum SessionRestoration {
    Resume,
    Load,
}
impl SessionRestoration {
    pub const fn method(self) -> &'static str {
        match self {
            Self::Resume => "session/resume",
            Self::Load => "session/load",
        }
    }
}

#[derive(Debug)]
pub struct Capabilities {
    pub restoration: Option<SessionRestoration>,
    pub supports_images: bool,
    pub offers_gemini_key: bool,
    pub version: Option<String>,
}
impl Capabilities {
    pub fn parse(value: &Value) -> Result<Self, WireError> {
        if value["protocolVersion"].as_u64() != Some(1) {
            return Err(WireError);
        }
        let caps = &value["agentCapabilities"];
        if !caps.is_object() {
            return Err(WireError);
        }
        Ok(Self {
            restoration: if caps["sessionCapabilities"]["resume"].is_object() {
                Some(SessionRestoration::Resume)
            } else if caps["loadSession"] == true {
                Some(SessionRestoration::Load)
            } else {
                None
            },
            supports_images: caps["promptCapabilities"]["image"] == true,
            offers_gemini_key: value["authMethods"]
                .as_array()
                .is_some_and(|v| v.iter().any(|m| m["id"] == "gemini-api-key")),
            version: value["agentInfo"]["version"]
                .as_str()
                .and_then(|v| identifier(v).ok())
                .map(str::to_owned),
        })
    }
}
#[derive(Debug, Default)]
pub struct ModelSelector {
    pub option_id: Option<String>,
    pub values: Vec<String>,
    pub current: Option<String>,
}
impl ModelSelector {
    pub fn parse(session: &Value) -> Result<Self, WireError> {
        let mut selector = Self::default();
        if let Some(option) = session["configOptions"].as_array().and_then(|options| {
            options
                .iter()
                .find(|o| o["category"] == "model" && o["type"] == "select")
        }) {
            selector.option_id = Some(identifier(option["id"].as_str().ok_or(WireError)?)?.into());
            selector.current = option["currentValue"].as_str().map(str::to_owned);
            for item in option["options"].as_array().ok_or(WireError)? {
                if let Some(group) = item["options"].as_array() {
                    for item in group {
                        selector.push(&item["value"])?;
                    }
                } else {
                    selector.push(&item["value"])?;
                }
            }
        } else if let Some(models) = session["models"]["availableModels"].as_array() {
            selector.current = session["models"]["currentModelId"]
                .as_str()
                .map(str::to_owned);
            for m in models {
                selector.push(&m["modelId"])?;
            }
        }
        if let Some(id) = &selector.current {
            identifier(id)?;
        }
        Ok(selector)
    }
    fn push(&mut self, value: &Value) -> Result<(), WireError> {
        let name = identifier(value.as_str().ok_or(WireError)?)?;
        if self.values.len() >= 128 || name.len() > 256 {
            return Err(WireError);
        }
        if !self.values.iter().any(|id| id == name) {
            self.values.push(name.into());
        }
        Ok(())
    }
}
