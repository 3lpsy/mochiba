use gatehouse_webui_api::{CatalogStreamItem, Document, SessionSummary};

/// Action required by the session catalog driver after applying one SSE frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogAction {
    Updated,
    NeedsResync,
    Revoked,
}

/// Applies one decoded catalog SSE frame to the in-memory session list.
pub(crate) fn apply_catalog_item(
    sessions: &mut Vec<Document<SessionSummary>>,
    item: CatalogStreamItem,
) -> CatalogAction {
    match item {
        CatalogStreamItem::Upsert(doc) => {
            let doc = *doc;
            if let Some(existing) = sessions
                .iter_mut()
                .find(|row| row.value.id == doc.value.id || row.id == doc.id)
            {
                *existing = doc;
            } else {
                sessions.insert(0, doc);
            }
            CatalogAction::Updated
        }
        CatalogStreamItem::Remove { id } => {
            let id_str = id.to_string();
            sessions.retain(|row| row.value.id != id && row.id != id_str);
            CatalogAction::Updated
        }
        CatalogStreamItem::Resync => CatalogAction::NeedsResync,
        CatalogStreamItem::Revoked => CatalogAction::Revoked,
    }
}

#[cfg(test)]
mod tests {
    use super::{CatalogAction, apply_catalog_item};
    use gatehouse_webui_api::{CatalogStreamItem, Document, SessionSummary};
    use gatehouse_wire::{ActorId, HarnessKind, ProfileId, SessionId, ThreadSection};

    fn sample_doc(id: SessionId, revision: u64, title: &str) -> Document<SessionSummary> {
        Document {
            id: id.to_string(),
            revision,
            value: SessionSummary {
                id,
                owner_id: ActorId::new(),
                machine_id: "worker-1".into(),
                profile_id: ProfileId::new(),
                harness: HarnessKind::Claude,
                workspace: "/work".into(),
                workspace_label: Some("repo".into()),
                status: "running".into(),
                last_sequence: revision,
                end_status: None,
                title: title.into(),
                archived: false,
                section: ThreadSection::Active,
                project: String::new(),
                parent_session_id: None,
                spawn_depth: 0,
                spawned_by_agent: false,
            },
        }
    }

    #[test]
    fn apply_catalog_item_handles_upsert_patch_remove_resync_and_revoked() {
        let first = SessionId::new();
        let second = SessionId::new();
        let mut sessions = vec![sample_doc(first, 1, "Initial")];

        // Upsert new session inserts it into the catalog.
        assert_eq!(
            apply_catalog_item(
                &mut sessions,
                CatalogStreamItem::Upsert(Box::new(sample_doc(second, 1, "Second"))),
            ),
            CatalogAction::Updated
        );
        assert_eq!(sessions.len(), 2);

        // Patching an existing session updates revision and fields in place.
        assert_eq!(
            apply_catalog_item(
                &mut sessions,
                CatalogStreamItem::Upsert(Box::new(sample_doc(first, 3, "Renamed"))),
            ),
            CatalogAction::Updated
        );
        assert_eq!(sessions.len(), 2);
        let updated = sessions.iter().find(|row| row.value.id == first).unwrap();
        assert_eq!(updated.revision, 3);
        assert_eq!(updated.value.title, "Renamed");

        // Removing a session deletes it by SessionId.
        assert_eq!(
            apply_catalog_item(&mut sessions, CatalogStreamItem::Remove { id: first }),
            CatalogAction::Updated
        );
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].value.id, second);

        assert_eq!(
            apply_catalog_item(&mut sessions, CatalogStreamItem::Resync),
            CatalogAction::NeedsResync
        );
        assert_eq!(
            apply_catalog_item(&mut sessions, CatalogStreamItem::Revoked),
            CatalogAction::Revoked
        );
    }
}
