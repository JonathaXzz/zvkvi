// vodka-rdna's own views in the upstream layout: the graphics tier cards,
// the driver notice, custom environment variables and script hooks.
// Pure renderers; src/rdna.ts holds their actions.
import { icons } from './controls'
import { t } from './i18n'
import { state } from './state'
import type { TierSpec } from './types'
import { esc } from './ui'
import { isDriverBlocked } from './rdna-lock'

const tx = (source: string, ...args: (string | number)[]) => esc(t(source, ...args))

/** Set while a tier change is saved. */
export const presetUi = { applying: false }

function tiers(): TierSpec[] {
  return state.boot?.presets ?? []
}

function maxRank(): number {
  const id = state.hardware?.maxPreset ?? 'low'
  return tiers().find(tier => tier.id === id)?.rank ?? 0
}

export function activeTierId(): string {
  return state.config.launch.graphicsPreset || state.hardware?.maxPreset || 'low'
}

export function displayToken(value: string): string {
  return value === 'default' ? 'Default' : value.charAt(0).toUpperCase() + value.slice(1)
}

function summary(tier: TierSpec): string {
  const console = tier.console === 'series-x' ? 'Series X' : 'Series S'
  const resolution = tier.resolution === 'default' ? '4K' : tier.resolution.replace('x', '×')
  const upscaler = `FSR ${t(displayToken(tier.upscalerMode))}`
  const fg = tier.frameGeneration === 'off' ? t('FG Off') : `FSR FG ${tier.frameGeneration.replace('x', '×')}`
  const textures = tier.textureDetail === 'default' ? '' : ` · ${t('Textures −2')}`
  return `${console} · ${resolution} · ${upscaler} · ${fg}${textures}`
}

function requirement(tier: TierSpec): string {
  return tier.minVramGb === 0 && tier.minRamGb === 0
    ? t('Any hardware (fallback)')
    : t('Requires {0} GB VRAM · {1} GB RAM', tier.minVramGb, tier.minRamGb)
}

/** The tier cards with Override, above the console and quality presets. */
export function renderHardwarePresets(): string {
  if (!tiers().length) return ''
  const active = activeTierId()
  const max = maxRank()
  const override = Boolean(state.config.launch.graphicsOverride)
  const hw = state.hardware
  const gb = (bytes?: number | null) => bytes ? Math.round(bytes / 2 ** 30) : null
  const facts = [
    hw?.gpu,
    gb(hw?.vramBytes) != null ? `${gb(hw?.vramBytes)} GB VRAM` : null,
    gb(hw?.ramBytes) != null ? `${gb(hw?.ramBytes)} GB RAM` : null,
    hw?.amdDriver ? `Adrenalin ${hw.amdDriver}` : null,
  ].filter(Boolean).join(' · ')
  const pending = presetUi.applying || state.hardwarePending || !state.settingsLoaded
  const cards = tiers().map(tier => {
    const unlocked = tier.rank <= max
    const locked = !unlocked && !override
    const selected = tier.id === active
    const badge = selected ? t('Active') : locked ? t('Locked') : !unlocked ? t('Override') : t('Unlocked')
    return `<button type="button" class="preset-card${selected ? ' is-selected' : ''}${locked ? ' is-locked' : ''}"
        data-action="hardware-preset" data-tier="${esc(tier.id)}" aria-pressed="${selected}"
        title="${esc(locked ? requirement(tier) : summary(tier))}"${locked || pending ? ' disabled' : ''}>
      <span class="preset-card-top"><span class="preset-card-name">${tx(tier.label)}</span>
        <span class="preset-badge${selected ? ' is-active' : locked ? ' is-locked' : ''}">${esc(badge)}</span></span>
      <span class="preset-card-req">${esc(requirement(tier))}</span>
      <span class="preset-card-summary">${esc(summary(tier))}</span>
    </button>`
  }).join('')
  const toggle = override
    ? `<button type="button" class="btn sm" data-action="graphics-relock"${pending ? ' disabled' : ''}>${tx('Disable Override (Re-lock)')}</button>`
    : `<button type="button" class="btn sm" data-action="graphics-override"${pending ? ' disabled' : ''}>${tx('Enable Override')}</button>`
  return `<div class="adv-section preset-panel${override ? ' is-override' : ''}" data-row-key="graphicsPreset">
    <div class="preset-panel-head">
      <div>
        <h3 class="adv-section-title">${tx('Graphics Quality Preset')}
          <span class="preset-mode-pill"><span class="dot ${override ? 'warn' : 'ok'}"></span>${tx(override ? 'Override Active' : 'Hardware Locked')}</span></h3>
        <p class="setting-desc">${tx(override
          ? 'Override is active: all quality tiers and individual graphics settings are unlocked. Stability issues may occur.'
          : 'Higher quality tiers unlock automatically based on your VRAM and RAM. Individual graphics settings are locked to ensure consistent stability.')}</p>
        ${facts ? `<p class="setting-desc preset-hw-line">${esc(facts)}</p>` : ''}
      </div>
      ${toggle}
    </div>
    <div class="preset-grid">${cards}</div>
    ${override ? '' : `<p class="quick-hint">${tx('Graphics settings are locked to the "{0}" preset. To modify individual options, enable Override.', t(displayToken(active)))}</p>`}
  </div>`
}

/** The Play page's notice while the Radeon driver is older than the verified release. */
export function renderDriverBlockedBanner(): string {
  if (!isDriverBlocked()) return ''
  const hw = state.hardware!
  const detected = hw.amdDriver ? `Adrenalin ${hw.amdDriver}` : t('Unknown')
  return `<div class="callout driver-block-banner" role="alert">
    <div class="callout-body">
      <span class="callout-icon">${icons.warn}</span>
      <p class="callout-text"><strong>${tx('AMD Driver Update Required (Adrenalin {0}+)', hw.minAmdDriver ?? '')}</strong>
        ${tx('Detected: {0}. Launching is blocked until you update to AMD Adrenalin {1} or newer (cannot be bypassed by Override).', detected, hw.minAmdDriver ?? '')}</p>
    </div>
    <div class="callout-actions">
      <button type="button" class="btn sm primary" data-action="open-link" data-link="amd-driver">${icons.download}<span>${tx('Get Latest AMD Driver')}</span></button>
    </div>
  </div>`
}

/** Common debugging and workaround switches, each with its exact value. */
export const diagnosticPresets: { key: string; value: string; label: string; description: string }[] = [
  { key: 'LARP_D3D12_DRED', value: '1', label: 'DRED Breadcrumbs', description: 'Records GPU command progress and memory faults to help diagnose crashes. Can significantly reduce performance.' },
  { key: 'LARP_D3D12_DRED', value: 'hw', label: 'DRED Page Faults', description: 'Collects GPU memory-fault details without full command tracing. A lighter alternative to breadcrumbs; choose one DRED mode.' },
  { key: 'LARP_D3D12_DEBUG', value: '1', label: 'D3D12 Debug', description: 'Enables the Direct3D 12 debug layer, when available, to report graphics API errors. Use for troubleshooting, not normal play.' },
  { key: 'LARP_AMD_FAST_FP', value: '0', label: 'Disable Fast-FP', description: 'Forces stricter floating-point math on AMD GPUs. Use to investigate rendering issues; can cause hangs or artifacts on RX 9000 cards.' },
  { key: 'LARP_KILLS_GO_ON', value: '0', label: 'Disable Kills-Go-On', description: 'Reverts an AMD shader workaround that keeps discarded pixel lanes running. May help GPU crashes, but can bring back jagged foliage edges.' },
]

/** The Advanced → Diagnostics rows: presets, the variables set, and a new one. */
export function renderCustomEnv(): string {
  const env = state.config.launch.customEnv ?? {}
  const entries = Object.entries(env).sort(([a], [b]) => a.localeCompare(b))
  const disabled = state.updateInstalling ? ' disabled' : ''
  const presets = diagnosticPresets.map(preset => {
    const active = env[preset.key] === preset.value
    const id = `env-preset-${preset.key}-${preset.value}`
    return `<div class="env-preset-row">
      <button type="button" class="btn sm env-preset${active ? ' primary' : ''}" data-env-preset-key="${esc(preset.key)}"
        data-env-preset-val="${esc(preset.value)}" aria-pressed="${active}" aria-describedby="${esc(id)}"${disabled}>
        <span>${tx(preset.label)}</span><code class="env-preset-key" dir="ltr">${esc(preset.key)}=${esc(preset.value)}</code>
      </button>
      <p class="setting-desc" id="${esc(id)}">${tx(preset.description)}</p>
    </div>`
  }).join('')
  const rows = entries.map(([key, value]) => `<div class="setting-row" data-row-key="customEnv-${esc(key)}">
      <div class="setting-info"><div class="setting-label-row"><code class="setting-label" dir="ltr">${esc(key)}</code></div></div>
      <div class="setting-control-cell env-value">
        <input type="text" class="input" data-env-val="${esc(key)}" value="${esc(value)}" spellcheck="false" autocomplete="off" aria-label="${esc(key)}" dir="ltr"${disabled}>
        <button type="button" class="btn sm ghost" data-env-remove="${esc(key)}" aria-label="${tx('Remove {0}', key)}" title="${tx('Remove {0}', key)}"${disabled}>${icons.close}</button>
      </div>
    </div>`).join('')
  return `<div class="flat-rows">
    <div class="setting-row env-presets-row" data-row-key="customEnv">
      <div class="setting-info">
        <div class="setting-label-row"><span class="setting-label">${tx('Quick Diagnostic Presets')}</span></div>
        <p class="setting-desc">${tx('Click to toggle common debugging and workaround flags passed to ZvkVI-Motor.exe on launch.')}</p>
      </div>
      <div class="setting-control-cell env-preset-grid">${presets}</div>
    </div>
    ${rows}
    <div class="setting-row" data-row-key="customEnvAdd">
      <div class="setting-info">
        <div class="setting-label-row"><span class="setting-label">${tx('Add Variable')}</span></div>
        <p class="setting-desc">${tx('Overrides launcher defaults when set (e.g. LARP_D3D12_DRED = 1).')}</p>
      </div>
      <div class="setting-control-cell env-value">
        <input type="text" class="input" id="custom-env-key" placeholder="LARP_D3D12_DRED" spellcheck="false" autocomplete="off" aria-label="${tx('Variable name')}" dir="ltr"${disabled}>
        <input type="text" class="input" id="custom-env-val" placeholder="1" spellcheck="false" autocomplete="off" aria-label="${tx('Variable value')}" dir="ltr"${disabled}>
        <button type="button" class="btn sm primary" data-action="add-custom-env"${disabled}>${tx('+ Add')}</button>
      </div>
    </div>
  </div>`
}


/* ---------------------------------------------------------------------------
 * Neural rendering on AMD cards (`nr.rs`)
 * ------------------------------------------------------------------------- */

/** The library and model row of Settings → Graphics → Neural rendering. */
export function renderNeuralModel(): string {
  const pkg = state.packages.find(item => item.id === 'nr')
  const nr = state.nrStatus
  const busy = state.runtimeBusy || !!state.runtimeAuto?.active || !!state.process?.active || state.updateInstalling
  const library = nr?.outdated || pkg?.mismatched.length
    ? t('Library made for another core (ABI {0}, needs {1}): update the NR package.', nr?.abi ?? '?', nr?.expectedAbi ?? 3)
    : nr?.library || pkg?.status === 'Verified'
      ? t('Library installed (vodka_nr.dll in the nr folder).')
      : t('Library not installed.')
  const installLabel = nr?.library ? t('Update NR package') : t('Install NR package')
  const libraryOk = !!nr?.library && !nr.outdated
  const model = nr?.model
    ? t('Model ready ({0}).', 'dlssnr-amd')
    : t('No model yet: extract it from your own nvngx_dlssnr.dll ({0}).', (nr?.supportedDlls ?? ['310.9.16', '310.8.0']).join(t(' or ')))
  return `<div class="setting-row" data-row-key="neuralModel">
    <div class="setting-info">
      <div class="setting-label-row"><span class="setting-label">${tx('Neural rendering files')}</span></div>
      <p class="setting-desc">${esc(library)}</p>
      <p class="setting-desc">${esc(model)}</p>
      ${nr?.customFolder ? `<p class="setting-desc" dir="ltr">LARP_NR_PATH: ${esc(nr.folder)}</p>` : ''}
    </div>
    <div class="setting-control-cell env-value">
      ${libraryOk && pkg?.status === 'Verified' ? '' : `<button type="button" class="btn sm${libraryOk ? '' : ' primary'}" data-runtime="nr"${busy || !pkg ? ' disabled' : ''}>${icons.download}<span>${esc(installLabel)}</span></button>`}
      <button type="button" class="btn sm" data-action="nr-extract"${busy || !nr?.extractor ? ' disabled' : ''}
        title="${tx('Runs dlssnr_extract_model.exe on the nvngx_dlssnr.dll you pick. Nothing of NVIDIA\'s is downloaded.')}">${icons.upload}<span>${tx('Extract model from nvngx_dlssnr.dll…')}</span></button>
    </div>
  </div>`
}

/** Returns the neural rendering look settings to the network's own. */
export function renderNeuralReset(): string {
  return `<div class="setting-row" data-row-key="neuralReset">
    <div class="setting-info"><div class="setting-label-row"><span class="setting-label">${tx('Reset look')}</span></div>
      <p class="setting-desc">${tx('Style, intensity, local structure and tone, and the skin mask back to the network\'s own.')}</p></div>
    <div class="setting-control-cell"><button type="button" class="btn sm" data-action="neural-reset"${state.settingsLoaded ? '' : ' disabled'}>${icons.revert}<span>${tx('Reset look')}</span></button></div>
  </div>`
}
