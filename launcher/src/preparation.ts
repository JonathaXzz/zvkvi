import { state } from './state'

// The backend validates folders, but does not inspect a cache at startup.
// Only a completed, non-legacy run for these inputs can establish readiness,
// or a game that made every pipeline before it gave the player control.
// ZvkVI: that is remembered across starts of the launcher, for its version.
const readyKey = 'zvkvi-shaders-ready'

function preparationPaths(): string {
  const { gameDir, larpExe, dataDir, cacheDir, shaderReplace } = state.config.paths
  return JSON.stringify([gameDir, larpExe, dataDir, cacheDir, shaderReplace])
}

function preparationInputs(): string {
  const effects = ['depth_of_field', 'vignette', 'aim_vignette', 'dark_edges', 'heat_haze', 'anisotropic_filtering']
  return JSON.stringify([preparationPaths(), state.config.launch.prepareMode,
    ...effects.map(key => state.values[key])])
}

let activeInputs: { paths: string; settings: string } | undefined
let preparedInputs: string | undefined
let launchAfter = false

function shadersReady(): boolean {
  return !!preparedInputs && preparedInputs === preparationInputs()
}

function rememberReady(inputs: string): void {
  preparedInputs = inputs
  try { localStorage.setItem(readyKey, JSON.stringify([state.boot.appVersion, inputs])) } catch { /* session only */ }
}

/** At startup: what an earlier start of this version of the launcher saw made. */
function restoreReady(): void {
  try {
    const [version, inputs] = JSON.parse(localStorage.getItem(readyKey) ?? '[]')
    if (version === state.boot.appVersion && typeof inputs === 'string') preparedInputs = inputs
  } catch { /* nothing remembered */ }
}

/** The core holds the game's input until every queued pipeline is made
 * (`larp_gpu::pipeline::make`), unless they are made on demand. */
function ingestGameReadiness(text: string): boolean {
  if (state.config.launch.lazyPipelines || !text.includes('pipelines: every queued one is made')) return false
  rememberReady(preparationInputs())
  return true
}

/** Whether a game started now may still make pipelines while it is played. */
function mayStutter(): boolean {
  return !!state.config.launch.lazyPipelines && !shadersReady()
}

function playWhenDone(): boolean {
  return launchAfter
}

function setPlayWhenDone(value: boolean): void {
  launchAfter = value
}

function beginPreparation(): void {
  activeInputs = { paths: preparationPaths(), settings: preparationInputs() }
  preparedInputs = undefined
}

// Consume the one-shot request even on cancellation, failure or a path change.
function finishPreparation(): boolean {
  const inputs = activeInputs
  activeInputs = undefined
  const requested = launchAfter
  launchAfter = false
  const status = state.process
  if (!inputs || !status || status.active || status.kind !== 'shaders' || status.cancelled ||
      status.failed || state.stopping || state.shaderStats.compatibility ||
      status.message === 'Shader translation finished in compatibility mode') return false
  const { done, total } = state.shaderStats
  if (total != null && (!total || done == null || done < total)) return false
  if (inputs.paths !== preparationPaths()) return false
  if (state.shaderStats.newlyTranslated != null) rememberReady(inputs.settings)
  return requested && state.ready && !state.cacheWrite && (!state.cacheEdit || state.cacheEdit.value === state.config.paths.cacheDir)
}

export { beginPreparation, finishPreparation, ingestGameReadiness, mayStutter, playWhenDone, restoreReady, setPlayWhenDone, shadersReady }
