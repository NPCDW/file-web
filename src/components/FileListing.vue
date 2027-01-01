<script setup lang="ts">
import type { CSSProperties, Ref } from 'vue'
import { AlertCircle, ArrowDown, ArrowUp, ArrowUpDown, FilePlus2, FolderOpen, FolderPlus, LoaderCircle, RefreshCw, Search } from 'lucide-vue-next'
import type { Entry, ListSort } from '../api'
import type { Rect } from '../virtualList'
import type { OpenIntent } from '../files'
import type { Operation } from '../useWorkspace'
import EntryActions from './EntryActions.vue'
import FileIcon from './FileIcon.vue'

type EntryActionBindings = {
  entry: Entry
  expanded: boolean
  previewable: boolean
  editable: boolean
  downloading: boolean
  archiveDisabled: boolean
  onToggle(event: MouseEvent): void
  onOpen(intent: OpenIntent): void
  onDetails(): void
  onOperation(mode: Operation): void
  onDownload(): void
  onArchive(): void
  onRemove(): void
}

const props = defineProps<{
  surface: Ref<HTMLElement | undefined>
  moreMarker: Ref<HTMLElement | undefined>
  entries: readonly Entry[]
  visibleEntries: readonly Entry[]
  windowEntries: readonly Entry[]
  windowStart: number
  topSpacer: number
  bottomSpacer: number
  virtualStyles: CSSProperties
  selectionRectangle?: Rect
  skippedPaths: number
  listError: string
  loading: boolean
  filter: string
  totalEntries: number
  nextCursor: string | null
  loadingMore: boolean
  loadMoreError?: 'retry' | 'expired'
  path: string
  layout: 'list' | 'grid'
  batchMode: boolean
  selectionReady: boolean
  dropTarget?: string
  selected(path: string): boolean
  canDrag(entry: Entry): boolean
  columns: readonly { key: ListSort; label: string }[]
  sort: { key: ListSort; descending: boolean }
  sortDirection(key: ListSort): 'ascending' | 'descending' | 'none' | 'other' | undefined
  entryActions(entry: Entry): EntryActionBindings
  formatSize(bytes: number): string
  formatDate(timestamp: number): string
  typeLabel(entry: Entry): string
  loadMore(): Promise<boolean>
  load(): void
  goParent(): void
  setFilter(value: string): void
  startOperation(mode: 'new-file' | 'new-folder'): void
  selectEntry(event: MouseEvent, entry: Entry): void
  activateEntry(event: MouseEvent, entry: Entry): void
  changeSort(key: ListSort): void
  onKeydown(event: KeyboardEvent): void
  startMarquee(event: PointerEvent): void
  startEntryDrag(event: PointerEvent, entry: Entry): void
  marqueeClick(event: MouseEvent): void
}>()
const emit = defineEmits<{ sort: [key: ListSort] }>()

function setSurface(element: unknown) {
  props.surface.value = element instanceof HTMLElement ? element : undefined
}
function setMoreMarker(element: unknown) {
  props.moreMarker.value = element instanceof HTMLElement ? element : undefined
}
function selectSort(event: Event) {
  emit('sort', (event.target as HTMLSelectElement).value as ListSort)
}
</script>

<template>
  <p v-if="skippedPaths && !listError" class="notice notice-warning" role="status"><AlertCircle :size="17" />此目录有 {{ skippedPaths }} 项因路径超限或名称不受支持而无法显示。</p>
  <div v-if="!listError && visibleEntries.length" class="list-sort" :class="{ 'list-sort-table': layout === 'list' }">
    <label for="entry-sort">排序</label>
    <select id="entry-sort" :value="sort.key" @change="selectSort"><option v-for="column in columns" :key="column.key" :value="column.key">{{ column.label }}</option></select>
    <button type="button" class="icon-button" :aria-label="sort.descending ? '当前降序，切换为升序' : '当前升序，切换为降序'" :title="sort.descending ? '降序' : '升序'" @click="changeSort(sort.key)"><ArrowDown v-if="sort.descending" :size="16" /><ArrowUp v-else :size="16" /></button>
  </div>
  <div v-if="listError" class="list-state" role="alert">
    <span class="state-icon state-error"><AlertCircle :size="28" /></span><h3>未能加载目录</h3><p>{{ listError }}</p>
    <div class="state-actions"><button v-if="path" type="button" class="button button-white" @click="goParent()">返回上级</button><button type="button" class="button button-soft" @click="load()"><RefreshCw :size="16" />重试</button></div>
  </div>
  <div v-else-if="loading && !entries.length" class="list-state" role="status"><LoaderCircle :size="26" class="spin state-loader" /><p>正在读取目录…</p></div>
  <div v-else-if="!visibleEntries.length && skippedPaths && !filter.trim()" class="list-state">
    <h3>没有可显示的项目</h3><p>可尝试将此目录移到较浅的位置，或在服务器上调整文件名。</p>
  </div>
  <div v-else-if="!visibleEntries.length && !nextCursor" class="list-state">
    <span class="state-icon"><Search v-if="filter.trim()" :size="30" /><FolderOpen v-else :size="33" :stroke-width="1.65" /></span>
    <h3>{{ filter.trim() ? '没有匹配的项目' : '这个目录还是空的' }}</h3>
    <p>{{ filter.trim() ? '请换一个名称搜索，或清除当前筛选。' : '上传你已有的文件，或新建文件夹、文件开始整理。' }}</p>
    <div class="state-actions">
      <button v-if="filter.trim()" type="button" class="button button-soft" @click="setFilter('')">清除筛选</button>
      <template v-else><button type="button" class="button button-soft" @click="startOperation('new-folder')"><FolderPlus :size="17" />新建文件夹</button><button type="button" class="button button-soft" @click="startOperation('new-file')"><FilePlus2 :size="17" />新建文件</button></template>
    </div>
  </div>
  <div v-else :ref="setSurface" class="file-entries" tabindex="-1" :style="virtualStyles" :class="{ 'batch-mode': batchMode }" @keydown="onKeydown" @pointerdown="startMarquee" @click.capture="marqueeClick" @dragstart.prevent>
    <table v-if="layout === 'list'" class="file-table" :aria-rowcount="totalEntries + 1">
      <colgroup><col class="col-name" /><col class="col-type" /><col class="col-size" /><col class="col-date" /><col v-if="!batchMode" class="col-action" /></colgroup>
      <thead><tr>
        <th v-for="column in columns" :key="column.key" :class="'cell-' + column.key" scope="col" :aria-sort="sortDirection(column.key)">
          <button type="button" class="sort-button" @click="changeSort(column.key)">{{ column.label }}<ArrowDown v-if="sort.key === column.key && sort.descending" :size="13" /><ArrowUp v-else-if="sort.key === column.key" :size="13" /><ArrowUpDown v-else :size="12" class="sort-neutral" /></button>
        </th><th v-if="!batchMode" class="cell-action" scope="col">操作</th>
      </tr></thead>
      <tbody>
        <tr v-if="topSpacer" class="virtual-spacer" aria-hidden="true"><td :colspan="batchMode ? 4 : 5" :style="{ height: topSpacer + 'px' }"></td></tr>
        <tr v-for="(entry, index) in windowEntries" :key="entry.path" :data-entry-path="entry.path" :data-entry-index="windowStart + index" :aria-rowindex="windowStart + index + 2" :class="{ 'entry-selected': batchMode && selected(entry.path), 'entry-drop-target': dropTarget === entry.path }" @click="selectEntry($event, entry)">
          <td class="cell-name"><button type="button" class="entry-name" :data-entry-draggable="canDrag(entry) ? 'true' : undefined" :data-entry-drag-pending="selected(entry.path) && !selectionReady ? 'true' : undefined" :title="entry.name" :aria-pressed="batchMode ? selected(entry.path) : undefined" @pointerdown="startEntryDrag($event, entry)" @click.stop="activateEntry($event, entry)"><FileIcon :entry="entry" /><span>{{ entry.name }}<small class="mobile-file-meta" aria-hidden="true">{{ typeLabel(entry) }}</small></span></button></td>
          <td class="cell-type">{{ typeLabel(entry) }}</td><td class="cell-size">{{ entry.kind === 'directory' ? '—' : formatSize(entry.size) }}</td><td class="cell-date">{{ formatDate(entry.modifiedAt) }}</td>
          <td v-if="!batchMode" class="cell-action"><EntryActions v-bind="entryActions(entry)" /></td>
        </tr>
        <tr v-if="bottomSpacer" class="virtual-spacer" aria-hidden="true"><td :colspan="batchMode ? 4 : 5" :style="{ height: bottomSpacer + 'px' }"></td></tr>
      </tbody>
    </table>
    <ul v-else class="entry-tiles" aria-label="文件列表">
      <li v-if="topSpacer" class="virtual-spacer" aria-hidden="true" :style="{ height: topSpacer + 'px' }"></li>
      <li v-for="(entry, index) in windowEntries" :key="entry.path" :data-entry-path="entry.path" :data-entry-index="windowStart + index" :aria-posinset="windowStart + index + 1" :aria-setsize="totalEntries" class="entry-tile" :class="{ 'entry-selected': batchMode && selected(entry.path), 'entry-drop-target': dropTarget === entry.path }" @click="selectEntry($event, entry)">
        <button type="button" class="entry-name" :data-entry-draggable="canDrag(entry) ? 'true' : undefined" :data-entry-drag-pending="selected(entry.path) && !selectionReady ? 'true' : undefined" :title="entry.name" :aria-pressed="batchMode ? selected(entry.path) : undefined" @pointerdown="startEntryDrag($event, entry)" @click.stop="activateEntry($event, entry)"><FileIcon :entry="entry" /><span>{{ entry.name }}<small>{{ typeLabel(entry) }}{{ entry.kind === 'file' ? ' · ' + formatSize(entry.size) : '' }}</small></span></button>
        <EntryActions v-if="!batchMode" v-bind="entryActions(entry)" />
      </li>
      <li v-if="bottomSpacer" class="virtual-spacer" aria-hidden="true" :style="{ height: bottomSpacer + 'px' }"></li>
    </ul>
    <div v-if="selectionRectangle" class="selection-rectangle" aria-hidden="true" :style="{ left: selectionRectangle.left + 'px', top: selectionRectangle.top + 'px', width: selectionRectangle.width + 'px', height: selectionRectangle.height + 'px' }"></div>
  </div>
  <div v-if="nextCursor" :ref="setMoreMarker" class="load-more-marker"><button type="button" class="button button-white" :disabled="loadingMore" @click="loadMoreError === 'expired' ? load() : loadMore()">{{ loadingMore ? '正在读取…' : loadMoreError === 'expired' ? '刷新目录' : loadMoreError ? '重试加载更多' : '加载更多（已加载 ' + entries.length + ' / ' + totalEntries + ' 项）' }}</button></div>
  <footer class="list-footer"><span>{{ filter.trim() ? '匹配 ' + totalEntries + ' 项' : '共 ' + totalEntries + ' 项' }}<span v-if="nextCursor"> · 已加载 {{ entries.length }} 项</span></span><span v-if="loading && entries.length" role="status">正在刷新…</span></footer>
</template>
