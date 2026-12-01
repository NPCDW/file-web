<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as monaco from 'monaco-editor/esm/vs/editor/editor.api.js'
import EditorWorker from 'monaco-editor/esm/vs/editor/editor.worker.js?worker'
import JsonWorker from 'monaco-editor/esm/vs/language/json/json.worker.js?worker'
import 'monaco-editor/esm/vs/editor/contrib/find/browser/findController.js'
import 'monaco-editor/esm/vs/editor/contrib/bracketMatching/browser/bracketMatching.js'
import 'monaco-editor/esm/vs/basic-languages/javascript/javascript.contribution.js'
import 'monaco-editor/esm/vs/basic-languages/typescript/typescript.contribution.js'
import 'monaco-editor/esm/vs/basic-languages/css/css.contribution.js'
import 'monaco-editor/esm/vs/basic-languages/html/html.contribution.js'
import 'monaco-editor/esm/vs/basic-languages/markdown/markdown.contribution.js'
import 'monaco-editor/esm/vs/basic-languages/python/python.contribution.js'
import 'monaco-editor/esm/vs/basic-languages/rust/rust.contribution.js'
import 'monaco-editor/esm/vs/basic-languages/shell/shell.contribution.js'
import 'monaco-editor/esm/vs/basic-languages/yaml/yaml.contribution.js'
import 'monaco-editor/esm/vs/language/json/monaco.contribution.js'

globalThis.MonacoEnvironment = {
  getWorker: (_workerId, label) => label === 'json' ? new JsonWorker() : new EditorWorker(),
}

const props = defineProps<{ modelValue: string; path: string; dark: boolean; readonly?: boolean; asText?: boolean }>()
const editorTheme = (dark: boolean) => dark ? 'vs-dark' : 'vs'
const emit = defineEmits<{ 'update:modelValue': [value: string]; error: [] }>()
const host = ref<HTMLElement>()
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
    instance.focus()
  } catch {
    emit('error')
  }
})

watch(() => props.dark, dark => { if (instance) monaco.editor.setTheme(editorTheme(dark)) })
watch(() => props.readonly, readOnly => instance?.updateOptions({ readOnly: readOnly ?? false }))
onBeforeUnmount(() => { change?.dispose(); instance?.dispose(); model?.dispose() })
</script>

<template><div ref="host" class="code-editor" /></template>
