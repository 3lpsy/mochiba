use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use orch_driver::DriverError;
use orch_runtime::{EnvironmentVariables, SecretString};

pub(crate) struct BasicCredentials {
    username: String,
    password: SecretString,
}

impl BasicCredentials {
    pub(crate) fn generate() -> Result<Self, DriverError> {
        let mut random = [0_u8; 32];
        getrandom::fill(&mut random).map_err(|_| {
            DriverError::protocol(
                gatehouse_wire::HarnessKind::OpenCode,
                "could not generate an ephemeral server credential",
            )
        })?;
        Ok(Self {
            username: "gatehouse".to_owned(),
            password: SecretString::new(URL_SAFE_NO_PAD.encode(random)),
        })
    }

    pub(crate) fn inject(&self, environment: &mut EnvironmentVariables) -> Result<(), DriverError> {
        environment.insert_plain("OPENCODE_SERVER_USERNAME", &self.username)?;
        environment.insert_secret(
            "OPENCODE_SERVER_PASSWORD",
            self.password.expose_secret().to_owned(),
        )?;
        environment.insert_plain("OPENCODE_CLIENT", "gatehouse")?;
        Ok(())
    }

    pub(crate) fn username(&self) -> &str {
        &self.username
    }

    pub(crate) fn password(&self) -> &str {
        self.password.expose_secret()
    }
}
