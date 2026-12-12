use super::model::{Options, User};
use gatehouse_webui_api::{ApiError, Client};
pub(super) async fn load(api: &Client, admin: bool) -> Result<Options, ApiError> {
    let profiles = mochiba_webui_settings_core::shared::catalog(api, "profiles").await?;
    let machines = mochiba_webui_settings_core::shared::catalog(api, "machines").await?;
    let mut warnings = vec![];
    let teams = optional(api.teams().await, "Teams", &mut warnings);
    let credentials = optional(api.credentials().await, "Git secrets", &mut warnings);
    let users = if admin {
        optional(
            mochiba_webui_settings_core::shared::catalog::<User>(api, "users").await,
            "Users",
            &mut warnings,
        )
    } else {
        vec![]
    };
    Ok(Options {
        warnings,
        profiles,
        machines,
        teams,
        users,
        credentials,
    })
}
fn optional<T>(
    result: Result<Vec<T>, ApiError>,
    label: &str,
    warnings: &mut Vec<String>,
) -> Vec<T> {
    match result {
        Ok(rows) => rows,
        Err(error) => {
            warnings.push(format!(
                "{label} could not be loaded. Existing selections are retained. {error}"
            ));
            vec![]
        }
    }
}
