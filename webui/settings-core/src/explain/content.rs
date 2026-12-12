pub(super) struct Node {
    pub label: &'static str,
    pub detail: &'static str,
    pub concept: &'static str,
}

pub(super) struct Concept {
    pub title: &'static str,
    pub summary: &'static str,
    pub inputs: [Node; 2],
    pub steps: [Node; 2],
    pub points: [&'static str; 3],
    pub note: &'static str,
    pub related: [&'static str; 3],
}

pub(super) fn node(label: &'static str, detail: &'static str, concept: &'static str) -> Node {
    Node {
        label,
        detail,
        concept,
    }
}

pub(super) fn lookup(key: &str) -> Option<Concept> {
    super::workspace_network::lookup(key)
        .or_else(|| super::runtimes::lookup(key))
        .or_else(|| super::connections::lookup(key))
        .or_else(|| super::resources::lookup(key))
        .or_else(|| super::administration::lookup(key))
}
