use crate::{Connection, Error, ForgeKind};
use gatehouse_wire::PullRequest;
use serde_json::Value;
impl Connection {
    pub async fn lookup(&self, number: u64) -> Result<PullRequest, Error> {
        if number == 0 {
            return Err(Error::Configuration);
        }
        if !self
            .permissions
            .contains(&gatehouse_wire::ForgePermission::Read)
        {
            return Err(Error::Denied);
        }
        let key = format!("{}/{number}", self.collection()?);
        self.pull(&self.call(reqwest::Method::GET, &key, &[], None).await?)
    }

    pub(super) fn pull(&self, row: &Value) -> Result<PullRequest, Error> {
        let (number, head, base, branch, link) = match self.kind {
            ForgeKind::Github | ForgeKind::Forgejo => {
                ("number", "/head/sha", "/base/ref", "/head/ref", "/html_url")
            }
            ForgeKind::Gitlab => (
                "iid",
                "/sha",
                "/target_branch",
                "/source_branch",
                "/web_url",
            ),
            ForgeKind::Bitbucket => (
                "id",
                "/source/commit/hash",
                "/destination/branch/name",
                "/source/branch/name",
                "/links/html/href",
            ),
            ForgeKind::Azure => (
                "pullRequestId",
                "/lastMergeSourceCommit/commitId",
                "/targetRefName",
                "/sourceRefName",
                "/_links/web/href",
            ),
            ForgeKind::Git => return Err(Error::Denied),
        };
        let field = |path| {
            row.pointer(path)
                .and_then(Value::as_str)
                .ok_or(Error::Response)
        };
        let number = row[number]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or(Error::Response)?;
        let url = if let Ok(link) = field(link) {
            link.to_owned()
        } else if self.kind == ForgeKind::Azure {
            format!(
                "{}/pullrequest/{number}",
                self.repository.trim_end_matches('/')
            )
        } else {
            return Err(Error::Response);
        };
        let title = field("/title")?.to_owned();
        let head = field(head)?.to_owned();
        if !gatehouse_wire::is_git_oid(&head)
            || title.len() > 1024
            || !url::Url::parse(&url).is_ok_and(|u| crate::config::is_https(&u))
        {
            return Err(Error::Response);
        }
        let branch_name =
            |k| field(k).map(|s| s.strip_prefix("refs/heads/").unwrap_or(s).to_owned());
        Ok(PullRequest {
            number,
            title,
            head,
            base: branch_name(base)?,
            head_branch: branch_name(branch)?,
            url,
            is_branch_review: matches!(self.kind, ForgeKind::Azure | ForgeKind::Bitbucket),
            is_branch_merge: self.kind == ForgeKind::Bitbucket,
        })
    }
}
