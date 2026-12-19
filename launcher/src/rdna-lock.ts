// vodka-rdna: which graphics rows the hardware-gated tier holds, and the
// AMD driver gate. Pure: the settings renderers and presets read it.
import { advancedEngineFields, graphicsTabFields, postfxFields, upscalingTabFields, worldFields } from './controls'
import { state } from './state'

/** Graphics rows the active tier holds until Override is on. */
const LOCKED_KEYS = new Set<string>([
  'preset',
  ...graphicsTabFields.filter(key => !['perfOverlay', 'hidePipelineBanner', 'panel_scale', 'perf_alerts'].includes(key)),
  ...postfxFields,
  ...worldFields,
  ...upscalingTabFields,
  ...advancedEngineFields,
  'fsr_version',
  'anti_lag',
  'neural_reuse',
])


export function isGraphicsLocked(): boolean {
  return !state.config?.launch?.graphicsOverride && (state.boot?.presets?.length ?? 0) > 0
}

/** Whether the tier holds `key` (an untested engine field counts too). */
export function isLockedGraphicsKey(key: string): boolean {
  return isGraphicsLocked() && (LOCKED_KEYS.has(key) || Boolean(state.definitions.get(key)?.advanced))
}

export const lockedHint = 'Locked to the active graphics preset. Enable Override in Settings → Graphics to modify.'

export function isDriverBlocked(): boolean {
  const hw = state.hardware
  return Boolean(hw && hw.vendorId === 0x1002 && hw.amdDriverOk === false)
}

