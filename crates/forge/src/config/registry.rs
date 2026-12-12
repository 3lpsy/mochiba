use super::secret::{SecretSource, is_https, resolve_secret, static_connection_id};
use crate::{Error, ssrf::OutboundHttpPolicy};
use gatehouse_wire::{ActorId, ForgeKind, ForgePermission, ProfileId};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use url::Url;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StaticConnectionRow {
    kind: ForgeKind,
    repository: String,
    api: Option<Url>,
    actor: ActorId,
    profile: ProfileId,
    permissions: BTreeSet<ForgePermission>,
    api_token_file: Option<PathBuf>,
    push_token_file: Option<PathBuf>,
    push_username: Option<String>,
    api_username: Option<String>,
    reviewer_id: Option<uuid::Uuid>,
}

#[derive(Clone)]
pub struct Connection {
    pub kind: ForgeKind,
    pub repository: String,
    pub api: Option<Url>,
    pub actor: ActorId,
    pub profile: ProfileId,
    pub permissions: BTreeSet<ForgePermission>,
    api_secret: Option<SecretSource>,
    push_secret: Option<SecretSource>,
    pub push_username: Option<String>,
    pub(crate) api_username: Option<String>,
    pub(crate) reviewer_id: Option<uuid::Uuid>,
    pub(crate) outbound_policy: Option<OutboundHttpPolicy>,
}

#[derive(Default)]
pub struct Registry(BTreeMap<(ActorId, ProfileId, String), Connection>);

impl Registry {
    pub fn load(path: &Path) -> Result<Self, Error> {
        use std::io::Read;
        let file = std::fs::File::open(path).map_err(|_| Error::Configuration)?;
        let mut bytes = Vec::new();
        file.take(1_048_577)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Configuration)?;
        Self::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > 1024 * 1024 {
            return Err(Error::Configuration);
        }
        let rows: Vec<StaticConnectionRow> =
            serde_json::from_slice(bytes).map_err(|_| Error::Configuration)?;
        if rows.len() > 4096 {
            return Err(Error::Configuration);
        }
        let mut map = BTreeMap::new();
        for row in rows {
            validate_static_row(&row)?;
            let conn = Connection {
                kind: row.kind,
                repository: row.repository.clone(),
                api: row.api,
                actor: row.actor,
                profile: row.profile,
                permissions: row.permissions,
                api_secret: row.api_token_file.map(SecretSource::File),
                push_secret: row.push_token_file.map(SecretSource::File),
                push_username: row.push_username,
                api_username: row.api_username,
                reviewer_id: row.reviewer_id,
                outbound_policy: None,
            };
            if map
                .insert((row.actor, row.profile, row.repository), conn)
                .is_some()
            {
                return Err(Error::Configuration);
            }
        }
        Ok(Self(map))
    }

    pub fn connection(
        &self,
        actor: ActorId,
        profile: ProfileId,
        repository: &str,
    ) -> Option<&Connection> {
        self.0.get(&(actor, profile, repository.to_owned()))
    }

    pub fn entries(&self) -> impl Iterator<Item = (String, &Connection)> {
        self.0.values().map(|conn| {
            (
                static_connection_id(conn.actor, conn.profile, &conn.repository),
                conn,
            )
        })
    }

    pub fn find_by_id(&self, id: &str) -> Option<&Connection> {
        self.entries()
            .find_map(|(entry_id, conn)| (entry_id == id).then_some(conn))
    }
}

fn validate_static_row(row: &StaticConnectionRow) -> Result<(), Error> {
    let repo = Url::parse(&row.repository).map_err(|_| Error::Configuration)?;
    let bad_user = |v: &str| {
        v.is_empty() || v.len() > 256 || v.contains(':') || v.chars().any(char::is_control)
    };
    if !is_https(&repo)
        || !row.api.as_ref().is_none_or(is_https)
        || row.repository != repo.as_str()
        || row.permissions.is_empty()
        || row.api_username.as_deref().is_some_and(bad_user)
        || (row.kind == ForgeKind::Azure
            && row.permissions.contains(&ForgePermission::Review)
            && row.reviewer_id.is_none())
        || (row.kind != ForgeKind::Git && (row.api.is_none() || row.api_token_file.is_none()))
        || row
            .api_token_file
            .as_deref()
            .is_some_and(|p| !p.is_absolute())
        || row
            .push_token_file
            .as_deref()
            .is_some_and(|p| !p.is_absolute())
        || (row.permissions.contains(&ForgePermission::Push)
            && (row.push_token_file.is_none() || row.push_username.as_deref().is_none_or(bad_user)))
    {
        return Err(Error::Configuration);
    }
    Ok(())
}

pub type HttpsCredentials = (Zeroizing<String>, Zeroizing<String>);

pub struct DynamicConnectionSpec {
    pub kind: ForgeKind,
    pub repository: String,
    pub api: Option<Url>,
    pub actor: ActorId,
    pub profile: ProfileId,
    pub permissions: BTreeSet<ForgePermission>,
    pub api_token: Option<Zeroizing<String>>,
    pub push_token: Option<Zeroizing<String>>,
    pub push_username: Option<String>,
    pub api_username: Option<String>,
    pub reviewer_id: Option<uuid::Uuid>,
    pub outbound_policy: OutboundHttpPolicy,
}

impl Connection {
    pub fn from_dynamic(spec: DynamicConnectionSpec) -> Self {
        Self {
            kind: spec.kind,
            repository: spec.repository,
            api: spec.api,
            actor: spec.actor,
            profile: spec.profile,
            permissions: spec.permissions,
            api_secret: spec.api_token.map(SecretSource::Inline),
            push_secret: spec.push_token.map(SecretSource::Inline),
            push_username: spec.push_username,
            api_username: spec.api_username,
            reviewer_id: spec.reviewer_id,
            outbound_policy: Some(spec.outbound_policy),
        }
    }

    #[must_use]
    pub fn with_outbound_policy(mut self, policy: OutboundHttpPolicy) -> Self {
        self.outbound_policy = Some(policy);
        self
    }

    pub fn is_api_secret_configured(&self) -> bool {
        self.api_secret.is_some()
    }

    pub fn is_push_secret_configured(&self) -> bool {
        self.push_secret.is_some()
    }

    pub fn api_username(&self) -> Option<&str> {
        self.api_username.as_deref()
    }

    pub fn reviewer_id(&self) -> Option<uuid::Uuid> {
        self.reviewer_id
    }

    pub(crate) fn api_token(&self) -> Result<Zeroizing<String>, Error> {
        resolve_secret(self.api_secret.as_ref())
    }

    pub fn push_token(&self) -> Result<Zeroizing<String>, Error> {
        if !self.permissions.contains(&ForgePermission::Push) {
            return Err(Error::Denied);
        }
        resolve_secret(self.push_secret.as_ref())
    }

    /// Resolves static HTTPS fetch credentials when a static connection configures a token file.
    pub fn static_https_credentials(&self) -> Result<Option<HttpsCredentials>, Error> {
        if let (Some(source), Some(user)) = (self.push_secret.as_ref(), self.push_username.as_ref())
        {
            let token = resolve_secret(Some(source))?;
            return Ok(Some((Zeroizing::new(user.clone()), token)));
        }
        if let Some(source) = self.api_secret.as_ref() {
            let token = resolve_secret(Some(source))?;
            let user = self
                .push_username
                .as_deref()
                .or(self.api_username.as_deref())
                .unwrap_or("git");
            return Ok(Some((Zeroizing::new(user.to_owned()), token)));
        }
        Ok(None)
    }
}
