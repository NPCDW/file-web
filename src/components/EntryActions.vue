<script setup lang="ts">
import { ArrowRight, Copy, Download, Ellipsis, Eye, FileArchive, Info, Pencil, Trash2 } from 'lucide-vue-next'
import type { Entry } from '../api'
import { canCopy } from '../files'
import type { OpenIntent } from '../files'
import type { Operation } from '../useWorkspace'

defineProps<{ entry: Entry; expanded: boolean; previewable: boolean; editable: boolean; downloading: boolean; archiveDisabled: boolean }>()
const emit = defineEmits<{
  toggle: [event: MouseEvent]; open: [intent: OpenIntent]; details: []; operation: [mode: Operation]; download: []; archive: []; remove: []
}>()
</script>

<template>
  <div class="row-actions">
    <button v-if="editable" type="button" class="icon-button row-edit" title="编辑文本" :aria-label="`编辑文本：${entry.name}`" @click="emit('open', 'edit')"><Pencil :size="16" /></button>
    <div class="menu-anchor" @click.stop>
      <button type="button" class="icon-button" title="更多操作" :aria-label="`更多操作：${entry.name}`" :aria-expanded="expanded" @click="emit('toggle', $event)"><Ellipsis :size="20" /></button>
      <div v-if="expanded" class="action-menu row-menu" role="group" :aria-label="`${entry.name} 的操作`">
        <button v-if="previewable" type="button" @click="emit('open', 'preview')"><Eye :size="16" />预览</button>
        <button v-if="editable" type="button" @click="emit('open', 'edit')"><Pencil :size="16" />编辑文本</button>
        <button type="button" @click="emit('details')"><Info :size="16" />详细信息</button>
        <button type="button" @click="emit('operation', 'rename')"><Pencil :size="16" />重命名</button>
        <button type="button" @click="emit('operation', 'move')"><ArrowRight :size="16" />移动</button>
        <button v-if="canCopy(entry)" type="button" @click="emit('operation', 'copy')"><Copy :size="16" />复制</button>
        <button v-if="entry.kind === 'file'" type="button" :disabled="downloading" @click="emit('download')"><Download :size="16" />下载</button>
        <button v-else-if="entry.kind === 'directory'" type="button" :disabled="archiveDisabled" @click="emit('archive')"><FileArchive :size="16" />打包下载</button>
        <div class="menu-divider"></div><button type="button" class="menu-danger" @click="emit('remove')"><Trash2 :size="16" />删除</button>
      </div>
    </div>
  </div>
</template>
