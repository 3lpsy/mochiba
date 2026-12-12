use std::{fmt, fs::OpenOptions, io::Read, path::Path};

use http::{HeaderMap, HeaderName, HeaderValue};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};

#[derive(Default)]
struct PrivateHeaders(HeaderMap);

impl<'de> Deserialize<'de> for PrivateHeaders {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct HeadersVisitor;
        impl<'de> Visitor<'de> for HeadersVisitor {
            type Value = PrivateHeaders;
            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a bounded JSON object of unique export headers")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut values: M) -> Result<Self::Value, M::Error> {
                let mut result = HeaderMap::new();
                while let Some((name, value)) = values.next_entry::<String, String>()? {
                    let name: HeaderName = name
                        .parse()
                        .map_err(|_| de::Error::custom("invalid export header name"))?;
                    if result.len() == 16
                        || result.contains_key(&name)
                        || matches!(
                            name.as_str(),
                            "host"
                                | "content-length"
                                | "content-type"
                                | "content-encoding"
                                | "connection"
                                | "transfer-encoding"
                                | "cookie"
                                | "proxy-authorization"
                        )
                    {
                        return Err(de::Error::custom(
                            "duplicate, forbidden or excessive export headers",
                        ));
                    }
                    if value.is_empty() || value.len() > 4096 {
                        return Err(de::Error::custom("invalid export header value"));
                    }
                    let mut value: HeaderValue = value
                        .parse()
                        .map_err(|_| de::Error::custom("invalid export header value"))?;
                    value.set_sensitive(true);
                    result.insert(name, value);
                }
                Ok(PrivateHeaders(result))
            }
        }
        deserializer.deserialize_map(HeadersVisitor)
    }
}

pub(crate) fn read(path: Option<&Path>) -> Result<HeaderMap, String> {
    let Some(path) = path else {
        return Ok(HeaderMap::new());
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Resolve secret-volume links, then reject non-regular opened descriptors without waiting.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| "telemetry.tracing.headers_file could not be opened")?;
    let metadata = file
        .metadata()
        .map_err(|_| "telemetry.tracing.headers_file metadata could not be read")?;
    if !metadata.is_file() || metadata.len() > 8192 {
        return Err(
            "telemetry.tracing.headers_file must be a regular JSON file of at most 8192 bytes"
                .into(),
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o007 != 0 {
            return Err(
                "telemetry.tracing.headers_file must not be accessible to other users".into(),
            );
        }
    }
    let mut bytes = Vec::new();
    file.take(8193)
        .read_to_end(&mut bytes)
        .map_err(|_| "telemetry.tracing.headers_file could not be read")?;
    if bytes.len() > 8192 {
        return Err("telemetry.tracing.headers_file exceeds 8192 bytes".into());
    }
    let parsed = serde_json::from_slice::<PrivateHeaders>(&bytes);
    bytes.fill(0);
    parsed.map(|headers| headers.0).map_err(|_| {
        "telemetry.tracing.headers_file must contain unique valid export headers".into()
    })
}

#[cfg(test)]
pub(crate) fn parse(value: &[u8]) -> Result<HeaderMap, serde_json::Error> {
    serde_json::from_slice::<PrivateHeaders>(value).map(|headers| headers.0)
}
