use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{EnsureValid, ValidationErrors};

macro_rules! identifier {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            pub fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(value).map(Self)
            }
        }

        impl EnsureValid for $name {
            fn ensure_valid(&self) -> Result<(), ValidationErrors> {
                if self.0.get_version_num() == 7 {
                    Ok(())
                } else {
                    Err(ValidationErrors::one(
                        "id",
                        "invalid_version",
                        "must be a UUID version 7 identifier",
                    ))
                }
            }
        }
    };
}

identifier!(ActorId);
identifier!(CommandId);
identifier!(ProfileId);
identifier!(RequestId);
identifier!(SessionId);
identifier!(TurnId);
