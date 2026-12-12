pub fn goal_objective(draft: &str) -> Option<&str> {
    let rest = draft.trim_start().strip_prefix("/goal")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

pub fn open_goal(objective: &str) -> Result<(), &'static str> {
    let unavailable = "Open a session to set a goal. Your draft is saved.";
    let init = web_sys::CustomEventInit::new();
    init.set_detail(&objective.into());
    init.set_cancelable(true);
    let event = web_sys::CustomEvent::new_with_event_init_dict("mochiba-goal", &init)
        .map_err(|_| unavailable)?;
    let window = web_sys::window().ok_or(unavailable)?;
    match window.dispatch_event(&event) {
        Ok(false) => Ok(()),
        _ => Err(unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::goal_objective;
    #[test]
    fn only_the_leading_goal_command_opens_the_editor() {
        assert_eq!(goal_objective("/goal"), Some(""));
        assert_eq!(
            goal_objective(" /goal  Finish the docs "),
            Some("Finish the docs")
        );
        assert_eq!(goal_objective("/goalkeeper"), None);
        assert_eq!(goal_objective("Explain /goal"), None);
    }
}
