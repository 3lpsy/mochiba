use super::{
    model::{Axis, PanelSizes, limits},
    state::{Preferences, persist, viewport},
};
use dioxus::prelude::*;
#[derive(Clone, Copy)]
struct Drag {
    pointer: i32,
    coordinate: f64,
    size: f64,
}
#[component]
pub fn ResizeHandle(axis: Axis) -> Element {
    let mut sizes = use_context::<Signal<PanelSizes>>();
    let preferences = use_context::<Signal<Preferences>>();
    let mut drag = use_signal(|| None::<Drag>);
    let (id, label, controls) = match axis {
        Axis::Left => (
            "resize-sessions",
            "Resize session sidebar",
            "sessions-panel",
        ),
        Axis::Right => (
            "resize-workspace",
            "Resize workspace sidebar",
            "workspace-panel",
        ),
        Axis::Terminal => (
            "resize-terminal",
            "Resize terminal height",
            "terminal-panel",
        ),
    };
    let orientation = if axis == Axis::Terminal {
        "horizontal"
    } else {
        "vertical"
    };
    let (minimum, maximum) = limits(axis, viewport());
    use_drop(move || {
        if drag.peek().is_some() {
            set_resizing(None);
        }
    });
    rsx! {div{
        id,class:format!("panel-resize-handle resize-{}",match axis{Axis::Left=>"left",Axis::Right=>"right",Axis::Terminal=>"terminal"}),
        role:"separator",tabindex:0,aria_label:label,aria_controls:controls,aria_orientation:orientation,
        "aria-valuemin":minimum.round().to_string(),"aria-valuemax":maximum.round().to_string(),"aria-valuenow":sizes().value(axis).round().to_string(),
        title:"Drag to resize. Arrow keys adjust; Home and End set limits. Double-click resets.",
        onpointerdown:move |event:PointerEvent|{
            if !event.is_primary()||event.trigger_button()!=Some(dioxus::html::input_data::MouseButton::Primary){return;}
            event.prevent_default();event.stop_propagation();
            if let Some(element)=element(id){let _=element.set_pointer_capture(event.pointer_id());let _=element.set_attribute("data-dragging","true");}
            let coordinate=if axis==Axis::Terminal{event.client_coordinates().y}else{event.client_coordinates().x};
            drag.set(Some(Drag{pointer:event.pointer_id(),coordinate,size:sizes.peek().value(axis)}));set_resizing(Some(axis));
        },
        onpointermove:move |event:PointerEvent|{if let Some(start)=drag()&&start.pointer==event.pointer_id(){event.prevent_default();event.stop_propagation();let coordinate=if axis==Axis::Terminal{event.client_coordinates().y}else{event.client_coordinates().x};let delta=coordinate-start.coordinate;let value=start.size+if axis==Axis::Left{delta}else{-delta};sizes.write().set(axis,value,viewport());}},
        onpointerup:move |event:PointerEvent|{if drag.peek().is_some_and(|start|start.pointer==event.pointer_id()){event.stop_propagation();drag.set(None);release(id,event.pointer_id());persist(preferences,axis,Some(sizes.peek().value(axis)));}},
        onpointercancel:move |event:PointerEvent|{drag.set(None);release(id,event.pointer_id());persist(preferences,axis,Some(sizes.peek().value(axis)));},
        onlostpointercapture:move |_|{drag.set(None);if let Some(element)=element(id){let _=element.remove_attribute("data-dragging");}set_resizing(None);persist(preferences,axis,Some(sizes.peek().value(axis)));},
        ondoubleclick:move |_|{let value=PanelSizes::defaults(viewport()).value(axis);sizes.write().set(axis,value,viewport());persist(preferences,axis,None);},
        onkeydown:move |event:KeyboardEvent|{
            let (minimum,maximum)=limits(axis,viewport());let current=sizes.peek().value(axis);let step=if event.modifiers().contains(Modifiers::SHIFT){32.0}else{8.0};
            let next=match event.key(){Key::Home=>Some(minimum),Key::End=>Some(maximum),Key::ArrowRight if axis==Axis::Left=>Some(current+step),Key::ArrowLeft if axis==Axis::Left=>Some(current-step),Key::ArrowLeft if axis==Axis::Right=>Some(current+step),Key::ArrowRight if axis==Axis::Right=>Some(current-step),Key::ArrowUp if axis==Axis::Terminal=>Some(current+step),Key::ArrowDown if axis==Axis::Terminal=>Some(current-step),_=>None};
            if let Some(next)=next{event.prevent_default();event.stop_propagation();sizes.write().set(axis,next,viewport());persist(preferences,axis,Some(sizes.peek().value(axis)));}
        }
    }}
}
fn element(id: &str) -> Option<web_sys::Element> {
    web_sys::window()?.document()?.get_element_by_id(id)
}
fn set_resizing(axis: Option<Axis>) {
    if let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
        if let Some(axis) = axis {
            let _ = root.set_attribute(
                "data-panel-resizing",
                if axis == Axis::Terminal {
                    "vertical"
                } else {
                    "horizontal"
                },
            );
        } else {
            let _ = root.remove_attribute("data-panel-resizing");
        }
    }
}
fn release(id: &str, pointer: i32) {
    if let Some(element) = element(id) {
        let _ = element.release_pointer_capture(pointer);
        let _ = element.remove_attribute("data-dragging");
    }
    set_resizing(None);
}
