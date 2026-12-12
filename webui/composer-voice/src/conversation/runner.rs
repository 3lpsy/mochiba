use super::effects::{EffectContext, build_audio_config, run_effect};
use super::prefetch::PrefetchCache;
use super::state::ConversationMachine;
use super::types::{ConversationEffect, ConversationEvent, ConversationState, VoiceSubmitRequest};
use crate::audio::{AudioEngine, is_browser_tts_available};
use dioxus::prelude::*;
use futures_util::StreamExt;
use gatehouse_webui_api::Client;
use gatehouse_wire::{SessionId, VoiceCapabilities};
use mochiba_webui_component_requests::Requests;
use mochiba_webui_provider_workbench::{VoicePreferences, VoiceTurnOutcome};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Clone, Copy)]
pub(super) struct ConversationController {
    pub state: Signal<ConversationState>,
    pub status: Signal<String>,
    pub level: Signal<f32>,
    pub is_muted: Signal<bool>,
    pub events: Coroutine<ConversationEvent>,
}

/// Owns the conversation state machine, audio engine, and async STT/TTS/submission effects.
pub(super) fn use_conversation_controller(
    client: Client,
    session: SessionId,
    capabilities: VoiceCapabilities,
    prefs: Signal<VoicePreferences>,
    on_submit: EventHandler<VoiceSubmitRequest>,
    on_close: EventHandler<()>,
) -> ConversationController {
    let outcomes = try_use_context::<Signal<BTreeMap<SessionId, VoiceTurnOutcome>>>();
    let requests = try_use_context::<Signal<Requests>>();
    let initial_seq = outcomes
        .and_then(|map| map.peek().get(&session).map(outcome_sequence))
        .unwrap_or(0);
    let initial_prefs = prefs.peek().clone();
    let is_tts = capabilities.server_tts || is_browser_tts_available();

    let machine = use_hook(move || {
        Rc::new(RefCell::new(ConversationMachine::new(
            initial_prefs.push_to_talk,
            initial_prefs.skip_code_blocks,
            is_tts,
            initial_seq,
        )))
    });
    let engine = use_hook(|| Rc::new(RefCell::new(None::<AudioEngine>)));
    let prefetch = use_hook(|| Rc::new(RefCell::new(PrefetchCache::default())));
    let sender_slot = use_hook(|| Rc::new(RefCell::new(None::<Coroutine<ConversationEvent>>)));

    let mut ui_state = use_signal(|| ConversationState::Idle);
    let mut ui_status = use_signal(String::new);
    let ui_level = use_signal(|| 0.0_f32);
    let mut ui_muted = use_signal(|| false);

    let engine_drop = engine.clone();
    let prefetch_drop = prefetch.clone();
    use_drop(move || {
        prefetch_drop.borrow_mut().clear();
        engine_drop.borrow_mut().take();
    });

    let caps_for_loop = capabilities.clone();
    let machine_loop = machine.clone();
    let engine_loop = engine.clone();
    let prefetch_loop = prefetch.clone();
    let sender_loop = sender_slot.clone();
    let events = use_coroutine(move |mut rx: UnboundedReceiver<ConversationEvent>| {
        let client = client.clone();
        let caps = caps_for_loop.clone();
        let machine = machine_loop.clone();
        let engine = engine_loop.clone();
        let prefetch = prefetch_loop.clone();
        let sender_loop = sender_loop.clone();
        async move {
            while let Some(event) = rx.next().await {
                let Some(sender) = *sender_loop.borrow() else {
                    continue;
                };
                let effects = {
                    let mut m = machine.borrow_mut();
                    let effects = m.apply(event);
                    ui_state.set(m.state.clone());
                    ui_status.set(m.status_line.clone());
                    ui_muted.set(m.is_muted);
                    effects
                };
                let ctx = EffectContext {
                    client: &client,
                    caps: &caps,
                    prefs,
                    machine: &machine,
                    engine: &engine,
                    prefetch: &prefetch,
                    ui_level,
                    sender,
                    on_submit,
                    on_close,
                };
                for effect in effects {
                    run_effect(effect, &ctx);
                }
            }
        }
    });
    *sender_slot.borrow_mut() = Some(events);

    // Start hands-free listening immediately upon mounting the bar.
    use_hook(move || {
        events.send(ConversationEvent::Start);
    });

    use_sync_preferences(capabilities, prefs, machine, engine, ui_status);
    use_relay_session_signals(session, outcomes, requests, events);

    ConversationController {
        state: ui_state,
        status: ui_status,
        level: ui_level,
        is_muted: ui_muted,
        events,
    }
}

fn use_sync_preferences(
    capabilities: VoiceCapabilities,
    prefs: Signal<VoicePreferences>,
    machine: Rc<RefCell<ConversationMachine>>,
    engine: Rc<RefCell<Option<AudioEngine>>>,
    mut ui_status: Signal<String>,
) {
    use_effect(move || {
        let current = prefs();
        let cfg = build_audio_config(&capabilities, &current);
        if let Some(eng) = engine.borrow().as_ref() {
            eng.update_config(&cfg);
        }
        let is_tts_now = capabilities.server_tts || is_browser_tts_available();
        let effect = {
            let mut m = machine.borrow_mut();
            let eff =
                m.sync_preferences(current.push_to_talk, current.skip_code_blocks, is_tts_now);
            ui_status.set(m.status_line.clone());
            eff
        };
        if let Some(ConversationEffect::SetAudioMode(mode)) = effect
            && let Some(eng) = engine.borrow().as_ref()
        {
            eng.set_mode(mode);
        }
    });
}

fn use_relay_session_signals(
    session: SessionId,
    outcomes: Option<Signal<BTreeMap<SessionId, VoiceTurnOutcome>>>,
    requests: Option<Signal<Requests>>,
    events: Coroutine<ConversationEvent>,
) {
    use_effect(move || {
        if let Some(map) = outcomes
            && let Some(outcome) = map.read().get(&session).cloned()
        {
            events.send(ConversationEvent::TurnOutcome(outcome));
        }
    });

    use_effect(move || {
        if let Some(reqs) = requests
            && let Some(request_id) = reqs.read().first_unanswered(session)
        {
            events.send(ConversationEvent::ApprovalPending {
                request_key: request_id.to_string(),
            });
        }
    });
}

const fn outcome_sequence(outcome: &VoiceTurnOutcome) -> u64 {
    match outcome {
        VoiceTurnOutcome::Completed(reply) => reply.sequence,
        VoiceTurnOutcome::Failed { sequence, .. } => *sequence,
        VoiceTurnOutcome::Rejected { .. } => 0,
    }
}
