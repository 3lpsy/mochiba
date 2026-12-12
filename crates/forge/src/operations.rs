use crate::{Connection, Error, ForgeKind};
use gatehouse_wire::{ForgeAction, ForgePermission, PullRequests};
use reqwest::Method;
use serde_json::json;

impl Connection {
    pub async fn pulls(&self, page: u32) -> Result<PullRequests, Error> {
        if page == 0 || page > 100_000 {
            return Err(Error::Configuration);
        }
        if !self.permissions.contains(&ForgePermission::Read) || self.kind == ForgeKind::Git {
            return Ok(PullRequests {
                permissions: self.permissions.clone(),
                items: vec![],
                next: None,
            });
        }
        let params = match self.kind {
            ForgeKind::Bitbucket => vec![
                ("state", "OPEN".into()),
                ("pagelen", "30".into()),
                ("page", page.to_string()),
            ],
            ForgeKind::Azure => vec![
                ("searchCriteria.status", "active".into()),
                ("$top", "30".into()),
                ("$skip", ((page - 1) * 30).to_string()),
            ],
            kind => vec![
                (
                    "state",
                    if kind == ForgeKind::Gitlab {
                        "opened"
                    } else {
                        "open"
                    }
                    .into(),
                ),
                ("page", page.to_string()),
                (
                    if kind == ForgeKind::Forgejo {
                        "limit"
                    } else {
                        "per_page"
                    },
                    "30".into(),
                ),
            ],
        };
        let data = self
            .call(Method::GET, self.collection()?, &params, None)
            .await?;
        let rows = match self.kind {
            ForgeKind::Bitbucket => data["values"].as_array(),
            ForgeKind::Azure => data["value"].as_array(),
            _ => data.as_array(),
        }
        .filter(|v| v.len() <= 30)
        .ok_or(Error::Response)?;
        let items = rows
            .iter()
            .map(|v| self.pull(v))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(PullRequests {
            permissions: self.permissions.clone(),
            next: (items.len() == 30).then_some(page + 1),
            items,
        })
    }

    pub async fn act(&self, action: &ForgeAction) -> Result<(), Error> {
        if !action.is_valid() || !self.permissions.contains(&action.permission()) {
            return Err(Error::Denied);
        }
        if matches!(self.kind, ForgeKind::Bitbucket | ForgeKind::Azure) {
            return self.hosted_action(action).await;
        }
        let collection = self.collection()?;
        let gitlab = self.kind == ForgeKind::Gitlab;
        let (method, path, body) = match action {
            ForgeAction::Open {
                head,
                base,
                title,
                body,
            } => {
                let body = if gitlab {
                    json!({"source_branch":head,"target_branch":base,"title":title,"description":body})
                } else {
                    json!({"head":head,"base":base,"title":title,"body":body})
                };
                (Method::POST, collection.to_owned(), body)
            }
            ForgeAction::Approve { number, head }
            | ForgeAction::Comment { number, head, .. }
            | ForgeAction::Merge { number, head } => {
                let pr = format!("{collection}/{number}");
                let live = self.pull(&self.call(Method::GET, &pr, &[], None).await?)?;
                if live.head != *head {
                    return Err(Error::Conflict);
                }
                match (self.kind, action) {
                    (ForgeKind::Gitlab, ForgeAction::Comment { body, .. }) => {
                        (Method::POST, format!("{pr}/notes"), json!({"body":body}))
                    }
                    (ForgeKind::Gitlab, ForgeAction::Approve { .. }) => {
                        (Method::POST, format!("{pr}/approve"), json!({"sha":head}))
                    }
                    (ForgeKind::Gitlab | ForgeKind::Github, ForgeAction::Merge { .. }) => {
                        (Method::PUT, format!("{pr}/merge"), json!({"sha":head}))
                    }
                    (ForgeKind::Forgejo, ForgeAction::Merge { .. }) => (
                        Method::POST,
                        format!("{pr}/merge"),
                        json!({"head_commit_id":head,"do":"merge"}),
                    ),
                    (_, ForgeAction::Approve { .. }) => (
                        Method::POST,
                        format!("{pr}/reviews"),
                        json!({"event":"APPROVE","commit_id":head}),
                    ),
                    (_, ForgeAction::Comment { body, .. }) => (
                        Method::POST,
                        format!("{pr}/reviews"),
                        json!({"event":"COMMENT","commit_id":head,"body":body}),
                    ),
                    _ => return Err(Error::Denied),
                }
            }
            ForgeAction::Push { .. } => return Err(Error::Denied),
        };
        self.call(method, &path, &[], Some(body)).await?;
        Ok(())
    }
}
