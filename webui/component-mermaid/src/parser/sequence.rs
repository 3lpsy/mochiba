//! Sequence diagram parser supporting participants, actors, arrows, notes, and blocks.

use crate::model::{
    MAX_MERMAID_EDGES, MAX_MERMAID_NODES, RenderError, SeqItem, SeqParticipant, SequenceDiagram,
};
use crate::parser::dispatch::unquote;

pub(super) fn parse(body: &[String]) -> Result<SequenceDiagram, RenderError> {
    let mut diagram = SequenceDiagram {
        participants: Vec::new(),
        items: Vec::new(),
    };

    for line in body {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("autonumber")
            || trimmed.starts_with("activate ")
            || trimmed.starts_with("deactivate ")
            || trimmed.starts_with("title ")
        {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("participant ")
            .or_else(|| trimmed.strip_prefix("actor "))
        {
            let is_actor = trimmed.starts_with("actor ");
            let (id, label) = parse_participant_decl(rest);
            ensure_participant(&mut diagram.participants, &id, Some(label), is_actor)?;
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("Note ")
            .or_else(|| trimmed.strip_prefix("note "))
        {
            if let Some(note) = parse_note(&mut diagram.participants, rest)? {
                push_item(&mut diagram.items, note)?;
            }
            continue;
        }
        if let Some((kind, label)) = parse_block_start(trimmed) {
            push_item(
                &mut diagram.items,
                SeqItem::BlockStart {
                    kind: kind.to_owned(),
                    label: label.to_owned(),
                },
            )?;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("else") {
            push_item(
                &mut diagram.items,
                SeqItem::BlockDivider {
                    label: rest.trim().to_owned(),
                },
            )?;
            continue;
        }
        if trimmed == "end" {
            push_item(&mut diagram.items, SeqItem::BlockEnd)?;
            continue;
        }
        if let Some(msg) = parse_message(&mut diagram.participants, trimmed)? {
            push_item(&mut diagram.items, msg)?;
        }
    }

    if diagram.participants.is_empty() {
        return Err(RenderError::EmptyDiagram);
    }
    Ok(diagram)
}

fn push_item(items: &mut Vec<SeqItem>, item: SeqItem) -> Result<(), RenderError> {
    if items.len() >= MAX_MERMAID_EDGES {
        return Err(RenderError::TooManyEdges);
    }
    items.push(item);
    Ok(())
}

fn parse_participant_decl(rest: &str) -> (String, String) {
    if let Some((id, alias)) = rest.split_once(" as ") {
        (id.trim().to_owned(), unquote(alias))
    } else {
        let id = rest.trim().to_owned();
        (id.clone(), id)
    }
}

fn ensure_participant(
    participants: &mut Vec<SeqParticipant>,
    id: &str,
    label: Option<String>,
    is_actor: bool,
) -> Result<usize, RenderError> {
    let clean = id.trim();
    if let Some(idx) = participants.iter().position(|p| p.id == clean) {
        if let Some(lbl) = label
            && !lbl.is_empty()
        {
            participants[idx].label = lbl;
        }
        if is_actor {
            participants[idx].is_actor = true;
        }
        return Ok(idx);
    }
    if participants.len() >= MAX_MERMAID_NODES {
        return Err(RenderError::TooManyNodes);
    }
    let idx = participants.len();
    participants.push(SeqParticipant {
        id: clean.to_owned(),
        label: label.unwrap_or_else(|| clean.to_owned()),
        is_actor,
    });
    Ok(idx)
}

fn parse_block_start(line: &str) -> Option<(&str, &str)> {
    for kind in ["loop", "alt", "opt", "par", "critical", "rect"] {
        if let Some(rest) = line.strip_prefix(kind)
            && (rest.is_empty() || rest.starts_with(' '))
        {
            return Some((kind, rest.trim()));
        }
    }
    None
}

fn parse_note(
    participants: &mut Vec<SeqParticipant>,
    rest: &str,
) -> Result<Option<SeqItem>, RenderError> {
    let Some((target_part, text_part)) = rest.split_once(':') else {
        return Ok(None);
    };
    let targets = target_part
        .trim()
        .strip_prefix("right of ")
        .or_else(|| target_part.trim().strip_prefix("left of "))
        .or_else(|| target_part.trim().strip_prefix("over "))
        .unwrap_or(target_part.trim());
    let mut ids = Vec::new();
    for raw in targets.split(',') {
        let name = raw.trim();
        if !name.is_empty() {
            ids.push(ensure_participant(participants, name, None, false)?);
        }
    }
    if ids.is_empty() {
        return Ok(None);
    }
    Ok(Some(SeqItem::Note {
        participants: ids,
        text: unquote(text_part),
    }))
}

fn parse_message(
    participants: &mut Vec<SeqParticipant>,
    line: &str,
) -> Result<Option<SeqItem>, RenderError> {
    const ARROWS: &[(&str, bool, bool)] = &[
        ("-->>", true, false),
        ("->>", false, false),
        ("--x", true, true),
        ("-x", false, true),
        ("--)", true, false),
        ("-)", false, false),
        ("-->", true, false),
        ("->", false, false),
    ];
    for &(arrow, is_dashed, is_cross) in ARROWS {
        if let Some((from_raw, rest)) = line.split_once(arrow) {
            let (to_raw, label_raw) = rest.split_once(':').unwrap_or((rest, ""));
            let to_clean = to_raw.trim().trim_start_matches(['+', '-']).trim();
            let from_clean = from_raw.trim();
            if from_clean.is_empty() || to_clean.is_empty() {
                continue;
            }
            let from = ensure_participant(participants, from_clean, None, false)?;
            let to = ensure_participant(participants, to_clean, None, false)?;
            return Ok(Some(SeqItem::Message {
                from,
                to,
                label: unquote(label_raw),
                is_dashed,
                is_cross,
            }));
        }
    }
    Ok(None)
}
