<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as monaco from 'monaco-editor'
import EditorWorker from 'monaco-editor/esm/vs/editor/editor.worker.js?worker'
import CssWorker from 'monaco-editor/esm/vs/language/css/css.worker.js?worker'
import HtmlWorker from 'monaco-editor/esm/vs/language/html/html.worker.js?worker'
import JsonWorker from 'monaco-editor/esm/vs/language/json/json.worker.js?worker'
import TypeScriptWorker from 'monaco-editor/esm/vs/language/typescript/ts.worker.js?worker'
import { listEditorLanguages, resolveEditorLanguage } from '../editorLanguages'
import EditorLanguagePicker from './EditorLanguagePicker.vue'

globalThis.MonacoEnvironment = {
  getWorker(_workerId, label) {
    if (label === 'json') return new JsonWorker()
    if (label === 'css' || label === 'scss' || label === 'less') return new CssWorker()
    if (label === 'html' || label === 'handlebars' || label === 'razor') return new HtmlWorker()
    if (label === 'javascript' || label === 'typescript') return new TypeScriptWorker()
    return new EditorWorker()
  },
}

const props = defineProps<{ modelValue: string; path: string; dark: boolean; readonly?: boolean; asText?: boolean }>()
const editorTheme = (dark: boolean) => dark ? 'vs-dark' : 'vs'
const emit = defineEmits<{ 'update:modelValue': [value: string]; error: [] }>()
const host = ref<HTMLElement>()
const detectedLanguage = ref<string | null>(null)
const languages = listEditorLanguages(monaco.languages.getLanguages())
const mode = ref<string | null>(null)
const language = computed(() => resolveEditorLanguage(mode.value, detectedLanguage.value ?? 'plaintext'))
let instance: monaco.editor.IStandaloneCodeEditor | undefined
let model: monaco.editor.ITextModel | undefined
let change: monaco.IDisposable | undefined

onMounted(() => {
  if (!host.value) return
  try {
    model = monaco.editor.createModel(props.modelValue, props.asText ? 'plaintext' : undefined, monaco.Uri.from({ scheme: 'inmemory', path: '/' + props.path }))
    instance = monaco.editor.create(host.value, {
      model,
      theme: editorTheme(props.dark),
      automaticLayout: true,
      ariaLabel: `文本编辑器：${props.path}`,
      readOnly: props.readonly ?? false,
      minimap: { enabled: false },
      fontSize: 14,
      tabSize: 2,
      scrollBeyondLastLine: false,
      wordWrap: 'off',
      renderLineHighlight: 'all',
      padding: { top: 12, bottom: 12 },
    })
    change = model.onDidChangeContent(() => { if (model) emit('update:modelValue', model.getValue(undefined, true)) })
    detectedLanguage.value = model.getLanguageId()
    instance.focus()
  } catch {
    emit('error')
  }
})

watch(language, id => {
  if (model && id !== model.getLanguageId()) monaco.editor.setModelLanguage(model, id)
})
watch(() => props.dark, dark => { if (instance) monaco.editor.setTheme(editorTheme(dark)) })
watch(() => props.readonly, readOnly => instance?.updateOptions({ readOnly: readOnly ?? false }))
onBeforeUnmount(() => { change?.dispose(); instance?.dispose(); model?.dispose() })
</script>

<template>
  <EditorLanguagePicker v-if="detectedLanguage !== null" v-model="mode" :detected-language="detectedLanguage" :languages="languages" />
  <div ref="host" class="code-editor" />
</template>
