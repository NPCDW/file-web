<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { Maximize, Minimize, X } from 'lucide-vue-next'
import type { Entry } from '../api'
import FileIcon from './FileIcon.vue'

withDefaults(defineProps<{
  title: string; subtitle?: string; entry?: Entry; wide?: boolean; busy?: boolean; fullscreenable?: boolean; fullscreen?: boolean
}>(), {
  subtitle: '', wide: false, busy: false, fullscreenable: false, fullscreen: false,
})
const emit = defineEmits<{ close: []; toggleFullscreen: [] }>()
const frame = ref<HTMLDialogElement>()
let trigger: HTMLElement | null = null
let backdropPress = false
function beginPress(event: PointerEvent) { backdropPress = event.target === event.currentTarget }
function closeIfBackdrop(event: MouseEvent) {
  if (backdropPress && event.target === event.currentTarget) emit('close')
  backdropPress = false
}
onMounted(() => {
  trigger = document.activeElement instanceof HTMLElement ? document.activeElement : null
  frame.value?.showModal()
})
onBeforeUnmount(() => {
  frame.value?.close()
  if (trigger?.isConnected) trigger.focus({ preventScroll: true })
})
</script>

<template>
  <dialog
    ref="frame" class="dialog" :class="{ 'dialog-wide': wide, 'dialog-fullscreen': fullscreenable && fullscreen }" aria-labelledby="dialog-title"
    @cancel.prevent="emit('close')"
    @pointerdown="beginPress"
    @click="closeIfBackdrop"
  >
    <div class="dialog-inner">
      <header class="dialog-header">
        <FileIcon v-if="entry" :entry="entry" />
        <div class="dialog-heading">
          <h2 id="dialog-title">{{ title }}</h2>
          <p v-if="subtitle">{{ subtitle }}</p>
        </div>
        <button
          v-if="fullscreenable" type="button" class="icon-button dialog-fullscreen-toggle"
          :aria-label="fullscreen ? '退出全屏' : '进入全屏'" :title="fullscreen ? '退出全屏' : '进入全屏'"
          @click="emit('toggleFullscreen')"
        >
          <Minimize v-if="fullscreen" :size="18" aria-hidden="true" />
          <Maximize v-else :size="18" aria-hidden="true" />
        </button>
        <button type="button" class="icon-button dialog-close" aria-label="关闭对话框" title="关闭" :disabled="busy" @click="emit('close')"><X :size="20" /></button>
      </header>
      <div class="dialog-body"><slot /></div>
      <footer v-if="$slots.footer" class="dialog-footer"><slot name="footer" /></footer>
    </div>
  </dialog>
</template>

<style scoped>
.dialog-fullscreen-toggle { margin-left: auto; align-self: flex-start; }
.dialog-fullscreen-toggle + .dialog-close { margin-left: 0; }

.dialog-fullscreen {
  position: fixed; inset: 0; margin: 0;
  width: 100%; max-width: none;
  height: 100vh; height: 100dvh; max-height: none;
  overflow: auto; border: 0; border-radius: 0; box-shadow: none;
}
.dialog-fullscreen .dialog-inner {
  display: flex; flex-direction: column; height: 100%;
}
.dialog-fullscreen .dialog-header,
.dialog-fullscreen .dialog-footer { flex: none; }
.dialog-fullscreen .dialog-body {
  display: flex; flex-direction: column; flex: 1; min-height: 7rem; overflow: auto;
}
.dialog-fullscreen .dialog-body > :deep(.text-preview),
.dialog-fullscreen .dialog-body > :deep(.code-editor),
.dialog-fullscreen .dialog-body > :deep(.image-preview),
.dialog-fullscreen .dialog-body > :deep(.video-preview),
.dialog-fullscreen .dialog-body > :deep(.audio-preview) {
  flex: 1 0 5rem; min-height: 0; max-height: none;
}
.dialog-fullscreen .dialog-body > :deep(.code-editor) { height: auto; }
.dialog-fullscreen .dialog-body > :deep(.image-preview) { grid-template: minmax(0, 1fr) / minmax(0, 1fr); }
.dialog-fullscreen .dialog-body > :deep(.image-preview img) { width: 100%; height: 100%; max-height: none; }
.dialog-fullscreen .dialog-body > :deep(.video-preview) { object-fit: contain; }
</style>
