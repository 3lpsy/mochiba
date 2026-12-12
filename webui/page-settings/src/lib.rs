//! Thin settings shell composing the modular `view-settings-*` crates.
#![allow(non_snake_case)]

mod page;

pub use mochiba_webui_settings_core::{
    ManagementDrafts, ProfileDrafts, ProfileReloadGuard, is_settings_location, open_settings,
    open_settings_page,
};
pub use mochiba_webui_view_settings_infra::{NewWorktree, WorkerLaunch};
pub use page::{Settings, SettingsProps};
