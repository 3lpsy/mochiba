use dioxus::prelude::*;
use gatehouse_webui_api::{
    Profile, WorkerTemplate, runtime_backend_label, worker_provisioner_label,
};

pub(crate) fn format_context_label(
    selected_profile: Option<&Profile>,
    selected_template: Option<&WorkerTemplate>,
    harness: &str,
) -> String {
    selected_profile.map_or_else(
        || "Session setup".into(),
        |profile| match selected_template {
            Some(tpl) => {
                let provisioner = worker_provisioner_label(tpl);
                let target = match tpl.runtime_backend {
                    Some(runtime) => format!(
                        "{} ({} · {})",
                        tpl.id,
                        provisioner,
                        runtime_backend_label(runtime)
                    ),
                    None => format!("{} ({provisioner})", tpl.id),
                };
                format!("{} · {harness} · {target}", profile.name)
            }
            None => format!("{} · {harness}", profile.name),
        },
    )
}

#[component]
pub(super) fn LaunchNotices(
    is_default_notice: bool,
    is_runtime_unavailable: bool,
    is_on_demand_hint: bool,
    is_profiles_empty: bool,
    mut error: Signal<String>,
) -> Element {
    if !(is_default_notice || is_runtime_unavailable || is_on_demand_hint || is_profiles_empty) {
        return rsx! {};
    }
    rsx! {
        div { class: "composer-launch-notices",
            if is_default_notice {
                p {
                    class: "setup-notice",
                    role: "status",
                    "Your saved default profile is unavailable. Review the selected profile before starting."
                }
            }
            if is_runtime_unavailable {
                p {
                    class: "setup-notice",
                    role: "status",
                    "No orchestrator or on-demand template is available for this profile. Choose another profile or refresh setup after connecting one."
                }
            }
            if is_on_demand_hint {
                p {
                    class: "setup-notice",
                    role: "status",
                    "No enrolled orchestrator; choose an on-demand orchestrator to start."
                }
            }
            if is_profiles_empty {
                div { class: "setup-notice-row",
                    p { class: "setup-notice", "Create a profile to choose where sessions run." }
                    a {
                        class: "setup-action",
                        href: "/settings/profiles",
                        onclick: move |event| {
                            event.prevent_default();
                            if let Err(failure) = mochiba_webui_settings_core::open_settings_page("profiles") {
                                error.set(failure);
                            }
                        },
                        "Set up a profile"
                    }
                }
            }
        }
    }
}
