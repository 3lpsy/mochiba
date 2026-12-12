use crate::{Connection, Error, ForgeKind};
use gatehouse_wire::{PullReview, ReviewPatch, is_git_oid};
use reqwest::Method;
use serde_json::Value;

impl Connection {
    pub(super) async fn hosted_review(
        &self,
        number: u64,
        head: &str,
        page: u32,
        filename: Option<&str>,
    ) -> Result<PullReview, Error> {
        let info = self
            .call(
                Method::GET,
                &format!("{}/{number}", self.collection()?),
                &[],
                None,
            )
            .await?;
        if self.pull(&info)?.head != head {
            return Err(Error::Conflict);
        }
        let azure = self.kind == ForgeKind::Azure;
        let target = info
            .pointer(if azure {
                "/lastMergeTargetCommit/commitId"
            } else {
                "/destination/commit/hash"
            })
            .and_then(Value::as_str)
            .filter(|v| is_git_oid(v))
            .ok_or(Error::Response)?;
        let response = self.list_hosted_changes(head, target, page).await?;
        let rows = response[if azure { "changes" } else { "values" }]
            .as_array()
            .filter(|v| v.len() <= 30)
            .ok_or(Error::Response)?;
        let mut files = Vec::with_capacity(rows.len());
        for row in rows {
            if azure && row.pointer("/item/gitObjectType").and_then(Value::as_str) == Some("tree") {
                continue;
            }
            let path = if azure {
                row.pointer("/item/path")
            } else {
                row.pointer("/new/path")
                    .or_else(|| row.pointer("/old/path"))
            }
            .and_then(Value::as_str)
            .map(|s| s.trim_start_matches('/'))
            .filter(|s| !s.is_empty() && s.len() <= 4096)
            .ok_or(Error::Response)?;
            if filename.is_some_and(|p| p != path) {
                continue;
            }
            let difference = if filename.is_none() {
                None
            } else if azure {
                let ancestor = response["commonCommit"]
                    .as_str()
                    .filter(|s| is_git_oid(s))
                    .ok_or(Error::Response)?;
                let before = row["originalPath"].as_str().unwrap_or(path);
                let left = self.azure_content(ancestor, before).await?;
                let right = self.azure_content(head, path).await?;
                let (text, truncated) = mochiba_file_diff::unified(&left, &right)
                    .await
                    .map_err(|_| Error::Unavailable)?;
                Some(if truncated {
                    format!("{text}\n[Diff truncated]")
                } else {
                    text
                })
            } else {
                let data = self
                    .fetch(
                        Method::GET,
                        &format!("diff/{head}..{target}"),
                        &[("topic", "true".into()), ("path", path.to_owned())],
                        None,
                    )
                    .await?;
                Some(bounded_text(&data))
            };
            files.push(ReviewPatch {
                path: path.into(),
                patch: difference,
            });
        }
        if filename.is_some() && files.is_empty() {
            return Err(Error::NotFound);
        }
        Ok(PullReview {
            files,
            next: (filename.is_none() && rows.len() == 30).then_some(page + 1),
        })
    }
    async fn list_hosted_changes(
        &self,
        head: &str,
        target: &str,
        page: u32,
    ) -> Result<Value, Error> {
        let azure = self.kind == ForgeKind::Azure;
        let (resource, params) = if azure {
            (
                "diffs/commits".to_owned(),
                vec![
                    ("baseVersion", target.to_owned()),
                    ("baseVersionType", "commit".into()),
                    ("targetVersion", head.into()),
                    ("targetVersionType", "commit".into()),
                    ("diffCommonCommit", "true".into()),
                    ("$top", "30".into()),
                    ("$skip", ((page - 1) * 30).to_string()),
                ],
            )
        } else {
            (
                format!("diffstat/{head}..{target}"),
                vec![
                    ("topic", "true".into()),
                    ("pagelen", "30".into()),
                    ("page", page.to_string()),
                ],
            )
        };
        self.call(Method::GET, &resource, &params, None).await
    }
    async fn azure_content(&self, commit: &str, file: &str) -> Result<Vec<u8>, Error> {
        let params = [
            ("versionDescriptor.versionType", "commit".into()),
            ("versionDescriptor.version", commit.into()),
            ("path", format!("/{}", file.trim_start_matches('/'))),
            ("includeContent", "true".into()),
            ("$format", "json".into()),
        ];
        match self.call(Method::GET, "items", &params, None).await {
            Ok(v) => v["content"]
                .as_str()
                .map(|v| v.as_bytes().to_vec())
                .ok_or(Error::Response),
            Err(Error::NotFound) => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }
}
fn bounded_text(data: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(data).into_owned();
    if text.len() > 65_536 {
        text.truncate(text.floor_char_boundary(65_536));
        text.push_str("\n[Diff truncated]");
    }
    text
}
