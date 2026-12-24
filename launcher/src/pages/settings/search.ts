import { friendlyDescriptions, keybindGroups, launchFields, pathFields, segmentedTitleControls } from '../../controls'
import { settingCopy } from './copy'
import { t } from '../../i18n'
import type { Definition } from '../../types'
import { esc } from '../../ui'

/** Text as the search compares it: lower case and without accents, so "agua" finds "Água". */
function folded(text: string): string {
  return text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase()
}

export function searchTerms(query: string): string[] {
  return [...new Set(folded(query).trim().split(/\s+/).filter(Boolean))].sort((a, b) => b.length - a.length)
}

export function matchesTerms(parts: string[], terms: string[]): boolean {
  const text = folded(parts.join(' '))
  return terms.every(term => text.includes(term))
}

export function highlighted(text: string, terms: string[]): string {
  if (!terms.length) return esc(text)
  // Terms are folded: find them in the folded text and mark the characters they came from.
  const characters = [...text]
  const from: number[] = []
  let plain = ''
  characters.forEach((character, i) => {
    const piece = folded(character)
    plain += piece
    for (let n = 0; n < piece.length; n++) from.push(i)
  })
  const pattern = terms.map(term => term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|')
  let html = ''
  let done = 0
  for (const match of plain.matchAll(new RegExp(pattern, 'gu'))) {
    const start = Math.max(from[match.index]!, done)
    let end = from[match.index + match[0].length - 1]! + 1
    // An accent written as a character of its own belongs to the letter before it.
    while (end < characters.length && !folded(characters[end]!)) end++
    if (end <= start) continue
    html += esc(characters.slice(done, start).join('')) + `<mark>${esc(characters.slice(start, end).join(''))}</mark>`
    done = end
  }
  return html + esc(characters.slice(done).join(''))
}

const actions = keybindGroups.flatMap(group => group.actions)

// Include both source and translated text. Rendered hints can change when
// dependencies, GPU capabilities or runtime availability change.
export function searchAliases(key: string, def?: Definition): string[] {
  const launch = launchFields.find(f => f.key === key)
  const path = pathFields.find(f => f.key === key)
  const action = actions.find(a => a.key === key)
  const parts = [
    settingCopy[key]?.label, settingCopy[key]?.description, def?.label, friendlyDescriptions[key], def?.description, launch?.label, launch?.description,
    action?.label, action?.description, path?.label, path?.help,
    ...(def?.choices ?? []), ...(launch?.choices?.flat() ?? []),
    ...(segmentedTitleControls[key] ?? []).map(o => o.label),
  ]
  if (key.startsWith('runner-')) parts.push('Launch overrides', 'Inherit')
  if (key === 'neural_rendering' || key === 'neural_rendering_scale') parts.push('DLSS5', 'DLSS 5')
  if (key === 'importSaves') parts.push('Import saves')
  if (key === 'version') parts.push('Other versions', 'Previous versions')
  if (key === 'desktopShortcut') parts.push('Desktop shortcut', 'Create shortcut', 'Remove shortcut')
  if (key === 'rememberWindowState') parts.push('Remember window size and maximized state')
  return [key, ...parts.flatMap(part => part ? [part, t(part)] : [])]
}

// Highlight only text nodes we own. Never substitute inside control markup,
// attributes, paths, or strings already escaped by the row renderers.
export function filterRow(row: HTMLElement, key: string, def: Definition | undefined, terms: string[], section: string): boolean {
  const info = row.querySelector<HTMLElement>('.setting-info')!
  const visible = [...info.querySelectorAll<HTMLElement>('.setting-label, .setting-desc, .kb-pad-tag')]
  const group = row.closest('.adv-section, details')?.querySelector('.adv-section-title, .card-title, summary')
  const heading = [section, t(section), group?.textContent ?? '']
  const aliases = searchAliases(key, def)
  const text = visible.map(item => item.textContent ?? '')
  const keys = [...row.querySelectorAll<HTMLElement>('.kb-pill-key')].map(item => item.textContent ?? '')
  if (!matchesTerms([...text, ...keys, ...heading, ...aliases], terms)) return false
  const buttons = [...row.querySelectorAll('button')].map(button => button.textContent ?? '')
  const hidden = terms.filter(term => !matchesTerms([...text, ...keys, ...buttons, t(section), group?.textContent ?? ''], [term]))
  if (hidden.length) {
    const match = [...aliases, ...heading].find(part => hidden.some(term => folded(part).includes(term)))
    if (match) {
      const hint = document.createElement('span')
      hint.className = 'setting-match'
      hint.textContent = match
      info.append(hint)
      visible.push(hint)
    }
  }
  for (const item of [...visible, ...row.querySelectorAll<HTMLElement>('.kb-pill-key')]) {
    if (!item.childElementCount) item.innerHTML = highlighted(item.textContent ?? '', terms)
  }
  return true
}
