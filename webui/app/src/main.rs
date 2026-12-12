#![allow(non_snake_case)]

mod auth;
mod auth_owner;
mod pwa;
mod workbench;
mod workbench_background;
mod workbench_commands;
mod workbench_focus;
mod workbench_persistence;
mod workbench_sidebar;
mod workbench_state;
mod workbench_topbar;

fn main() {
    mochiba_webui_appearance::initialize();
    gatehouse_webui_logging::init();
    pwa::register_service_worker();
    dioxus::launch(auth::App);
}
