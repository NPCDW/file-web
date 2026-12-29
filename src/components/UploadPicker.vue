<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue'
import { FolderUp, LoaderCircle, Upload } from 'lucide-vue-next'
import { messageOf } from '../api'
import { readUploadDrop } from '../uploadSelection'
import type { FolderFiles, UploadMode } from '../uploadSelection'

const props = defineProps<{ mode: UploadMode }>()
const emit = defineEmits<{ select: [files: FolderFiles] }>()
const input = ref<HTMLInputElement>()
const reading = ref(false)
const error = ref('')
const dragDepth = ref(0)
const folder = computed(() => props.mode === 'folder')
const pickerSupported = computed(() => !folder.value || !!input.value && 'webkitdirectory' in input.value)
let active = true

function chooseFiles() {
  if (reading.value) return
  error.value = ''
  if (!pickerSupported.value) {
    error.value = '当前浏览器不支持文件夹选择，请尝试拖入文件夹或更换浏览器。'
    return
  }
  input.value?.click()
}

function fileSelection(event: Event) {
  const field = event.target as HTMLInputElement
  const files = Array.from(field.files ?? [])
  field.value = ''
  if (files.length && !reading.value) emit('select', files)
}

function dragOver(event: DragEvent) {
  if (event.dataTransfer) event.dataTransfer.dropEffect = reading.value ? 'none' : 'copy'
}

async function dropFiles(event: DragEvent) {
  dragDepth.value = 0
  if (reading.value || !event.dataTransfer) return
  error.value = ''
  reading.value = true
  try {
    const files = await readUploadDrop(event.dataTransfer, props.mode)
    if (active) emit('select', files)
  } catch (reason) {
    if (active) error.value = messageOf(reason)
  } finally {
    if (active) reading.value = false
  }
}

onBeforeUnmount(() => { active = false })
</script>

<template>
  <div class="upload-picker" @dragover.prevent @drop.prevent>
    <input ref="input" hidden type="file" :multiple="!folder" :webkitdirectory="folder ? '' : undefined" @change="fileSelection" />
    <button
      type="button" class="upload-dropzone" :class="{ 'upload-dragging': dragDepth > 0 }" :disabled="reading"
      :aria-busy="reading" aria-describedby="upload-picker-hint"
      @click="chooseFiles" @dragenter.prevent.stop="dragDepth++" @dragover.prevent.stop="dragOver"
      @dragleave.prevent.stop="dragDepth = Math.max(0, dragDepth - 1)" @drop.prevent.stop="dropFiles"
    >
      <LoaderCircle v-if="reading" :size="32" class="spin" aria-hidden="true" />
      <FolderUp v-else-if="folder" :size="32" aria-hidden="true" />
      <Upload v-else :size="32" aria-hidden="true" />
      <strong>{{ reading ? '正在读取拖入的项目…' : folder ? '将文件夹拖到此处' : '将文件拖到此处' }}</strong>
      <span>{{ folder ? '或点击选择文件夹' : '或点击选择文件，支持多选' }}</span>
    </button>
    <p id="upload-picker-hint" class="form-hint">{{ folder ? '每次上传一个文件夹，保留子目录结构。浏览器未提供的空目录需手动新建。' : '拖入或选择文件后立即开始上传。' }}</p>
    <p v-if="error" class="notice notice-error" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.upload-picker { display: grid; gap: 10px; }
.upload-dropzone {
  display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px;
  width: 100%; min-height: 210px; padding: 28px 16px; border: 2px dashed var(--strong-line); border-radius: 12px;
  background: var(--surface-soft); text-align: center;
}
.upload-dropzone svg { color: var(--accent); }
.upload-dropzone strong { font-size: 16px; }
.upload-dropzone span { color: var(--muted); font-size: 13px; }
.upload-dropzone:not(:disabled):hover, .upload-dropzone.upload-dragging { border-color: var(--accent); background: var(--accent-soft); }
.upload-dropzone:focus-visible { outline: 2px solid var(--focus); outline-offset: 3px; }
</style>
