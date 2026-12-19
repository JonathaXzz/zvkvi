//! Edges, repeat and capture for a single GameInput poll.

use super::*;
use crate::modules::gameinput::mnk;
use crate::settings::state;
use larp_game::settings::Target as OptionTarget;

fn is_alt(vk: u8) -> bool {
    matches!(vk, 0x12 | 0xA4 | 0xA5)
}

impl Rebind {
    fn next_key(&mut self, raw_vks: &[u8]) -> Option<u8> {
        self.ignored.retain(|key| raw_vks.contains(key));
        if raw_vks.contains(&0x0D) && raw_vks.iter().copied().any(is_alt) {
            // Ignore both halves of the fullscreen shortcut until each lifts.
            for &vk in raw_vks {
                if (vk == 0x0D || is_alt(vk)) && !self.ignored.contains(&vk) {
                    self.ignored.push(vk);
                }
            }
        }
        let mut fresh = raw_vks.iter().copied().filter(|vk| *vk != 0 && !self.ignored.contains(vk));
        fresh.clone().find(|&vk| !matches!(vk, 0x10..=0x12 | 0xA0..=0xA5)).or_else(|| fresh.next())
    }
}

/// The menu's share of a poll of the input (without raw keyboard keys).
pub fn input(held: u32, anything: bool) -> bool {
    input_with_keys(held, anything, &[])
}

/// The menu's share of a poll of the input: `held` actions, `anything` pressed,
/// and `raw_vks` (currently held keyboard virtual keys for live key rebinding).
/// Returns true if the title is to get no input from this poll.
pub fn input_with_keys(held: u32, anything: bool, raw_vks: &[u8]) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    poll_at(s, held, anything, raw_vks, Instant::now())
}

pub(super) fn poll_at(s: &mut State, held: u32, anything: bool, raw_vks: &[u8], now: Instant) -> bool {
    // The title's own first-person switch (its camera menu's prompt).
    if let Some(on) = crate::firstperson::native::take_change()
        && let Some(o) = s.opts.iter().position(|o| o.def.target == OptionTarget::FirstPerson)
    {
        change::change_option(s, o, Some(usize::from(on)), false);
        if s.menu.open {
            view::refresh(s, now, true);
        }
    }
    let escape_pressed = held & BACK != 0 && s.menu.held & BACK == 0;
    let pressed = held & !s.menu.held;
    s.menu.held = held;

    // F10 always wins, even during the release wait or a simultaneous click.
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            act(s, Action::Close, now);
        } else {
            s.menu.open = true;
            s.menu.swallow = None;
            if zh::enabled() {
                let word = |en| zh::ui(en).unwrap_or(en).to_owned();
                larp_overlay::settings::set_labels(larp_overlay::settings::Labels {
                    close: word("Close"), vram_in_use: word("VRAM in use"), reset: word("Reset to default"),
                });
            }
            pointer::set_open(true);
            view::refresh(s, now, true);
        }
        return true;
    }

    if s.menu.open && s.menu.rebind.is_some() {
        let down = pointer::take().is_some_and(|p| p.down);
        let changed = capture(s, escape_pressed, held & CONFIRM != 0 || down, raw_vks);
        view::refresh(s, now, changed);
        return true;
    }

    let first_person = pressed & FIRST_PERSON != 0;
    if first_person {
        change::flush(s);
        change::first_person(s);
    }
    if !s.menu.open {
        if let Some(deadline) = s.menu.swallow {
            // Nothing reaches the title until all is let go, for at most
            // a moment after F10 closes.
            if anything && now < deadline {
                return true;
            }
            s.menu.swallow = None;
        }
        return false;
    }
    let mut dirty = first_person;
    let keys = repeat(&mut s.menu, held, pressed, now);
    if let Some(action) = navigation(&s.menu, keys)
        && (s.menu.drag.is_none() || matches!(action, Action::Close))
    {
        dirty |= s.menu.hover.take().is_some();
        s.menu.reveal = matches!(action, Action::Select(_) | Action::Step(_) | Action::Press | Action::Reset);
        dirty |= act(s, action, now);
        if !dirty && s.menu.reveal {
            dirty = s.menu.shown.as_ref().is_some_and(|v| v.scroll != v.scroll_to(v.selected));
            s.menu.reveal = dirty;
        }
    } else {
        dirty |= mouse::poll(s, pointer::take(), now);
    }
    if s.menu.open {
        if s.menu.pending.as_ref().is_some_and(|p| now >= p.due) {
            change::flush(s);
            dirty = true;
        }
        view::refresh(s, now, dirty);
    }
    true
}

fn repeat(menu: &mut Menu, held: u32, pressed: u32, now: Instant) -> u32 {
    let mut act = pressed;
    match menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    act
}

fn navigation(menu: &Menu, keys: u32) -> Option<Action> {
    if keys & BACK != 0 {
        return Some(Action::Close);
    }
    if keys & (NEXT_PAGE | PREV_PAGE) != 0 {
        let count = Tab::ALL.len();
        let step = if keys & PREV_PAGE != 0 { count - 1 } else { 1 };
        return Some(Action::Tab((menu.page + step) % count));
    }
    if keys & (UP | DOWN) != 0 {
        let rows = &menu.items;
        let at = menu.shown.as_ref()?.selected;
        let count = rows.len();
        let step = if keys & UP != 0 { count.saturating_sub(1) } else { 1 };
        return (1..=count).find_map(|i| rows[(at + i * step) % count]).map(Action::Select);
    }
    if keys & (LEFT | RIGHT) != 0 {
        return Some(Action::Step(if keys & LEFT != 0 { -1 } else { 1 }));
    }
    if keys & RESET != 0 {
        return Some(Action::Reset);
    }
    (keys & CONFIRM != 0).then_some(Action::Press)
}

fn capture(s: &mut State, escape: bool, confirming: bool, raw_vks: &[u8]) -> bool {
    let rb = s.menu.rebind.as_mut().unwrap();
    let mouse = mnk::take_rebind_mouse_vk();
    // A fresh Escape cancels even on the poll that releases Enter/A. Never
    // let the click that started a rebind become the binding itself.
    if rb.wait_release && !escape {
        mnk::set_capturing_rebind(false);
        if !confirming {
            rb.wait_release = false;
            rb.ignored.extend_from_slice(raw_vks);
            mnk::set_capturing_rebind(true);
        }
        return false;
    }
    let key = if escape { Some(0x1b) } else { mouse.or_else(|| rb.next_key(raw_vks)) };
    let Some(vk) = key else { return false };
    mnk::set_capturing_rebind(false);
    let index = rb.control_idx;
    s.menu.rebind = None;
    s.menu.repeat = None;
    if vk == 0x79 {
        // F10 hides the menu, also while listening.
        input_close(s);
        return true;
    }
    if vk == 0x1b {
        s.menu.report(Ok(()), tr("Rebind cancelled."));
    } else {
        let binding = (vk != 0x2e).then_some(vk);
        let message = match binding {
            Some(vk) => format!("{} {}", tr("Bound to"), mnk::vk_name(vk)),
            None => tr("Binding cleared.").to_owned(),
        };
        s.menu.report(controls::bind(index, binding), &message);
    }
    true
}

fn input_close(s: &mut State) {
    close(s, Instant::now());
}

pub(super) fn close(s: &mut State, now: Instant) {
    mnk::set_capturing_rebind(false);
    pointer::set_open(false);
    let menu = &mut s.menu;
    menu.open = false;
    menu.armed = false;
    menu.drag = None;
    menu.hover = None;
    menu.shown = None;
    menu.sampled = None;
    menu.rebind = None;
    menu.repeat = None;
    // Keep a failed save visible on reopening.
    menu.status = menu.status.take().filter(|s| s.problem);
    menu.swallow = Some(now + SWALLOW_MAX);
    overlay::hide();
}
