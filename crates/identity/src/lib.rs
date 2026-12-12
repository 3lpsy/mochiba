//! Machine certificate issuance and opaque token verification for Gatehouse.

mod authority;
mod binding;
mod csr;
mod error;
mod secret;
mod tls;
mod token;

pub use authority::{IdentityAuthority, IssuedCertificate, verify_issued_certificate};
pub use binding::{MachineIdentity, VerifiedIdentity};
pub use csr::{CertificateRequest, ensure_request_key, generate_csr};
pub use error::IdentityError;
pub use secret::PrivateKeyPem;
pub use tls::{mtls_server_config, tonic_mtls_config};
pub use token::{ApiToken, EnrollmentToken, TokenHash, is_token_match, token_hash};
