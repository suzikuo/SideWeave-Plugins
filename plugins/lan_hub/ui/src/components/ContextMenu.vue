<script setup lang="ts">
import { nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { closeContextMenu, contextMenuState, type ContextMenuItem } from '../contextMenu'
import HubIcon from './HubIcon.vue'

const menuRef = ref<HTMLElement | null>(null)
const pos = ref({ left: 0, top: 0 })

async function updatePosition() {
  if (!contextMenuState.open) return
  pos.value = { left: contextMenuState.x, top: contextMenuState.y }
  await nextTick()
  const el = menuRef.value
  if (!el) return
  const rect = el.getBoundingClientRect()
  const vw = window.innerWidth
  const vh = window.innerHeight
  const pad = 8
  let left = contextMenuState.x
  let top = contextMenuState.y
  if (left + rect.width + pad > vw) left = Math.max(pad, vw - rect.width - pad)
  if (top + rect.height + pad > vh) top = Math.max(pad, vh - rect.height - pad)
  pos.value = { left, top }
}

watch(
  () => [contextMenuState.open, contextMenuState.x, contextMenuState.y, contextMenuState.items.length],
  () => {
    void updatePosition()
  },
)

function handleSelect(item: ContextMenuItem) {
  if (item.disabled || item.divider) return
  closeContextMenu()
  void item.action?.()
}

function handleGlobalDown(e: MouseEvent) {
  if (!contextMenuState.open) return
  if (menuRef.value && menuRef.value.contains(e.target as Node)) return
  closeContextMenu()
}

function handleKeyDown(e: KeyboardEvent) {
  if ((e.key === 'Escape' || e.key === 'Esc') && contextMenuState.open) {
    closeContextMenu()
    e.preventDefault()
    e.stopImmediatePropagation()
  }
}

onMounted(() => {
  window.addEventListener('mousedown', handleGlobalDown, true)
  window.addEventListener('keydown', handleKeyDown, true)
  window.addEventListener('blur', closeContextMenu)
  window.addEventListener('resize', closeContextMenu)
})

onUnmounted(() => {
  window.removeEventListener('mousedown', handleGlobalDown, true)
  window.removeEventListener('keydown', handleKeyDown, true)
  window.removeEventListener('blur', closeContextMenu)
  window.removeEventListener('resize', closeContextMenu)
})
</script>

<template>
  <Teleport to="body">
    <div
      v-if="contextMenuState.open"
      ref="menuRef"
      class="ctx-menu"
      :style="{ left: `${pos.left}px`, top: `${pos.top}px` }"
      @contextmenu.prevent
    >
      <template v-for="item in contextMenuState.items" :key="item.id">
        <div v-if="item.divider" class="ctx-divider" />
        <button
          v-else
          type="button"
          class="ctx-item"
          :class="{ danger: item.danger, disabled: item.disabled }"
          :disabled="item.disabled"
          @click="handleSelect(item)"
        >
          <span class="ctx-icon">
            <HubIcon v-if="item.icon" :name="item.icon" :size="14" />
          </span>
          <span class="ctx-label">{{ item.label }}</span>
        </button>
      </template>
    </div>
  </Teleport>
</template>

<style scoped>
.ctx-menu {
  position: fixed;
  z-index: 120;
  min-width: 158px;
  max-width: 240px;
  padding: 4px;
  border-radius: 9px;
  border: 1px solid var(--border-strong, var(--border));
  background: var(--surface);
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.36);
  display: flex;
  flex-direction: column;
  gap: 1px;
  user-select: none;
}
.ctx-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 6px 9px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--text);
  font-size: 12.5px;
  text-align: left;
  cursor: pointer;
}
.ctx-item:hover:not(:disabled) {
  background: var(--surface-container, var(--surface-subtle));
}
.ctx-item.danger {
  color: var(--danger);
}
.ctx-item.danger:hover:not(:disabled) {
  background: rgba(239, 68, 68, 0.14);
}
.ctx-item.disabled {
  opacity: 0.42;
  cursor: not-allowed;
}
.ctx-icon {
  width: 15px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  opacity: 0.85;
}
.ctx-label {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ctx-divider {
  height: 1px;
  margin: 4px 6px;
  background: var(--border);
}
</style>
