#![allow(non_snake_case)]

pub mod ai_credential_scope;
pub mod explain;
pub mod management_drafts;
pub mod menu;
pub mod navigation;
pub mod profile_drafts;
pub mod record_page;
pub mod runtime_ids;
pub mod secret_source;
pub mod shared;

pub use management_drafts::ManagementDrafts;
pub use mochiba_webui_component_ui::FormTabs;
pub use navigation::{Route, is_settings_location, open_settings, open_settings_page};
pub use profile_drafts::{ProfileDrafts, ReloadGuard as ProfileReloadGuard};

pub const STYLE: &str = include_str!("style.css");
pub const FORMS_STYLE: &str = include_str!("forms.css");
pub const NAVIGATION_STYLE: &str = include_str!("navigation.css");
