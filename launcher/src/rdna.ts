// vodka-rdna's own launcher parts, in the upstream layout: the hardware-gated
// graphics tiers with Override, the AMD driver gate, custom environment
// variables with diagnostic presets, script hooks, adding and removing mods,
// and zipped logs.
import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'
import { confirmAction } from './confirm'
import { flashSaved, setNotice } from './feedback'
import { t } from './i18n'
import { saveConfig, saveTitleSetting } from './persistence'
import { neuralLookFields } from './controls'
import { settingValue } from './render'
import { state } from './state'
import type { NrStatus, PresetApplyReply, Values } from './types'
import { activeTierId, displayToken, presetUi } from './rdna-view'
import { esc } from './ui'
import { views } from './views'

const tx = (source: string, ...args: (string | number)[]) => esc(t(source, ...args))

/* ---------------------------------------------------------------------------
 * Hardware-gated graphics tiers (`presets.rs`)
 * ------------------------------------------------------------------------- */

async function applyTier(preset: string, overrideEnabled: boolean, applyPresetValues: boolean): Promise<void> {
  if (presetUi.applying) return
  presetUi.applying = true
  views.refreshSettingsViewPreservingFocus()
  try {
    await state.configQueue
    await state.settingsQueue
    const reply = await invoke<PresetApplyReply>('apply_graphics_preset', {
      config: state.config, preset, overrideEnabled, applyPresetValues,
    })
    state.config = reply.config
    state.values = reply.settings
    state.pendingSettingWrites = {}
    flashSaved(overrideEnabled && !applyPresetValues
      ? t('Override enabled')
      : t('Preset: {0}', t(displayToken(reply.config.launch.graphicsPreset || preset))))
  } catch (error) {
    setNotice(error, true)
  } finally {
    presetUi.applying = false
    views.refreshSettingsViewPreservingFocus()
    views.updateQuickGraphics()
  }
}

async function requestOverride(): Promise<void> {
  const body = `<p>${tx('Are you sure you want to force-unlock graphics presets and individual settings?')}</p>
    <p class="override-modal-warn">${tx('Warning: Forcing higher quality settings than your VRAM/RAM supports or modifying locked graphics parameters has a high probability of causing out-of-memory crashes, GPU driver resets (0x887A0006), black textures, or severe stuttering.')}</p>
    <p>${tx('Note: Override does not bypass the minimum AMD Adrenalin driver version requirement ({0}+).', state.hardware?.minAmdDriver ?? '26.11.2')}</p>`
  if (await confirmAction(t('Force-enable Graphics Override?'), body, t('Force Enable Override'))) {
    await applyTier(activeTierId(), true, false)
  }
}

/* ---------------------------------------------------------------------------
 * Custom environment variables and diagnostic presets
 * ------------------------------------------------------------------------- */

const RESERVED_ENV = new Set([
  'PATH', 'PATHEXT', 'SYSTEMROOT', 'WINDIR', 'COMSPEC', 'APPDATA', 'LOCALAPPDATA', 'USERPROFILE', 'TEMP', 'TMP',
  'LARP_GAME_DIR', 'LARP_DATA_DIR', 'LARP_CACHE_DIR', 'LARP_SHADER_REPLACE', 'LARP_MFG_UNLOCKER',
  'LARP_DLSS_PATH', 'LARP_FSR_PATH', 'LARP_XESS_PATH', 'LARP_STREAMLINE_DIR', 'LARP_MNK_BINDINGS',
])

async function saveEnv(env: Values, label: string): Promise<void> {
  const previous = state.config.launch.customEnv
  state.config.launch.customEnv = env
  views.refreshSettingsViewPreservingFocus()
  try {
    await saveConfig(label)
  } catch {
    state.config.launch.customEnv = previous
    views.refreshSettingsViewPreservingFocus()
  }
}

function envCopy(): Values {
  return { ...(state.config.launch.customEnv ?? {}) }
}

async function addCustomEnv(): Promise<void> {
  const keyEl = document.getElementById('custom-env-key') as HTMLInputElement | null
  const valEl = document.getElementById('custom-env-val') as HTMLInputElement | null
  const key = (keyEl?.value ?? '').trim().toUpperCase()
  const value = valEl?.value ?? ''
  if (!key) {
    keyEl?.focus()
    return
  }
  if (key.length > 128 || !/^[A-Z0-9_]+$/.test(key)) {
    setNotice(t('Invalid environment variable name: {0}', key), true)
    keyEl?.focus()
    return
  }
  if (RESERVED_ENV.has(key)) {
    setNotice(t('Cannot override managed or system environment variable: {0}', key), true)
    keyEl?.focus()
    return
  }
  if (/[\0\r\n]/.test(value)) {
    setNotice(t('Invalid environment variable value for {0}', key), true)
    valEl?.focus()
    return
  }
  const env: Values = {}
  for (const [existing, existingValue] of Object.entries(envCopy())) {
    if (existing.toUpperCase() !== key) env[existing] = existingValue
  }
  env[key] = value
  await saveEnv(env, `${key}=${value}`)
}

/* ---------------------------------------------------------------------------
 * Mods: script hooks, adding and removing files
 * ------------------------------------------------------------------------- */

async function saveHooks(hooks: { path: string; enabled: boolean }[], label: string): Promise<void> {
  const previous = state.config.mods
  state.config.mods = { ...(previous ?? { enabled: true, scriptHooks: [] }), scriptHooks: hooks }
  try {
    await saveConfig(label)
  } catch (error) {
    state.config.mods = previous
    throw error
  }
}

function hooks(): { path: string; enabled: boolean }[] {
  return [...(state.config.mods?.scriptHooks ?? [])]
}

async function addScriptHooks(change: (action: () => Promise<unknown>) => Promise<void>): Promise<void> {
  const picked = await open({ multiple: true, filters: [{ name: 'Script hook', extensions: ['dll'] }] })
  const files = (Array.isArray(picked) ? picked : picked ? [picked] : []).filter((file): file is string => typeof file === 'string')
  if (!files.length) return
  await change(async () => {
    const next = hooks()
    for (const file of files) {
      const path = await invoke<string>('validate_script_hook', { path: file })
      if (!next.some(hook => hook.path.toLowerCase() === path.toLowerCase())) next.push({ path, enabled: true })
    }
    await saveHooks(next, t('Script hooks'))
  })
}

async function addMods(change: (action: () => Promise<unknown>) => Promise<void>): Promise<void> {
  const picked = await open({ multiple: true, filters: [{ name: 'Mods', extensions: ['dll', 'asi'] }] })
  const files = (Array.isArray(picked) ? picked : picked ? [picked] : []).filter((file): file is string => typeof file === 'string')
  if (!files.length) return
  await change(() => invoke('add_mods', { config: state.config, files }))
}

/* ---------------------------------------------------------------------------
 * Events
 * ------------------------------------------------------------------------- */

/** Handles this fork's buttons; false when `button` is not one of them. */
export async function handleRdnaClick(
  button: HTMLButtonElement,
  changeMods: (action: () => Promise<unknown>) => Promise<void>,
): Promise<boolean> {
  const data = button.dataset
  if (data.envPresetKey) {
    const key = data.envPresetKey.toUpperCase()
    const value = data.envPresetVal ?? '1'
    const env = envCopy()
    if (env[key] === value) delete env[key]
    else env[key] = value
    await saveEnv(env, env[key] === value ? `${key}=${value}` : t('Removed {0}', key))
    return true
  }
  if (data.envRemove) {
    const env = envCopy()
    delete env[data.envRemove]
    await saveEnv(env, t('Removed {0}', data.envRemove))
    return true
  }
  if (data.hookRemove) {
    const path = data.hookRemove
    await changeMods(() => saveHooks(hooks().filter(hook => hook.path !== path), t('Script hooks')))
    return true
  }
  if (data.modRemove) {
    const path = data.modRemove
    const name = path.split(/[\\/]/).pop() ?? path
    if (await confirmAction(t('Remove {0}?', name), `<p>${tx('The file is deleted from the mods folder.')}</p>`, t('Remove'))) {
      await changeMods(() => invoke('remove_mod', { config: state.config, path }))
    }
    return true
  }
  if (data.openFolder) {
    await invoke('open_folder', { path: data.openFolder })
    return true
  }
  switch (data.action) {
    case 'hardware-preset':
      if (data.tier) await applyTier(data.tier, Boolean(state.config.launch.graphicsOverride), true)
      return true
    case 'graphics-override':
      await requestOverride()
      return true
    case 'graphics-relock':
      await applyTier(activeTierId(), false, true)
      return true
    case 'add-custom-env':
      await addCustomEnv()
      return true
    case 'add-script-hook':
      await addScriptHooks(changeMods)
      return true
    case 'mods-add':
      await addMods(changeMods)
      return true
    case 'toggle-diagnostic': {
      const next = !state.config.launch.diagnosticMode
      state.config.launch.diagnosticMode = next
      button.setAttribute('aria-pressed', String(next))
      try {
        await saveConfig(next ? t('Diagnostic Mode: On') : t('Diagnostic Mode: Off'))
      } catch {
        state.config.launch.diagnosticMode = !next
        button.setAttribute('aria-pressed', String(!next))
        return true
      }
      setNotice(next
        ? t('Diagnostic Mode enabled: next launch will record full debug logs, D3D12 DRED/Debug, stall dumps, and crash minidumps (lower FPS expected).')
        : t('Diagnostic Mode disabled: next launch returns to normal performance logging.'))
      return true
    }
    case 'nr-extract':
      await extractNrModel()
      return true
    case 'neural-reset':
      for (const key of neuralLookFields) if (state.definitions.has(key)) saveTitleSetting(key, 'default', t('Reset look'))
      views.refreshSettingsViewPreservingFocus()
      return true
    case 'zip-logs': {
      const path = await invoke<string>('zip_logs', { config: state.config })
      setNotice(t('Saved logs to {0}', path))
      return true
    }
  }
  return false
}

/** Handles this fork's inputs; false when `target` is not one of them. */
export function handleRdnaChange(
  target: HTMLInputElement | HTMLSelectElement,
  changeMods: (action: () => Promise<unknown>) => Promise<void>,
): boolean {
  if (target.dataset.envVal) {
    const key = target.dataset.envVal
    if (/[\0\r\n]/.test(target.value)) {
      setNotice(t('Invalid environment variable value for {0}', key), true)
      target.value = state.config.launch.customEnv?.[key] ?? ''
      return true
    }
    void saveEnv({ ...envCopy(), [key]: target.value }, `${key}=${target.value}`)
    return true
  }
  if (target.dataset.hookToggle && target instanceof HTMLInputElement) {
    const path = target.dataset.hookToggle
    const enabled = target.checked
    void changeMods(() => saveHooks(hooks().map(hook => hook.path === path ? { ...hook, enabled } : hook), t('Script hooks')))
    return true
  }
  return false
}

/* ---------------------------------------------------------------------------
 * Neural rendering (`nr.rs`)
 * ------------------------------------------------------------------------- */

export async function refreshNrStatus(): Promise<void> {
  if (!state.config?.paths.larpExe) return
  try {
    state.nrStatus = await invoke<NrStatus>('nr_status', { config: state.config })
  } catch {
    state.nrStatus = undefined
  }
  if (state.tab === 'Settings' && state.settingsTab === 'graphics') views.refreshSettingsViewPreservingFocus()
}

async function extractNrModel(): Promise<void> {
  const picked = await open({
    title: t('Choose your nvngx_dlssnr.dll'),
    multiple: false,
    filters: [{ name: 'nvngx_dlssnr.dll', extensions: ['dll'] }],
  })
  if (typeof picked !== 'string') return
  try {
    const output = await invoke<string>('extract_nr_model', { config: state.config, dll: picked })
    setNotice(t('Model extracted. Neural rendering can run.') + (output ? '\n' + output : ''))
  } catch (error) {
    setNotice(error, true)
  } finally {
    await refreshNrStatus()
  }
}

/** Before Play: neural rendering on, but its card, upscaler, library or model is missing. */
export async function confirmNeuralRendering(): Promise<boolean> {
  if (settingValue('neural_rendering') !== 'on' || !state.definitions.has('neural_rendering')) return true
  await refreshNrStatus()
  const nr = state.nrStatus
  const problems: string[] = []
  if (!['rdna3', 'rdna4'].includes(state.hardware?.arch ?? '')) problems.push(t('Needs an AMD Radeon RX 7000 or RX 9000 card.'))
  if (!['default', 'fsr', 'xess'].includes(settingValue('upscaler'))) problems.push(t('Only with Upscaler set to FSR, XeSS or Auto.'))
  if (!nr?.library) problems.push(t('The neural rendering library (vodka_nr.dll in the nr folder) is not installed.'))
  else if (nr.outdated) problems.push(t('The neural rendering library is made for another core: update the NR package.'))
  if (nr && !nr.model) problems.push(t('No model yet: extract it from your own nvngx_dlssnr.dll ({0}).', nr.supportedDlls.join(t(' or '))))
  if (!problems.length) return true
  const body = `<p>${tx('Neural Rendering is on, but it will not run:')}</p><ul>${problems.map(problem => `<li>${esc(problem)}</li>`).join('')}</ul>
    <p>${tx('The game still starts, with the upscaler\'s picture.')}</p>`
  return confirmAction(t('Neural Rendering will not run'), body, t('Play anyway'))
}
