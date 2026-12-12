//! Typed multimedia, Mermaid, `MathML`, and attachment transcript fixtures.

use gatehouse_wire::{
    AttachmentKind, EventEnvelope, HarnessEvent, MessageAttachment, RequestId, SessionAttachment,
    SessionStatus,
};

use crate::data::common::{CLOCK_EPOCH_MS, CLOCK_EPOCH_SECS, command_id, session_id, turn_id};
use crate::data::session_models::{MessagePage, UserMessage};
use crate::data::session_multimedia_files::{SAMPLE_METRICS_CSV, SAMPLE_SCHEMA_JSON};
use crate::data::sessions::base_events;

const ATT_IMG_ID: &str = "01960000-0000-7000-8000-000000000701";
const ATT_PDF_ID: &str = "01960000-0000-7000-8000-000000000702";
const ATT_CSV_ID: &str = "01960000-0000-7000-8000-000000000703";
const ATT_JSON_ID: &str = "01960000-0000-7000-8000-000000000704";

pub fn session_multimedia_attachments() -> Vec<SessionAttachment> {
    let sid = session_id();
    let sha = "a".repeat(64);
    vec![
        SessionAttachment {
            attachment_id: ATT_IMG_ID.parse::<RequestId>().expect("static att id"),
            session_id: sid,
            filename: "architecture.svg".to_owned(),
            media_type: "image/svg+xml".to_owned(),
            kind: AttachmentKind::Svg,
            byte_size: 4_820,
            sha256: sha.clone(),
            width: None,
            height: None,
            has_preview: false,
            created_at_unix_seconds: CLOCK_EPOCH_SECS,
        },
        SessionAttachment {
            attachment_id: ATT_PDF_ID.parse::<RequestId>().expect("static att id"),
            session_id: sid,
            filename: "protocol-spec.pdf".to_owned(),
            media_type: "application/pdf".to_owned(),
            kind: AttachmentKind::Pdf,
            byte_size: 184_320,
            sha256: sha.clone(),
            width: None,
            height: None,
            has_preview: false,
            created_at_unix_seconds: CLOCK_EPOCH_SECS,
        },
        SessionAttachment {
            attachment_id: ATT_CSV_ID.parse::<RequestId>().expect("static att id"),
            session_id: sid,
            filename: "metrics.csv".to_owned(),
            media_type: "text/csv".to_owned(),
            kind: AttachmentKind::Csv,
            byte_size: SAMPLE_METRICS_CSV.len() as u64,
            sha256: sha.clone(),
            width: None,
            height: None,
            has_preview: false,
            created_at_unix_seconds: CLOCK_EPOCH_SECS,
        },
        SessionAttachment {
            attachment_id: ATT_JSON_ID.parse::<RequestId>().expect("static att id"),
            session_id: sid,
            filename: "schema.json".to_owned(),
            media_type: "application/json".to_owned(),
            kind: AttachmentKind::Json,
            byte_size: SAMPLE_SCHEMA_JSON.len() as u64,
            sha256: sha,
            width: None,
            height: None,
            has_preview: false,
            created_at_unix_seconds: CLOCK_EPOCH_SECS,
        },
    ]
}

pub fn session_multimedia_messages() -> MessagePage {
    let submitted = u64::try_from(CLOCK_EPOCH_MS)
        .unwrap_or(0)
        .saturating_sub(60_000);
    let attachments = vec![
        MessageAttachment {
            attachment_id: ATT_IMG_ID.parse::<RequestId>().expect("static att id"),
            filename: "architecture.svg".to_owned(),
            media_type: "image/svg+xml".to_owned(),
            kind: AttachmentKind::Svg,
            byte_size: 4_820,
            width: None,
            height: None,
            staged_path: Some(".mochiba-attachments/01960000-architecture.svg".to_owned()),
        },
        MessageAttachment {
            attachment_id: ATT_PDF_ID.parse::<RequestId>().expect("static att id"),
            filename: "protocol-spec.pdf".to_owned(),
            media_type: "application/pdf".to_owned(),
            kind: AttachmentKind::Pdf,
            byte_size: 184_320,
            width: None,
            height: None,
            staged_path: Some(".mochiba-attachments/01960000-protocol-spec.pdf".to_owned()),
        },
        MessageAttachment {
            attachment_id: ATT_CSV_ID.parse::<RequestId>().expect("static att id"),
            filename: "metrics.csv".to_owned(),
            media_type: "text/csv".to_owned(),
            kind: AttachmentKind::Csv,
            byte_size: SAMPLE_METRICS_CSV.len() as u64,
            width: None,
            height: None,
            staged_path: Some(".mochiba-attachments/01960000-metrics.csv".to_owned()),
        },
    ];
    MessagePage {
        items: vec![UserMessage {
            sequence: 1,
            command_id: command_id(),
            turn_id: turn_id(),
            text: "Review the attached architecture diagram, PDF spec, and transfer benchmarks."
                .to_owned(),
            images: Vec::new(),
            attachments,
            submitted_at_unix_ms: submitted,
            delivery_status: "accepted".to_owned(),
            rejection_reason: None,
        }],
        next: None,
    }
}

pub fn session_multimedia_events() -> Vec<EventEnvelope> {
    let base_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    let mut events = base_events(session_id());
    events.extend([
        EventEnvelope {
            session_id: session_id(),
            sequence: 3,
            emitted_at_unix_ms: base_ms.saturating_sub(30_000),
            event: HarnessEvent::TextDelta {
                turn_id: turn_id(),
                text: concat!(
                    "### Streaming Attachment Architecture\n\n",
                    "Attachments stream directly to disk and compute incremental digests in $O(n)$ time:\n\n",
                    "$$\n\\text{chunks} = \\frac{S}{256\\,\\text{KiB}}\n$$\n\n",
                    "```mermaid\n",
                    "flowchart LR\n",
                    "  Client([WebUI XHR]) -->|<= 50 MiB| GH[Gatehouse Store]\n",
                    "  GH -->|mTLS 256 KiB| Orch[(Orchestrator Staging)]\n",
                    "```\n\n",
                    "```rust\n",
                    "pub fn chunk_count(bytes: u64) -> u64 {\n",
                    "    bytes.div_ceil(256 * 1024)\n",
                    "}\n",
                    "```\n\n",
                    "- [x] Lossless 10 MiB images + 160 KiB inline previews\n",
                    "- [x] 50 MiB Range-seekable attachments & workspace streaming\n"
                )
                .to_owned(),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 4,
            emitted_at_unix_ms: base_ms.saturating_sub(20_000),
            event: HarnessEvent::TurnCompleted {
                turn_id: turn_id(),
                is_success: true,
                summary: Some("Verified streaming attachment architecture and limits.".to_owned()),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 5,
            emitted_at_unix_ms: base_ms.saturating_sub(15_000),
            event: HarnessEvent::Status {
                status: SessionStatus::Ready,
            },
        },
    ]);
    events
}
