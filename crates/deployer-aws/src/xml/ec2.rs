use std::collections::BTreeMap;

use crate::xml::parser::{XmlError, XmlEvent, parse_xml};

const MAX_ERROR_CODE_BYTES: usize = 128;
const INST_PREFIX: &[&str] = &[
    "DescribeInstancesResponse",
    "reservationSet",
    "item",
    "instancesSet",
    "item",
];
const NEXT_TOKEN: &[&str] = &["DescribeInstancesResponse", "nextToken"];

/// Instance metadata extracted from `DescribeInstancesResponse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ec2Instance {
    pub(crate) instance_id: String,
    pub(crate) state: String,
    pub(crate) subnet_id: String,
    pub(crate) tags: BTreeMap<String, String>,
}

/// One page of `DescribeInstancesResponse` results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DescribeInstancesPage {
    pub(crate) instances: Vec<Ec2Instance>,
    pub(crate) next_token: Option<String>,
}

#[derive(Default)]
struct DescribeState {
    saw_root: bool,
    instances: Vec<Ec2Instance>,
    next_token: Option<String>,
    next_token_buf: String,
    current: Option<Ec2Instance>,
    tag_key: String,
    tag_value: String,
}

impl DescribeState {
    fn handle(&mut self, event: XmlEvent<'_>) {
        match event {
            XmlEvent::Start { path } => self.on_start(path),
            XmlEvent::Text { path, text } => self.on_text(path, &text),
            XmlEvent::End { path } => self.on_end(path),
        }
    }

    fn on_start(&mut self, path: &[String]) {
        if is_path_eq(path, &["DescribeInstancesResponse"]) {
            self.saw_root = true;
        } else if is_path_eq(path, NEXT_TOKEN) {
            self.next_token_buf.clear();
        } else if let Some(rel) = strip_path_prefix(path, INST_PREFIX) {
            if rel.is_empty() {
                self.current = Some(Ec2Instance {
                    instance_id: String::new(),
                    state: String::new(),
                    subnet_id: String::new(),
                    tags: BTreeMap::new(),
                });
            } else if is_path_eq(rel, &["tagSet", "item"]) {
                self.tag_key.clear();
                self.tag_value.clear();
            }
        }
    }

    fn on_text(&mut self, path: &[String], text: &str) {
        if is_path_eq(path, NEXT_TOKEN) {
            self.next_token_buf.push_str(text);
            return;
        }
        let Some(rel) = strip_path_prefix(path, INST_PREFIX) else {
            return;
        };
        if let Some(inst) = self.current.as_mut() {
            if is_path_eq(rel, &["instanceId"]) {
                inst.instance_id.push_str(text);
                return;
            }
            if is_path_eq(rel, &["instanceState", "name"]) {
                inst.state.push_str(text);
                return;
            }
            if is_path_eq(rel, &["subnetId"]) {
                inst.subnet_id.push_str(text);
                return;
            }
        }
        if is_path_eq(rel, &["tagSet", "item", "key"]) {
            self.tag_key.push_str(text);
        } else if is_path_eq(rel, &["tagSet", "item", "value"]) {
            self.tag_value.push_str(text);
        }
    }

    fn on_end(&mut self, path: &[String]) {
        if is_path_eq(path, NEXT_TOKEN) {
            let trimmed = self.next_token_buf.trim();
            if !trimmed.is_empty() {
                self.next_token = Some(trimmed.to_owned());
            }
            self.next_token_buf.clear();
            return;
        }
        let Some(rel) = strip_path_prefix(path, INST_PREFIX) else {
            return;
        };
        if is_path_eq(rel, &["tagSet", "item"]) {
            if let Some(inst) = self.current.as_mut()
                && !self.tag_key.is_empty()
            {
                inst.tags
                    .insert(self.tag_key.clone(), self.tag_value.clone());
            }
            self.tag_key.clear();
            self.tag_value.clear();
        } else if rel.is_empty()
            && let Some(inst) = self.current.take()
        {
            self.instances.push(Ec2Instance {
                instance_id: inst.instance_id.trim().to_owned(),
                state: inst.state.trim().to_owned(),
                subnet_id: inst.subnet_id.trim().to_owned(),
                tags: inst.tags,
            });
        }
    }
}

/// Extracts non-empty `<instanceId>` elements from `RunInstancesResponse`.
pub(crate) fn parse_run_instances(xml: &str) -> Result<Vec<String>, XmlError> {
    let ids = parse_instance_id_list(xml, "RunInstancesResponse", true)?;
    if ids.is_empty() {
        return Err(XmlError::Malformed);
    }
    Ok(ids)
}

/// Extracts top-level instance items and `nextToken` from `DescribeInstancesResponse`.
pub(crate) fn parse_describe_instances(xml: &str) -> Result<DescribeInstancesPage, XmlError> {
    let mut state = DescribeState::default();
    parse_xml(xml, |event| {
        state.handle(event);
        Ok(())
    })?;
    if !state.saw_root {
        return Err(XmlError::Malformed);
    }
    Ok(DescribeInstancesPage {
        instances: state.instances,
        next_token: state.next_token,
    })
}

/// Extracts terminated `<instanceId>` elements from `TerminateInstancesResponse`.
pub(crate) fn parse_terminate_instances(xml: &str) -> Result<Vec<String>, XmlError> {
    parse_instance_id_list(xml, "TerminateInstancesResponse", false)
}

/// Extracts the first safe ASCII `<Code>` from an EC2 `<Response><Errors><Error>` payload.
pub(crate) fn parse_error_code(xml: &str) -> Option<String> {
    const CODE_PATH: &[&str] = &["Response", "Errors", "Error", "Code"];
    let mut buf = String::new();
    let mut first_code: Option<String> = None;

    let result = parse_xml(xml, |event| {
        match event {
            XmlEvent::Start { path } if is_path_eq(path, CODE_PATH) && first_code.is_none() => {
                buf.clear();
            }
            XmlEvent::Text { path, text }
                if is_path_eq(path, CODE_PATH) && first_code.is_none() =>
            {
                buf.push_str(&text);
            }
            XmlEvent::End { path } if is_path_eq(path, CODE_PATH) && first_code.is_none() => {
                let trimmed = buf.trim();
                if !trimmed.is_empty()
                    && trimmed.len() <= MAX_ERROR_CODE_BYTES
                    && trimmed.bytes().all(|byte| byte.is_ascii_graphic())
                {
                    first_code = Some(trimmed.to_owned());
                }
                buf.clear();
            }
            _ => {}
        }
        Ok(())
    });

    result.ok().and(first_code)
}

fn parse_instance_id_list(
    xml: &str,
    root: &str,
    reject_empty_item: bool,
) -> Result<Vec<String>, XmlError> {
    let root_path = [root];
    let id_path = [root, "instancesSet", "item", "instanceId"];
    let mut saw_root = false;
    let mut ids = Vec::new();
    let mut current_id = String::new();

    parse_xml(xml, |event| {
        match event {
            XmlEvent::Start { path } => {
                if is_path_eq(path, &root_path) {
                    saw_root = true;
                } else if is_path_eq(path, &id_path) {
                    current_id.clear();
                }
            }
            XmlEvent::Text { path, text } if is_path_eq(path, &id_path) => {
                current_id.push_str(&text);
            }
            XmlEvent::End { path } if is_path_eq(path, &id_path) => {
                let trimmed = current_id.trim();
                if trimmed.is_empty() {
                    if reject_empty_item {
                        return Err(XmlError::Malformed);
                    }
                } else {
                    ids.push(trimmed.to_owned());
                }
                current_id.clear();
            }
            _ => {}
        }
        Ok(())
    })?;

    if !saw_root {
        return Err(XmlError::Malformed);
    }
    Ok(ids)
}

fn strip_path_prefix<'a>(path: &'a [String], prefix: &[&str]) -> Option<&'a [String]> {
    (path.len() >= prefix.len() && is_path_eq(&path[..prefix.len()], prefix))
        .then(|| &path[prefix.len()..])
}

fn is_path_eq(path: &[String], expected: &[&str]) -> bool {
    path.len() == expected.len() && path.iter().zip(expected).all(|(a, b)| a == b)
}
