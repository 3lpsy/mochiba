use crate::{Gatehouse, ServerError};

impl Gatehouse {
    pub fn browser_origin(&self) -> Option<&str> {
        self.browser_origin.as_deref()
    }

    pub fn editor_origin(&self) -> Option<&str> {
        self.editor_origin.as_deref()
    }

    pub fn preview_origin(&self) -> Option<&str> {
        self.preview_origin.as_deref()
    }

    pub fn with_browser_origin(mut self, origin: &str) -> Result<Self, ServerError> {
        self.browser_origin = Some(distinct_origin(
            origin,
            &[self.editor_origin(), self.preview_origin()],
        )?);
        Ok(self)
    }

    pub fn with_editor_origin(mut self, origin: &str) -> Result<Self, ServerError> {
        self.editor_origin = Some(distinct_origin(
            origin,
            &[self.browser_origin(), self.preview_origin()],
        )?);
        Ok(self)
    }

    pub fn with_preview_origin(mut self, origin: &str) -> Result<Self, ServerError> {
        self.preview_origin = Some(distinct_origin(
            origin,
            &[self.browser_origin(), self.editor_origin()],
        )?);
        Ok(self)
    }
}

fn distinct_origin(origin: &str, others: &[Option<&str>]) -> Result<String, ServerError> {
    let url = url::Url::parse(origin).map_err(|_| ServerError::Invalid)?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https" || (url.scheme() == "http" && local))
    {
        return Err(ServerError::Invalid);
    }
    let normalized = url.origin().ascii_serialization();
    if others.contains(&Some(normalized.as_str())) {
        return Err(ServerError::Invalid);
    }
    Ok(normalized)
}
