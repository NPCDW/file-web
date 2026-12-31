<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { ChevronDown, ChevronRight, Folder, FolderOpen, LoaderCircle } from 'lucide-vue-next'
import { api, messageOf } from '../api'
import type { Entry } from '../api'
import { collator, navigationPath } from '../files'

const props = defineProps<{ initialDirectory: string }>()
const value = defineModel<string>({ required: true })
const field = ref<HTMLInputElement>()
const opened = reactive(new Set<string>())
const listings = reactive(new Map<string, { pending: true } | { entries: Entry[]; skippedPaths: number } | { error: string }>())
const controller = new AbortController()
const selected = computed(() => {
  if (!value.value) return null
  try { return navigationPath(value.value) } catch { return null }
})
const rows = computed(() => {
  const result: { path: string; name: string; depth: number }[] = []
  function visit(path: string, name: string, depth: number) {
    result.push({ path, name, depth })
    const list = listings.get(path)
    if (opened.has(path) && list && 'entries' in list) {
      for (const child of list.entries) visit(child.path, child.name, depth + 1)
    }
  }
  visit('', '根目录', 0)
  return result
})

async function readChildren(path: string) {
  const current = listings.get(path)
  if (current && 'entries' in current) return current.entries
  if (current && 'pending' in current) return
  listings.set(path, { pending: true })
  try {
    const { entries, skippedPaths } = await api.listDirectories(path, controller.signal)
    const directories = entries.sort((a, b) => collator.compare(a.name, b.name))
    if (controller.signal.aborted) return
    listings.set(path, { entries: directories, skippedPaths })
    return directories
  } catch (reason) {
    if (!controller.signal.aborted) listings.set(path, { error: messageOf(reason) })
  }
}

function toggle(path: string) {
  if (opened.delete(path)) return
  opened.add(path)
  void readChildren(path)
}

async function reveal(path: string) {
  let parent = ''
  for (const name of [...(path ? path.split('/') : []), '']) {
    opened.add(parent)
    const entries = await readChildren(parent)
    if (!name || !opened.has(parent)) return
    const child = entries?.find(entry => entry.name === name)
    if (!child) return
    parent = child.path
  }
}

onMounted(() => {
  field.value?.focus()
  void reveal(props.initialDirectory)
})
onBeforeUnmount(() => controller.abort())
</script>

<template>
  <label for="transfer-directory">目标目录</label>
  <input id="transfer-directory" ref="field" v-model="value" placeholder="例如：/归档，根目录请输入 /" aria-describedby="transfer-directory-hint" autocomplete="off" autocapitalize="off" spellcheck="false" />
  <p id="transfer-directory-hint" class="form-hint">点击目录名填写路径，也可以直接输入。目标目录必须已存在。</p>
  <ul class="directory-picker" aria-label="可选目录">
    <li v-for="row in rows" :key="row.path" :style="{ '--directory-depth': Math.min(row.depth, 14) }">
      <div class="directory-row" :class="{ 'directory-selected': row.path === selected }">
        <button type="button" class="icon-button directory-toggle" :aria-expanded="opened.has(row.path)" :aria-label="`${opened.has(row.path) ? '收起' : '展开'} /${row.path}`" @click="toggle(row.path)">
          <ChevronDown v-if="opened.has(row.path)" :size="15" aria-hidden="true" /><ChevronRight v-else :size="15" aria-hidden="true" />
        </button>
        <button type="button" class="directory-name" :aria-pressed="row.path === selected" :title="`/${row.path}`" @click="value = '/' + row.path">
          <component :is="opened.has(row.path) ? FolderOpen : Folder" :size="16" aria-hidden="true" /> <span>{{ row.path ? row.name : '根目录 /' }}</span>
        </button>
      </div>
      <template v-if="opened.has(row.path)">
        <template v-for="list in [listings.get(row.path)]" :key="row.path">
          <p v-if="list && 'pending' in list" class="directory-status" role="status"><LoaderCircle :size="15" class="spin" />正在读取…</p>
          <div v-else-if="list && 'error' in list" class="directory-status"><span role="alert">{{ list.error }}</span><button type="button" class="button button-white" @click="readChildren(row.path)">重试</button></div>
          <p v-else-if="list && 'entries' in list && list.skippedPaths" class="directory-status">{{ list.skippedPaths }} 项因路径超限或名称不受支持而无法显示。</p>
          <p v-else-if="list && 'entries' in list && !list.entries.length" class="directory-status">没有子目录</p>
        </template>
      </template>
    </li>
  </ul>
</template>

<style scoped>
.directory-picker { max-height: min(36vh, 235px); overflow: auto; padding: 4px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface-soft); list-style: none; }
.directory-row, .directory-status { margin-left: calc(var(--directory-depth) * clamp(8px, 2vw, 15px)); }
.directory-row { display: flex; align-items: stretch; min-height: 34px; border-radius: 7px; }
.directory-selected { background: var(--accent-soft); color: var(--accent-strong); }
.directory-toggle { flex: none; align-self: center; width: 29px; height: 29px; }
.directory-name { display: flex; align-items: center; gap: 7px; flex: 1; min-width: 0; padding: 3px 6px; border: 0; border-radius: 7px; color: inherit; background: transparent; text-align: left; }
.directory-name:hover { background: var(--surface-hover); }
.directory-name svg, .directory-status svg { flex: none; }
.directory-name span { overflow-wrap: anywhere; }
.directory-status { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; padding: 3px 6px 3px 35px; color: var(--muted); font-size: 12px; overflow-wrap: anywhere; }
.directory-status .button { min-height: 27px; padding: 2px 8px; }
</style>
