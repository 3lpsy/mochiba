use dioxus::prelude::*;
use mochiba_webui_component_icons::{Glyph, Icon};
use wasm_bindgen::JsCast;

#[component]
pub fn ModelMenu(
    id: String,
    value: String,
    models: Vec<String>,
    is_default_allowed: bool,
    onselect: EventHandler<String>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut focus = use_signal(|| 0_usize);
    let mut position = use_signal(String::new);
    let mut choices = vec![(String::new(), "Provider default".to_owned())];
    if !value.is_empty() && value != "__custom__" && !models.contains(&value) {
        choices.push((value.clone(), value.clone()));
    }
    choices.extend(models.into_iter().map(|value| (value.clone(), value)));
    choices.push(("__custom__".into(), "Enter a custom model…".into()));
    if !is_default_allowed && !value.is_empty() {
        choices.remove(0);
    }
    let selected = choices.iter().position(|(id, _)| id == &value).unwrap_or(0);
    let label = choices
        .get(selected)
        .map_or_else(|| "Choose model".into(), |(_, label)| label.clone());
    let trigger_id = format!("model-trigger-{id}");
    let menu_id = format!("model-menu-{id}");
    let trigger = trigger_id.clone();
    let mut show = move || {
        if let Some(element) = element(&trigger) {
            let rect = element.get_bounding_client_rect();
            let height = web_sys::window()
                .and_then(|window| window.inner_height().ok())
                .and_then(|value| value.as_f64())
                .unwrap_or(800.);
            let width = web_sys::window()
                .and_then(|window| window.inner_width().ok())
                .and_then(|value| value.as_f64())
                .unwrap_or(400.);
            let left = rect.left().min((width - 300.).max(8.)).max(8.);
            let bottom = (height - rect.top() + 8.).max(8.);
            position.set(format!(
                "left:{left}px;bottom:{bottom}px;max-height:{}px",
                (rect.top() - 16.).max(100.)
            ));
        }
        focus.set(selected);
        open.set(true);
    };
    let mut keyboard_show = show.clone();
    let focus_menu = menu_id.clone();
    use_effect(move || {
        if open() {
            let _ = focus();
            if let Some(menu) = element(&focus_menu) {
                let _ = menu.focus();
                if let Some(option) = element(&format!("{focus_menu}-option-{}", focus())) {
                    option.scroll_into_view_with_bool(false);
                }
            }
        }
    });
    let restore = trigger_id.clone();
    let close = move || {
        open.set(false);
        if let Some(button) = element(&restore) {
            let _ = button.focus();
        }
    };
    let mut dismiss = close.clone();
    let keyboard_choices = choices.clone();
    let mut keyboard_close = close.clone();
    rsx! {div {class:"styled-model",
        button {id:trigger_id,r#type:"button",class:"model-trigger",aria_label:"Model",aria_haspopup:"listbox",aria_expanded:open(),aria_controls:menu_id.clone(),
            onclick:move |_|{if open(){open.set(false);}else{show();}},
            onkeydown:move |event|{if matches!(event.key(),Key::ArrowDown|Key::ArrowUp){event.prevent_default();keyboard_show();}},
            Icon{kind:Glyph::Model}span{class:"model-name","{label}"}Icon{kind:Glyph::Chevron}
        }
        if open(){button{class:"model-menu-dismiss",aria_label:"Close model menu",tabindex:-1,onclick:move |_|dismiss()}}
        div {id:menu_id.clone(),class:"styled-model-menu",hidden:!open(),style:position(),role:"listbox",tabindex:0,aria_label:"Available models",aria_activedescendant:"{menu_id}-option-{focus}",
            onkeydown:move |event| {
                match event.key(){
                    Key::ArrowDown=>{event.prevent_default();focus.set((focus()+1)%keyboard_choices.len());},
                    Key::ArrowUp=>{event.prevent_default();focus.set((focus()+keyboard_choices.len()-1)%keyboard_choices.len());},
                    Key::Home=>{event.prevent_default();focus.set(0);},
                    Key::End=>{event.prevent_default();focus.set(keyboard_choices.len()-1);},
                    Key::Enter=>{event.prevent_default();onselect.call(keyboard_choices[focus().min(keyboard_choices.len()-1)].0.clone());keyboard_close();},
                    Key::Character(value) if value==" "=>{event.prevent_default();onselect.call(keyboard_choices[focus().min(keyboard_choices.len()-1)].0.clone());keyboard_close();},
                    Key::Escape=>{event.prevent_default();keyboard_close();},
                    Key::Tab=>{open.set(false);},
                    _=>{}
                }
            },
            div{class:"model-menu-label","Model"}
            for (index,(choice,label)) in choices.into_iter().enumerate(){
                button {key:"{choice}",id:"{menu_id}-option-{index}",r#type:"button",role:"option",tabindex:-1,aria_selected:value==choice,"data-model":choice.clone(),class:if focus()==index{"model-option focused"}else{"model-option"},
                    onclick:{let mut close=close.clone();move |_|{onselect.call(choice.clone());close();}},
                    span{"{label}"}if value==choice{Icon{kind:Glyph::Check}}
                }
            }
        }
    }}
}
fn element(id: &str) -> Option<web_sys::HtmlElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id(id)?
        .dyn_into()
        .ok()
}
