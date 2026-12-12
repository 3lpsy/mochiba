use super::{
    super::model::{Browser, Result},
    account_use, agent_switch, complete, git_secrets, launch, networking, runtimes,
    session_controls, workspaces,
};

#[derive(Clone, Copy, Debug)]
pub enum Journey {
    Full,
    Runtimes,
    AccountUse,
    Controls,
    GitSecrets,
    Networking,
    Workspaces,
    Workflows,
    Switch,
    Workbench,
}

impl Journey {
    pub fn capture_name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Runtimes => "runtimes",
            Self::AccountUse => "account-use",
            Self::Controls => "controls",
            Self::GitSecrets => "git-secrets",
            Self::Networking => "networking",
            Self::Workspaces => "workspaces",
            Self::Workflows => "workflows",
            Self::Switch => "agent-switch",
            Self::Workbench => "workbench",
        }
    }
}

pub async fn run(b: &Browser, journey: Journey) -> Result {
    launch::run(b).await?;
    match journey {
        Journey::Full => complete::run(b, false).await,
        Journey::Workbench => complete::run(b, true).await,
        Journey::Runtimes => runtimes(b).await,
        Journey::AccountUse => account_use(b).await,
        Journey::Controls => session_controls::run(b).await,
        Journey::GitSecrets => git_secrets(b).await,
        Journey::Networking => networking::run(b).await,
        Journey::Workspaces => workspaces::run(b).await,
        Journey::Workflows => super::workflows::run(b).await,
        Journey::Switch => {
            agent_switch::run(b).await?;
            let logs = b.driver.get_log("browser").await?;
            let anonymous = format!(
                "{}/api/v1/browser/me - Failed to load resource: the server responded with a status of 401 (Unauthorized)",
                b.fixture.origin
            );
            let failures: Vec<_> = logs
                .iter()
                .filter(|entry| entry.level == "SEVERE" && entry.message != anonymous)
                .collect();
            assert!(
                failures.is_empty(),
                "unexpected browser errors: {failures:?}"
            );
            Ok(())
        }
    }
}
