//! Dark-mode fallback card when Mermaid source is unsupported, malformed, or over limits.

use dioxus::prelude::*;

#[component]
pub(crate) fn FallbackCard(reason: String, source: String) -> Element {
    rsx! {
        div { class: "mermaid-fallback",
            div { class: "mermaid-fallback-header",
                span { class: "mermaid-badge", "Mermaid" }
                span { class: "mermaid-fallback-reason", "{reason}" }
            }
            pre { class: "mermaid-source",
                code { "{source}" }
            }
        }
    }
}
