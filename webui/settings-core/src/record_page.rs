use crate::navigation::Route;
use dioxus::prelude::*;

#[component]
pub fn DetailPage(
    title: String,
    page: String,
    id: String,
    fields: Vec<(String, String)>,
    can_edit: bool,
    onnavigate: EventHandler<Route>,
    children: Element,
) -> Element {
    let back = page.clone();
    rsx! {
        div {class:"record-page",
            div {class:"record-heading",button {class:"subtle",onclick:move |_|onnavigate.call(Route::Page(back.clone())),"← Back to list"}
                if can_edit {button {class:"primary",onclick:move |_|onnavigate.call(Route::EditRecord{page:page.clone(),id:id.clone()}),"Edit"}}
            }
            h2 {"{title}"}
            dl {class:"record-details",for (label,value) in fields {dt {"{label}"}dd {if value.is_empty(){"None"}else{"{value}"}}}}
            {children}
        }
    }
}
#[component]
pub fn RecordLink(
    title: String,
    subtitle: String,
    route: Route,
    onnavigate: EventHandler<Route>,
    #[props(default)] badge: Option<(String, String)>,
) -> Element {
    rsx! {
        li { class: "settings-row record-row",
            button { class: "record-link", onclick: move |_| onnavigate.call(route.clone()),
                span {
                    strong {
                        "{title}"
                        if let Some((label, cls)) = badge {
                            " "
                            span { class: "egress-verdict {cls}", "{label}" }
                        }
                    }
                    if !subtitle.is_empty() { small { "{subtitle}" } }
                }
                span { class: "record-chevron", aria_hidden: "true", "›" }
            }
        }
    }
}
pub fn selected_id(route: &Route) -> Option<&str> {
    match route {
        Route::Record { id, .. } | Route::EditRecord { id, .. } | Route::GrantRecord { id, .. } => {
            Some(id)
        }
        _ => None,
    }
}
pub fn is_editing(route: &Route) -> bool {
    matches!(route, Route::EditRecord { .. }) || matches!(route,Route::Record{id,..} if id=="new")
}

// Present wire enum names as readable labels without exposing Rust debug syntax.
pub fn label(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(|value| value.replace('_', " ")))
        .unwrap_or_default()
}
