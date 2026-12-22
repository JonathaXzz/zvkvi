// ZvkVI: the home page (banner, Play, Settings, time played, quick settings)
// and the experimental Vulkan card of System → Runtimes.
import { invoke } from '@tauri-apps/api/core'
import { icons } from './controls'
import { getLanguage, t } from './i18n'
import { graphicsSummary } from './pages/play'
import { mayStutter, shadersReady } from './preparation'
import { compactGpuName, el, formatBytes, tx } from './render'
import { state } from './state'
import { esc } from './ui'
import type { Page } from './views'

type Playtime = {
  totalSeconds: number
  sessions: number
  /** Unix seconds when the last session ended (0: never played). */
  lastPlayed: number
  lastSessionSeconds: number
  longestSessionSeconds: number
}

type VulkanStatus = { dir: string; version: string; missing: string[]; changed: string[] }

let playtime: Playtime | undefined
let banner: string | null | undefined
let vulkan: VulkanStatus | undefined


const quick: { section: string; label: string; detail: string; icon: string }[] = [
  { section: 'graphics', label: 'Graphics', detail: 'Preset, FSR / XeSS, frame generation', icon: icons.spark },
  { section: 'display', label: 'Display', detail: 'Resolution, HDR, overlay', icon: icons.console },
  { section: 'controls', label: 'Controls', detail: 'Mouse, keyboard, controller', icon: icons.mods },
  { section: 'game', label: 'Game', detail: 'Language, camera, fixes', icon: icons.play },
  { section: 'advanced', label: 'Performance', detail: 'Threads, memory, streaming', icon: icons.shaders },
  { section: 'launcher', label: 'Launcher', detail: 'Folders, appearance', icon: icons.settings },
]

function hours(seconds: number): string {
  const h = Math.floor(seconds / 3600)
  const m = Math.floor((seconds % 3600) / 60)
  return h ? t('{0} h {1} min', h, m) : t('{0} min', m)
}

function lastPlayedText(unix: number): [string, string] {
  if (!unix) return [t('Never'), t('Press Play to start your first session.')]
  const date = new Date(unix * 1000)
  const when = date.toLocaleString(getLanguage(), { dateStyle: 'medium', timeStyle: 'short' })
  const days = Math.floor((Date.now() - date.getTime()) / 86_400_000)
  const ago = days <= 0 ? t('Today') : days === 1 ? t('Yesterday') : t('{0} days ago', days)
  return [when, ago]
}

function statsHtml(): string {
  const p = playtime
  const [last, ago] = lastPlayedText(p?.lastPlayed ?? 0)
  const gpu = compactGpuName(state.hardware?.gpu)
  const vram = state.hardware?.vramBytes
  const cpu = state.hardware?.cpu?.name
  return `
    <div class="zv-stat zv-stat-big">
      <span class="zv-stat-label">${tx('Total time played')}</span>
      <strong class="zv-stat-value">${p ? esc(hours(p.totalSeconds)) : '—'}</strong>
      <span class="zv-stat-sub">${p ? esc(t('{0} sessions', p.sessions)) : ''}</span>
    </div>
    <div class="zv-stat">
      <span class="zv-stat-label">${tx('Last played')}</span>
      <strong class="zv-stat-value">${esc(last)}</strong>
      <span class="zv-stat-sub">${esc(ago)}</span>
    </div>
    <div class="zv-stat">
      <span class="zv-stat-label">${tx('Last session')}</span>
      <strong class="zv-stat-value">${p?.lastSessionSeconds ? esc(hours(p.lastSessionSeconds)) : '—'}</strong>
      <span class="zv-stat-sub">${p?.longestSessionSeconds ? esc(t('Longest: {0}', hours(p.longestSessionSeconds))) : ''}</span>
    </div>
    <div class="zv-hw">
      <span>${esc(gpu || t('Detecting GPU…'))}${vram ? ' · ' + esc(formatBytes(vram)) : ''}</span>
      ${cpu ? `<span>${esc(cpu)}</span>` : ''}
      <span>${state.config.launch.graphicsApi === 'vulkan' ? esc(t('Vulkan (experimental)')) : 'DirectX 12'}</span>
      ${state.config.launch.inputMode === 'kbm' ? `<span>${esc(t('Keyboard and mouse only'))}</span>`
        : state.config.launch.inputMode === 'pad' ? `<span>${esc(t('Controller only'))}</span>` : ''}
    </div>`
}

function statusLine(): string {
  if (state.process?.active && state.process.kind === 'play') return t('Playing')
  if (state.process?.active && state.process.kind === 'shaders') return t('Preparing shaders')
  if (mayStutter()) return t('Preparing shaders first reduces stutter in new areas.')
  return shadersReady() ? t('Shaders ready') : t('Ready to play')
}

function renderHome(): string {
  return `<section class="zv-home" aria-label="${tx('Home')}">
    <div class="zv-home-bg" id="zv-home-bg"${banner ? ` style="background-image:url('${banner}')"` : ''}></div>
    <div class="zv-home-shade"></div>
    <div class="zv-home-body">
      <div class="zv-home-left">
        <div class="zv-title">
          <img src="/brand/zvk-logo.png" alt="">
          <div>
            <h1>ZvkVI <small class="zv-version">v${esc(state.boot.appVersion)}</small></h1>
            <p>${tx('Grand Theft Auto VI · Xbox Series build on PC · AMD Radeon')}</p>
          </div>
        </div>
        <div class="zv-actions">
          <button type="button" class="zv-play" id="home-play" data-action="hero-play">${icons.play}<span>${tx('Play')}</span></button>
          <button type="button" class="zv-ghost" data-tab="Settings">${icons.settings}<span>${tx('Settings')}</span></button>
        </div>
        <p class="zv-status" id="home-status">${esc(statusLine())}</p>
        <p class="zv-summary" id="home-summary">${esc(graphicsSummary())}</p>
        <div class="zv-stats" id="home-stats">${statsHtml()}</div>
      </div>
      <aside class="zv-quick" aria-label="${tx('Game settings')}">
        <h2>${tx('Game settings')}</h2>
        ${quick.map(item => `<button type="button" class="zv-quick-row" data-jump-settings="${item.section}">
          <span class="zv-quick-icon">${item.icon}</span>
          <span class="zv-quick-text"><strong>${tx(item.label)}</strong><small>${tx(item.detail)}</small></span>
          <span class="zv-quick-go">›</span>
        </button>`).join('')}
        <button type="button" class="zv-quick-row" data-tab="Runtimes">
          <span class="zv-quick-icon">${icons.download}</span>
          <span class="zv-quick-text"><strong>${tx('Runtimes')}</strong><small>${tx('FSR, XeSS, Agility SDK, Vulkan')}</small></span>
          <span class="zv-quick-go">›</span>
        </button>
      </aside>
    </div>
  </section>`
}

let wasPlaying = false

/** Mirrors the footer's Play button: label, icon and whether it can be clicked. */
function updateHome(): void {
  // A finished session adds to the time played. The launcher writes it as the
  // game's process is reaped, just after the status that reports the exit.
  const playing = !!state.process?.active && state.process.kind === 'play'
  if (wasPlaying && !playing) window.setTimeout(refreshPlaytime, 1500)
  wasPlaying = playing
  const play = el<HTMLButtonElement>('home-play')
  const main = el<HTMLButtonElement>('topbar-launch')
  if (play && main) {
    play.innerHTML = main.innerHTML
    play.disabled = main.disabled
    play.title = main.title
    play.classList.toggle('is-running', main.classList.contains('is-running'))
  }
  const status = el('home-status')
  if (status) status.textContent = statusLine()
  const summary = el('home-summary')
  if (summary) summary.textContent = graphicsSummary()
  // The hardware line fills in once detection finishes.
  const box = el('home-stats')
  const stats = statsHtml()
  if (box && box.dataset.drawn !== stats) {
    box.innerHTML = stats
    box.dataset.drawn = stats
  }
}

async function loadHome(): Promise<void> {
  const [stats, picture] = await Promise.all([
    invoke<Playtime>('playtime_stats').catch(() => undefined),
    banner === undefined ? invoke<string | null>('home_banner').catch(() => null) : Promise.resolve(banner),
  ])
  playtime = stats
  banner = picture
  const bg = el('zv-home-bg')
  if (bg && banner) bg.style.backgroundImage = `url('${banner}')`
  updateHome()
}

/** Time played changes when a session ends. */
function refreshPlaytime(): void {
  if (state.tab === 'Home') void loadHome()
}

const homePage: Page = {
  render: renderHome,
  mounted() {
    updateHome()
    void loadHome()
  },
  update: updateHome,
}

function vulkanInner(): string {
  const active = state.config.launch.graphicsApi === 'vulkan'
  const v = vulkan
  const status = !v ? '' : v.missing.length ? 'Missing' : v.changed.length ? 'Installed' : 'Verified'
  const detail = !v ? tx('Checking…')
    : v.missing.length ? tx('Missing: {0}. The game uses DirectX 12 until the folder is complete.', v.missing.join(', '))
      : v.changed.length ? tx('Different build than the tested one: {0}.', v.changed.join(', '))
        : tx('{0} · ready', v.version)
  return `<div class="card-head">
      <h2 class="card-title" id="vulkan-heading">${tx('Vulkan (experimental)')}</h2>
      <span class="component-status" data-status="${status}">${status ? tx(status === 'Verified' ? 'Verified' : status === 'Installed' ? 'Installed' : 'Missing') : ''}</span>
    </div>
    <article class="runtime-row zv-vulkan">
      <div class="runtime-main">
        <p class="runtime-detail">${tx('vkd3d-proton (D3D12) and DXVK (DXGI) in the vulkan folder beside ZvkVI-Motor.exe. Used only when Graphics API is Vulkan.')}</p>
        <p class="runtime-detail">${detail}</p>
        <p class="runtime-detail zv-warn">${tx('Experimental: the AMD Vulkan driver has closed the game near ~10,500 pipelines before. If it closes, switch back to DirectX 12.')}</p>
      </div>
      <div class="runtime-actions">
        <button type="button" class="btn sm" data-jump-settings="graphics">${icons.settings}<span>${active ? tx('Vulkan is on') : tx('Graphics API')}</span></button>
        <button type="button" class="btn sm ghost" data-action="open-vulkan-folder">${icons.folder}<span>${tx('Open folder')}</span></button>
      </div>
    </article>`
}

let vulkanCheckedAt = 0

/** Fills System's Vulkan card. System redraws whole, often; the card draws
 *  from the last status at once and hashes the folder again at most every
 *  30 seconds. */
async function refreshVulkan(): Promise<void> {
  const draw = () => {
    const host = el('vulkan-runtime')
    if (host) host.innerHTML = vulkanInner()
  }
  draw()
  if (vulkan && Date.now() - vulkanCheckedAt < 30_000) return
  vulkanCheckedAt = Date.now()
  vulkan = await invoke<VulkanStatus>('vulkan_status').catch(() => undefined)
  draw()
}

async function openVulkanFolder(): Promise<void> {
  await invoke<void>('open_vulkan_folder')
}

export { homePage, openVulkanFolder, refreshPlaytime, refreshVulkan }
