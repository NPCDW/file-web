<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { ChevronDown, ChevronRight, Folder, FolderOpen, LoaderCircle } from 'lucide-vue-next'
import { api, ApiError, messageOf } from '../api'
import type { Entry } from '../api'
import { navigationPath } from '../files'
import { calculateRowWindow } from '../virtualList'

type DirectoryListing = { entries: Entry[]; nextCursor: string | null; skippedPaths: number; pending: boolean; loaded: boolean; expired: boolean; error: string }
type TreeRow =
  | { kind: 'directory'; path: string; name: string; depth: number }
  | { kind: 'more' | 'retry' | 'loading' | 'warning' | 'empty'; path: string; depth: number }

const props = defineProps<{ initialDirectory: string }>()
const value = defineModel<string>({ required: true })
const field = ref<HTMLInputElement>()
const tree = ref<HTMLElement>()
const scrollTop = ref(0)
const viewportHeight = ref(220)
const opened = reactive(new Set<string>())
const listings = reactive(new Map<string, DirectoryListing>())
const requests = new Map<string, AbortController>()
const rowHeight = 36
let revealVersion = 0
let observer: ResizeObserver | undefined
const selected = computed(() => {
  if (!value.value) return null
  try { return navigationPath(value.value) } catch { return null }
})
const rows = computed<TreeRow[]>(() => {
  const result: TreeRow[] = []
  function visit(path: string, name: string, depth: number) {
    result.push({ kind: 'directory', path, name, depth })
    if (!opened.has(path)) return
    const list = listings.get(path)
    if (!list) return
    for (const child of list.entries) visit(child.path, child.name, depth + 1)
    if (list.pending) result.push({ kind: 'loading', path, depth: depth + 1 })
    else if (list.error) result.push({ kind: 'retry', path, depth: depth + 1 })
    else if (list.nextCursor) result.push({ kind: 'more', path, depth: depth + 1 })
    else if (!list.entries.length && !list.skippedPaths) result.push({ kind: 'empty', path, depth: depth + 1 })
    if (list.skippedPaths) result.push({ kind: 'warning', path, depth: depth + 1 })
  }
  visit('', '根目录', 0)
  return result
})
const window = computed(() => calculateRowWindow(rows.value.length, scrollTop.value, scrollTop.value + viewportHeight.value, rowHeight))
const visibleRows = computed(() => rows.value.slice(window.value.start, window.value.end))

function updateViewport() {
  if (!tree.value) return
  scrollTop.value = tree.value.scrollTop
  viewportHeight.value = tree.value.clientHeight
}

function ensureListing(path: string): DirectoryListing {
  const current = listings.get(path)
  if (current) return current
  const listing = reactive<DirectoryListing>({ entries: [], nextCursor: null, skippedPaths: 0, pending: false, loaded: false, expired: false, error: '' })
  listings.set(path, listing)
  return listing
}

async function readChildren(path: string, more = false, restart = false) {
  const listing = ensureListing(path)
  if (listing.pending || (!restart && !more && listing.loaded) || (more && !listing.nextCursor)) return
  const controller = new AbortController()
  requests.set(path, controller)
  const cursor = more ? listing.nextCursor ?? undefined : undefined
  listing.pending = true
  listing.expired = false
  listing.error = ''
  try {
    const page = await api.listDirectoryPage(path, controller.signal, cursor)
    if (requests.get(path) !== controller) return
    if (more) listing.entries.push(...page.entries)
    else listing.entries = page.entries
    listing.nextCursor = page.nextCursor
    listing.skippedPaths = page.skippedPaths ?? 0
    listing.loaded = true
  } catch (reason) {
    if (requests.get(path) !== controller) return
    listing.expired = more && reason instanceof ApiError && [400, 409].includes(reason.status)
    listing.error = messageOf(reason)
  } finally {
    if (requests.get(path) === controller) {
      listing.pending = false
      requests.delete(path)
    }
  }
}

function cancelRequest(path: string) {
  const request = requests.get(path)
  if (!request) return
  requests.delete(path)
  request.abort()
  const listing = listings.get(path)
  if (listing) listing.pending = false
}

function toggle(path: string) {
  revealVersion++
  if (opened.delete(path)) {
    for (const target of opened) {
      if (!path || target.startsWith(path + '/')) opened.delete(target)
    }
    for (const target of requests.keys()) {
      if (target === path || !path || target.startsWith(path + '/')) cancelRequest(target)
    }
    return
  }
  opened.add(path)
  void readChildren(path)
}

async function reveal(path: string) {
  const version = ++revealVersion
  const current = () => version === revealVersion
  let parent = ''
  const names = path ? path.split('/') : []
  for (const name of [...names, '']) {
    opened.add(parent)
    const listing = ensureListing(parent)
    await readChildren(parent)
    if (!current() || !name) break
    while (current() && !listing.error && listing.nextCursor && !listing.entries.some(entry => entry.name === name)) {
      await readChildren(parent, true)
    }
    if (!current() || listing.error) return
    const child = listing.entries.find(entry => entry.name === name)
    if (!child) return
    parent = child.path
  }
  await nextTick()
  if (!current()) return
  updateViewport()
  const index = rows.value.findIndex(row => row.kind === 'directory' && row.path === parent)
  if (index >= 0 && tree.value) tree.value.scrollTop = Math.max(0, index * rowHeight - tree.value.clientHeight / 2)
}

function retry(path: string) {
  const listing = listings.get(path)
  if (listing?.expired) void readChildren(path, false, true)
  else void readChildren(path, Boolean(listing?.nextCursor), true)
}

onMounted(() => {
  field.value?.focus()
  updateViewport()
  observer = new ResizeObserver(updateViewport)
  if (tree.value) observer.observe(tree.value)
  void reveal(props.initialDirectory)
})
onBeforeUnmount(() => {
  revealVersion++
  observer?.disconnect()
  for (const target of requests.keys()) cancelRequest(target)
})
</script>

<template>
  <label for="transfer-directory">目标目录</label>
  <input id="transfer-directory" ref="field" v-model="value" placeholder="例如：/归档，根目录请输入 /" aria-describedby="transfer-directory-hint" autocomplete="off" autocapitalize="off" spellcheck="false" />
  <p id="transfer-directory-hint" class="form-hint">点击目录名填写路径，也可以直接输入。目标目录必须已存在。</p>
  <ul ref="tree" class="directory-picker" :style="{ '--directory-row-height': rowHeight + 'px' }" aria-label="可选目录" @scroll.passive="updateViewport">
    <li v-if="window.topSpacer" class="tree-spacer" aria-hidden="true" :style="{ height: window.topSpacer + 'px' }"></li>
    <li v-for="row in visibleRows" :key="row.kind + ':' + row.path" class="directory-item" :style="{ '--directory-depth': Math.min(row.depth, 14) }">
      <div v-if="row.kind === 'directory'" class="directory-row" :class="{ 'directory-selected': row.path === selected }">
        <button type="button" class="icon-button directory-toggle" :aria-expanded="opened.has(row.path)" :aria-label="(opened.has(row.path) ? '收起 ' : '展开 ') + '/' + row.path" @click="toggle(row.path)">
          <ChevronDown v-if="opened.has(row.path)" :size="15" aria-hidden="true" /><ChevronRight v-else :size="15" aria-hidden="true" />
        </button>
        <button type="button" class="directory-name" :aria-pressed="row.path === selected" :title="'/' + row.path" @click="value = '/' + row.path">
          <component :is="opened.has(row.path) ? FolderOpen : Folder" :size="16" aria-hidden="true" /> <span>{{ row.path ? row.name : '根目录 /' }}</span>
        </button>
      </div>
      <div v-else class="directory-status">
        <LoaderCircle v-if="row.kind === 'loading'" :size="15" class="spin" />
        <span v-if="row.kind === 'retry'" role="alert" :title="listings.get(row.path)?.error">{{ listings.get(row.path)?.error }}</span>
        <span v-else-if="row.kind === 'loading'" role="status">正在读取…</span>
        <span v-else-if="row.kind === 'more'" role="status">已加载 {{ listings.get(row.path)?.entries.length }} 项</span>
        <span v-else-if="row.kind === 'warning'" role="status">{{ listings.get(row.path)?.skippedPaths }} 项因路径超限或名称不受支持而无法显示。</span>
        <span v-else>没有子目录</span>
        <button v-if="row.kind === 'more'" type="button" class="button button-white" @click="readChildren(row.path, true)">加载更多</button>
        <button v-else-if="row.kind === 'retry'" type="button" class="button button-white" @click="retry(row.path)">{{ listings.get(row.path)?.expired ? '刷新目录' : '重试' }}</button>
      </div>
    </li>
    <li v-if="window.bottomSpacer" class="tree-spacer" aria-hidden="true" :style="{ height: window.bottomSpacer + 'px' }"></li>
  </ul>
</template>

<style scoped>
.directory-picker { max-height: min(36vh, 235px); overflow: auto; padding: 4px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface-soft); list-style: none; }
.directory-item { height: var(--directory-row-height); }
.directory-row, .directory-status { margin-left: calc(var(--directory-depth) * clamp(8px, 2vw, 15px)); height: 100%; }
.directory-row { display: flex; align-items: stretch; border-radius: 7px; }
.directory-selected { background: var(--accent-soft); color: var(--accent-strong); }
.directory-toggle { flex: none; align-self: center; width: 29px; height: 29px; }
.directory-name { display: flex; align-items: center; gap: 7px; flex: 1; min-width: 0; padding: 3px 6px; border: 0; border-radius: 7px; color: inherit; background: transparent; text-align: left; }
.directory-name:hover { background: var(--surface-hover); }
.directory-name svg, .directory-status svg { flex: none; }
.directory-name span, .directory-status span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.directory-status { display: flex; align-items: center; gap: 6px; padding: 3px 6px 3px 35px; color: var(--muted); font-size: 12px; }
.directory-status .button { min-height: 27px; padding: 2px 8px; }
</style>
