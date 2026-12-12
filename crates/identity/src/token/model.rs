use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use zeroize::Zeroizing;

use crate::IdentityError;

macro_rules! opaque_token {
    ($name:ident, $prefix:literal) => {
        pub struct $name(Zeroizing<String>);
        impl $name {
            pub fn mint() -> Result<Self, IdentityError> {
                let mut entropy = Zeroizing::new([0u8; 32]);
                getrandom::fill(&mut *entropy).map_err(|_| IdentityError::Unavailable)?;
                Ok(Self(Zeroizing::new(format!(
                    "{}{}",
                    $prefix,
                    URL_SAFE_NO_PAD.encode(*entropy)
                ))))
            }
            pub fn parse(value: String) -> Result<Self, IdentityError> {
                let value = Zeroizing::new(value);
                if !value.starts_with($prefix) {
                    return Err(IdentityError::Invalid);
                }
                ensure_token(&value)?;
                Ok(Self(value))
            }
            pub fn expose_secret(&self) -> &str {
                &self.0
            }
        }
        impl std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("[REDACTED TOKEN]")
            }
        }
    };
}

opaque_token!(EnrollmentToken, "ghreg_");
opaque_token!(ApiToken, "ghapi_");

pub(super) fn ensure_token(token: &str) -> Result<(), IdentityError> {
    let encoded = token
        .strip_prefix("ghreg_")
        .or_else(|| token.strip_prefix("ghapi_"))
        .ok_or(IdentityError::Invalid)?;
    if encoded.len() != 43 {
        return Err(IdentityError::Invalid);
    }
    let entropy = Zeroizing::new(
        URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| IdentityError::Invalid)?,
    );
    if entropy.len() != 32 || URL_SAFE_NO_PAD.encode(&*entropy) != encoded {
        return Err(IdentityError::Invalid);
    }
    Ok(())
}
