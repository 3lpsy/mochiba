use super::{super::model::Result, otlp_policy};
use opentelemetry_proto::tonic::{
    collector::trace::v1::ExportTraceServiceRequest,
    common::v1::{KeyValue, any_value::Value as Scalar},
};
use prost::Message;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone)]
pub struct ObservedSpan {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: String,
    pub name: String,
    pub kind: i32,
    pub attributes: BTreeMap<String, Value>,
}
pub struct Resource<'a> {
    pub source: Option<&'a str>,
    pub version: &'a str,
}

fn text(value: &str) -> Result {
    if value.len() > 256 {
        return Err("OTLP text exceeds bound".into());
    }
    Ok(())
}
fn attributes(values: &[KeyValue]) -> Result<BTreeMap<String, Value>> {
    if values.len() > 8 {
        return Err("OTLP attribute count exceeds bound".into());
    }
    let mut result = BTreeMap::new();
    for pair in values {
        text(&pair.key)?;
        let value = match pair.value.as_ref().and_then(|value| value.value.as_ref()) {
            Some(Scalar::StringValue(value)) => {
                text(value)?;
                json!(value)
            }
            Some(Scalar::IntValue(value)) => json!(value),
            _ => return Err("unique scalar OTLP attribute required".into()),
        };
        if result.insert(pair.key.clone(), value).is_some() {
            return Err("duplicate OTLP attribute".into());
        }
    }
    Ok(result)
}
fn hexadecimal(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(char::from(HEX[usize::from(byte >> 4)]));
        result.push(char::from(HEX[usize::from(byte & 15)]));
    }
    result
}

pub fn decode(raw: &[u8], expected: &Resource<'_>) -> Result<Vec<ObservedSpan>> {
    if raw.is_empty() || raw.len() > 1024 * 1024 {
        return Err("bounded OTLP batch required".into());
    }
    let request = ExportTraceServiceRequest::decode(raw)?;
    if request.encode_to_vec() != raw {
        return Err("noncanonical or unknown OTLP fields".into());
    }
    let mut expected_resource = BTreeMap::from([
        ("service.name".to_owned(), json!("gatehouse")),
        ("service.version".to_owned(), json!(expected.version)),
        ("deployment.environment.name".to_owned(), json!("test")),
    ]);
    if let Some(source) = expected.source {
        expected_resource.insert("vcs.ref.head.revision".to_owned(), json!(source));
    }
    let mut result = Vec::new();
    let mut identities = std::collections::BTreeSet::new();
    for group in request.resource_spans {
        let resource = group.resource.ok_or("complete OTLP resource required")?;
        let known_resource = opentelemetry_proto::tonic::resource::v1::Resource {
            attributes: resource.attributes.clone(),
            ..Default::default()
        };
        if resource.encode_to_vec() != known_resource.encode_to_vec() {
            return Err("unsupported OTLP resource fields".into());
        }
        if attributes(&resource.attributes)? != expected_resource
            || resource.dropped_attributes_count != 0
            || !group.schema_url.is_empty()
        {
            return Err("OTLP resource differs".into());
        }
        for scoped in group.scope_spans {
            let scope = scoped.scope.ok_or("complete OTLP scope required")?;
            if scope.name != "gatehouse.explicit"
                || !scope.version.is_empty()
                || !scope.attributes.is_empty()
                || scope.dropped_attributes_count != 0
                || !scoped.schema_url.is_empty()
            {
                return Err("OTLP scope differs".into());
            }
            for span in scoped.spans {
                if result.len() == 32 {
                    return Err("OTLP batch exceeds exporter span bound".into());
                }
                if span.trace_id.len() != 16
                    || span.trace_id.iter().all(|byte| *byte == 0)
                    || span.span_id.len() != 8
                    || span.span_id.iter().all(|byte| *byte == 0)
                    || !matches!(span.parent_span_id.len(), 0 | 8)
                    || !span.trace_state.is_empty()
                {
                    return Err("invalid explicit OTLP trace context".into());
                }
                if !otlp_policy::is_name(&span.name)
                    || !matches!(span.kind, 1..=3)
                    || span.start_time_unix_nano == 0
                    || span.start_time_unix_nano > span.end_time_unix_nano
                    || !span.events.is_empty()
                    || !span.links.is_empty()
                {
                    return Err("unexpected or incomplete OTLP operation".into());
                }
                let values = attributes(&span.attributes)?;
                if values
                    .iter()
                    .any(|(key, value)| !otlp_policy::is_allowed(key, value))
                {
                    return Err("unexpected private OTLP attribute".into());
                }
                if let Some(status) = span.status
                    && (!matches!(status.code, 0..=2)
                        || (!status.message.is_empty()
                            && !otlp_policy::ERRORS.contains(&status.message.as_str())))
                {
                    return Err("unexpected OTLP status text".into());
                }
                let trace_id = hexadecimal(&span.trace_id);
                let span_id = hexadecimal(&span.span_id);
                if !identities.insert((trace_id.clone(), span_id.clone())) {
                    return Err("unique OTLP spans required".into());
                }
                result.push(ObservedSpan {
                    trace_id,
                    span_id,
                    parent_span_id: hexadecimal(&span.parent_span_id),
                    name: span.name,
                    kind: span.kind,
                    attributes: values,
                });
            }
        }
    }
    if result.is_empty() {
        return Err("nonempty OTLP spans required".into());
    }
    Ok(result)
}
