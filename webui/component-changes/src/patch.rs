use crate::lines::{Line, Patch};
use dioxus::prelude::*;
use wasm_bindgen::JsCast;

#[component]
pub(crate) fn FileHeading(
    path: String,
    scope: String,
    #[props(default)] metadata: String,
    children: Element,
) -> Element {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
    rsx! { header { class:"patch-header",
        mochiba_webui_component_icons::Icon {kind:mochiba_webui_component_icons::Glyph::File}
        if metadata.is_empty() {
            div {class:"patch-name", title:"{path} ({scope})", strong {"{name}"} if !folder.is_empty() {span {"{folder}/"}}}
        } else {
            details {class:"patch-origin",
                summary {class:"patch-name", title:"Show patch header for {path} ({scope})", strong {"{name}"} if !folder.is_empty() {span {"{folder}/"}}}
                pre { "{metadata}" }
            }
        }
        {children}
    }}
}

#[component]
pub(crate) fn PatchReview(
    path: String,
    scope: String,
    patch: String,
    oncontext: EventHandler<String>,
    #[props(default)] onopenline: Option<EventHandler<u32>>,
) -> Element {
    let review_id = dioxus::dioxus_core::current_scope_id().0;
    let mut split = use_signal(|| false);
    let mut anchor = use_signal(|| None::<(u32, bool)>);
    let parsed_patch = Patch::parse(&patch);
    let (added, removed) = (parsed_patch.added, parsed_patch.removed);
    let lines = &parsed_patch.lines;
    let largest = lines
        .iter()
        .filter_map(|line| line.old.max(line.new))
        .max()
        .unwrap_or(1);
    let gutter = (largest.checked_ilog10().unwrap_or(0) + 3).max(4);
    let cell = |line: Option<&Line>, before: bool| {
        let Some(line) = line else {
            return rsx! { div {class:"diff-cell empty"} };
        };
        let number = if before { line.old } else { line.new };
        let Some(num) = number else {
            return rsx! {div {class:"diff-cell diff-meta",code {"{line.text}"}}};
        };
        let side = if before { "before" } else { "after" };
        let sign = if matches!(line.kind, '+' | '-') {
            line.kind
        } else {
            ' '
        };
        let pressed = anchor().is_some_and(|(source, old)| {
            (before == old || !split()) && (if old { line.old } else { line.new }) == Some(source)
        });
        rsx! { div {class:"diff-cell {line.class()}",
            button {class:"line-anchor", title:"Comment on line {num} ({side})", aria_label:"Comment on line {num} ({side})",
                aria_pressed:pressed, onclick:move |_| {
                    anchor.set(Some((num,before)));
                }, "{num}"
            }
            span {class:"diff-sign","aria-hidden":"true","{sign}"}
            {source_line(line)}
        }}
    };
    let inline_note = |left: Option<&Line>, right: Option<&Line>| {
        let Some((num, before)) = anchor() else {
            return rsx! {};
        };
        if (if before {
            left.and_then(|line| line.old)
        } else {
            right.and_then(|line| line.new)
        }) != Some(num)
        {
            return rsx! {};
        }
        rsx! {LineNote {key:"{num}-{before}",path:path.clone(),scope:scope.clone(),num,before,oncontext,onopenline, onclose:move |()|{
            if let Some(button) = web_sys::window().and_then(|window|window.document())
                .and_then(|doc|doc.get_element_by_id(&format!("review-patch-{review_id}")))
                .and_then(|el|el.query_selector(".line-anchor[aria-pressed=true]").ok().flatten())
                .and_then(|el|el.dyn_into::<web_sys::HtmlElement>().ok()) {
                let _ = button.focus();
            }
            anchor.set(None);
        }}}
    };
    rsx! {
        FileHeading {path:path.clone(),scope:scope.clone(), metadata:if lines.is_empty() {String::new()} else {parsed_patch.header.to_owned()},
            div {class:"patch-counts",title:"{added} additions, {removed} deletions",
                span {class:"added-count","+{added}"}
                span {class:"removed-count","−{removed}"}
            }
            div {class:"diff-layout",role:"group",aria_label:"Diff layout",
                for (is_split, glyph, label) in [(false,mochiba_webui_component_icons::Glyph::Unified,"Unified"),(true,mochiba_webui_component_icons::Glyph::Split,"Split")] {
                    button { aria_label:label, title:"{label} diff", aria_pressed:split()==is_split,
                        onclick:move |_|split.set(is_split), mochiba_webui_component_icons::Icon {kind:glyph}
                    }
                }
            }
        }
        div {id:"review-patch-{review_id}",class:if split() {"review-patch split"} else {"review-patch"}, style:"--line-width:{gutter}ch", tabindex:"0",role:"region", aria_label:"File diff",
            if lines.is_empty() { pre {class:"patch-metadata", "{parsed_patch.header}"} }
            else if split() {
                for (index,(left,right)) in parsed_patch.pairs.iter().map(|(a,b)| (a.map(|i|&lines[i]),b.map(|i|&lines[i]))).enumerate() {
                    div { key:"{index}",class:"patch-pair",
                        if let Some(line) = left.filter(|line|line.old.is_none() && line.new.is_none()) {
                            div {class:"review-row metadata", {cell(Some(line),true)}}
                        } else { div {class:"review-row",{cell(left,true)}{cell(right,false)}} }
                        {inline_note(left,right)}
                    }
                }
            } else {
                for (index,line) in lines.iter().enumerate() {
                    div {key:"{index}",class:"review-row",
                        {cell(Some(line),line.new.is_none())}
                        {inline_note(Some(line),Some(line))}
                    }
                }
            }
        }
    }
}

#[component]
fn LineNote(
    path: String,
    scope: String,
    num: u32,
    before: bool,
    oncontext: EventHandler<String>,
    #[props(default)] onopenline: Option<EventHandler<u32>>,
    onclose: EventHandler<()>,
) -> Element {
    let mut note = use_signal(String::new);
    rsx! {section {class:"diff-note",
        onkeydown:move |e|{if e.key()==Key::Escape {e.prevent_default();e.stop_propagation();onclose.call(());}},
        label { "Comment on {path}:{num}" textarea {value:note, maxlength:4096,
            onmounted:move |event| {spawn(async move {let _=event.set_focus(true).await;});},
            oninput:move |e|note.set(e.value())
        }}
        div {
            button { disabled:note().trim().is_empty()||note().len()>4096,
                onclick:move |_| {
                    let side=if before {"before"} else {"after"};
                    onclose.call(());
                    oncontext.call(format!("{path}:{num} ({scope}, {side})\n{}",note().trim()));
                },
                "Add to draft"
            }
            if let Some(open_line) = onopenline {
                button {
                    r#type: "button",
                    onclick: move |_| {
                        onclose.call(());
                        open_line.call(num);
                    },
                    "Open at line {num}"
                }
            }
            button {onclick:move |_| onclose.call(()), "Cancel"}
        }
    }}
}

fn source_line(line: &Line) -> Element {
    let mut offset = 0;
    let pieces = mochiba_webui_component_ui::code_tokens(line.text)
        .into_iter()
        .map(|(class, token)| {
            let start = offset;
            offset += token.len();
            let from = line.changed.start.max(start);
            let to = line.changed.end.min(offset);
            if from < to {
                let (prefix, marked) = token.split_at(from - start);
                let (changed, suffix) = marked.split_at(to - from);
                rsx! {span {class, "{prefix}" mark {class:"changed-text", "{changed}"} "{suffix}"}}
            } else if class.is_empty() {
                rsx! {"{token}"}
            } else {
                rsx! {span {class, "{token}"}}
            }
        });
    rsx! {code {for piece in pieces { {piece} }}}
}
