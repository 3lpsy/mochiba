mod egress_fields;
mod form;
mod git_fields;
mod kind;
mod mcp_fields;
mod profile;
mod profile_binding;
mod scope;
pub(crate) use form::SecretForm;
pub(crate) use profile::ProfileSecrets;

#[cfg(test)]
mod tests;
