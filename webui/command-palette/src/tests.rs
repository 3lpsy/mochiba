use std::collections::BTreeSet;

use crate::{CommandId, CommandRegistry, FocusContext, KeyChord, Keybindings};

#[test]
fn all_20_commands_have_unique_ids_and_zero_default_or_reserved_conflicts() {
    let all = CommandRegistry::all();
    assert_eq!(all.len(), 20);

    let unique_ids: BTreeSet<_> = all.iter().map(|spec| spec.id).collect();
    assert_eq!(unique_ids.len(), 20);

    let defaults = Keybindings::defaults();
    assert_eq!(defaults.conflicts(), Vec::new());

    // Verify zero collisions against reserved editor/composer/terminal/clipboard chords.
    let reserved = [
        KeyChord::new(true, false, false, "s"), // Ctrl/Cmd+S (save file)
        KeyChord::new(true, false, false, "enter"), // Ctrl/Cmd+Enter (submit)
        KeyChord::new(true, true, false, "l"),  // Ctrl/Cmd+Shift+L (terminal selection)
        KeyChord::new(true, false, false, "c"), // Copy
        KeyChord::new(true, false, false, "v"), // Paste
        KeyChord::new(true, false, false, "x"), // Cut
        KeyChord::new(true, false, false, "a"), // Select all
        KeyChord::new(true, false, false, "z"), // Undo
        KeyChord::new(true, false, false, "y"), // Redo
        KeyChord::new(true, true, false, "c"),  // Linux terminal copy
        KeyChord::new(true, true, false, "v"),  // Linux terminal paste
        KeyChord::new(true, true, false, "i"),  // Browser DevTools
        KeyChord::new(true, true, false, "j"),  // Browser Console
    ];
    for chord in &reserved {
        assert_eq!(
            defaults.resolve_chord(chord, false, FocusContext::Normal),
            None,
            "default keybinding collided with reserved chord {}",
            chord.label()
        );
    }
}

#[test]
fn ranked_search_finds_diff_mic_approve_background_and_terminal() {
    assert!(
        CommandRegistry::search("diff")
            .iter()
            .any(|s| s.id == CommandId::OpenDiff)
    );
    let mic = CommandRegistry::search("mic");
    assert!(mic.iter().any(|s| s.id == CommandId::ToggleDictation));
    assert!(
        mic.iter()
            .any(|s| s.id == CommandId::ToggleVoiceConversation)
    );
    assert_eq!(
        CommandRegistry::search("approve").first().map(|s| s.id),
        Some(CommandId::ApprovePendingRequest)
    );
    assert_eq!(
        CommandRegistry::search("background").first().map(|s| s.id),
        Some(CommandId::ToggleBackgroundSubmit)
    );
    assert!(
        CommandRegistry::search("terminal")
            .iter()
            .any(|s| s.id == CommandId::ToggleTerminal)
    );
    assert!(
        CommandRegistry::search("g n")
            .iter()
            .any(|s| s.id == CommandId::TabNetwork)
    );
    assert!(
        CommandRegistry::search("egress")
            .iter()
            .any(|s| s.id == CommandId::TabNetwork)
    );
}

#[test]
fn conflict_detection_replace_reset_and_legacy_migration() {
    let mut keys = Keybindings::defaults();
    let open_palette_chord = keys.chord(CommandId::OpenPalette).unwrap().clone();
    assert_eq!(
        keys.find_conflict(CommandId::OpenDiff, &open_palette_chord),
        Some(CommandId::OpenPalette)
    );

    let cleared = keys
        .assign_replacing_conflicts(CommandId::OpenDiff, open_palette_chord.clone())
        .unwrap();
    assert_eq!(cleared, vec![CommandId::OpenPalette]);
    assert_eq!(keys.chord(CommandId::OpenPalette), None);
    assert_eq!(keys.chord(CommandId::OpenDiff), Some(&open_palette_chord));
    assert_eq!(keys.conflicts(), Vec::new());

    keys.reset_command(CommandId::OpenDiff);
    assert_eq!(
        keys.chord(CommandId::OpenDiff),
        Some(&KeyChord::new(true, true, false, "g"))
    );

    // Resetting a command whose default chord is held by another command clears the conflict.
    let diff_default = KeyChord::new(true, true, false, "g");
    keys.assign_replacing_conflicts(CommandId::OpenPalette, diff_default.clone())
        .unwrap();
    assert_eq!(keys.chord(CommandId::OpenDiff), None);
    let cleared = keys.reset_command(CommandId::OpenDiff);
    assert_eq!(cleared, vec![CommandId::OpenPalette]);
    assert_eq!(keys.chord(CommandId::OpenDiff), Some(&diff_default));
    assert_eq!(keys.chord(CommandId::OpenPalette), None);
    assert_eq!(keys.conflicts(), Vec::new());

    keys.reset_defaults();
    assert_eq!(keys, Keybindings::defaults());

    // V2 storage JSON normalizes uppercase keys and deduplicates stored/default conflicts.
    let v2_raw = r#"{
        "bindings": {
            "open_palette": {"primary": true, "shift": false, "alt": false, "key": "P"},
            "open_diff": {"primary": true, "shift": false, "alt": false, "key": "p"},
            "focus_composer": {"primary": true, "shift": true, "alt": false, "key": "M"},
            "tab_files": {"primary": true, "shift": false, "alt": false, "key": "Escape"}
        }
    }"#;
    let loaded_v2 = Keybindings::from_storage_json(v2_raw);
    assert_eq!(
        loaded_v2.chord(CommandId::OpenPalette),
        Some(&KeyChord::new(true, false, false, "p"))
    );
    assert_eq!(loaded_v2.chord(CommandId::OpenDiff), None);
    // Stored FocusComposer (Ctrl+Shift+M) overrides newly added default on ToggleDictation cleanly.
    assert_eq!(
        loaded_v2.chord(CommandId::FocusComposer),
        Some(&KeyChord::new(true, true, false, "m"))
    );
    assert_eq!(loaded_v2.chord(CommandId::ToggleDictation), None);
    // Invalid stored Escape chord is ignored, preserving TabFiles default.
    assert_eq!(
        loaded_v2.chord(CommandId::TabFiles),
        Some(&KeyChord::new(true, true, false, "1"))
    );
    assert_eq!(loaded_v2.conflicts(), Vec::new());

    // Legacy v1 localStorage JSON migrates cleanly.
    let migrated = Keybindings::from_storage_json(r#"{"palette":"P","new_thread":"ShiftN"}"#);
    assert_eq!(
        migrated.chord(CommandId::OpenPalette),
        Some(&KeyChord::new(true, false, false, "p"))
    );
    assert_eq!(
        migrated.chord(CommandId::NewSession),
        Some(&KeyChord::new(true, true, false, "n"))
    );
    assert_eq!(migrated.conflicts(), Vec::new());

    // Rejects invalid chords (modifierless or reserved keys).
    assert!(!KeyChord::new(false, false, false, "k").is_valid());
    assert!(!KeyChord::new(true, false, false, "Tab").is_valid());
    assert!(!KeyChord::new(true, false, false, "Escape").is_valid());
    assert!(!KeyChord::new(true, false, false, "Shift").is_valid());
}

#[test]
fn focus_context_matrix_isolates_modals_recorders_terminals_and_inputs() {
    let keys = Keybindings::defaults();
    let ctrl_k = KeyChord::new(true, false, false, "k");
    let ctrl_b = KeyChord::new(true, false, false, "b");
    let ctrl_shift_tick = KeyChord::new(true, true, false, "`");
    let ctrl_shift_e = KeyChord::new(true, true, false, "e");
    let alt_one = KeyChord::new(false, false, true, "1");

    // ModalDialog and Recording block all global shortcuts.
    assert_eq!(
        keys.resolve_chord(&ctrl_shift_tick, false, FocusContext::ModalDialog),
        None
    );
    assert_eq!(
        keys.resolve_chord(&ctrl_shift_tick, false, FocusContext::Recording),
        None
    );

    // Terminal blocks Ctrl+K, Ctrl+B (tmux), and Alt+1, while allowing Ctrl+Shift+` and Ctrl+Shift+E.
    assert_eq!(
        keys.resolve_chord(&ctrl_k, false, FocusContext::Terminal),
        None
    );
    assert_eq!(
        keys.resolve_chord(&ctrl_b, false, FocusContext::Terminal),
        None
    );
    assert!(!FocusContext::Terminal.is_allowed(&alt_one, false, true));
    assert_eq!(
        keys.resolve_chord(&ctrl_shift_tick, false, FocusContext::Terminal),
        Some(CommandId::ToggleTerminal)
    );
    assert_eq!(
        keys.resolve_chord(&ctrl_shift_e, false, FocusContext::Terminal),
        Some(CommandId::FocusComposer)
    );
    // Meta+K works on macOS inside Terminal without intercepting Ctrl+K on PTYs.
    assert_eq!(
        keys.resolve_chord(&ctrl_k, true, FocusContext::Terminal),
        Some(CommandId::OpenPalette)
    );
    assert_eq!(
        keys.resolve_chord(&ctrl_shift_e, true, FocusContext::Terminal),
        Some(CommandId::FocusComposer)
    );

    // TextInput blocks bare Alt+letter and standard clipboard chords.
    assert!(!FocusContext::TextInput.is_allowed(&alt_one, false, true));
    assert!(!FocusContext::TextInput.is_allowed(
        &KeyChord::new(true, false, false, "c"),
        false,
        true
    ));
    assert_eq!(
        keys.resolve_chord(&ctrl_k, false, FocusContext::TextInput),
        Some(CommandId::OpenPalette)
    );
}
