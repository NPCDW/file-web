<script setup lang="ts">
import { nextTick, ref, watch } from 'vue'
import { ChevronRight, CornerDownLeft, Home, LogOut, Pencil, Settings } from 'lucide-vue-next'
import BrandMark from './BrandMark.vue'

const { showSettings, crumbs = [], path, dropTarget } = defineProps<{
  showSettings?: boolean
  crumbs?: { name: string; path: string }[]
  path?: string
  dropTarget?: string
  logoutBusy: boolean
}>()
const emit = defineEmits<{
  browse: [path: string]; navigate: [path: string]; settings: [open: boolean]; logout: []
  dragover: [event: DragEvent, path: string]
  dragleave: [event: DragEvent, path: string]
  drop: [event: DragEvent, path: string]
}>()

const editing = ref(false)
const draft = ref('')
const pathField = ref<HTMLInputElement>()
const editButton = ref<HTMLButtonElement>()

async function startEditing() {
  if (path === undefined) return
  draft.value = '/' + path
  editing.value = true
  await nextTick()
  pathField.value?.focus()
}

async function stopEditing(restoreFocus = false) {
  if (!editing.value) return
  editing.value = false
  if (restoreFocus) {
    await nextTick()
    editButton.value?.focus({ preventScroll: true })
  }
}

function editorFocusOut(event: FocusEvent) {
  const form = event.currentTarget as HTMLFormElement
  if (event.relatedTarget instanceof Node && form.contains(event.relatedTarget)) return
  void stopEditing()
}

function cancelEdit(event: KeyboardEvent) {
  if (event.isComposing) return
  event.preventDefault()
  void stopEditing(true)
}

function submitPath() {
  if (!editing.value) return
  void stopEditing(true)
  emit('navigate', draft.value)
}

watch(() => path, () => { void stopEditing() })
</script>

<template>
  <header class="topbar">
    <div class="topbar-left">
      <BrandMark class="mobile-brand" />
      <form v-if="editing" class="path-editor" @submit.prevent="submitPath" @focusout="editorFocusOut" @keydown.esc="cancelEdit">
        <input ref="pathField" v-model="draft" type="text" aria-label="目录路径" autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="go" />
        <button type="submit" class="icon-button" title="前往路径" aria-label="前往路径" @pointerdown.prevent><CornerDownLeft :size="17" aria-hidden="true" /></button>
      </form>
      <nav v-else aria-label="当前位置" class="breadcrumb">
        <ol>
          <li><button v-if="showSettings || crumbs.length" type="button" class="crumb-button" :class="{ 'entry-drop-target': dropTarget === '' }" @dragover="emit('dragover', $event, '')" @dragleave="emit('dragleave', $event, '')" @drop="emit('drop', $event, '')" @click="showSettings ? emit('settings', false) : emit('browse', '')"><Home :size="15" aria-hidden="true" />我的文件</button><span v-else aria-current="page"><Home :size="15" aria-hidden="true" />我的文件</span></li>
          <li v-if="showSettings"><ChevronRight :size="14" class="crumb-separator" aria-hidden="true" /><span aria-current="page">设置</span></li>
          <li v-for="(crumb, index) in crumbs" :key="crumb.path"><ChevronRight :size="14" class="crumb-separator" aria-hidden="true" />
            <button v-if="index < crumbs.length - 1" type="button" class="crumb-button" :class="{ 'entry-drop-target': dropTarget === crumb.path }" :title="crumb.name" @dragover="emit('dragover', $event, crumb.path)" @dragleave="emit('dragleave', $event, crumb.path)" @drop="emit('drop', $event, crumb.path)" @click="emit('browse', crumb.path)">{{ crumb.name }}</button>
            <span v-else aria-current="page" :title="crumb.name">{{ crumb.name }}</span>
          </li>
        </ol>
      </nav>
      <button v-if="path !== undefined && !editing" ref="editButton" type="button" class="icon-button" title="编辑路径" aria-label="编辑路径" @click="startEditing"><Pencil :size="17" aria-hidden="true" /></button>
    </div>
    <button type="button" class="icon-button mobile-settings" title="设置" aria-label="设置" :aria-pressed="Boolean(showSettings)" @click="emit('settings', !showSettings)"><Settings :size="18" /></button>
    <button type="button" class="icon-button mobile-logout" title="退出登录" aria-label="退出登录" :disabled="logoutBusy" @click="emit('logout')"><LogOut :size="18" /></button>
  </header>
</template>
