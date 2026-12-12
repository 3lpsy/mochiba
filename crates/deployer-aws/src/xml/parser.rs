pub(crate) const MAX_XML_DEPTH: usize = 32;
pub(crate) const MAX_XML_ELEMENTS: usize = 100_000;

/// Errors produced by the bounded streaming XML parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XmlError {
    Malformed,
    ForbiddenDoctype,
    DepthExceeded,
    ElementLimitExceeded,
}

/// Path-tagged streaming events emitted during XML traversal.
pub(crate) enum XmlEvent<'a> {
    Start { path: &'a [String] },
    Text { path: &'a [String], text: String },
    End { path: &'a [String] },
}

struct ParseState {
    stack: Vec<String>,
    element_count: usize,
    saw_root_closed: bool,
}

/// Parses a single-root XML document while rejecting `<!DOCTYPE`/`<!ENTITY` and enforcing bounds.
pub(crate) fn parse_xml<F>(input: &str, mut on_event: F) -> Result<(), XmlError>
where
    F: FnMut(XmlEvent<'_>) -> Result<(), XmlError>,
{
    let mut rest = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut state = ParseState {
        stack: Vec::new(),
        element_count: 0,
        saw_root_closed: false,
    };

    while !rest.is_empty() {
        if let Some(after_lt) = rest.strip_prefix('<') {
            rest = handle_markup(after_lt, &mut state, &mut on_event)?;
        } else {
            let next_lt = rest.find('<').unwrap_or(rest.len());
            let chunk = &rest[..next_lt];
            rest = &rest[next_lt..];
            if state.stack.is_empty() {
                if !chunk.trim().is_empty() {
                    return Err(XmlError::Malformed);
                }
            } else {
                let text = decode_entities(chunk)?;
                on_event(XmlEvent::Text {
                    path: &state.stack,
                    text,
                })?;
            }
        }
    }

    if !state.stack.is_empty() || state.element_count == 0 {
        return Err(XmlError::Malformed);
    }
    Ok(())
}

fn handle_markup<'a, F>(
    after_lt: &'a str,
    state: &mut ParseState,
    on_event: &mut F,
) -> Result<&'a str, XmlError>
where
    F: FnMut(XmlEvent<'_>) -> Result<(), XmlError>,
{
    if let Some(comment) = after_lt.strip_prefix("!--") {
        let end = comment.find("-->").ok_or(XmlError::Malformed)?;
        return Ok(&comment[end + 3..]);
    }
    if let Some(cdata) = after_lt.strip_prefix("![CDATA[") {
        if state.stack.is_empty() {
            return Err(XmlError::Malformed);
        }
        let end = cdata.find("]]>").ok_or(XmlError::Malformed)?;
        let text = cdata[..end].to_owned();
        on_event(XmlEvent::Text {
            path: &state.stack,
            text,
        })?;
        return Ok(&cdata[end + 3..]);
    }
    if let Some(pi) = after_lt.strip_prefix('?') {
        let end = pi.find("?>").ok_or(XmlError::Malformed)?;
        return Ok(&pi[end + 2..]);
    }
    if after_lt.starts_with('!') {
        let bytes = after_lt.as_bytes();
        if bytes
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"!DOCTYPE"))
            || bytes
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"!ENTITY"))
        {
            return Err(XmlError::ForbiddenDoctype);
        }
        return Err(XmlError::Malformed);
    }
    if let Some(close) = after_lt.strip_prefix('/') {
        let end = close.find('>').ok_or(XmlError::Malformed)?;
        let raw_name = close[..end].trim();
        let name = extract_local_name(raw_name)?;
        if state.stack.last().map(String::as_str) != Some(name) {
            return Err(XmlError::Malformed);
        }
        on_event(XmlEvent::End { path: &state.stack })?;
        state.stack.pop();
        if state.stack.is_empty() {
            state.saw_root_closed = true;
        }
        return Ok(&close[end + 1..]);
    }

    if state.saw_root_closed {
        return Err(XmlError::Malformed);
    }
    state.element_count += 1;
    if state.element_count > MAX_XML_ELEMENTS {
        return Err(XmlError::ElementLimitExceeded);
    }
    let (raw_tag, rest) = split_open_tag(after_lt)?;
    let (body, is_self_closing) = match raw_tag.strip_suffix('/') {
        Some(trimmed) => (trimmed, true),
        None => (raw_tag, false),
    };
    let name_end = body
        .find(|ch: char| ch.is_ascii_whitespace())
        .unwrap_or(body.len());
    let name = extract_local_name(&body[..name_end])?.to_owned();
    if state.stack.len() >= MAX_XML_DEPTH {
        return Err(XmlError::DepthExceeded);
    }
    state.stack.push(name);
    on_event(XmlEvent::Start { path: &state.stack })?;
    if is_self_closing {
        on_event(XmlEvent::End { path: &state.stack })?;
        state.stack.pop();
        if state.stack.is_empty() {
            state.saw_root_closed = true;
        }
    }
    Ok(rest)
}

fn split_open_tag(input: &str) -> Result<(&str, &str), XmlError> {
    let mut quote: Option<u8> = None;
    for (idx, byte) in input.bytes().enumerate() {
        match quote {
            Some(q) if byte == q => quote = None,
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            None if byte == b'>' => return Ok((&input[..idx], &input[idx + 1..])),
            None if byte == b'<' => return Err(XmlError::Malformed),
            Some(_) | None => {}
        }
    }
    Err(XmlError::Malformed)
}

fn extract_local_name(raw_name: &str) -> Result<&str, XmlError> {
    if let Some((prefix, local)) = raw_name.split_once(':') {
        if is_valid_xml_ident(prefix) && is_valid_xml_ident(local) {
            return Ok(local);
        }
        return Err(XmlError::Malformed);
    }
    if is_valid_xml_ident(raw_name) {
        Ok(raw_name)
    } else {
        Err(XmlError::Malformed)
    }
}

fn is_valid_xml_ident(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn decode_entities(raw: &str) -> Result<String, XmlError> {
    if !raw.contains('&') {
        return Ok(raw.to_owned());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let semi = after.find(';').ok_or(XmlError::Malformed)?;
        let entity = &after[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let code =
                    u32::from_str_radix(&entity[2..], 16).map_err(|_| XmlError::Malformed)?;
                out.push(decode_char_ref(code)?);
            }
            _ if entity.starts_with('#') => {
                let code = entity[1..]
                    .parse::<u32>()
                    .map_err(|_| XmlError::Malformed)?;
                out.push(decode_char_ref(code)?);
            }
            _ => return Err(XmlError::Malformed),
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn decode_char_ref(code: u32) -> Result<char, XmlError> {
    if code == 0 {
        return Err(XmlError::Malformed);
    }
    char::from_u32(code).ok_or(XmlError::Malformed)
}
