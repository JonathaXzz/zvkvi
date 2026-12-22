//! Mouse, keyboard and key binding rows, stored in bindings.ini
//! (`crate::modules::gameinput::mnk`): their words (English and Chinese),
//! steps and defaults, and the layout presets.

use std::path::PathBuf;
use std::sync::OnceLock;

use larp_overlay::settings::Control;

use super::{pt, tr, zh};
use crate::modules::gameinput::mnk;
use crate::vehicle::AutoCenterMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Id {
    AimSensitivity,
    StickSensitivity,
    InvertY,
    SprintMode,
    KeyboardDriving,
    VehicleAutoCenter,
    NativeActions,
    WheelWeaponSwitch,
    PromptStyle,
    Bind(usize),
    ApplyStandardPreset,
    ApplyClassicPreset,
    ResetDefaults,
}

/// Every control but the key bindings.
#[cfg(test)]
pub(super) const ALL: [Id; 12] = [
    Id::AimSensitivity, Id::StickSensitivity, Id::InvertY, Id::SprintMode, Id::KeyboardDriving,
    Id::VehicleAutoCenter, Id::NativeActions, Id::WheelWeaponSwitch, Id::PromptStyle, Id::ApplyStandardPreset,
    Id::ApplyClassicPreset, Id::ResetDefaults,
];

const AIM_SENS_STEPS: &[f32] = &[
    0.0004, 0.0006, 0.0008, 0.0010, 0.0012, 0.0015, 0.0018, 0.0022, 0.0026, 0.0030, 0.0040, 0.0050, 0.0060,
];
const STICK_SENS_STEPS: &[f32] = &[0.045, 0.075, 0.100, 0.135, 0.175, 0.220, 0.280, 0.350];

type Save = Result<PathBuf, String>;

enum Field {
    Slider {
        steps: &'static [f32],
        decimals: usize,
        default: f32,
        get: fn() -> f32,
        set: fn(f32) -> Save,
    },
    Switch {
        default: bool,
        get: fn() -> bool,
        set: fn(bool) -> Save,
    },
    Stepper {
        /// The choices' texts in bindings.ini's words, shown through [`zh`].
        names: &'static [&'static str],
        default: usize,
        get: fn() -> usize,
        set: fn(usize) -> Save,
    },
    Key(Option<&'static mnk::ControlMeta>),
    Button(fn() -> Save),
}

fn entry(id: Id) -> (&'static str, &'static str, &'static str, &'static str, Field) {
    use Field::*;
    match id {
        Id::AimSensitivity => (
            "Aim sensitivity",
            "1:1 native mouse sensitivity (rad/count). Hotkeys: [ / ] adjust live.",
            "瞄准灵敏度",
            "1:1 原生鼠标灵敏度 (弧度/计数)。快捷键：[ / ] 实时微调。",
            Slider {
                steps: AIM_SENS_STEPS, decimals: 4, default: 0.0015,
                get: mnk::aim_sensitivity, set: mnk::set_aim_sensitivity,
            },
        ),
        Id::StickSensitivity => (
            "Stick sensitivity",
            "Mouse-to-right-stick speed (used on weapon wheel and Alt RightStickMouse).",
            "摇杆模拟灵敏度",
            "鼠标转右摇杆速度 (用于武器轮与按住 Alt 时的右摇杆模式)。",
            Slider {
                steps: STICK_SENS_STEPS, decimals: 3, default: 0.135,
                get: mnk::stick_sensitivity, set: mnk::set_stick_sensitivity,
            },
        ),
        Id::InvertY => (
            "Invert Y",
            "Invert vertical 1:1 mouse aiming.",
            "反转 Y 轴",
            "反转 1:1 鼠标瞄准的垂直方向。",
            Switch { default: false, get: mnk::invert_y, set: mnk::set_invert_y },
        ),
        Id::SprintMode => (
            "Sprint mode",
            "Optional Auto-Sprint mode: tap (auto-tap A), holda (hold A), click/hold (LS for Standard FPS).",
            "冲刺模式",
            "可选自动冲刺模式：tap (自动连点A)、holda (按住A)、click/hold (标准FPS左摇杆)。",
            Stepper {
                names: &["tap", "holda", "click", "hold"],
                default: 0,
                get: || mnk::SprintMode::ALL.iter().position(|&m| m == mnk::sprint_mode()).unwrap_or(0),
                set: |i| mnk::set_sprint_mode(mnk::SprintMode::ALL[i]),
            },
        ),
        Id::KeyboardDriving => (
            "Keyboard driving",
            "W/S gas/brake, Shift/Ctrl lean, Space handbrake (boats keep jump), Q/E aircraft yaw. F5 toggles.",
            "键盘驾驶",
            "W/S 油门刹车，Shift/Ctrl 压车，Space 手刹(船只跳跃)，Q/E 飞机偏航。F5 切换。",
            Switch { default: true, get: mnk::keyboard_driving_setting, set: mnk::set_keyboard_driving },
        ),
        Id::VehicleAutoCenter => (
            "Vehicle auto-center",
            "Vehicle follow camera: auto (1.5s mouse hold), off (never), or on (stock). F8 cycles live.",
            "载具镜头自动回正",
            "载具跟随镜头：自动 (移动鼠标后暂停1.5秒)、关 (从不) 或 开 (原版)。F8 实时切换。",
            Stepper {
                names: &["off", "auto (1.5s)", "on"],
                default: AutoCenterMode::Auto as usize,
                get: || mnk::vehicle_auto_center_mode() as usize,
                set: |i| mnk::set_vehicle_auto_center_mode(AutoCenterMode::from_u8(i as u8)),
            },
        ),
        Id::NativeActions => (
            "Native PC actions",
            "Surgical native game controls: wheel weapon switch, H headlights, G quick-throw, X shoulder, Ctrl dive, RMB car aim.",
            "原生 PC 动作",
            "原生 PC 操控增强：滚轮切枪、H 车灯、G 快捷投掷、X 换肩、Ctrl 下潜、右键车内瞄准。",
            Switch { default: true, get: mnk::native_actions_enabled, set: mnk::set_native_actions_enabled },
        ),
        Id::WheelWeaponSwitch => (
            "Wheel weapon switch",
            "Scroll wheel cycles weapons on foot and items inside Weapon Wheel (Map zoom and Menus unaffected).",
            "滚轮切换武器",
            "步行时用鼠标滚轮切换武器，并在武器轮内切换物品 (不影响地图缩放和菜单)。",
            Switch { default: true, get: mnk::wheel_weapon_switch_enabled, set: mnk::set_wheel_weapon_switch_enabled },
        ),
        Id::PromptStyle => (
            "Button prompts",
            "On-screen icon style: auto (PC key caps with bindings.ini), keys, xbox, or playstation.",
            "按键图标风格",
            "屏幕按键提示风格：自动 (带 bindings.ini 显示键鼠)、键鼠、Xbox 或 PlayStation。",
            Stepper {
                names: &["auto", "keys", "xbox", "playstation"],
                default: 0,
                get: || mnk::PromptMode::ALL.iter().position(|&m| m == mnk::prompt_mode()).unwrap_or(0),
                set: |i| mnk::set_prompt_mode(mnk::PromptMode::ALL[i]),
            },
        ),
        Id::Bind(i) => {
            let meta = mnk::CONTROLS.get(i);
            let (label, about) = meta.map_or(("Key binding", "This action is unavailable."), |m| (m.label, m.about));
            let (zh_label, zh_about) = meta.and_then(|m| zh::binding(m.key)).unwrap_or((label, about));
            (label, about, zh_label, zh_about, Key(meta))
        }
        Id::ApplyStandardPreset => (
            "Preset: Standard",
            "Updates A/B/X/LS/View/Sprint for Standard (preserves sensitivity & other settings).",
            "键位预设: 标准方案 (Standard)",
            "仅更新 A/B/X/LS/View/Sprint 匹配游戏内默认方案 (保留灵敏度与其他设置)。",
            Button(|| mnk::apply_layout_preset(false)),
        ),
        Id::ApplyClassicPreset => (
            "Preset: Classic",
            "Updates A/B/X/LS/View/Sprint for Classic (preserves sensitivity & other settings).",
            "键位预设: 经典方案 (Classic)",
            "仅更新 A/B/X/LS/View/Sprint 匹配经典键位与游戏内 Classic 方案 (保留灵敏度与其他设置)。",
            Button(|| mnk::apply_layout_preset(true)),
        ),
        Id::ResetDefaults => (
            "Reset all controls to defaults",
            "Restore all sensitivity, toggle, and key binding values in bindings.ini to defaults.",
            "恢复全部默认控制设置",
            "将 bindings.ini 中的所有灵敏度、开关与按键绑定全部恢复为默认值。",
            Button(mnk::reset_defaults),
        ),
    }
}

pub(super) fn words(id: Id) -> (&'static str, &'static str) {
    let (label, about, zh_label, zh_about, _) = entry(id);
    if zh::enabled() {
        (zh_label, zh_about)
    } else if pt::enabled() {
        let bound = match id {
            Id::Bind(i) => mnk::CONTROLS.get(i).and_then(|m| pt::binding(m.key)),
            _ => None,
        };
        bound.or_else(|| pt::control(label)).unwrap_or((label, about))
    } else {
        (label, about)
    }
}

fn shown(name: &str) -> String {
    if zh::enabled() {
        zh::choice(name)
    } else if pt::enabled() {
        pt::choice(name)
    } else {
        name.to_owned()
    }
}

fn nearest(steps: &[f32], value: f32) -> usize {
    steps.iter().enumerate()
        .min_by(|(_, a), (_, b)| (*a - value).abs().total_cmp(&(*b - value).abs()))
        .map_or(0, |(i, _)| i)
}

pub(super) fn index(id: Id) -> usize {
    match entry(id).4 {
        Field::Slider { steps, get, .. } => nearest(steps, get()),
        Field::Switch { get, .. } => usize::from(get()),
        Field::Stepper { get, .. } => get(),
        Field::Key(_) | Field::Button(_) => 0,
    }
}

pub(super) fn count(id: Id) -> usize {
    match entry(id).4 {
        Field::Slider { steps, .. } => steps.len(),
        Field::Switch { .. } => 2,
        Field::Stepper { names, .. } => names.len(),
        Field::Key(_) | Field::Button(_) => 0,
    }
}

pub(super) fn control(id: Id, at: Option<usize>, listening: bool) -> Control {
    match entry(id).4 {
        Field::Slider { steps, decimals, get, .. } => {
            // Hotkeys and file edits can land between steps. Snap just the handle until the player edits it.
            let value = at.and_then(|i| steps.get(i).copied()).unwrap_or_else(get);
            let i = nearest(steps, value);
            let fraction = i as f32 / (steps.len() - 1) as f32;
            let value = if value == steps[i] {
                format!("{value:.decimals$}")
            } else {
                format!("{value:.6}").trim_end_matches('0').trim_end_matches('.').to_owned()
            };
            Control::Slider { value, fraction }
        }
        Field::Switch { get, .. } => Control::Switch(at.map_or_else(get, |i| i != 0)),
        Field::Stepper { names, get, .. } => {
            let index = at.unwrap_or_else(get).min(names.len() - 1);
            Control::Stepper { value: shown(names[index]), index, count: names.len() }
        }
        Field::Key(meta) => {
            let text = if listening {
                tr("Press a key").to_owned()
            } else {
                meta.map_or_else(String::new, |m| mnk::format_binding(m.key))
            };
            Control::Key { text, listening }
        }
        Field::Button(_) => Control::Button(tr(match id {
            Id::ResetDefaults => "Reset",
            _ => "Apply",
        }).to_owned()),
    }
}

pub(super) fn default_text(id: Id) -> String {
    match entry(id).4 {
        Field::Slider { default, decimals, .. } => format!("{default:.decimals$}"),
        Field::Switch { default, .. } => shown(if default { "on" } else { "off" }),
        Field::Stepper { default, names, .. } => shown(names[default]),
        Field::Key(Some(meta)) => meta.default_text.to_owned(),
        Field::Key(None) | Field::Button(_) => String::new(),
    }
}

pub(super) fn is_default(id: Id) -> bool {
    // An inactive store has no saved choices to mark as changed.
    if !mnk::enabled() {
        return true;
    }
    match entry(id).4 {
        Field::Slider { default, get, .. } => get() == default,
        Field::Switch { default, get, .. } => get() == default,
        Field::Stepper { default, get, .. } => get() == default,
        Field::Key(Some(meta)) => mnk::format_binding(meta.key) == meta.default_text,
        Field::Key(None) | Field::Button(_) => true,
    }
}

/// Whether the step can go back to its default here (a key binding is
/// reset with the whole layout).
pub(super) fn resettable(id: Id) -> bool {
    matches!(entry(id).4, Field::Slider { .. } | Field::Switch { .. } | Field::Stepper { .. })
}

pub(super) fn is_button(id: Id) -> bool {
    matches!(entry(id).4, Field::Button(_))
}

pub(super) fn next_start(id: Id) -> bool {
    id == Id::PromptStyle || (id == Id::VehicleAutoCenter && !crate::vehicle::auto_center_hook_active())
}

/// The step shown differs from the one this run started with (the first
/// time the menu read it).
pub(super) fn waits_for_start(id: Id, shown: Option<usize>) -> bool {
    static STARTED: [OnceLock<usize>; 2] = [OnceLock::new(), OnceLock::new()];
    if !next_start(id) {
        return false;
    }
    let started = *STARTED[usize::from(id == Id::VehicleAutoCenter)].get_or_init(|| index(id));
    shown.unwrap_or_else(|| index(id)) != started
}

pub(super) fn active() -> Result<(), String> {
    mnk::enabled().then_some(()).ok_or_else(|| tr("Mouse & Keyboard inactive (check Enabled=1 or bindings.ini syntax).").to_owned())
}

fn save(id: Id, edit: impl FnOnce() -> Save) -> Result<(), String> {
    active()?;
    edit().map(|_| ()).map_err(|error| {
        tracing::warn!(?id, %error, file = ?mnk::bindings_path(), "could not save mouse and keyboard controls");
        format!("{} ({error})", tr("Could not save bindings.ini."))
    })
}

pub(super) fn apply(id: Id, index: usize) -> Result<(), String> {
    save(id, || match entry(id).4 {
        Field::Slider { steps, set, .. } if index < steps.len() => set(steps[index]),
        Field::Switch { set, .. } if index < 2 => set(index != 0),
        Field::Stepper { names, set, .. } if index < names.len() => set(index),
        _ => Err(format!("invalid step {index}")),
    })
}

pub(super) fn reset(id: Id) -> Result<(), String> {
    save(id, || match entry(id).4 {
        Field::Slider { default, set, .. } => set(default),
        Field::Switch { default, set, .. } => set(default),
        Field::Stepper { default, set, .. } => set(default),
        Field::Key(_) => Err("a key binding is reset with Reset all controls".to_owned()),
        Field::Button(press) => press(),
    })
}

pub(super) fn press(id: Id) -> Result<(), String> {
    save(id, || match entry(id).4 {
        Field::Button(press) => press(),
        _ => Err("not a button".to_owned()),
    })
}

pub(super) fn bind(id: usize, vk: Option<u8>) -> Result<(), String> {
    save(Id::Bind(id), || {
        let meta = mnk::CONTROLS.get(id).ok_or("unknown key binding")?;
        mnk::set_binding(meta.key, vk)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_control_has_words_and_its_default_among_its_steps() {
        for id in ALL.into_iter().chain((0..mnk::CONTROLS.len()).map(Id::Bind)) {
            let (label, about, zh_label, zh_about, field) = entry(id);
            assert!(!label.is_empty() && !about.is_empty() && !zh_label.is_empty() && !zh_about.is_empty(), "{id:?}");
            match field {
                Field::Slider { steps, default, .. } => assert!(steps.contains(&default), "{id:?}"),
                Field::Stepper { names, default, .. } => assert!(default < names.len(), "{id:?}"),
                _ => {}
            }
        }
        assert_eq!(count(Id::SprintMode), mnk::SprintMode::ALL.len());
        assert_eq!(count(Id::PromptStyle), mnk::PromptMode::ALL.len());
    }
}
