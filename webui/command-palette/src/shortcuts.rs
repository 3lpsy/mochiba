//! Per-actor keybinding table, conflict detection, legacy migration, and window `keydown` hook.

use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::ActorId;
use serde::{Deserialize, Serialize};

use crate::chord::KeyChord;
use crate::focus::FocusContext;
use crate::registry::{CommandId, CommandRegistry};

/// Complete per-actor keybinding table with conflict detection and legacy storage migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keybindings {
    bindings: BTreeMap<CommandId, Option<KeyChord>>,
}

impl Default for Keybindings {
    fn default() -> Self {
        Self::defaults()
    }
}

impl Keybindings {
    pub fn defaults() -> Self {
        let bindings = CommandRegistry::all()
            .into_iter()
            .map(|spec| (spec.id, spec.default_chord))
            .collect();
        Self { bindings }
    }

    pub fn chord(&self, id: CommandId) -> Option<&KeyChord> {
        self.bindings.get(&id).and_then(Option::as_ref)
    }

    pub fn is_custom(&self, id: CommandId) -> bool {
        self.chord(id) != CommandRegistry::find(id).default_chord.as_ref()
    }

    pub fn find_conflict(&self, target: CommandId, chord: &KeyChord) -> Option<CommandId> {
        self.bindings.iter().find_map(|(&id, existing)| {
            (id != target && existing.as_ref() == Some(chord)).then_some(id)
        })
    }

    pub fn conflicts(&self) -> Vec<(CommandId, CommandId, KeyChord)> {
        let mut seen: BTreeMap<&KeyChord, CommandId> = BTreeMap::new();
        let mut found = Vec::new();
        for (&id, chord) in &self.bindings {
            if let Some(chord) = chord {
                if let Some(&first) = seen.get(chord) {
                    found.push((first, id, chord.clone()));
                } else {
                    seen.insert(chord, id);
                }
            }
        }
        found
    }

    pub fn set_binding(&mut self, id: CommandId, chord: Option<KeyChord>) -> Result<(), String> {
        let normalized = chord.map(KeyChord::normalized);
        if let Some(ref c) = normalized
            && !c.is_valid()
        {
            return Err("Shortcut must include Ctrl/⌘ or Alt and a non-reserved key.".into());
        }
        self.bindings.insert(id, normalized);
        Ok(())
    }

    /// Assigns `chord` to `id` and unbinds any conflicting command in one atomic update.
    pub fn assign_replacing_conflicts(
        &mut self,
        id: CommandId,
        chord: KeyChord,
    ) -> Result<Vec<CommandId>, String> {
        let chord = chord.normalized();
        if !chord.is_valid() {
            return Err("Shortcut must include Ctrl/⌘ or Alt and a non-reserved key.".into());
        }
        let mut cleared = Vec::new();
        for (&other, existing) in &mut self.bindings {
            if other != id && existing.as_ref() == Some(&chord) {
                *existing = None;
                cleared.push(other);
            }
        }
        self.bindings.insert(id, Some(chord));
        Ok(cleared)
    }

    /// Restores `id` to its default chord, clearing any conflicting binding on another command.
    pub fn reset_command(&mut self, id: CommandId) -> Vec<CommandId> {
        if let Some(chord) = CommandRegistry::find(id).default_chord {
            self.assign_replacing_conflicts(id, chord)
                .unwrap_or_default()
        } else {
            self.bindings.insert(id, None);
            Vec::new()
        }
    }

    pub fn reset_defaults(&mut self) {
        *self = Self::defaults();
    }

    /// Resolves a browser `KeyboardEvent` under `context`, returning the matched command.
    pub fn resolve_event(
        &self,
        event: &web_sys::KeyboardEvent,
        context: FocusContext,
    ) -> Option<CommandId> {
        for spec in CommandRegistry::all() {
            let Some(chord) = self.chord(spec.id) else {
                continue;
            };
            if chord.is_match(event)
                && context.is_allowed(chord, event.meta_key(), spec.is_terminal_safe)
            {
                return Some(spec.id);
            }
        }
        None
    }

    /// Pure chord resolver used in unit tests across `FocusContext` matrices.
    pub fn resolve_chord(
        &self,
        chord: &KeyChord,
        is_meta: bool,
        context: FocusContext,
    ) -> Option<CommandId> {
        for spec in CommandRegistry::all() {
            let Some(bound) = self.chord(spec.id) else {
                continue;
            };
            if bound == chord && context.is_allowed(bound, is_meta, spec.is_terminal_safe) {
                return Some(spec.id);
            }
        }
        None
    }

    /// Parses either the v2 `Keybindings` format or legacy `{"palette","new_thread"}` JSON.
    pub fn from_storage_json(raw: &str) -> Self {
        let mut table = Self::defaults();
        if let Ok(parsed) = serde_json::from_str::<Self>(raw) {
            let mut claimed = BTreeSet::new();
            for (id, chord) in parsed.bindings {
                match chord {
                    None => {
                        table.bindings.insert(id, None);
                    }
                    Some(raw_chord) => {
                        let normalized = raw_chord.normalized();
                        if !normalized.is_valid() {
                            continue;
                        }
                        if claimed.insert(normalized.clone()) {
                            let _ = table.assign_replacing_conflicts(id, normalized);
                        } else {
                            table.bindings.insert(id, None);
                        }
                    }
                }
            }
            return table;
        }
        if let Ok(legacy) = serde_json::from_str::<LegacyBindings>(raw) {
            let palette = legacy.palette.to_chord();
            let new_thread = legacy.new_thread.to_chord();
            if palette != new_thread {
                let _ = table.assign_replacing_conflicts(CommandId::OpenPalette, palette);
                let _ = table.assign_replacing_conflicts(CommandId::NewSession, new_thread);
            }
        }
        table
    }

    pub fn load(actor: ActorId) -> Self {
        storage()
            .and_then(|store| {
                store
                    .get_item(&format!("mochiba.shortcuts.{actor}"))
                    .ok()
                    .flatten()
            })
            .map_or_else(Self::defaults, |raw| Self::from_storage_json(&raw))
    }

    pub fn save(&self, actor: ActorId) {
        if let (Some(store), Ok(json)) = (storage(), serde_json::to_string(self)) {
            let _ = store.set_item(&format!("mochiba.shortcuts.{actor}"), &json);
        }
    }
}

#[derive(Deserialize)]
struct LegacyBindings {
    palette: LegacyShortcut,
    new_thread: LegacyShortcut,
}

#[derive(Deserialize)]
enum LegacyShortcut {
    K,
    P,
    ShiftK,
    ShiftN,
    ShiftO,
}

impl LegacyShortcut {
    fn to_chord(&self) -> KeyChord {
        match self {
            Self::K => KeyChord::primary("k", false),
            Self::P => KeyChord::primary("p", false),
            Self::ShiftK => KeyChord::primary("k", true),
            Self::ShiftN => KeyChord::primary("n", true),
            Self::ShiftO => KeyChord::primary("o", true),
        }
    }
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}
