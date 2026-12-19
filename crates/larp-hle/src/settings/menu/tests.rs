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

#[test]
fn settings_view_lists_every_tab() {
    assert_eq!(Tab::ALL.len(), 5);
    let names: Vec<_> = Tab::ALL.iter().map(|t| t.name()).collect();
    if !zh::enabled() {
        assert_eq!(names, ["Graphics", "Display", "Controls", "Key bindings", "Advanced"]);
    }
}
