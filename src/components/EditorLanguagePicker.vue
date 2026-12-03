<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from 'vue'
import { Check, ChevronDown, Search } from 'lucide-vue-next'
import { searchEditorLanguages } from '../editorLanguages'
import type { EditorLanguage } from '../editorLanguages'

const props = defineProps<{ detectedLanguage: string; languages: readonly EditorLanguage[] }>()
const mode = defineModel<string | null>({ required: true })
const id = useId()
const open = ref(false)
const query = ref('')
const highlighted = ref(0)
const trigger = ref<HTMLButtonElement>()
const field = ref<HTMLInputElement>()
const list = ref<HTMLElement>()
const auto = computed<EditorLanguage>(() => {
  const label = props.languages.find(item => item.id === props.detectedLanguage)?.label ?? props.detectedLanguage
  return { id: null, label: `自动（${label}）`, terms: ['自动', 'auto'] }
})
const currentLabel = computed(() => mode.value === null ? auto.value.label
  : props.languages.find(item => item.id === mode.value)?.label ?? mode.value)
const matches = computed(() => searchEditorLanguages([auto.value, ...props.languages], query.value))
const optionId = (index: number) => `${id}-option-${index}`

async function show() {
  query.value = ''
  highlighted.value = 0
  open.value = true
  await nextTick()
  field.value?.focus()
}

function close(restoreFocus = false) {
  open.value = false
  if (restoreFocus) trigger.value?.focus({ preventScroll: true })
}

function focusOut(event: FocusEvent) {
  const picker = event.currentTarget as HTMLElement
  if (!(event.relatedTarget instanceof Node) || !picker.contains(event.relatedTarget)) close()
}

function choose(item: EditorLanguage) {
  mode.value = item.id
  close(true)
}

function keydown(event: KeyboardEvent) {
  if (event.isComposing) return
  if (open.value && event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    close(true)
    return
  }
  const delta = event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : 0
  if (!open.value && delta) {
    event.preventDefault()
    void show()
  } else if (event.target === field.value) {
    if (delta) {
      event.preventDefault()
      if (matches.value.length) highlighted.value = (highlighted.value + delta + matches.value.length) % matches.value.length
    } else if (event.key === 'Enter') {
      event.preventDefault()
      const item = matches.value[highlighted.value]
      if (item) choose(item)
    }
  }
}

watch(query, () => { highlighted.value = 0 })
watch([highlighted, matches], () => {
  if (open.value) list.value?.children.item(highlighted.value)?.scrollIntoView({ block: 'nearest' })
}, { flush: 'post' })
</script>

<template>
  <div class="editor-language-picker" @focusout="focusOut" @keydown="keydown">
    <span :id="`${id}-label`" class="language-label">语言模式</span>
    <button ref="trigger" type="button" class="button button-white language-trigger" :aria-labelledby="`${id}-label ${id}-value`" aria-haspopup="listbox" :aria-expanded="open" :aria-controls="open ? `${id}-list` : undefined" @mousedown="open && $event.preventDefault()" @click="open ? close(true) : show()">
      <span :id="`${id}-value`">{{ currentLabel }}</span><ChevronDown :size="15" aria-hidden="true" />
    </button>
    <div v-if="open" class="language-popup">
      <label class="language-search">
        <Search :size="16" aria-hidden="true" />
        <input ref="field" v-model="query" type="text" role="combobox" aria-label="搜索语言" aria-autocomplete="list" aria-expanded="true" :aria-controls="`${id}-list`" :aria-activedescendant="matches[highlighted] ? optionId(highlighted) : undefined" placeholder="搜索语言、别名或后缀" autocomplete="off" autocapitalize="off" spellcheck="false" />
      </label>
      <ul :id="`${id}-list`" ref="list" class="language-options" role="listbox" tabindex="-1" :aria-labelledby="`${id}-label`">
        <li v-for="(item, index) in matches" :id="optionId(index)" :key="item.id ?? ''" role="option" :aria-selected="item.id === mode" :class="{ 'language-highlight': index === highlighted }" @mousedown.prevent @click="choose(item)">
          {{ item.label }}<Check v-if="item.id === mode" :size="15" aria-hidden="true" />
        </li>
      </ul>
      <p v-if="!matches.length" class="language-empty form-hint" role="status">没有匹配的语言。</p>
    </div>
  </div>
</template>

<style scoped>
.editor-language-picker { position: relative; display: flex; align-items: center; gap: 8px; min-width: 0; }
.language-label { flex: none; font-weight: 650; }
.language-trigger { min-width: 0; max-width: 100%; min-height: 34px; padding: 4px 10px; font-size: 13px; }
.language-trigger span { overflow: hidden; text-overflow: ellipsis; }
.language-popup { position: absolute; inset-inline-start: 0; top: calc(100% + 5px); z-index: 6; width: min(100%, 340px); padding: 5px; border: 1px solid var(--strong-line); border-radius: 11px; background: var(--surface); box-shadow: var(--overlay-shadow); }
.language-search { display: flex; align-items: center; gap: 7px; padding: 0 8px; color: var(--muted); border: 1px solid var(--line); border-radius: 7px; background: var(--surface-soft); }
.language-search svg { flex: none; }
.language-search input { width: 100%; min-width: 0; min-height: 34px; padding: 4px 0; border: 0; color: var(--ink); background: transparent; }
.language-search:focus-within { outline: 2px solid var(--focus); }
.language-search input:focus-visible { outline: none; }
.language-options { list-style: none; padding: 0; max-height: min(35vh, 260px); overflow: auto; }
.language-options:not(:empty) { margin-top: 5px; }
.language-options li { display: flex; align-items: center; justify-content: space-between; gap: 7px; min-height: 31px; padding: 3px 8px; border-radius: 7px; cursor: pointer; overflow-wrap: anywhere; }
.language-options li svg { flex: none; }
.language-options li:hover, .language-options .language-highlight { color: var(--accent-strong); background: var(--accent-soft); }
.language-empty { padding: 7px 8px 3px; }
</style>
