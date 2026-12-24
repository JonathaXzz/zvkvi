//! The rows in F10: which tab and group each setting and control is in,
//! its words and how its value is shown. The game definitions own the
//! values and how they apply.
//!
//! A setting no group names (one added later) is not lost: it is shown
//! under "More" on Graphics (picture settings) or Advanced (untested).

use std::borrow::Cow;

use larp_game::settings::{Page, Setting, Target};

use super::controls::Id;
use super::{pt, tr, zh};
use crate::modules::gameinput::mnk;
use crate::settings::definitions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Graphics,
    Display,
    Controls,
    KeyBindings,
    Advanced,
}

impl Tab {
    pub(super) const ALL: [Tab; 5] = [Self::Graphics, Self::Display, Self::Controls, Self::KeyBindings, Self::Advanced];

    pub(super) fn name(self) -> &'static str {
        tr(match self {
            Self::Graphics => "Graphics",
            Self::Display => "Display",
            Self::Controls => "Controls",
            Self::KeyBindings => "Key bindings",
            Self::Advanced => "Advanced",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Option(&'static str),
    Control(Id),
}

pub(super) struct Group {
    pub title: &'static str,
    pub note: Option<&'static str>,
    /// Starts a part of the page, with a line above (shown even when empty).
    pub major: bool,
    pub items: Vec<Item>,
}

/// A group of settings by key. Keys this build does not define are left out.
struct Keys {
    title: &'static str,
    note: Option<&'static str>,
    major: bool,
    keys: &'static [&'static str],
}

const fn keys(title: &'static str, keys: &'static [&'static str]) -> Keys {
    Keys { title, note: None, major: false, keys }
}

const GRAPHICS: &[Keys] = &[
    keys("Image quality", &[
        "upscaler", "upscaler_mode", "fsr_version", "upscaler_sharpening", "upscaler_sharpener", "ray_reconstruction",
    ]),
    keys("Smoothness and response", &[
        "frame_generation", "frame_generator", "hud_outside_generation", "reflex", "anti_lag", "frame_warp", "frame_warp_reach",
    ]),
    keys("Detail", &["texture_detail", "anisotropic_filtering", "draw_scale", "crowd_density", "traffic_density"]),
    keys("Effects", &[
        "motion_blur", "depth_of_field", "vignette", "aim_vignette", "dark_edges", "heat_haze", "rain_fix",
    ]),
    keys("Experimental", &[
        "neural_rendering", "neural_rendering_scale", "neural_reuse", "neural_style", "neural_intensity",
        "neural_local_structure", "neural_local_tone", "neural_skin_structure", "neural_auto_mask",
    ]),
];

const DISPLAY: &[Keys] = &[
    keys("Screen", &["display_mode", "resolution", "frame_rate"]),
    keys("Brightness and HDR", &[
        "gamma", "hdr", "hdr_peak_brightness", "hdr_brightness", "hdr_black_level", "hdr_paper_white",
    ]),
    keys("Camera", &["first_person", "first_person_fov"]),
    keys("Overlays", &["panel_scale", "panel_position", "menu_scale", "overlay_opacity", "perf_alerts"]),
];

const CONTROLLER: Keys = keys("Controller", &[
    "swap_face_buttons", "left_stick_sensitivity", "left_stick_curve", "right_stick_sensitivity", "right_stick_curve",
]);

const ADVANCED: &[Keys] = &[
    keys("Rendering", &["scaling_mode", "taa", "motion_blur_limit", "motion_blur_scale", "sync_interval"]),
    Keys {
        title: "Engine overrides",
        note: Some("Console settings that were never tested on PC. Some do nothing, and some can break the picture."),
        major: true,
        keys: &[],
    },
    keys("Shadows and ray tracing", &[
        "directional_shadow_quality", "local_shadow_quality", "rt_directional_shadows", "rt_local_shadows",
        "rt_lod_light_shadows", "rt_dynamic_shadows", "bvh_quality", "directional_screen_space_shadow_quality",
        "world_height_shadow_quality", "shadow_alpha_shadow_quality", "shadow_alpha_tinted_shadows",
        "shadow_grass_shadows", "shadow_long_shadows", "shadow_particle_shadows", "shadow_soft_shadows",
    ]),
    keys("Lighting and fog", &[
        "global_illumination_quality", "volumetrics_quality", "lighting_quality", "volumetrics_lighting_quality",
        "volumetrics_raymarch_resolution_unclamped", "alpha_transmission", "subsurface_scatter_quality",
        "lens_flares_screen_res_div_exponent", "timecycle_quality",
    ]),
    keys("Water and reflections", &[
        "water_quality", "reflection_quality", "mirror_quality", "water_lighting_quality", "water_reflection_res_x",
        "water_reflection_res_y", "water_reflection_ssr", "water_simulation_quality",
        "water_surface_wave_sim_quality", "water_tessellation_quality", "ssro_sample_count",
    ]),
    keys("Textures and distance", &[
        "grass_lod", "lod_scale", "tex_lod_scale_global", "tex_lod_scale_mat_high", "tex_lod_scale_mat_med",
        "tex_lod_scale_mat_low", "tex_lod_scale_buildings", "tex_lod_scale_objects", "tex_lod_scale_hd",
        "tex_lod_scale_orphan_hd", "tex_lod_scale_lod", "tex_lod_scale_slod1", "tex_lod_scale_slod2",
        "tex_lod_scale_slod3", "tex_lod_scale_slod4", "texture_quality", "texture_streaming_quality",
        "max_tex_upgrades_per_frame", "manual_mip_bias", "decoration_resolution_shift", "small_cull_threshold",
        "imposter_quality", "sharpen_intensity",
    ]),
    keys("World, vehicles and people", &[
        "particle_quality", "tree_quality", "vehicle_hd_count", "vehicle_lod_bias", "vehicle_max_texture_quality",
        "damage_models_enabled", "ped_max_texture_quality", "ped_prop_max_texture_quality",
        "weapon_max_texture_quality", "hair_gpu_memory_budget", "hair_simulation_quality", "fur_display_quality",
        "tree_tessellation_enabled", "tessellation", "pom_quality", "decal_quality", "deepsurface_quality",
        "map_msaa", "vrs_enabled", "async_compute_enabled", "transfer_queues_enabled", "desired_fps",
        "graphics_quality_preset",
    ]),
];

/// Key bindings by `mnk::CONTROLS` key; one this build does not have is
/// left out, and one no group names is shown under "More".
const BINDINGS: &[(&str, &[&str])] = &[
    ("On foot", &["MoveUp", "MoveDown", "MoveLeft", "MoveRight", "A", "X", "LS", "RS", "Dive", "Sprint"]),
    ("Combat", &["RT", "LT", "B", "LB", "RB", "QuickThrow", "SwitchShoulder", "Focus"]),
    ("Vehicles", &["Y", "Handbrake", "Horn", "Headlights", "VehicleAim"]),
    ("Aircraft", &["AircraftYawLeft", "AircraftYawRight", "AircraftPitchForward", "AircraftPitchBack", "AircraftGear"]),
    ("Phone and menus", &["DpadRight", "DpadUp", "View", "Menu", "DpadDown", "DpadLeft"]),
    ("Minigames", &["RightStickMouse", "LookUp", "LookDown", "LookLeft", "LookRight"]),
];

/// Whether the menu offers `def`: not one kept to the file alone; one given
/// at the launch alone shows, fixed (the output size).
pub(super) fn offered(def: &Setting) -> bool {
    !def.ini_only() && (!def.at_launch() || matches!(def.target, Target::OutputSize { .. }))
}

fn defined(key: &str) -> bool {
    definitions().any(|d| d.key == key && offered(d))
}

fn named(key: &str) -> bool {
    GRAPHICS.iter().chain(DISPLAY).chain([&CONTROLLER]).chain(ADVANCED).any(|g| g.keys.contains(&key))
}

fn option_groups(groups: &[Keys]) -> Vec<Group> {
    groups.iter().map(|g| Group {
        title: g.title,
        note: g.note,
        major: g.major,
        items: g.keys.iter().copied().filter(|k| defined(k)).map(Item::Option).collect(),
    }).collect()
}

/// The settings of `page` no group names.
fn more(page: Page) -> Group {
    let items = definitions()
        .filter(|d| d.page == page && offered(d) && !named(d.key))
        .map(|d| Item::Option(d.key))
        .collect();
    Group { title: "More", note: None, major: false, items }
}

fn control(items: &[Id]) -> Vec<Item> {
    items.iter().copied().map(Item::Control).collect()
}

fn binding(key: &str) -> Option<Item> {
    mnk::CONTROLS.iter().position(|m| m.key == key).map(|i| Item::Control(Id::Bind(i)))
}

pub(super) fn groups(tab: Tab) -> Vec<Group> {
    let group = |title, items| Group { title, note: None, major: false, items };
    match tab {
        Tab::Graphics => {
            let mut groups = option_groups(GRAPHICS);
            groups.push(more(Page::Picture));
            groups
        }
        Tab::Display => option_groups(DISPLAY),
        Tab::Controls => {
            let mut groups = vec![
                group("Mouse", control(&[Id::AimSensitivity, Id::StickSensitivity, Id::InvertY, Id::WheelWeaponSwitch])),
                group("Keyboard", control(&[Id::SprintMode, Id::NativeActions, Id::PromptStyle])),
                group("Driving", control(&[Id::KeyboardDriving, Id::VehicleAutoCenter])),
            ];
            groups.extend(option_groups(std::slice::from_ref(&CONTROLLER)));
            groups
        }
        Tab::KeyBindings => {
            let mut groups: Vec<Group> = BINDINGS.iter()
                .map(|(title, keys)| group(title, keys.iter().filter_map(|k| binding(k)).collect()))
                .collect();
            let listed = |key: &str| BINDINGS.iter().any(|(_, keys)| keys.contains(&key));
            groups.push(group("More", (0..mnk::CONTROLS.len())
                .filter(|&i| !listed(mnk::CONTROLS[i].key))
                .map(|i| Item::Control(Id::Bind(i)))
                .collect()));
            groups.push(group("Layouts and defaults", control(&[
                Id::ApplyStandardPreset, Id::ApplyClassicPreset, Id::ResetDefaults,
            ])));
            groups
        }
        Tab::Advanced => {
            let mut groups = option_groups(ADVANCED);
            groups.push(more(Page::Untested));
            groups
        }
    }
}

pub(super) struct Words {
    pub label: &'static str,
    pub about: &'static str,
}

/// Plainer words, from upstream vodka 0.8's F10 catalog, for settings whose
/// definition is the same here. The others (this fork's own, or ones that
/// behave differently here) keep their definition's words.
fn plain(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "ray_reconstruction" => ("Ray Reconstruction",
            "Uses DLSS to clean up noise in ray-traced reflections and shadows. Uses more VRAM."),
        "texture_detail" => ("Texture quality",
            "Lower this first if you run out of VRAM. Each step down halves the resolution of streamed textures."),
        "draw_scale" => ("Draw distance",
            "How far away objects and grass keep their detail. Below 100%, the game also hides more small objects."),
        "crowd_density" => ("Pedestrian density", "Fewer pedestrians take load off the CPU in busy areas."),
        "traffic_density" => ("Traffic density", "Fewer moving and parked vehicles take load off the CPU in busy areas."),
        "motion_blur" => ("Motion blur", "Blurs fast movement."),
        "display_mode" => ("Display mode", "Alt+Enter switches between them while you play."),
        "resolution" => ("Resolution", "The game sets this once when it starts. Change it in the launcher before you play."),
        "frame_rate" => ("Frame rate limit",
            "A steady lower limit can feel smoother than a higher frame rate that jumps around."),
        "gamma" => ("Gamma", "Higher values look darker."),
        "panel_scale" => ("Performance overlay size", "Size of the F9 overlay. Large sizes shrink to fit your screen."),
        "panel_position" => ("Performance overlay position", "Choose which corner of the screen shows F9."),
        "menu_scale" => ("Settings menu size", "Resize the F10 menu and its text. The menu stays centered."),
        "overlay_opacity" => ("Overlay opacity",
            "Lower values show more of the game behind F9, F10 and notices. Text stays solid."),
        "perf_alerts" => ("Performance alerts",
            "Auto warns you when VRAM, memory or shader compilation lowers your FPS. Always shows what is holding \
             your FPS back at the top of the screen. F11 dismisses them."),
        "taa" => ("Temporal anti-aliasing", "Smooths jagged edges by blending several frames. Set to 0 to turn it off."),
        "motion_blur_limit" => ("Motion blur limit", "The longest streak the blur can make."),
        "motion_blur_scale" => ("Motion blur strength", "How strong the blur is."),
        "sync_interval" => ("Sync interval",
            "How many display refreshes each frame lasts. Only sets the frame rate when the game's limit is zero."),
        "directional_shadow_quality" => ("Sun shadows", "Quality of the sun's shadows."),
        "local_shadow_quality" => ("Local light shadows", "Quality of shadows cast by nearby lights."),
        "rt_directional_shadows" => ("Ray-traced sun shadows", "Quality of ray-traced shadows cast by the sun."),
        "rt_local_shadows" => ("Ray-traced local shadows", "Quality of ray-traced shadows cast by nearby lights."),
        "rt_lod_light_shadows" => ("Ray-traced distant lights", "Uses ray tracing for shadows cast by distant lights."),
        "rt_dynamic_shadows" => ("Ray-traced moving shadows", "Uses ray tracing for shadows of moving objects."),
        "bvh_quality" => ("Ray-tracing detail", "Quality of the structures the game uses to trace rays through the scene."),
        "directional_screen_space_shadow_quality" => ("On-screen sun shadows",
            "Quality of sun shadows calculated from what is visible on screen."),
        "world_height_shadow_quality" => ("Terrain shadows", "Quality of shadows calculated from the height of the terrain."),
        "shadow_alpha_shadow_quality" => ("See-through shadows", "Quality of shadows cast by see-through surfaces."),
        "shadow_alpha_tinted_shadows" => ("Tinted shadows", "Lets see-through surfaces tint their shadows."),
        "shadow_grass_shadows" => ("Grass shadows", "Quality of shadows cast by grass."),
        "shadow_long_shadows" => ("Long shadows", "Lets objects cast long shadows."),
        "shadow_particle_shadows" => ("Particle shadows", "Lets particles cast shadows."),
        "shadow_soft_shadows" => ("Soft shadows", "Quality of the soft edges of shadows."),
        "global_illumination_quality" => ("Global illumination", "Quality of light that bounces off surfaces."),
        "volumetrics_quality" => ("Fog and light shafts", "Quality of effects such as fog and shafts of light."),
        "lighting_quality" => ("Lighting", "Quality of the lighting in the scene."),
        "volumetrics_lighting_quality" => ("Fog lighting", "Quality of the lighting in fog and other effects in the air."),
        "volumetrics_raymarch_resolution_unclamped" => ("Uncapped fog resolution",
            "Removes the resolution limit when tracing light through fog and similar effects."),
        "alpha_transmission" => ("Light through thin surfaces",
            "Quality of light passing through leaves, cloth and other thin surfaces."),
        "subsurface_scatter_quality" => ("Light under the skin",
            "Quality of light scattered just below surfaces such as skin."),
        "lens_flares_screen_res_div_exponent" => ("Lens flare resolution",
            "Resolution of lens flares as a fraction of the screen size."),
        "timecycle_quality" => ("Time of day", "Quality of lighting and other effects that change with the time of day."),
        "water_quality" => ("Water", "Quality of the water in the scene."),
        "reflection_quality" => ("Reflections", "Quality of reflections."),
        "mirror_quality" => ("Mirrors", "Quality of reflections in mirrors."),
        "water_lighting_quality" => ("Water lighting", "Quality of the lighting on water."),
        "water_reflection_res_x" => ("Water reflection width", "Width of the reflection on water, in pixels."),
        "water_reflection_res_y" => ("Water reflection height", "Height of the reflection on water, in pixels."),
        "water_reflection_ssr" => ("On-screen reflections on water",
            "Uses what is visible on screen to draw reflections on water."),
        "water_simulation_quality" => ("Water movement", "Quality of the water simulation."),
        "water_surface_wave_sim_quality" => ("Surface waves", "Quality of waves on the surface of the water."),
        "water_tessellation_quality" => ("Water surface detail", "How finely the game divides the water surface into shapes."),
        "ssro_sample_count" => ("Reflection and shading samples",
            "How many samples the game takes from the screen for reflections and shading where light is blocked."),
        "grass_lod" => ("Grass distance", "How far away grass keeps its detail."),
        "lod_scale" => ("Object distance", "How far away objects keep their detail."),
        "tex_lod_scale_global" => ("Texture distance", "How far away textures keep their detail."),
        "tex_lod_scale_mat_high" => ("High-detail material distance",
            "How far away textures on high-detail materials keep their detail."),
        "tex_lod_scale_mat_med" => ("Medium-detail material distance",
            "How far away textures on medium-detail materials keep their detail."),
        "tex_lod_scale_mat_low" => ("Low-detail material distance",
            "How far away textures on low-detail materials keep their detail."),
        "tex_lod_scale_buildings" => ("Building texture distance", "How far away building textures keep their detail."),
        "tex_lod_scale_objects" => ("Object texture distance", "How far away object textures keep their detail."),
        "tex_lod_scale_hd" => ("Detailed model texture distance",
            "How far away textures on high-detail models keep their detail."),
        "tex_lod_scale_orphan_hd" => ("Standalone model texture distance",
            "How far away textures keep their detail on high-detail models without a parent model."),
        "tex_lod_scale_lod" => ("Distant model textures", "How far away textures on distant models keep their detail."),
        "tex_lod_scale_slod1" => ("Far model textures, level 1",
            "How far away textures keep their detail on the first level of far models."),
        "tex_lod_scale_slod2" => ("Far model textures, level 2",
            "How far away textures keep their detail on the second level of far models."),
        "tex_lod_scale_slod3" => ("Far model textures, level 3",
            "How far away textures keep their detail on the third level of far models."),
        "tex_lod_scale_slod4" => ("Far model textures, level 4",
            "How far away textures keep their detail on the fourth level of far models."),
        "texture_quality" => ("Engine texture quality", "No part of the game is known to read this texture quality setting."),
        "texture_streaming_quality" => ("Texture streaming", "Quality of texture loading as you move through the world."),
        "max_tex_upgrades_per_frame" => ("Texture upgrades per frame",
            "How many textures can switch to a higher level of detail in one frame."),
        "manual_mip_bias" => ("Texture detail bias", "Negative values sharpen textures and positive values soften them."),
        "decoration_resolution_shift" => ("Decoration texture resolution",
            "Resolution of decoration textures as a fraction of their full size."),
        "small_cull_threshold" => ("Small object cutoff",
            "Objects smaller than this are hidden, so lower values keep more objects visible."),
        "imposter_quality" => ("Distant stand-ins", "Quality of the flat images that stand in for distant objects."),
        "sharpen_intensity" => ("Engine sharpening", "No part of the game is known to read this extra sharpening strength."),
        "particle_quality" => ("Particles", "Quality of particles such as smoke, sparks and dust."),
        "tree_quality" => ("Trees", "Quality of the trees in the scene."),
        "vehicle_hd_count" => ("High-detail vehicles", "How many vehicles can appear in high detail at once."),
        "vehicle_lod_bias" => ("Vehicle detail bias", "Adjusts the level of detail the game chooses for vehicles."),
        "vehicle_max_texture_quality" => ("Vehicle texture limit", "Highest texture quality allowed for vehicles."),
        "damage_models_enabled" => ("Damage models", "Shows damage to vehicles and objects."),
        "ped_max_texture_quality" => ("Character texture limit", "Highest texture quality allowed for people."),
        "ped_prop_max_texture_quality" => ("Accessory texture limit",
            "Highest texture quality allowed for people's accessories."),
        "weapon_max_texture_quality" => ("Weapon texture limit", "Highest texture quality allowed for weapons."),
        "hair_gpu_memory_budget" => ("Hair memory budget", "How much GPU memory the game sets aside for hair."),
        "hair_simulation_quality" => ("Hair movement", "Quality of the hair simulation."),
        "fur_display_quality" => ("Fur", "Quality of the fur the game draws."),
        "tree_tessellation_enabled" => ("Extra tree geometry", "Divides tree surfaces into smaller shapes for finer detail."),
        "tessellation" => ("Surface detail", "How finely the game divides surfaces into smaller shapes."),
        "pom_quality" => ("Surface depth", "Quality of the depth effect that makes flat textures look uneven."),
        "decal_quality" => ("Decals", "Quality of markings applied to surfaces."),
        "deepsurface_quality" => ("Snow, mud and sand", "Quality of surfaces that change shape, such as snow, mud and sand."),
        "map_msaa" => ("Smooth map edges", "Uses multiple samples per pixel to smooth edges on the map."),
        "vrs_enabled" => ("Variable-rate shading",
            "Lets the GPU shade different parts of the picture at different levels of detail."),
        "async_compute_enabled" => ("Asynchronous compute", "Lets the game send calculations to a separate GPU queue."),
        "transfer_queues_enabled" => ("Transfer queues", "Lets the game use separate queues for data transfers."),
        "desired_fps" => ("Desired frame rate", "No part of the game is known to read this second frame rate setting."),
        "graphics_quality_preset" => ("Engine graphics preset",
            "No part of the game is known to read this graphics preset number."),
        _ => return None,
    })
}

pub(super) fn words(key: &str) -> Words {
    if zh::enabled() && let Some((label, about)) = zh::setting(key) {
        return Words { label, about };
    }
    if pt::enabled() && let Some((label, about)) = pt::setting(key) {
        return Words { label, about };
    }
    if let Some((label, about)) = plain(key) {
        return Words { label, about };
    }
    match definitions().find(|s| s.key == key) {
        Some(s) => Words { label: s.label, about: s.about },
        None => Words { label: "", about: "" },
    }
}

/// A choice's text as the menu shows it.
pub(super) fn choice(key: &str, text: &'static str) -> Cow<'static, str> {
    match key {
        "resolution" => return text.replace('x', "×").into(),
        "hdr_peak_brightness" | "hdr_paper_white" => return format!("{text} nits").into(),
        "first_person_fov" | "frame_warp_reach" => return format!("{text}°").into(),
        "fsr_version" => return format!("FSR {text}").into(),
        _ => {}
    }
    if zh::enabled() {
        return match (key, text) {
            ("panel_position", "top-left") => "左上".into(),
            ("panel_position", "top-right") => "右上".into(),
            ("panel_position", "bottom-left") => "左下".into(),
            ("panel_position", "bottom-right") => "右下".into(),
            ("upscaler", "off") => "关 (游戏自带 TAAU)".into(),
            ("anisotropic_filtering", "game") => "游戏默认".into(),
            ("texture_detail", "1 level down") => "一半".into(),
            ("texture_detail", "2 levels down") => "四分之一".into(),
            (_, "always") => "始终".into(),
            ("neural_style", "standard") => "标准".into(),
            ("neural_style", "natural") => "自然".into(),
            ("neural_style", "cinematic") => "电影".into(),
            (_, "linear") => "线性".into(),
            (_, "quadratic") => "二次曲线".into(),
            _ => zh::choice(text).into(),
        };
    }
    let english: &'static str = match (key, text) {
        ("panel_position", "top-left") => "Top left",
        ("panel_position", "top-right") => "Top right",
        ("panel_position", "bottom-left") => "Bottom left",
        ("panel_position", "bottom-right") => "Bottom right",
        ("upscaler", "off") => "TAAU",
        ("upscaler_sharpening", "1") => "1.0",
        ("anisotropic_filtering", "game") => "Game default",
        ("texture_detail", "1 level down") => "Half",
        ("texture_detail", "2 levels down") => "Quarter",
        ("decoration_resolution_shift" | "lens_flares_screen_res_div_exponent", shift) => match shift {
            "0" => "Full",
            "1" => "Half",
            "2" => "Quarter",
            "3" => "1/8",
            "4" => "1/16",
            _ => shift,
        },
        (_, "dlss") => "DLSS",
        (_, "fsr") => "FSR",
        (_, "xess") => "XeSS",
        (_, "rcas") => "RCAS",
        (_, "cas") => "CAS",
        (_, "nis") => "NIS",
        (_, "off") => "Off",
        (_, "on") => "On",
        (_, "boost") => "Boost",
        (_, "standard") => "Standard",
        (_, "natural") => "Natural",
        (_, "cinematic") => "Cinematic",
        (_, "full") => "Full",
        (_, "native") => "Native",
        (_, "ultra quality") => "Ultra quality",
        (_, "quality") => "Quality",
        (_, "balanced") => "Balanced",
        (_, "performance") => "Performance",
        (_, "ultra performance") => "Ultra performance",
        (_, "borderless") => "Borderless",
        (_, "windowed") => "Windowed",
        (_, "linear") => "Linear",
        (_, "quadratic") => "Quadratic",
        (_, "auto") => "Auto",
        (_, "always") => "Always",
        (_, "launcher") => "Launcher",
        (_, "low") => "Low",
        (_, "medium") => "Medium",
        (_, "high") => "High",
        (_, "very high") => "Very high",
        (_, "ultra") => "Ultra",
        _ => text,
    };
    if pt::enabled() {
        return pt::shown(english).map_or_else(|| pt::choice(english).into(), Cow::Borrowed);
    }
    Cow::Borrowed(english)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind { Stepper, Switch, Slider, Fixed }

/// Settings with many evenly spaced steps are sliders.
const SLIDERS: &[&str] = &[
    "upscaler_sharpening", "neural_rendering_scale", "draw_scale", "crowd_density", "traffic_density", "gamma",
    "panel_scale", "menu_scale", "overlay_opacity", "scaling_mode", "grass_lod", "lod_scale", "tex_lod_scale_global",
    "tex_lod_scale_mat_high", "tex_lod_scale_mat_med", "tex_lod_scale_mat_low", "tex_lod_scale_buildings",
    "tex_lod_scale_objects", "tex_lod_scale_hd", "tex_lod_scale_orphan_hd", "tex_lod_scale_lod",
    "tex_lod_scale_slod1", "tex_lod_scale_slod2", "tex_lod_scale_slod3", "tex_lod_scale_slod4",
    "vehicle_hd_count", "sharpen_intensity", "hdr_peak_brightness", "hdr_brightness", "hdr_black_level",
    "hdr_paper_white", "first_person_fov", "left_stick_sensitivity", "right_stick_sensitivity", "neural_intensity",
    "neural_local_structure", "neural_local_tone", "neural_skin_structure",
];

/// Choices shown with the most detail on the left; the others with the
/// most detail on the right.
const DESCENDING: &[&str] = &[
    "texture_detail", "lens_flares_screen_res_div_exponent", "manual_mip_bias", "decoration_resolution_shift",
    "small_cull_threshold",
];

pub(super) fn kind(def: &Setting) -> Kind {
    match def.choices {
        _ if def.at_launch() => Kind::Fixed,
        [a, b] if (a.text, b.text) == ("off", "on") => Kind::Switch,
        _ if SLIDERS.contains(&def.key) || def.choices.iter().all(|c| c.text.ends_with('%')) => Kind::Slider,
        _ => Kind::Stepper,
    }
}

/// The choices of `def` (indices) from left to right.
pub(super) fn order(def: &Setting) -> Vec<usize> {
    let mut indices: Vec<_> = (0..def.choices.len()).collect();
    indices.sort_by(|&a, &b| def.choices[a].value.total_cmp(&def.choices[b].value));
    if DESCENDING.contains(&def.key) {
        indices.reverse();
    }
    // The game encodes full resolution as zero, before all the fractions.
    if def.key == "scaling_mode" {
        indices.rotate_left(1);
    }
    indices
}

/// Whether `key` shows, given the effective values of the others.
pub(super) fn relevant(key: &str, value: &dyn Fn(&str) -> f64) -> bool {
    match key {
        "upscaler_mode" | "upscaler_sharpening" => value("upscaler") > 0.0,
        "fsr_version" => value("upscaler") == 2.0,
        "upscaler_sharpener" => value("upscaler") > 0.0 && value("upscaler_sharpening") > 0.0,
        "scaling_mode" => value("upscaler") == 0.0,
        "frame_generator" | "hud_outside_generation" => value("frame_generation") > 0.0,
        "neural_rendering_scale" | "neural_reuse" | "neural_style" | "neural_intensity" | "neural_local_structure"
        | "neural_local_tone" | "neural_skin_structure" | "neural_auto_mask" => value("neural_rendering") > 0.0,
        "motion_blur_limit" | "motion_blur_scale" => value("motion_blur") > 0.0,
        "first_person_fov" => value("first_person") > 0.0,
        "frame_warp_reach" => value("frame_warp") > 0.0,
        "hdr_peak_brightness" | "hdr_brightness" | "hdr_black_level" | "hdr_paper_white" => value("hdr") > 0.0,
        "gamma" => value("hdr") == 0.0,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::controls;

    #[test]
    fn every_setting_and_control_appears_once_with_words() {
        let mut expected: Vec<_> = definitions().filter(|d| offered(d)).map(|s| Item::Option(s.key)).collect();
        expected.extend(controls::ALL.iter().copied().map(Item::Control));
        expected.extend((0..mnk::CONTROLS.len()).map(|i| Item::Control(Id::Bind(i))));
        for tab in Tab::ALL {
            let mut labels = std::collections::HashSet::new();
            for group in groups(tab) {
                for item in group.items {
                    let at = expected.iter().position(|&i| i == item)
                        .unwrap_or_else(|| panic!("unknown or repeated row {item:?} in {tab:?}"));
                    expected.swap_remove(at);
                    let (label, about) = match item {
                        Item::Option(key) => {
                            let w = words(key);
                            (w.label, w.about)
                        }
                        Item::Control(id) => controls::words(id),
                    };
                    assert!(!label.is_empty() && !about.is_empty(), "{item:?}");
                    assert!(labels.insert(label), "duplicate {label} in {tab:?}");
                }
            }
        }
        assert!(expected.is_empty(), "missing rows: {expected:?}");
    }

    #[test]
    fn the_new_settings_have_their_pages() {
        let tab_of = |key: &'static str| Tab::ALL.into_iter()
            .find(|&t| groups(t).iter().any(|g| g.items.contains(&Item::Option(key))));
        for key in ["hdr_peak_brightness", "hdr_brightness", "hdr_black_level", "hdr_paper_white", "first_person_fov",
                    "first_person", "panel_scale", "panel_position", "menu_scale", "overlay_opacity", "perf_alerts"] {
            if defined(key) {
                assert_eq!(tab_of(key), Some(Tab::Display), "{key}");
            }
        }
        for key in ["left_stick_sensitivity", "left_stick_curve", "right_stick_sensitivity", "right_stick_curve",
                    "swap_face_buttons"] {
            if defined(key) {
                assert_eq!(tab_of(key), Some(Tab::Controls), "{key}");
            }
        }
    }

    #[test]
    fn all_choices_are_reachable_and_right_increases_detail() {
        for def in definitions() {
            let mut indices = order(def);
            indices.sort_unstable();
            assert_eq!(indices, (0..def.choices.len()).collect::<Vec<_>>(), "{}", def.key);
        }
        if zh::enabled() || pt::enabled() {
            return;
        }
        let steps = |key: &str| {
            let def = definitions().find(|s| s.key == key).unwrap();
            order(def).into_iter().map(|i| choice(key, def.choices[i].text)).collect::<Vec<_>>()
        };
        assert_eq!(steps("perf_alerts"), ["Off", "Auto", "Always"]);
        assert_eq!(steps("display_mode"), ["Windowed", "Borderless"]);
        assert_eq!(steps("panel_position"), ["Top left", "Top right", "Bottom left", "Bottom right"]);
        let scales = steps("scaling_mode");
        assert_eq!(scales[0], "1/2");
        assert_eq!(scales.last().unwrap(), "1/1");
    }

    #[test]
    fn controls_match_the_actual_ranges() {
        let control = |key: &str| kind(definitions().find(|s| s.key == key).unwrap());
        assert_eq!(control("resolution"), Kind::Fixed);
        assert_eq!(control("overlay_opacity"), Kind::Slider);
        assert_eq!(control("panel_scale"), Kind::Slider);
        assert_eq!(control("perf_alerts"), Kind::Stepper);
        assert_eq!(control("anti_lag"), Kind::Switch);
    }
}
