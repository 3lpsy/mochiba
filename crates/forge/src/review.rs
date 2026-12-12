use crate::{Connection, Error, ForgeKind};
use gatehouse_wire::{ForgePermission, PullReview, ReviewPatch};
use reqwest::Method;
impl Connection {
    pub async fn review(
        &self,
        number: u64,
        head: &str,
        page: u32,
        filename: Option<&str>,
    ) -> Result<PullReview, Error> {
        if !self.permissions.contains(&ForgePermission::Read) {
            return Err(Error::Denied);
        }
        if number == 0 || !gatehouse_wire::is_git_oid(head) || page == 0 || page > 100_000 {
            return Err(Error::Configuration);
        }
        if filename.is_some_and(|f| f.is_empty() || f.len() > 4096) {
            return Err(Error::Configuration);
        }
        if matches!(self.kind, ForgeKind::Azure | ForgeKind::Bitbucket) {
            return self.hosted_review(number, head, page, filename).await;
        }
        let pr = format!("{}/{number}", self.collection()?);
        let check = async || {
            if self
                .pull(&self.call(Method::GET, &pr, &[], None).await?)?
                .head
                != head
            {
                return Err(Error::Conflict);
            }
            Ok(())
        };
        check().await?;
        let (segment, filename_key, diff_key, page_size) = match self.kind {
            ForgeKind::Gitlab => ("diffs", "new_path", "diff", "per_page"),
            ForgeKind::Forgejo => ("files", "filename", "patch", "limit"),
            ForgeKind::Github => ("files", "filename", "patch", "per_page"),
            ForgeKind::Bitbucket | ForgeKind::Azure | ForgeKind::Git => return Err(Error::Denied),
        };
        let rows = self
            .call(
                Method::GET,
                &format!("{pr}/{segment}"),
                &[("page", page.to_string()), (page_size, "30".into())],
                None,
            )
            .await?;
        let rows = rows
            .as_array()
            .filter(|v| v.len() <= 30)
            .ok_or(Error::Response)?;
        let mut files = Vec::with_capacity(rows.len());
        for row in rows {
            let name = row[filename_key]
                .as_str()
                .filter(|s| s.len() <= 4096)
                .ok_or(Error::Response)?
                .to_owned();
            if filename.is_some_and(|f| f != name) {
                continue;
            }
            let mut patch = row[diff_key]
                .as_str()
                .filter(|v| v.len() <= 65_536)
                .map(str::to_owned);
            if self.kind == ForgeKind::Forgejo && filename.is_some() && patch.is_none() {
                let bytes = self
                    .fetch(
                        Method::GET,
                        &format!("{pr}.diff"),
                        &[("binary", "false".into())],
                        None,
                    )
                    .await?;
                let text = serde_json::from_slice::<String>(&bytes)
                    .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned());
                patch = crate::diff::section(&text, &name);
            }
            files.push(ReviewPatch { path: name, patch });
        }
        check().await?;
        Ok(PullReview {
            next: (files.len() == 30).then_some(page + 1),
            files,
        })
    }
}
