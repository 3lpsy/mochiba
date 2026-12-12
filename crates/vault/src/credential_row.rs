//! A credential row: its policy document and the value sealed under it.
use crate::{
    VaultError,
    crypto::{Envelope, MasterKey},
    model::SecretPolicy,
};
use orch_runtime::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The row's `associated_data` value for [`Binding::Document`].
const DOCUMENT_BINDING: u8 = 2;
const DOCUMENT_DOMAIN: &[u8] = b"mochiba-credential-policy/2\n";

/// What a row's sealed value authenticates, named by the row's stored `associated_data`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Binding {
    /// Rows with no `associated_data`: the policy re-serialized from the struct. A start reseals
    /// them, yet one can stay (it did not open, lost a write race, came back in a restore), so
    /// removing this needs a start that refuses any marker-less row, and from then on a missing
    /// marker is an error, never this binding or the document one.
    LegacyStruct,
    /// The policy document exactly as stored, in canonical form, so a field added to the
    /// struct later never changes what an existing row verifies against.
    Document,
}

#[derive(Serialize, Deserialize)]
struct Row {
    policy: Value,
    encrypted: Envelope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    associated_data: Option<u8>,
}

/// A row as read or sealed. A row is always written from the document it was sealed with, so a
/// policy change goes through [`StoredCredential::seal`], never an edit of a read row.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "Row", into = "Row")]
pub(crate) struct StoredCredential {
    policy: SecretPolicy,
    document: Value,
    binding: Binding,
    encrypted: Envelope,
}

impl TryFrom<Row> for StoredCredential {
    type Error = VaultError;

    fn try_from(row: Row) -> Result<Self, VaultError> {
        let binding = match row.associated_data {
            None => Binding::LegacyStruct,
            Some(DOCUMENT_BINDING) => Binding::Document,
            Some(_) => return Err(VaultError::Invalid("unknown credential row format")),
        };
        Ok(Self {
            policy: serde_json::from_value(row.policy.clone())?,
            document: row.policy,
            binding,
            encrypted: row.encrypted,
        })
    }
}

impl From<StoredCredential> for Row {
    fn from(stored: StoredCredential) -> Self {
        Self {
            policy: stored.document,
            encrypted: stored.encrypted,
            associated_data: match stored.binding {
                Binding::LegacyStruct => None,
                Binding::Document => Some(DOCUMENT_BINDING),
            },
        }
    }
}

impl StoredCredential {
    pub(crate) fn seal(
        key: &MasterKey,
        policy: SecretPolicy,
        secret: &SecretString,
    ) -> Result<Self, VaultError> {
        let document = serde_json::to_value(&policy)?;
        Self::seal_document(key, policy, document, secret)
    }

    pub(crate) fn seal_document(
        key: &MasterKey,
        policy: SecretPolicy,
        document: Value,
        secret: &SecretString,
    ) -> Result<Self, VaultError> {
        let encrypted = key.encrypt(
            &document_associated_data(&document)?,
            secret.expose_secret().as_bytes(),
        )?;
        Ok(Self {
            policy,
            document,
            binding: Binding::Document,
            encrypted,
        })
    }

    pub(crate) fn open(&self, key: &MasterKey) -> Result<SecretString, VaultError> {
        let associated_data = match self.binding {
            Binding::LegacyStruct => serde_json::to_vec(&self.policy)?,
            Binding::Document => document_associated_data(&self.document)?,
        };
        let plaintext = key.decrypt(&associated_data, &self.encrypted)?;
        let secret = std::str::from_utf8(&plaintext).map_err(|_| VaultError::Encryption)?;
        Ok(SecretString::new(secret))
    }

    pub(crate) fn is_legacy(&self) -> bool {
        self.binding == Binding::LegacyStruct
    }

    /// The same policy document and value under the current binding.
    pub(crate) fn reseal(self, key: &MasterKey) -> Result<Self, VaultError> {
        let secret = self.open(key)?;
        Self::seal_document(key, self.policy, self.document, &secret)
    }

    pub(crate) const fn policy(&self) -> &SecretPolicy {
        &self.policy
    }

    pub(crate) fn into_policy(self) -> SecretPolicy {
        self.policy
    }
}

fn document_associated_data(document: &Value) -> Result<Vec<u8>, VaultError> {
    let mut output = DOCUMENT_DOMAIN.to_vec();
    write_canonical(document, &mut output)?;
    Ok(output)
}

/// JSON with object keys sorted, so the bytes depend only on the document, not on the
/// database's key order or the struct's field order.
fn write_canonical(value: &Value, output: &mut Vec<u8>) -> Result<(), VaultError> {
    match value {
        Value::Array(items) => {
            output.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push(b',');
                }
                write_canonical(item, output)?;
            }
            output.push(b']');
        }
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_unstable_by(|left, right| left.0.cmp(right.0));
            output.push(b'{');
            for (index, (name, item)) in entries.into_iter().enumerate() {
                if index > 0 {
                    output.push(b',');
                }
                serde_json::to_writer(&mut *output, name)?;
                output.push(b':');
                write_canonical(item, output)?;
            }
            output.push(b'}');
        }
        scalar => serde_json::to_writer(&mut *output, scalar)?,
    }
    Ok(())
}
