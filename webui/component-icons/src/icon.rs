use crate::Glyph;
use dioxus::prelude::*;

/// Renders a crisp 24x24 stroke icon using `currentColor`.
#[component]
pub fn Icon(
    kind: Glyph,
    #[props(default = 16)] size: u16,
    #[props(default)] class: Option<&'static str>,
) -> Element {
    rsx! {
        svg {
            class: class.unwrap_or(""),
            width: size,
            height: size,
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: kind.stroke_width(),
            stroke_linecap: "round",
            stroke_linejoin: "round",
            "aria-hidden": "true",
            path { d: kind.path() }
        }
    }
}
