<script setup lang="ts">
import { ArrowRight, Copy, Download, Ellipsis, Eye, FileArchive, Info, Pencil, Trash2 } from 'lucide-vue-next'
import { ref, watch } from 'vue'
import type { Entry } from '../api'
import type { OpenIntent } from '../files'
import type { Operation } from '../useWorkspace'

defineProps<{ entry: Entry; expanded: boolean; previewable: boolean; editable: boolean; downloading: boolean; archiveDisabled: boolean }>()
const emit = defineEmits<{
  toggle: [event: MouseEvent]; open: [intent: OpenIntent]; details: []; operation: [mode: Operation]; download: []; archive: []; remove: []
}>()
const anchor = ref<HTMLElement>()
const rowMenu = ref<HTMLElement>()
const menuGap = 6
const viewportMargin = 8

watch(rowMenu, (menu, _, onCleanup) => {
  const buttonContainer = anchor.value
  if (!menu || !buttonContainer) return

  const viewport = window.visualViewport
  const offset = `calc(100% + ${menuGap}px)`
  const updatePosition = () => {
    const { top, bottom } = buttonContainer.getBoundingClientRect()
    const viewportTop = viewport?.offsetTop ?? 0
    const viewportBottom = viewportTop + (viewport?.height ?? document.documentElement.clientHeight)
    const above = top - viewportTop - menuGap - viewportMargin
    const below = viewportBottom - bottom - menuGap - viewportMargin
    // Include items that are already scrolling inside the menu and add back its border.
    const height = menu.scrollHeight + menu.offsetHeight - menu.clientHeight
    const opensUp = height > below && above > below
    menu.style.top = opensUp ? 'auto' : offset
    menu.style.bottom = opensUp ? offset : 'auto'
    menu.style.maxHeight = `${Math.max(0, opensUp ? above : below)}px`
  }

  updatePosition()
  const observer = new ResizeObserver(updatePosition)
  observer.observe(buttonContainer)
  observer.observe(menu)
  window.addEventListener('resize', updatePosition)
  window.addEventListener('scroll', updatePosition, { passive: true })
  viewport?.addEventListener('resize', updatePosition)
  viewport?.addEventListener('scroll', updatePosition)
  onCleanup(() => {
    observer.disconnect()
    window.removeEventListener('resize', updatePosition)
    window.removeEventListener('scroll', updatePosition)
    viewport?.removeEventListener('resize', updatePosition)
    viewport?.removeEventListener('scroll', updatePosition)
  })
}, { flush: 'post' })
</script>

<template>
  <div class="row-actions">
    <div ref="anchor" class="menu-anchor" @click.stop>
      <button type="button" class="icon-button" title="更多操作" :aria-label="`更多操作：${entry.name}`" :aria-expanded="expanded" @click="emit('toggle', $event)"><Ellipsis :size="20" /></button>
      <div v-if="expanded" ref="rowMenu" class="action-menu row-menu" role="group" :aria-label="`${entry.name} 的操作`">
        <button v-if="previewable" type="button" @click="emit('open', 'preview')"><Eye :size="16" />预览</button>
        <button v-if="editable" type="button" @click="emit('open', 'edit')"><Pencil :size="16" />编辑文本</button>
        <button type="button" @click="emit('details')"><Info :size="16" />详细信息</button>
        <button type="button" @click="emit('operation', 'rename')"><Pencil :size="16" />重命名</button>
        <button type="button" @click="emit('operation', 'move')"><ArrowRight :size="16" />移动</button>
        <button type="button" @click="emit('operation', 'copy')"><Copy :size="16" />复制</button>
        <button v-if="entry.kind === 'file'" type="button" :disabled="downloading" @click="emit('download')"><Download :size="16" />下载</button>
        <button v-else-if="entry.kind === 'directory'" type="button" :disabled="archiveDisabled" @click="emit('archive')"><FileArchive :size="16" />打包下载</button>
        <div class="menu-divider"></div><button type="button" class="menu-danger" @click="emit('remove')"><Trash2 :size="16" />删除</button>
      </div>
    </div>
  </div>
</template>
