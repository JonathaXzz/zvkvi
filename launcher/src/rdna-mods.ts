// vodka-rdna's rows of the Mods page: script hooks and removing mod files.
// Pure renderers; src/rdna.ts holds their actions.
import { icons } from './controls'
import { t } from './i18n'
import type { ScriptHookEntry } from './types'
import { esc } from './ui'

const tx = (source: string, ...args: (string | number)[]) => esc(t(source, ...args))

/** The script hooks section of the Mods page. */
export function renderScriptHooks(hooks: ScriptHookEntry[] | undefined, busy: boolean): string {
  const list = hooks ?? []
  const disabled = busy ? ' disabled' : ''
  const rows = list.map(hook => `<div class="mod-row script-hook" title="${esc(hook.path)}">
      <span><bdi>${esc(hook.name)}</bdi><small dir="ltr">${esc(hook.exists ? hook.folder : t('File not found'))}</small></span>
      <span class="mod-buttons">
        <button type="button" class="btn sm ghost" data-open-folder="${esc(hook.folder)}"${hook.exists ? '' : ' disabled'}>${icons.folder}<span>${tx('Open folder')}</span></button>
        <button type="button" class="btn sm ghost" data-hook-remove="${esc(hook.path)}" aria-label="${tx('Remove {0}', hook.name)}"${disabled}>${icons.trash}</button>
        <label class="switch-label"><input type="checkbox" data-hook-toggle="${esc(hook.path)}"${hook.enabled ? ' checked' : ''}${disabled || !hook.exists ? ' disabled' : ''} aria-label="${esc(hook.name)}"></label>
      </span>
    </div>`).join('')
  return `<section class="mod-group script-hooks">
    <div class="mod-folder">
      <div><strong>${tx('Script hooks')}</strong>
        <p>${tx('DLLs loaded from their own folders (LARP_SCRIPT_HOOKS), so files beside them load too.')}</p></div>
      <button type="button" class="btn" data-action="add-script-hook"${disabled}>${icons.upload}<span>${tx('Add script hook')}</span></button>
    </div>
    ${rows || `<p class="mod-note">${tx('No script hooks added.')}</p>`}
  </section>`
}

/** Remove buttons beside the mod files the page lists. */
export function renderModRemove(path: string, name: string, busy: boolean): string {
  return `<button type="button" class="btn sm ghost mod-remove" data-mod-remove="${esc(path)}"
    aria-label="${tx('Remove {0}', name)}" title="${tx('Remove {0}', name)}"${busy ? ' disabled' : ''}>${icons.trash}</button>`
}

