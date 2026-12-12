/// The textarea keeps one disposable space so mobile keyboards emit deletion events.
pub(crate) const SENTINEL: &str = " ";
pub(crate) fn committed(value: &str) -> Option<Vec<u8>> {
    if value.is_empty() {
        return Some(vec![127]);
    }
    let text = value.strip_prefix(SENTINEL).unwrap_or(value);
    if text.is_empty() {
        return None;
    }
    Some(text.replace("\r\n", "\r").replace('\n', "\r").into_bytes())
}
#[cfg(test)]
mod tests;
