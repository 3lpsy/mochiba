use dioxus::prelude::*;
use gatehouse_webui_api::{Client, GoalAction, GoalControl, GoalStatus, StartGoal, ThreadGoal};
use gatehouse_wire::{RequestId, SessionId};

#[component]
pub fn GoalPanel(client: Client, session: SessionId) -> Element {
    let mut open = use_signal(|| false);
    let mut objective = use_signal(String::new);
    let mut condition = use_signal(String::new);
    let mut turns = use_signal(|| "6".to_owned());
    let mut minutes = use_signal(|| "30".to_owned());
    let mut pending = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut value = use_signal(|| None::<ThreadGoal>);
    let setup = client.clone();
    use_future(move || {
        let api = setup.clone();
        async move {
            loop {
                match api.thread_goal(session).await {
                    Ok(goal) => value.set(goal),
                    Err(e) => {
                        error.set(format!("Could not load this goal. {e}"));
                        return;
                    }
                }
                gloo_timers::future::TimeoutFuture::new(
                    if value
                        .peek()
                        .as_ref()
                        .is_some_and(|g| g.status == GoalStatus::Active)
                    {
                        2500
                    } else {
                        15000
                    },
                )
                .await;
            }
        }
    });
    let _shortcut = use_hook(move || {
        std::rc::Rc::new(super::listener::GoalShortcut::new(move |draft| {
            if let Some(document) = web_sys::window().and_then(|w| w.document())
                && document
                    .query_selector("#thread-tools:popover-open")
                    .ok()
                    .flatten()
                    .is_none()
                && let Some(button) = document.get_element_by_id("thread-tools-trigger")
                && let Some(button) = wasm_bindgen::JsCast::dyn_ref::<web_sys::HtmlElement>(&button)
            {
                button.click();
            }
            open.set(true);
            if !draft.is_empty() {
                objective.set(draft);
            }
        }))
    });
    let control_client = client.clone();
    let control = move |action| {
        if pending() {
            return;
        }
        let Some(goal) = value() else {
            return;
        };
        let api = control_client.clone();
        pending.set(true);
        error.set(String::new());
        spawn(async move {
            match api
                .control_goal(
                    session,
                    &GoalControl {
                        id: goal.request.id,
                        action,
                    },
                )
                .await
            {
                Ok(goal) => value.set(Some(goal)),
                Err(e) => error.set(format!("Could not update the goal. {e}")),
            }
            pending.set(false);
        });
    };
    let summary = value().map_or_else(
        || "Set a goal".into(),
        |goal| {
            format!(
                "Goal · {} · {}/{} turns",
                goal.status.label(),
                goal.turns,
                goal.request.max_turns
            )
        },
    );
    let is_open_goal = value().is_some_and(|g| g.status.is_open());
    let start_client = client.clone();
    rsx! {div{class:"thread-goal",button{r#type:"button",aria_expanded:open(),onclick:move |_|open.toggle(),"{summary}"}
        if open(){
            if let Some(goal)=value(){div{class:"goal-details",strong{"{goal.request.objective}"}p{"Complete when {goal.request.condition}"}small{"{goal.status.label()} · {goal.turns}/{goal.request.max_turns} turns"}
                if let Some(detail)=goal.detail{p{"{detail}"}}
                if goal.status.is_open(){div{class:"toolbar",
                    for (label,action) in [if goal.status==GoalStatus::Active{("Pause",GoalAction::Pause)}else{("Resume",GoalAction::Resume)},("Mark complete",GoalAction::Complete),("Stop goal",GoalAction::Cancel)]{button{r#type:"button",disabled:pending(),onclick:{let mut send=control.clone();move |_|send(action)},"{label}"}}
                }}
            }}
            if !is_open_goal{form{class:"checkpoint-form",onsubmit:move|event|{event.prevent_default();if pending(){return;}let req=StartGoal{id:RequestId::new(),objective:objective(),condition:condition(),max_turns:turns().parse().unwrap_or_default(),max_minutes:minutes().parse().unwrap_or_default()};
                if !req.is_valid(){error.set("Enter a goal, a completion condition and valid limits.".into());return;}
                let api=start_client.clone();pending.set(true);error.set(String::new());spawn(async move{match api.start_goal(session,&req).await{Ok(goal)=>{value.set(Some(goal));objective.set(String::new());condition.set(String::new());},Err(e)=>error.set(format!("Could not start this goal. {e}"))}pending.set(false);});
            },
                label{"Goal" textarea{required:true,maxlength:4096,value:objective,oninput:move|e|objective.set(e.value())}}
                label{"Complete when" textarea{required:true,maxlength:4096,value:condition,oninput:move|e|condition.set(e.value())}}
                div{class:"goal-limits",
                    label{"Maximum turns" input{r#type:"number",min:1,max:64,required:true,value:turns,oninput:move|e|turns.set(e.value())}}
                    label{"Time limit (minutes)" input{r#type:"number",min:1,max:1440,required:true,value:minutes,oninput:move|e|minutes.set(e.value())}}
                }
                button{r#type:"submit",disabled:pending(),"Start goal"}
            }}
            if !error().is_empty(){p{class:"error",role:"alert","{error}"}}
        }
    }}
}
