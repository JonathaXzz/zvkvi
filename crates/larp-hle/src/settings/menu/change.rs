//! Choice order, preview and commit. A pending choice uses the same indices
//! as the file, independent of the display order and the currently visible rows.

use super::*;
use crate::settings::{Pick, QUEUED, apply_ours, layer_default, save};
use larp_game::settings::{Setting, Target, When};
use larp_overlay::settings::Control;

/// A step is saved once the player has stopped stepping this long.
const PAUSE: Duration = Duration::from_millis(400);

/// The value `opt` has at default: the layer's own for one of its options,
/// else the title's as its blocks carry it.
pub(super) fn default_value(_s: &State, opt: &Opt) -> Option<f64> {
    let def = opt.def;
    layer_default(def)
        .and_then(|text| def.choices.iter().find(|c| c.text == text))
        .map(|c| c.value)
        .or(opt.title)
}

/// Native / DLAA on a Series S, where the title asserts at a native render
/// size (`larp_gpu::dlss` answers it as Quality there anyway).
pub(super) fn hidden(def: &Setting, index: usize) -> bool {
    matches!(def.target, Target::UpscalerScale)
        && def.choices[index].value >= 0.98
        && larp_gpu::console::current() == larp_gpu::console::Console::SeriesS
}

/// The value `opt` has now in the menu: the environment's, the step shown,
/// the file's, else its default.
pub(super) fn effective(s: &State, opt: &Opt) -> Option<f64> {
    if let Some((_, value)) = opt.env {
        return Some(value);
    }
    let def = opt.def;
    match s.menu.shown_index(Item::Option(def.key)).or(opt.wanted) {
        Some(i) => Some(def.choices[i].value),
        None => default_value(s, opt),
    }
}

pub(super) struct Steps {
    pub order: Vec<usize>,
    pub at: Option<usize>,
}

impl Steps {
    pub fn option(s: &State, opt: &Opt) -> Self {
        let def = opt.def;
        let mut order = catalog::order(def);
        order.retain(|&i| !hidden(def, i));
        let at = effective(s, opt).and_then(|v| order.iter().enumerate()
            .min_by(|&(_, &a), &(_, &b)| {
                (def.choices[a].value - v).abs().total_cmp(&(def.choices[b].value - v).abs())
            }).map(|(i, _)| i));
        Self { order, at }
    }

    fn next(&self, action: Action, switch: bool) -> Option<usize> {
        let last = self.order.len().checked_sub(1)?;
        let index = match action {
            Action::Fraction(f) => (f.clamp(0.0, 1.0) * last as f32).round() as usize,
            Action::Press if switch => usize::from(self.at == Some(0)),
            Action::Step(d) => self.at.map_or(0, |at| at.saturating_add_signed(d as isize).min(last)),
            _ => return None,
        };
        (self.at != Some(index)).then(|| self.order[index])
    }
}

/// Settings whose step shows at once, before it is saved: the picture's
/// field of view and the overlays' own looks.
fn previews(def: &Setting) -> bool {
    matches!(def.target, Target::FirstPersonFov | Target::PanelScale)
}

pub(super) fn edit(s: &mut State, item: Item, action: Action, now: Instant) -> bool {
    if let Item::Control(_) = item
        && let Err(why) = controls::active()
    {
        s.menu.report(Err(why), "");
        return true;
    }
    let (steps, switch) = match item {
        Item::Option(key) => {
            let Some(opt) = option(s, key) else { return false };
            let kind = catalog::kind(opt.def);
            if kind == catalog::Kind::Fixed {
                return false;
            }
            if let (Some((text, _)), Some(var)) = (&opt.env, opt.def.env) {
                if matches!(action, Action::Press | Action::Step(_) | Action::Fraction(_) | Action::Reset) {
                    let text = if zh::enabled() {
                        format!("已被环境变量 {var}={text} 锁定，无法在此修改。")
                    } else if pt::enabled() {
                        format!("Travado por {var}={text} no ambiente: não muda aqui.")
                    } else {
                        format!("Fixed by {var}={text} in the environment: not changed here.")
                    };
                    s.menu.report(Err(text), "");
                    return true;
                }
                return false;
            }
            (Steps::option(s, opt), kind == catalog::Kind::Switch)
        }
        Item::Control(Id::ResetDefaults) => {
            if action != Action::Press {
                return false;
            }
            if s.menu.armed {
                s.menu.report(controls::press(Id::ResetDefaults), tr("Reset all controls to defaults."));
            }
            s.menu.armed = !s.menu.armed;
            return true;
        }
        Item::Control(id) if controls::is_button(id) => {
            if action != Action::Press {
                return false;
            }
            s.menu.report(controls::press(id), tr("Layout preset applied."));
            return true;
        }
        Item::Control(Id::Bind(i)) => {
            if action != Action::Press {
                return false;
            }
            s.menu.rebind = Some(Rebind { control_idx: i, wait_release: true, ..Default::default() });
            s.menu.repeat = None;
            s.menu.status = None;
            return true;
        }
        Item::Control(id) => {
            if action == Action::Reset && !controls::resettable(id) {
                return false;
            }
            let at = s.menu.shown_index(item).unwrap_or_else(|| controls::index(id));
            let switch = matches!(controls::control(id, Some(at), false), Control::Switch(_));
            (Steps { order: (0..controls::count(id)).collect(), at: Some(at) }, switch)
        }
    };
    if action == Action::Reset {
        s.menu.pending = None;
        commit(s, item, None);
        return true;
    }
    let Some(index) = steps.next(action, switch) else { return false };
    if let Item::Option(key) = item
        && let Some(o) = option(s, key)
        && previews(o.def)
    {
        apply_ours(o.def, Some(o.def.choices[index].value));
    }
    s.menu.pending = Some(Pending { item, index, due: now + PAUSE });
    s.menu.status = None;
    true
}

/// Saves the step still waiting, if any. False if that failed.
pub(super) fn flush(s: &mut State) -> bool {
    let Some(p) = s.menu.pending.take() else { return true };
    commit(s, p.item, Some(p.index));
    s.menu.status.as_ref().is_none_or(|s| !s.problem)
}

fn commit(s: &mut State, item: Item, index: Pick) {
    match item {
        Item::Control(id) => {
            let result = index.map_or_else(|| controls::reset(id), |i| controls::apply(id, i));
            let label = controls::words(id).0;
            let saved = if zh::enabled() {
                format!("{label}：已保存。")
            } else if pt::enabled() {
                format!("{label}: salvo.")
            } else {
                format!("{label} saved.")
            };
            s.menu.report(result, &saved);
        }
        Item::Option(key) => {
            let Some(o) = s.opts.iter().position(|o| o.def.key == key) else { return };
            change(s, o, index);
        }
    }
}

/// F7: the first-person option follows the title's own switch.
pub(super) fn first_person(s: &mut State) {
    if let Some(o) = s.opts.iter().position(|o| o.def.target == Target::FirstPerson) {
        let on = crate::firstperson::native::toggle_direct();
        change_option(s, o, Some(usize::from(on)), false);
    }
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
pub(super) fn change(s: &mut State, o: usize, to: Pick) {
    change_option(s, o, to, true);
}

/// As [`change`]; with `apply` false the layer already runs with it (the
/// title's own first-person switch).
pub(super) fn change_option(s: &mut State, o: usize, to: Pick, apply: bool) {
    let opt = &mut s.opts[o];
    if opt.env.is_some() || to.is_some_and(|i| hidden(opt.def, i)) {
        return;
    }
    if opt.wanted == to {
        if previews(opt.def) {
            apply_ours(opt.def, opt.written());
        }
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    let text = to.map_or("default", |i| def.choices[i].text);
    s.file.set(def.key, text, def.page);
    let saved = if !s.writable {
        Err(format!("not written: {} could not be read at the start", s.path.display()))
    } else {
        save(&s.path, &s.file.text())
            .map(|()| format!("written to {}", s.path.display()))
            .map_err(|e| format!("not written to {} ({e})", s.path.display()))
    };
    let saved = match saved {
        Ok(saved) => saved,
        Err(why) => {
            tracing::warn!(key = def.key, "settings: menu choice {why}");
            s.menu.report(Err(tr("Could not save settings.ini. Check file access and try again.").into()), "");
            why
        }
    };
    let opt = &mut s.opts[o];
    opt.wanted = to;
    let label = catalog::words(def.key).label;
    let value = to.map_or_else(|| tr("Default").into(), |i| catalog::choice(def.key, def.choices[i].text));
    let later = matches!(opt.when(s.live), When::Start(_)) && to != opt.running;
    if s.menu.status.as_ref().is_none_or(|s| !s.problem) {
        let suffix = if later { tr(", from the next start") } else { "" };
        s.menu.report(Ok(()), &format!("{label}: {value}{suffix}"));
    }
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            if apply {
                apply_ours(def, to.map(|i| def.choices[i].value));
            }
            if w == When::Now {
                "at once, by the layer"
            } else {
                "at the title's frame reset, which the layer asks for"
            }.to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now { "at once" } else { "at once, by the title's frame reset" }.to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
}
