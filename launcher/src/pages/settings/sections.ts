import { keybindGroups, settingsTabs } from '../../controls'
import type { Definition, SettingsTab } from '../../types'

export type Section = { id: SettingsTab; label: string; keys: string[] }

export const parents: Partial<Record<SettingsTab, SettingsTab>> = {
  keybinds: 'controls', experimental: 'advanced', version: 'launcher',
}

export type Group = [string, string[]]
export const groups: Partial<Record<SettingsTab, Group[]>> = {
  graphics: [
    ['Preset', ['graphicsPreset', 'preset', 'console', 'graphicsApi']],
    // ZvkVI: right under the presets, so nobody scrolls two screens to find them.
    ['Lighting and reflections', ['giFineGrid', 'waterFullRes']],
    ['Image quality', ['upscaler', 'fsr_version', 'upscaler_mode', 'upscaler_sharpener', 'upscaler_sharpening', 'ray_reconstruction']],
    ['Frame generation', ['frame_generation', 'frame_generator', 'hud_outside_generation', 'useMfgUnlocker']],
    ['Input delay', ['reflex', 'anti_lag', 'frame_warp']],
    ['Detail', ['texture_detail', 'anisotropic_filtering', 'draw_scale', 'crowd_density', 'traffic_density']],
    ['Effects', ['motion_blur', 'depth_of_field', 'vignette', 'aim_vignette', 'dark_edges', 'heat_haze']],
    ['Neural rendering', ['neural_rendering', 'neural_rendering_scale', 'neural_reuse', 'neuralModel', 'neural_style', 'neural_intensity', 'neural_local_structure', 'neural_local_tone', 'neural_auto_mask', 'neural_skin_structure', 'neuralReset']],
  ],
  display: [
    ['Screen', ['display_mode', 'resolution', 'ultrawide', 'vsync', 'frame_rate']],
    ['Brightness and HDR', ['gamma', 'hdr', 'hdr_peak_brightness', 'hdr_paper_white', 'hdr_black_level', 'hdr_brightness']],
    ['Overlays', ['perfOverlay', 'panel_scale', 'perf_alerts', 'panel_position', 'menu_scale', 'overlay_opacity', 'hidePipelineBanner', 'overlayLanguage']],
  ],
  controls: [
    ['Devices', ['inputMode']],
    ['Mouse', ['nativeAim', 'aimSensitivity', 'sensitivity', 'invertY', 'menuMouse', 'wheelWeaponSwitch']],
    ['Keyboard', ['keybinds', 'prompts', 'nativeActions', 'autoPadLayout', 'keyboardDriving', 'vehicleAutoCenter', 'sprintMode']],
    ['Controller', ['swap_face_buttons', 'dsInput', 'dsTriggers', 'dsTriggerStrength', 'dsHaptics', 'dsLightbar', 'left_stick_sensitivity', 'left_stick_curve', 'right_stick_sensitivity', 'right_stick_curve']],
  ],
  game: [
    ['General', ['gameLanguage', 'skipIntro']],
    ['Camera', ['first_person', 'first_person_fov']],
    ['Fixes', ['weatherFix', 'rainFix', 'rain_fix']],
    ['Owned content', ['ultimateEdition', 'addOnPack']],
  ],
  launcher: [
    ['Appearance', ['language', 'uiScale', 'theme', 'palette']],
    ['Behavior', ['autoMinimize', 'discordPresence', 'autoRuntimes', 'rememberWindowState', 'desktopShortcut', 'version']],
    ['Folders', ['gameDir', 'larpExe', 'dataDir', 'cacheDir', 'bindings']],
  ],
  advanced: [
    ['Rendering', ['dlssPreset', 'dlssInt8', 'frame_warp_reach', 'scaling_mode', 'taa', 'motion_blur_scale', 'motion_blur_limit']],
    ['Performance', ['asyncCompute', 'subrenderWorkers', 'pipelineWorkers', 'cpuOptimized', 'prepareMode', 'lazyPipelines', 'gpuCrashDiagnostics']],
    ['Diagnostics', ['diagnosticMode', 'customEnv']],
    ['Memory', ['cardBudget', 'streamBudget', 'keptMipsMb', 'mipBias', 'dstorageCacheGb']],
    ['Presentation', ['allowTearing', 'sync_interval']],
    ['Overrides', ['experimental', 'mfgUnlocker', 'shaderReplace', 'driverProfile']],
  ],
}

export function settingsSections(definitions: Iterable<Definition>, overrides: readonly string[] = []): Section[] {
  const sections = settingsTabs.map(tab => {
    const keys = groups[tab.id]!.flatMap(([, keys]) => keys)
    if (tab.id === 'launcher') keys.push(...overrides.map(id => 'runner-' + id))
    return { ...tab, keys }
  })
  return [...sections,
    { id: 'keybinds', label: 'Key bindings', keys: keybindGroups.flatMap(group => group.actions.map(action => action.key)) },
    { id: 'experimental', label: 'Engine overrides', keys: [...definitions].filter(def => def.advanced).map(def => def.key) },
    { id: 'version', label: 'Version', keys: [] },
  ]
}

// Only When::Start settings must wait for another launch. When::Reset
// settings can also take effect when the game recreates its renderer.
export const startOnly = new Set([
  'resolution', 'hdr', 'depth_of_field', 'vignette', 'aim_vignette', 'dark_edges',
  'heat_haze', 'prompts', 'anisotropic_filtering',
])
