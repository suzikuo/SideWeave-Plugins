import { reactive } from 'vue'

export interface ContextMenuItem {
  id: string
  label: string
  icon?:
    | 'copy'
    | 'trash'
    | 'edit'
    | 'folder-open'
    | 'qr'
    | 'key'
    | 'logout'
    | 'paperclip'
    | 'plus'
    | 'lock'
    | 'power'
    | 'scissors'
    | 'clipboard'
    | 'check'
    | 'eye-off'
    | 'shield'
    | 'settings'
    | 'refresh'
  danger?: boolean
  disabled?: boolean
  divider?: boolean
  action?: () => void | Promise<void>
}

export const contextMenuState = reactive<{
  open: boolean
  x: number
  y: number
  items: ContextMenuItem[]
}>({
  open: false,
  x: 0,
  y: 0,
  items: [],
})

export function showContextMenu(event: MouseEvent, items: ContextMenuItem[]) {
  event.preventDefault()
  event.stopPropagation()
  const filtered = items.filter(Boolean)
  if (!filtered.length) {
    closeContextMenu()
    return
  }
  contextMenuState.x = event.clientX
  contextMenuState.y = event.clientY
  contextMenuState.items = filtered
  contextMenuState.open = true
}

export function closeContextMenu() {
  contextMenuState.open = false
}

export function showTextEditContextMenu(
  event: MouseEvent,
  el: HTMLInputElement | HTMLTextAreaElement,
) {
  const hasSelection = (el.selectionStart ?? 0) !== (el.selectionEnd ?? 0)
  const isReadonly = el.readOnly || el.disabled
  const selectedText = hasSelection
    ? el.value.slice(el.selectionStart ?? 0, el.selectionEnd ?? 0)
    : ''

  showContextMenu(event, [
    {
      id: 'cut',
      label: '剪切',
      icon: 'scissors',
      disabled: !hasSelection || isReadonly,
      action: async () => {
        if (!selectedText) return
        try {
          await navigator.clipboard.writeText(selectedText)
        } catch {
          document.execCommand('cut')
          return
        }
        const start = el.selectionStart ?? 0
        const end = el.selectionEnd ?? 0
        el.value = el.value.slice(0, start) + el.value.slice(end)
        el.setSelectionRange(start, start)
        el.dispatchEvent(new Event('input', { bubbles: true }))
      },
    },
    {
      id: 'copy',
      label: '复制',
      icon: 'copy',
      disabled: !hasSelection,
      action: async () => {
        if (!selectedText) return
        try {
          await navigator.clipboard.writeText(selectedText)
        } catch {
          document.execCommand('copy')
        }
      },
    },
    {
      id: 'paste',
      label: '粘贴',
      icon: 'clipboard',
      disabled: isReadonly,
      action: async () => {
        try {
          const text = await navigator.clipboard.readText()
          if (text) {
            const start = el.selectionStart ?? el.value.length
            const end = el.selectionEnd ?? el.value.length
            el.value = el.value.slice(0, start) + text + el.value.slice(end)
            const nextPos = start + text.length
            el.setSelectionRange(nextPos, nextPos)
            el.dispatchEvent(new Event('input', { bubbles: true }))
          }
        } catch {
          document.execCommand('paste')
        }
      },
    },
    { id: 'div', label: '', divider: true },
    {
      id: 'select-all',
      label: '全选',
      icon: 'check',
      disabled: !el.value.length,
      action: () => {
        el.focus()
        el.select()
      },
    },
  ])
}
