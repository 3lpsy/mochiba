use dioxus::prelude::*;

use super::content::{Node, lookup};
use crate::navigation;

#[component]
pub fn InfoLink(concept: String) -> Element {
    let Some(value) = lookup(&concept) else {
        return rsx! {};
    };
    rsx! {
        style { {include_str!("style.css")} }
        a {
            class: "concept-info", href: "/explain/{concept}",
            title: "About {value.title}", "aria-label": "About {value.title}",
            onclick: move |event| {
                event.stop_propagation();
                if navigation::open_explanation(&concept).is_ok() { event.prevent_default(); }
            },
            "i"
        }
    }
}

#[component]
pub fn Explain(concept: String, onback: EventHandler<String>) -> Element {
    let Some(value) = lookup(&concept) else {
        return rsx! { p { role: "status", "This explanation is unavailable." } };
    };
    let back = concept.clone();
    rsx! {
        style { {include_str!("style.css")} }
        article { class: "concept-page",
            a {
                class: "concept-back", href: "/settings/{concept}",
                onclick: move |event| { event.prevent_default(); onback.call(back.clone()); },
                "← {value.title}"
            }
            h1 { "{value.title}" }
            p { class: "concept-summary", "{value.summary}" }
            figure { class: "concept-flow", "aria-label": "How {value.title} connects to a session",
                div { class: "concept-inputs",
                    for item in &value.inputs { {flow_node(item)} }
                }
                span { class: "concept-arrow", "aria-label": "connects to", "→" }
                {flow_node(&value.steps[0])}
                span { class: "concept-arrow", "aria-label": "connects to", "→" }
                {flow_node(&value.steps[1])}
            }
            ul { class: "concept-points", for point in value.points { li { "{point}" } } }
            p { class: "concept-note", "{value.note}" }
            nav { class: "concept-related", "aria-label": "Related concepts",
                for key in value.related {
                    if let Some(related) = lookup(key) {
                        a {
                            href: "/explain/{key}",
                            onclick: move |event| {
                                if navigation::open_explanation(key).is_ok() { event.prevent_default(); }
                            },
                            "{related.title} →"
                        }
                    }
                }
            }
        }
    }
}

fn flow_node(item: &Node) -> Element {
    let concept = item.concept;
    rsx! {
        div { class: "concept-node",
            if concept.is_empty() {
                strong { "{item.label}" }
            } else {
                a {
                    href: "/explain/{concept}",
                    onclick: move |event| {
                        if navigation::open_explanation(concept).is_ok() { event.prevent_default(); }
                    },
                    "{item.label}"
                }
            }
            span { "{item.detail}" }
        }
    }
}
