use crate::{Connection, Error, ForgeKind};
use gatehouse_wire::ForgeAction;
use reqwest::Method;
use serde_json::{Value, json};
impl Connection {
    pub(super) async fn hosted_action(&self, action: &ForgeAction) -> Result<(), Error> {
        let collection = self.collection()?;
        let azure = self.kind == ForgeKind::Azure;
        let (method, path, body) = match action {
            ForgeAction::Open {
                head,
                base,
                title,
                body,
            } => {
                let body = if azure {
                    json!({"sourceRefName":format!("refs/heads/{head}"),"targetRefName":format!("refs/heads/{base}"),"title":title,"description":body,"supportsIterations":true})
                } else {
                    json!({"title":title,"description":body,"source":{"branch":{"name":head}},"destination":{"branch":{"name":base}}})
                };
                (Method::POST, collection.to_owned(), Some(body))
            }
            ForgeAction::Comment { number, head, .. }
            | ForgeAction::Approve { number, head }
            | ForgeAction::Merge { number, head } => {
                let pr = format!("{collection}/{number}");
                if self
                    .pull(&self.call(Method::GET, &pr, &[], None).await?)?
                    .head
                    != *head
                {
                    return Err(Error::Conflict);
                }
                match action {
                    ForgeAction::Comment { body, .. } => {
                        if azure {
                            (
                                Method::POST,
                                format!("{pr}/threads"),
                                Some(
                                    json!({"comments":[{"parentCommentId":0,"content":body,"commentType":1}],"status":1}),
                                ),
                            )
                        } else {
                            (
                                Method::POST,
                                format!("{pr}/comments"),
                                Some(json!({"content":{"raw":body}})),
                            )
                        }
                    }
                    ForgeAction::Approve { .. } => {
                        if azure {
                            let reviewer = self.reviewer_id.as_ref().ok_or(Error::Configuration)?;
                            (
                                Method::PUT,
                                format!("{pr}/reviewers/{reviewer}"),
                                Some(json!({"id":reviewer,"vote":10})),
                            )
                        } else {
                            (Method::POST, format!("{pr}/approve"), None)
                        }
                    }
                    ForgeAction::Merge { .. } => {
                        if azure {
                            (
                                Method::PATCH,
                                pr,
                                Some(
                                    json!({"status":"completed","lastMergeSourceCommit":{"commitId":head},"completionOptions":{"deleteSourceBranch":false}}),
                                ),
                            )
                        } else {
                            (
                                Method::POST,
                                format!("{pr}/merge"),
                                Some(json!({"close_source_branch":false})),
                            )
                        }
                    }
                    _ => return Err(Error::Denied),
                }
            }
            ForgeAction::Push { .. } => return Err(Error::Denied),
        };
        let response = self.call(method, &path, &[], body).await?;
        if azure
            && matches!(action, ForgeAction::Merge { .. })
            && response
                .get("mergeFailureMessage")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
