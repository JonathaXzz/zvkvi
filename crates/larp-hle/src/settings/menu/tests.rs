//! The menu's words in both languages.

use super::*;
use crate::modules::gameinput::mnk;
use crate::settings::definitions;

#[test]
fn chinese_covers_every_row_group_and_fixed_word() {
    for def in definitions().filter(|d| catalog::offered(d)) {
        assert!(zh::setting(def.key).is_some(), "missing Chinese translation for setting {}", def.key);
    }
    for meta in mnk::CONTROLS {
        assert!(zh::binding(meta.key).is_some(), "missing Chinese translation for binding {}", meta.key);
    }
    for tab in Tab::ALL {
        for group in catalog::groups(tab) {
            assert!(zh::ui(group.title).is_some(), "group {}", group.title);
            if let Some(note) = group.note {
                assert!(zh::ui(note).is_some(), "note {note}");
            }
        }
    }
    for word in ["Graphics", "Display", "Controls", "Key bindings", "Advanced", "Close", "VRAM in use",
                 "Reset to default", "Press a key", "Apply", "Reset", "Rebind cancelled.", "Bound to",
                 "Binding cleared.", "Reset all controls to defaults.", "Layout preset applied.",
                 "Mouse & Keyboard inactive (check Enabled=1 or bindings.ini syntax).", "Could not save bindings.ini.",
                 "Could not save settings.ini. Check file access and try again.", ", from the next start"]
        .iter().chain(view::WORDS)
    {
        assert!(zh::ui(word).is_some(), "missing Chinese for {word:?}");
    }
}

// ZvkVI: Brazilian Portuguese covers what the Chinese covers.
#[test]
fn portuguese_covers_every_row_group_and_fixed_word() {
    for def in definitions().filter(|d| catalog::offered(d)) {
        assert!(pt::setting(def.key).is_some(), "missing Portuguese translation for setting {}", def.key);
    }
    for meta in mnk::CONTROLS {
        assert!(pt::binding(meta.key).is_some(), "missing Portuguese translation for binding {}", meta.key);
    }
    for tab in Tab::ALL {
        for group in catalog::groups(tab) {
            assert!(pt::ui(group.title).is_some(), "group {}", group.title);
            if let Some(note) = group.note {
                assert!(pt::ui(note).is_some(), "note {note}");
            }
        }
    }
    for word in ["Graphics", "Display", "Controls", "Key bindings", "Advanced", "Close", "VRAM in use",
                 "Reset to default", "Press a key", "Apply", "Reset", "Rebind cancelled.", "Bound to",
                 "Binding cleared.", "Reset all controls to defaults.", "Layout preset applied.",
                 "Mouse & Keyboard inactive (check Enabled=1 or bindings.ini syntax).", "Could not save bindings.ini.",
                 "Could not save settings.ini. Check file access and try again.", ", from the next start"]
        .iter().chain(view::WORDS)
    {
        assert!(pt::ui(word).is_some(), "missing Portuguese for {word:?}");
    }
    for label in ["Aim sensitivity", "Stick sensitivity", "Invert Y", "Sprint mode", "Keyboard driving",
                  "Vehicle auto-center", "Native PC actions", "Wheel weapon switch", "Button prompts",
                  "Preset: Standard", "Preset: Classic", "Reset all controls to defaults"] {
        assert!(pt::control(label).is_some(), "missing Portuguese for control {label:?}");
    }
    // Accents are in the overlay's own font (Archivo), so they draw as letters.
    assert_eq!(pt::ui("Graphics"), Some("Gráficos"));
}

#[test]
fn settings_view_lists_every_tab() {
    assert_eq!(Tab::ALL.len(), 5);
    let names: Vec<_> = Tab::ALL.iter().map(|t| t.name()).collect();
    if !zh::enabled() && !pt::enabled() {
        assert_eq!(names, ["Graphics", "Display", "Controls", "Key bindings", "Advanced"]);
    }
}
