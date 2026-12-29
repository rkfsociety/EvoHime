/** App-local shortcuts. A physical key code keeps the same position in RU/EN layouts. */
export type AppShortcutAction = 'sidebar' | 'new_chat' | 'browser' | 'browser_address' | 'help'

/** Only the installed TaskTimeline's ordinary composer, never an arbitrary editor. */
export function isOrdinaryComposerTarget(target: EventTarget | null): target is HTMLTextAreaElement {
  return target instanceof HTMLTextAreaElement && document.getElementById('task-prompt') === target
    && target.matches('#root .shell > main.main .conversation-chat-column section.chat > .composer > .composer__content > .composer__inner > .composer__box > .composer__prompt-row > textarea#task-prompt:not(:disabled):not([readonly])')
    && !target.closest('.markdown-message,.browser-session-panel,[role="dialog"],dialog,[inert]')
}

export function appShortcutAction(event: KeyboardEvent, helpOpen = false): AppShortcutAction | null {
  if (event.defaultPrevented || event.repeat || event.isComposing || !event.ctrlKey
    || event.metaKey || event.altKey || event.getModifierState('AltGraph')) return null
  let action: AppShortcutAction | null = null
  if (event.shiftKey) {
    if (event.code === 'KeyS') action = 'sidebar'
    else if (event.code === 'KeyO') action = 'new_chat'
  } else {
    if (event.code === 'KeyB') action = 'sidebar'
    else if (event.code === 'KeyN') action = 'new_chat'
    else if (event.code === 'KeyT') action = 'browser'
    else if (event.code === 'KeyL') action = 'browser_address'
    else if (event.code === 'Slash') action = 'help'
  }
  if (!action) return null
  if (helpOpen) return action === 'help' ? action : null

  // Keep normal text editing, local dialogs and the embedded browser's own
  // keyboard behavior. Ctrl+L may select the actual enabled browser address.
  const path = event.composedPath()
  const elements = path.filter((node): node is Element => node instanceof Element)
  if (elements.length === 0 && event.target instanceof Element) elements.push(event.target)
  if (elements.some(element => element.closest('[role="dialog"],dialog,[aria-modal="true"]'))) return null
  const address = elements[0]?.matches('.browser-session-panel input[type="url"]:not(:disabled)') === true
  // Ctrl+B retains editor formatting. The explicit Ctrl+Shift+S layout key
  // may work in the ordinary composer without reading or changing its draft.
  const composerSidebar = action === 'sidebar' && event.shiftKey && event.code === 'KeyS'
    && isOrdinaryComposerTarget(elements[0] ?? null)
  if (elements.some(element => element.closest('.browser-session-panel,iframe,webview')) && !(action === 'browser_address' && address)) return null
  if (elements.some(element => element.closest('input,textarea,select,[contenteditable],[role="textbox"],[role="combobox"]'))
    && !(action === 'browser_address' && address) && !composerSidebar) return null
  return action
}
