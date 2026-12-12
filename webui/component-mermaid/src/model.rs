//! Pure-Rust AST and safety bounds for offline Mermaid diagram rendering.

pub const MAX_MERMAID_SOURCE_BYTES: usize = 64 * 1024;
pub const MAX_MERMAID_NODES: usize = 200;
pub const MAX_MERMAID_EDGES: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    SourceTooLarge,
    TooManyNodes,
    TooManyEdges,
    UnsupportedType(String),
    EmptyDiagram,
    ParseError(String),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SourceTooLarge => {
                write!(f, "Diagram source exceeds the 64 KiB rendering limit.")
            }
            Self::TooManyNodes => {
                write!(
                    f,
                    "Diagram exceeds the {MAX_MERMAID_NODES}-node rendering limit."
                )
            }
            Self::TooManyEdges => {
                write!(
                    f,
                    "Diagram exceeds the {MAX_MERMAID_EDGES}-edge rendering limit."
                )
            }
            Self::UnsupportedType(kind) => {
                write!(
                    f,
                    "Diagram type `{kind}` is not supported by the offline renderer."
                )
            }
            Self::EmptyDiagram => write!(f, "Diagram has no renderable elements."),
            Self::ParseError(detail) => write!(f, "Could not parse diagram: {detail}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    TopDown,
    BottomTop,
    LeftRight,
    RightLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NodeShape {
    #[default]
    Rect,
    Rounded,
    Stadium,
    Diamond,
    Circle,
    Hexagon,
    Subroutine,
    Cylinder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EdgeStyle {
    #[default]
    Solid,
    Dashed,
    Thick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub lines: Vec<String>,
    pub shape: NodeShape,
    pub is_terminal: bool,
    pub subgraph: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub style: EdgeStyle,
    pub has_arrow: bool,
    pub start_marker: Option<String>,
    pub end_marker: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subgraph {
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowGraph {
    pub direction: Direction,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub subgraphs: Vec<Subgraph>,
}

impl FlowGraph {
    pub fn ensure_node(
        &mut self,
        id: &str,
        label: Option<String>,
        shape: Option<NodeShape>,
        subgraph: Option<usize>,
    ) -> Result<(), RenderError> {
        if let Some(existing) = self.nodes.iter_mut().find(|node| node.id == id) {
            if let Some(lbl) = label
                && !lbl.is_empty()
            {
                existing.label = lbl;
            }
            if let Some(sh) = shape {
                existing.shape = sh;
            }
            if existing.subgraph.is_none() {
                existing.subgraph = subgraph;
            }
            return Ok(());
        }
        if self.nodes.len() >= MAX_MERMAID_NODES {
            return Err(RenderError::TooManyNodes);
        }
        self.nodes.push(GraphNode {
            id: id.to_owned(),
            label: label.unwrap_or_else(|| id.to_owned()),
            lines: Vec::new(),
            shape: shape.unwrap_or(NodeShape::Rect),
            is_terminal: false,
            subgraph,
        });
        Ok(())
    }

    pub fn push_edge(&mut self, edge: GraphEdge) -> Result<(), RenderError> {
        if self.edges.len() >= MAX_MERMAID_EDGES {
            return Err(RenderError::TooManyEdges);
        }
        self.edges.push(edge);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeqParticipant {
    pub id: String,
    pub label: String,
    pub is_actor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeqItem {
    Message {
        from: usize,
        to: usize,
        label: String,
        is_dashed: bool,
        is_cross: bool,
    },
    Note {
        participants: Vec<usize>,
        text: String,
    },
    BlockStart {
        kind: String,
        label: String,
    },
    BlockDivider {
        label: String,
    },
    BlockEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceDiagram {
    pub participants: Vec<SeqParticipant>,
    pub items: Vec<SeqItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MindmapNode {
    pub label: String,
    pub depth: usize,
    pub children: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MindmapDiagram {
    pub nodes: Vec<MindmapNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PieSlice {
    pub label: String,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PieDiagram {
    pub title: Option<String>,
    pub slices: Vec<PieSlice>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Diagram {
    Flowchart(FlowGraph),
    Sequence(SequenceDiagram),
    State(FlowGraph),
    Class(FlowGraph),
    Er(FlowGraph),
    Mindmap(MindmapDiagram),
    Pie(PieDiagram),
}
