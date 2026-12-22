// ZvkVI: the other GTA VI ports on this PC (`ports.rs`): their icon, their
// shader cache (emptied to the Recycle Bin) and a button that opens their own
// launcher.
import { invoke } from '@tauri-apps/api/core'
import { confirmAction } from '../confirm'
import { icons } from '../controls'
import { setNotice } from '../feedback'
import { t } from '../i18n'
import { el, formatBytes, tx } from '../render'
import { esc } from '../ui'
import { type Page } from '../views'

type Port = {
  id: string
  name: string
  launcher: string
  folder: string
  icon: string | null
  cacheDir: string | null
  cacheBytes: number
  sharedWith: string[]
}

let ports: Port[] | null = null
let loading = false
let busy = ''

function portRow(port: Port): string {
  const icon = port.icon
    ? `<img class="zv-port-icon" src="${esc(port.icon)}" alt="" width="48" height="48">`
    : `<span class="zv-port-icon zv-port-icon-empty" aria-hidden="true">${icons.folder}</span>`
  const cache = port.cacheDir
    ? tx('Shaders: {0}', port.cacheBytes ? formatBytes(port.cacheBytes) : t('empty'))
    : tx('No shader cache found')
  const shared = port.sharedWith.length
    ? `<p class="runtime-detail zv-warn">${tx('Same cache as {0}: emptying it clears theirs too.', port.sharedWith.join(', '))}</p>`
    : ''
  const working = busy === port.id
  return `<article class="runtime-row zv-port" data-port="${esc(port.id)}">
      ${icon}
      <div class="runtime-main">
        <h3 class="runtime-title">${esc(port.name)}</h3>
        <p class="runtime-detail" title="${esc(port.launcher)}">${esc(port.folder)}</p>
        <p class="runtime-detail" title="${esc(port.cacheDir ?? '')}">${cache}</p>
        ${shared}
      </div>
      <div class="runtime-actions">
        <button type="button" class="btn sm" data-port-open="${esc(port.id)}">${icons.play}<span>${tx('Open launcher')}</span></button>
        <button type="button" class="btn sm ghost" data-port-empty="${esc(port.id)}"
          ${!port.cacheDir || !port.cacheBytes || working ? 'disabled' : ''}>${icons.trash}<span>${working ? tx('Emptying…') : tx('Delete shaders')}</span></button>
      </div>
    </article>`
}

function renderPorts(): string {
  const list = ports === null
    ? `<p class="runtime-detail" role="status">${tx('Looking for ports…')}</p>`
    : ports.length
      ? ports.map(portRow).join('')
      : `<p class="runtime-detail">${tx('No other port was found in the game folder or in Downloads.')}</p>`
  // A cache shared by several ports counts once.
  const seen = new Set<string>()
  let total = 0
  for (const port of ports ?? []) {
    const key = port.cacheDir?.toLowerCase()
    if (key && !seen.has(key)) {
      seen.add(key)
      total += port.cacheBytes
    }
  }
  return `<div class="runtimes-stack zv-ports-page">
      <div class="page-head">
        <div><h1>${tx('Other ports')}</h1>
        <p>${tx('Ports installed on this PC, found in the game folder and in Downloads. Their shaders take {0}.', formatBytes(total))}</p></div>
        <button type="button" class="btn" data-port-refresh ${loading ? 'disabled' : ''}>${icons.refresh}<span>${tx('Search again')}</span></button>
      </div>
      <section aria-label="${tx('Other ports')}">${list}</section>
    </div>`
}

function draw(): void {
  const host = el('zv-ports')
  if (host) host.innerHTML = renderPorts()
}

async function load(): Promise<void> {
  if (loading) return
  loading = true
  draw()
  try {
    ports = await invoke<Port[]>('other_ports')
  } catch (error) {
    ports = []
    setNotice(String(error), true)
  } finally {
    loading = false
    draw()
  }
}

async function emptyCache(port: Port): Promise<void> {
  const others = port.sharedWith.length ? ' ' + t('The same folder is used by {0}.', port.sharedWith.join(', ')) : ''
  const yes = await confirmAction(
    t('Delete the shaders of {0}?', port.name),
    `<p>${esc(t('{0} go to the Recycle Bin. {1} prepares its shaders again the next time it starts.', formatBytes(port.cacheBytes), port.name) + others)}</p>
     <p class="runtime-detail">${esc(port.cacheDir ?? '')}</p>`,
    t('Delete shaders'),
  )
  if (!yes) return
  busy = port.id
  draw()
  try {
    const freed = await invoke<number>('empty_port_cache', { id: port.id })
    setNotice(t('{0} freed from {1}.', formatBytes(freed), port.name))
  } catch (error) {
    setNotice(String(error), true)
  } finally {
    busy = ''
    await load()
  }
}

function wire(): void {
  const host = el('zv-ports')
  if (!host) return
  host.onclick = event => {
    const target = (event.target as HTMLElement).closest<HTMLButtonElement>('button')
    if (!target || target.disabled) return
    if (target.hasAttribute('data-port-refresh')) {
      void load()
      return
    }
    const open = target.dataset.portOpen
    const empty = target.dataset.portEmpty
    const port = (ports ?? []).find(p => p.id === (open ?? empty))
    if (!port) return
    if (open) {
      invoke('open_port_launcher', { id: port.id })
        .then(() => setNotice(t('Opening {0}…', port.name)))
        .catch(error => setNotice(String(error), true))
    } else if (empty) {
      void emptyCache(port)
    }
  }
}

const portsPage: Page = {
  render: () => `<div id="zv-ports">${renderPorts()}</div>`,
  mounted() {
    wire()
    if (ports === null) void load()
  },
}

export { portsPage }
