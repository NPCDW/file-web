<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as monaco from 'monaco-editor/esm/vs/editor/editor.api'
import 'monaco-editor/esm/vs/editor/editor.all.js'
import type * as MonacoTypes from 'monaco-editor'
import EditorWorker from 'monaco-editor/esm/vs/editor/editor.worker.js?worker'
import CssWorker from 'monaco-editor/esm/vs/language/css/css.worker.js?worker'
import HtmlWorker from 'monaco-editor/esm/vs/language/html/html.worker.js?worker'
import JsonWorker from 'monaco-editor/esm/vs/language/json/json.worker.js?worker'
import TypeScriptWorker from 'monaco-editor/esm/vs/language/typescript/ts.worker.js?worker'
import { listEditorLanguages, resolveEditorLanguage } from '../editorLanguages'
import { createEditorText } from '../editorLineEndings'
import { monacoLanguageRegistrations } from '../monacoLanguages'
import EditorLanguagePicker from './EditorLanguagePicker.vue'

globalThis.MonacoEnvironment = {
  ...globalThis.MonacoEnvironment,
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
const languages = listEditorLanguages(monacoLanguageRegistrations)
const basicLanguageModules = import.meta.glob('../../node_modules/monaco-editor/esm/vs/basic-languages/*/*.contribution.js')
const languageContributions: Record<string, () => Promise<unknown>> = {
  css: () => import('monaco-editor/esm/vs/language/css/monaco.contribution'),
  scss: () => import('monaco-editor/esm/vs/language/css/monaco.contribution'),
  less: () => import('monaco-editor/esm/vs/language/css/monaco.contribution'),
  html: () => import('monaco-editor/esm/vs/language/html/monaco.contribution'),
  handlebars: () => import('monaco-editor/esm/vs/language/html/monaco.contribution'),
  razor: () => import('monaco-editor/esm/vs/language/html/monaco.contribution'),
  json: () => import('monaco-editor/esm/vs/language/json/monaco.contribution'),
  javascript: () => import('monaco-editor/esm/vs/language/typescript/monaco.contribution'),
  typescript: () => import('monaco-editor/esm/vs/language/typescript/monaco.contribution'),
}
const mode = ref<string | null>(null)
const languageError = ref('')
const language = computed(() => resolveEditorLanguage(mode.value, detectedLanguage.value ?? 'plaintext'))
let instance: MonacoTypes.editor.IStandaloneCodeEditor | undefined
let model: MonacoTypes.editor.ITextModel | undefined
let change: MonacoTypes.IDisposable | undefined
let disposed = false

async function loadLanguage(id: string) {
  if (id === 'plaintext') return
  const service = languageContributions[id]
  const contribution = Object.entries(basicLanguageModules).find(([path]) => path.endsWith('/' + id + '/' + id + '.contribution.js'))?.[1]
  if (contribution) await contribution()
  if (service) await service()
}

function detectLanguage(path: string) {
  const filename = path.split('/').at(-1)?.toLowerCase() ?? ''
  const named = monacoLanguageRegistrations.find(item => ('filenames' in item ? item.filenames : []).some(name => name.toLowerCase() === filename))
  if (named) return named.id
  const extension = monacoLanguageRegistrations
    .flatMap(item => item.extensions.map(value => ({ id: item.id, value: value.toLowerCase() })))
    .filter(item => filename.endsWith(item.value))
    .sort((left, right) => right.value.length - left.value.length)[0]
  return extension?.id ?? 'plaintext'
}

onMounted(async () => {
  const initial = props.asText ? 'plaintext' : detectLanguage(props.path)
  try {
    await loadLanguage(initial)
    if (disposed || !host.value) return
    model = monaco.editor.createModel(props.modelValue, initial, monaco.Uri.from({ scheme: 'inmemory', path: '/' + props.path }))
    const applyChanges = createEditorText(props.modelValue, model.getValueLength(), model.getEOL())
    instance = monaco.editor.create(host.value, {
      model,
      theme: editorTheme(props.dark),
      automaticLayout: true,
      useShadowDOM: true,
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
    change = model.onDidChangeContent(event => {
      emit('update:modelValue', applyChanges(event.changes, event.eol))
    })
    detectedLanguage.value = initial
    instance.focus()
  } catch {
    if (!disposed) emit('error')
  }
})

watch(language, async (id, _, onCleanup) => {
  languageError.value = ''
  const target = model
  if (!target || id === target.getLanguageId()) return
  let cancelled = false
  onCleanup(() => { cancelled = true })
  const current = () => !cancelled && !target.isDisposed() && language.value === id
  try {
    await loadLanguage(id)
    if (current()) monaco.editor.setModelLanguage(target, id)
  } catch {
    if (current()) languageError.value = '语言模式加载失败，请重新选择语言。'
  }
})
watch(() => props.dark, dark => { if (instance) monaco.editor.setTheme(editorTheme(dark)) })
watch(() => props.readonly, readOnly => instance?.updateOptions({ readOnly: readOnly ?? false }))
onBeforeUnmount(() => { disposed = true; change?.dispose(); instance?.dispose(); model?.dispose() })
</script>

<template>
  <EditorLanguagePicker v-if="detectedLanguage !== null" v-model="mode" :detected-language="detectedLanguage" :languages="languages" />
  <p v-if="languageError" class="notice notice-error" role="alert">{{ languageError }}</p>
  <div ref="host" class="code-editor" />
</template>
