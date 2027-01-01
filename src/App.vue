<script setup lang="ts">
import { computed, defineAsyncComponent, defineComponent, h, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  AlertCircle, ArrowRight, Check, ChevronDown, ChevronRight, Copy, Download,
  Eye, EyeOff, FileArchive, FilePlus2, Folder, FolderOpen, FolderPlus, FolderUp, HardDrive, Info, KeyRound, LayoutGrid, List,
  LoaderCircle, LockKeyhole, LogOut, Pencil, RefreshCw, Save, Search, Settings, ShieldCheck, Trash2, Upload, X,
} from 'lucide-vue-next'
import { pathUrl } from './api'
import type { Entry } from './api'
import { canEdit, canPreview, formatDate, formatSize, parentPath, previewPage, textLimit, typeLabel } from './files'
import type { OpenIntent } from './files'
import { layoutLabels } from './preferences'
import { useEntryDrag } from './useEntryDrag'
import { useLayout } from './useLayout'
import { useMarqueeSelection } from './useMarqueeSelection'
import { useTheme } from './useTheme'
import { useVirtualList } from './useVirtualList'
import { archiveSelectionLimit, operationLabel, useWorkspace } from './useWorkspace'
import type { Operation, SortKey } from './useWorkspace'
import { batchLabels } from './workspaceBatch'
import { conflictChoices } from './workspaceTransfer'
import BrandMark from './components/BrandMark.vue'
import DialogFrame from './components/DialogFrame.vue'
import DirectoryPicker from './components/DirectoryPicker.vue'
import StoragePanel from './components/StoragePanel.vue'
import UploadPicker from './components/UploadPicker.vue'
import WorkspaceNavigation from './components/WorkspaceNavigation.vue'
import WorkspaceSettings from './components/WorkspaceSettings.vue'
import FileListing from './components/FileListing.vue'
import FileIcon from './components/FileIcon.vue'
import BatchOutcomes from './components/BatchOutcomes.vue'

const { preference: themePreference, dark } = useTheme()

const {
  session, token, loginBusy, loginError, loginNotice, logoutBusy, path, entries, storage, loading, listError, filter,
  settings, settingsLoading, settingsError, settingsSaving, loadSettings, updateSettings, addShortcut,
  sort, crumbs, visibleEntries, dialog, dialogBusy, dirty, upload, uploadFailures, uploadReport, dismissUploadReport, downloading, toast,
  entryFor, selectedEntries, selectedCount, allSelected, isSelected, toggleSelection, replaceSelection, clearSelection,
  startBatch, submitBatch, moveEntriesTo, submitTransfer, transferConflicts, pendingTransferConflicts, transferConflict, resolveTransferConflict, openTransferTarget,
  archiveTask, startArchive, submitArchive, archiveDownloadStarted, checkingArchiveDownload, dismissArchive,
  connect, disconnect, load, navigate, changeSort, openEntry, openDetails, confirmOpen, mediaFailed, saveEditor, startOperation, submitOperation,
  startDelete, confirmDelete, closeDialog, startUpload, submitUpload, download, totalEntries, skippedPaths, nextCursor, loadingMore, loadMore, loadMoreError, setFilter,
  selectAllResults: selectAllResultsAsync, selectingAll, selectionReady,
} = useWorkspace()

const { layout: activeLayout, setLayout } = useLayout(() => settings.value?.preferences.layout)

const showToken = ref(false)
const loginField = ref<HTMLInputElement>()
const dialogInput = ref<HTMLInputElement>()
const archiveFormatField = ref<HTMLSelectElement>()
const batchCloseButton = ref<HTMLButtonElement>()
const conflictHeading = ref<HTMLElement>()
const mainContent = ref<HTMLElement>()
const showSettings = ref(false)
const batchMode = computed(() => selectedCount.value > 0)
const fileEntries = ref<HTMLElement>()
const loadMoreMarker = ref<HTMLElement>()
const listingRefs = { surface: fileEntries, moreMarker: loadMoreMarker }
const { entries: windowEntries, start: windowStart, topSpacer, bottomSpacer, styles: virtualStyles, pathsInRect, onKeydown: onEntryKey } = useVirtualList(
  fileEntries, () => visibleEntries.value, () => activeLayout.value ?? 'list', loadMore,
)
const { rectangle: selectionRectangle, start: startMarquee, click: marqueeClick, cancel: cancelMarquee } = useMarqueeSelection(
  fileEntries, () => !loading.value && !listError.value && !dialog.value,
  () => selectedEntries.value.map(entry => entry.path), replaceSelection, () => dismissMenu(), pathsInRect,
)
const {
  targetPath: dropTarget, preview: dragPreview, dragging: entryDragging, canDrag,
  start: startEntryDrag, cancel: cancelEntryDrag, click: dragClick, resetClick: resetDragClick,
} = useEntryDrag(
  () => visibleEntries.value, () => selectedEntries.value, () => batchMode.value,
  () => !loading.value && !listError.value && !dialog.value && session.value === 'active' && !showSettings.value,
  (items, target, batch) => { void moveEntriesTo(items, target, batch) },
  () => path.value,
  () => { cancelMarquee(); dismissMenu() },
  entryFor,
  () => selectionReady.value,
)
const archiveDisabled = computed(() => loading.value || archiveTask.value?.state === 'preparing' || archiveTask.value?.state === 'ready')
const dialogFullscreen = ref(false)
const openingUnknown = computed(() => dialog.value?.kind === 'editor' && dialog.value.asText && dialog.value.version === null)
const fullscreenable = computed(() => dialog.value?.kind === 'preview' || (dialog.value?.kind === 'editor' && !openingUnknown.value))
const preferences = computed(() => settings.value?.preferences)
const layouts = [
  { key: 'list', icon: List }, { key: 'grid', icon: LayoutGrid },
] as const
const isPreviewable = (entry: Entry) => canPreview(entry, preferences.value?.maxBytes)
const isEditable = (entry: Entry) => canEdit(entry, preferences.value?.maxBytes)
const menu = ref<{ kind: 'upload' } | { kind: 'entry'; path: string } | null>(null)
let menuTrigger: HTMLElement | null = null
const directoryName = computed(() => crumbs.value.at(-1)?.name ?? '我的文件')
const columns: { key: SortKey; label: string }[] = [
  { key: 'name', label: '名称' }, { key: 'type', label: '类型' }, { key: 'size', label: '大小' }, { key: 'date', label: '修改时间' },
]
const dialogTitle = computed(() => {
  const item = dialog.value
  if (item?.kind === 'details') return '详细信息'
  if (item?.kind === 'preview') return '文件预览'
  if (item?.kind === 'editor') return openingUnknown.value ? '打开文件' : '编辑文本'
  if (item?.kind === 'delete') return item.entry.kind === 'directory' ? '删除文件夹？' : '删除此项目？'
  if (item?.kind === 'batch') return batchLabels.delete
  if (item?.kind === 'transfer') return item.batch ? batchLabels[item.mode] : operationLabel[item.mode]
  if (item?.kind === 'archive') return '打包下载'
  if (item?.kind === 'upload') return item.mode === 'folder' ? '上传文件夹' : '上传文件'
  return item?.kind === 'operation' ? operationLabel[item.mode] : ''
})
const dialogEntry = computed(() => {
  const panel = dialog.value
  if (panel?.kind === 'transfer' && !panel.batch) return panel.entries[0]
  return panel && 'entry' in panel ? panel.entry : undefined
})
const dialogSubtitle = computed(() => {
  const panel = dialog.value
  if (panel?.kind === 'batch' || (panel?.kind === 'transfer' && panel.batch)) return `${panel.entries.length} 个所选项目`
  if (panel?.kind === 'archive' && !panel.entry) return `${panel.paths.length} 个所选项目`
  if (panel?.kind === 'upload') return `上传到 /${panel.directory}`
  return dialogEntry.value?.name
})
const batchProgress = computed(() => {
  const panel = dialog.value
  if (panel?.kind !== 'batch' && panel?.kind !== 'transfer') return
  if (!panel.progress) return
  const { name, done, total, copied } = panel.progress
  const copying = panel.kind === 'transfer' && panel.mode === 'copy'
  return { name, total, count: copying ? copied ?? done : done, label: copying ? '已复制' : '已处理' }
})
const archiveFormatLabels = { zip: 'ZIP', 'tar.gz': 'TAR.GZ' }
const textPreview = computed(() => {
  const item = dialog.value
  return item?.kind === 'preview' ? previewPage(item.text, item.page) : null
})
const editorNotice = (text: string, error = false) => defineComponent({
  render: () => h('p', { class: error ? 'notice notice-error' : 'dialog-loading', role: error ? 'alert' : 'status' }, text),
})
const CodeEditor = defineAsyncComponent({
  loader: () => import('./components/CodeEditor.vue'),
  loadingComponent: editorNotice('正在加载 Monaco 编辑器…'),
  errorComponent: editorNotice('未能加载编辑器。请检查网络连接，然后刷新页面重试。', true),
  delay: 100,
})

function toggleMenu(event: MouseEvent, next: NonNullable<typeof menu.value>) {
  const current = menu.value
  if (current?.kind === next.kind
    && (next.kind !== 'entry' || (current.kind === 'entry' && current.path === next.path))) {
    dismissMenu()
    return
  }
  menuTrigger = event.currentTarget as HTMLElement
  menu.value = next
}
function dismissMenu(restore = false) {
  if (restore) menuTrigger?.focus({ preventScroll: true })
  menu.value = null
  menuTrigger = null
}
function runAction(action: () => void) {
  dismissMenu(true)
  action()
}
function onWorkspaceClick(event: MouseEvent) {
  const interactive = event.composedPath().some(node => node instanceof Element && node.matches(
    '[data-entry-path], button, a, input, select, textarea, label, dialog, [role="button"]',
  ))
  dismissMenu()
  if (batchMode.value && !dialog.value && !event.defaultPrevented && !interactive) {
    clearSelection()
  }
}
function onWorkspaceKey(event: KeyboardEvent) {
  if (menu.value && event.key === 'Escape') { event.preventDefault(); dismissMenu(true) }
}
function dialogShortcut(event: KeyboardEvent) {
  if (dialog.value?.kind === 'editor' && (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
    event.preventDefault()
    event.stopPropagation()
    void saveEditor()
  }
}
function selectEntry(event: MouseEvent, entry: Entry) {
  if (loading.value || listError.value) return
  if (batchMode.value || event.ctrlKey || event.metaKey) toggleSelection(entry.path, !isSelected(entry.path))
}
function activateEntry(event: MouseEvent, entry: Entry) {
  dismissMenu()
  if (batchMode.value || event.ctrlKey || event.metaKey) selectEntry(event, entry)
  else openEntry(entry)
}
function sortDirection(key: SortKey) {
  return sort.value.key === key ? (sort.value.descending ? 'descending' : 'ascending') : undefined
}
function updateFilter(event: Event) {
  setFilter((event.target as HTMLInputElement).value)
}
function selectAllResults() {
  void selectAllResultsAsync(!allSelected.value)
}
function checkLoadMore() {
  const marker = loadMoreMarker.value
  if (!marker || loading.value || loadingMore.value || loadMoreError.value || !nextCursor.value || listError.value) return
  if (marker.getBoundingClientRect().top < window.innerHeight + 500) void loadMore()
}
watch([loadMoreMarker, loading, nextCursor, loadingMore], checkLoadMore, { flush: 'post' })
onMounted(() => {
  window.addEventListener('scroll', checkLoadMore, { passive: true })
  window.addEventListener('resize', checkLoadMore, { passive: true })
  checkLoadMore()
})
onBeforeUnmount(() => {
  window.removeEventListener('scroll', checkLoadMore)
  window.removeEventListener('resize', checkLoadMore)
})
async function switchPage(settings: boolean) {
  showSettings.value = settings
  await nextTick()
  mainContent.value?.focus()
}
function browse(target: string) {
  if (showSettings.value) void switchPage(false)
  void load(target)
}
function entryActions(entry: Entry) {
  return {
    entry, expanded: menu.value?.kind === 'entry' && menu.value.path === entry.path,
    previewable: isPreviewable(entry), editable: isEditable(entry), downloading: downloading.value, archiveDisabled: archiveDisabled.value,
    onToggle: (event: MouseEvent) => toggleMenu(event, { kind: 'entry', path: entry.path }),
    onOpen: (intent: OpenIntent) => runAction(() => openEntry(entry, intent)),
    onDetails: () => runAction(() => { void openDetails(entry) }),
    onOperation: (mode: Operation) => runAction(() => startOperation(mode, entry)),
    onDownload: () => runAction(() => { void download(entry) }),
    onArchive: () => runAction(() => startArchive(entry)),
    onRemove: () => runAction(() => startDelete(entry)),
  }
}
function detailLimit(entry: Entry) {
  const maxBytes = preferences.value?.maxBytes ?? null
  return entry.preview === 'audio' || entry.preview === 'video' || entry.preview === 'image'
    ? maxBytes ?? Infinity : textLimit(maxBytes)
}
watch([loading, activeLayout], () => { cancelMarquee(); cancelEntryDrag() }, { flush: 'sync' })
watch([path, filter, sort], () => {
  const top = fileEntries.value?.getBoundingClientRect().top
  if (top !== undefined && top < 0) window.scrollBy({ top: top - 120, behavior: 'instant' })
}, { flush: 'sync' })
watch(windowEntries, items => {
  const current = menu.value
  if (current?.kind === 'entry' && !items.some(entry => entry.path === current.path)) dismissMenu()
})
watch([path, filter, session], () => dismissMenu())
watch(showSettings, clearSelection)
watch(fullscreenable, value => { if (!value) dialogFullscreen.value = false })
watch(session, async value => {
  showToken.value = false
  if (value === 'login') {
    showSettings.value = false
    await nextTick()
    loginField.value?.focus()
  }
})
watch(() => dialog.value?.kind, async value => {
  await nextTick()
  if (value === 'archive') archiveFormatField.value?.focus()
  if (value === 'operation') {
    dialogInput.value?.focus()
    dialogInput.value?.select()
  }
})
watch(() => transferConflict.value?.path, async current => {
  if (!current) return
  await nextTick()
  conflictHeading.value?.focus()
})
watch(() => {
  const panel = dialog.value
  return (panel?.kind === 'batch' || panel?.kind === 'transfer') && !!panel.outcomes
}, async completed => {
  if (completed) {
    await nextTick()
    batchCloseButton.value?.focus()
  }
})
</script>

<template>
  <main v-if="session === 'checking'" class="boot" aria-busy="true" role="status">
    <BrandMark />
    <span>正在连接文件工作台…</span>
  </main>

  <main v-else-if="session === 'login'" class="login-screen">
    <div class="login-brand brand"><BrandMark /><span><strong>栖格文件</strong><small>文件工作台</small></span></div>
    <div class="login-layout">
      <section class="login-feature" aria-label="工作台介绍">
        <div class="feature-content">
          <span class="feature-tag"><Folder :size="15" /> 专属文件空间</span>
          <h1>文件，自有条理。</h1>
          <p>浏览、整理和编辑服务器上的文件，<br />不必离开浏览器。</p>
        </div>
        <div class="feature-art" aria-hidden="true">
          <div class="art-orbit art-orbit-one"></div><div class="art-orbit art-orbit-two"></div>
          <div class="art-card art-card-back"></div>
          <div class="art-card art-card-main"><FolderOpen :size="63" :stroke-width="1.25" /></div>
          <div class="art-card art-card-lock"><LockKeyhole :size="23" :stroke-width="1.8" /></div>
        </div>
        <span class="feature-footer">文件预览 <i></i> 在线编辑 <i></i> 安全会话</span>
      </section>
      <section class="login-card" aria-labelledby="login-title">
        <span class="login-key"><KeyRound :size="23" /></span>
        <h2 id="login-title">登录工作台</h2>
        <p>输入访问令牌以连接到文件服务。</p>
        <form class="login-form" @submit.prevent="connect">
          <p v-if="loginNotice" class="notice notice-info" role="status">{{ loginNotice }}</p>
          <label for="access-token">访问令牌</label>
          <div class="token-input">
            <input id="access-token" ref="loginField" v-model="token" :type="showToken ? 'text' : 'password'" placeholder="请输入 Bearer Token" required autocomplete="off" spellcheck="false" :disabled="loginBusy" :aria-describedby="loginError ? 'login-error' : undefined" />
            <button type="button" class="icon-button" :aria-label="showToken ? '隐藏访问令牌' : '显示访问令牌'" :aria-pressed="showToken" @click="showToken = !showToken"><EyeOff v-if="showToken" :size="18" /><Eye v-else :size="18" /></button>
          </div>
          <p id="login-error" v-if="loginError" class="notice notice-error" role="alert">{{ loginError }}</p>
          <button type="submit" class="button button-primary login-submit" :disabled="loginBusy || !token.trim()">
            <LoaderCircle v-if="loginBusy" class="spin" :size="18" />{{ loginBusy ? '正在登录…' : '登录' }}<ArrowRight v-if="!loginBusy" :size="18" />
          </button>
        </form>
        <div class="login-security"><ShieldCheck :size="16" /> 令牌仅用于登录，不会保存在浏览器存储中。</div>
      </section>
    </div>
  </main>

  <main v-else-if="!settings || !preferences" class="boot" :aria-busy="settingsLoading">
    <BrandMark />
    <template v-if="settingsError">
      <h1>未能加载设置</h1>
      <p class="notice notice-error" role="alert"><AlertCircle :size="18" />{{ settingsError }}</p>
      <div class="state-actions">
        <button type="button" class="button button-soft" @click="loadSettings"><RefreshCw :size="16" />重试</button>
        <button type="button" class="button button-white" :disabled="logoutBusy" @click="disconnect">{{ logoutBusy ? '正在退出…' : '退出登录' }}</button>
      </div>
    </template>
    <span v-else role="status">正在加载工作台设置…</span>
  </main>

  <div v-else class="workspace" :class="{ 'entry-dragging': entryDragging }" @pointerdown.capture="resetDragClick" @click.capture="dragClick" @click="onWorkspaceClick" @keydown="onWorkspaceKey">
    <a class="skip-link" href="#main-content">跳转到{{ showSettings ? '设置' : '文件列表' }}</a>
    <aside class="sidebar" aria-label="工作区侧栏">
      <div class="brand"><BrandMark /><span><strong>栖格文件</strong><small>文件工作台</small></span></div>
      <nav aria-label="工作区导航" class="side-navigation">
        <p class="nav-label">工作区</p>
        <button class="side-link" :class="{ 'side-primary': !showSettings }" type="button" :aria-current="showSettings || path ? undefined : 'page'" @click="browse('')"><HardDrive :size="18" /><span>我的文件</span><ChevronRight :size="15" class="side-arrow" /></button>
        <template v-if="preferences.shortcuts.length">
          <p class="nav-label shortcut-label">快捷目录</p>
          <button v-for="target in preferences.shortcuts" :key="target" class="side-link" type="button" :class="{ 'active-shortcut': !showSettings && path === target }" :aria-current="!showSettings && path === target ? 'page' : undefined" :title="target" @click="browse(target)"><Folder :size="17" /><span>{{ target.split('/').at(-1) }}</span></button>
        </template>
      </nav>
      <div class="sidebar-footer">
        <StoragePanel v-if="storage" :storage="storage" />
        <button type="button" class="side-link" :class="{ 'active-shortcut': showSettings }" :aria-current="showSettings ? 'page' : undefined" @click="switchPage(true)"><Settings :size="17" /><span>设置</span></button>
        <button type="button" class="side-link logout-button" :disabled="logoutBusy" @click="disconnect"><LogOut :size="17" /><span>{{ logoutBusy ? '正在退出…' : '退出登录' }}</span></button>
      </div>
    </aside>

    <div class="workspace-content">
      <WorkspaceNavigation v-if="showSettings" show-settings :logout-busy="logoutBusy" @settings="switchPage" @logout="disconnect" />

      <main id="main-content" ref="mainContent" class="content" tabindex="-1">
        <WorkspaceSettings v-if="showSettings" v-model:theme="themePreference" :path="path" :settings="settings" :storage="storage" :saving="settingsSaving" :update-settings="updateSettings" :add-shortcut="addShortcut" />
        <template v-else>
        <section class="page-intro" aria-labelledby="page-title">
          <div class="intro-text">
            <div class="eyebrow"><span></span> 文件管理</div>
            <h1 id="page-title">{{ directoryName }}</h1>
            <p>{{ path ? '浏览和管理此目录中的文件。' : '在一个地方浏览、管理和编辑你的文件。' }}</p>
          </div>
        </section>

        <div v-if="upload" class="notice notice-info upload-notice" role="status"><LoaderCircle :size="17" class="spin" /><span>{{ upload.phase === 'directory' ? '正在创建文件夹' : '正在上传文件' }} {{ Math.min(upload.done + 1, upload.total) }} / {{ upload.total }}：<strong>{{ upload.name }}</strong></span><progress :value="upload.done" :max="upload.total" aria-label="上传进度" /></div>
        <section v-if="!upload && uploadFailures.length" class="notice notice-error upload-errors" aria-label="上传错误">
          <div>
            <strong>{{ uploadReport?.summary ?? '未能开始上传' }}</strong>
            <ul><li v-for="(failure, index) in uploadFailures" :key="index">{{ failure }}</li></ul>
            <details v-if="uploadReport?.skipped.length">
              <summary>查看未执行的项目</summary>
              <pre>{{ uploadReport.skipped.join('\n') }}</pre>
            </details>
          </div>
          <button type="button" class="icon-button" aria-label="关闭上传错误" @click="dismissUploadReport"><X :size="17" /></button>
        </section>
        <div v-if="archiveTask" class="notice archive-notice" :class="archiveTask.state === 'failed' ? 'notice-error' : 'notice-info'">
          <p v-if="archiveTask.state === 'preparing'" role="status"><LoaderCircle :size="17" class="spin" />正在准备 {{ archiveFormatLabels[archiveTask.format] }} 压缩包…</p>
          <div v-else-if="archiveTask.state === 'ready'">
            <p role="status">{{ archiveFormatLabels[archiveTask.format] }} 压缩包已就绪，15 分钟内可下载一次。</p>
            <a :href="archiveTask.href" :download="archiveTask.filename" :aria-disabled="checkingArchiveDownload || undefined" target="_blank" rel="noopener" class="archive-download" @click="archiveDownloadStarted" @auxclick.middle="archiveDownloadStarted"><Download :size="16" />下载 {{ archiveTask.filename }}</a>
            <p v-if="checkingArchiveDownload" role="status">正在确认下载状态…</p>
          </div>
          <p v-else-if="archiveTask.state === 'failed'" role="alert"><AlertCircle :size="17" />{{ archiveTask.error }}</p>
          <p v-else-if="archiveTask.state === 'handed-off'" role="status">已将下载交给浏览器。请在浏览器的下载列表查看状态。</p>
          <p v-else role="status">下载链接已过期。如仍需下载，请重新打包。</p>
          <button v-if="archiveTask.state === 'preparing'" type="button" class="button button-white" @click="dismissArchive">停止跟踪</button>
          <button v-else type="button" class="icon-button" aria-label="关闭压缩任务通知" @click="dismissArchive"><X :size="17" /></button>
        </div>

        <WorkspaceNavigation
          class="file-topbar" :crumbs="crumbs" :path="path" :shortcuts="preferences.shortcuts" :drop-target="dropTarget" :logout-busy="logoutBusy"
          @browse="load" @navigate="navigate" @settings="switchPage" @logout="disconnect"
        />
        <section class="file-panel" aria-labelledby="list-title" :aria-busy="loading">
          <header class="list-toolbar">
            <div class="list-label"><div class="list-symbol"><List :size="19" /></div><h2 id="list-title">文件列表</h2><span class="count">{{ totalEntries }} 项</span></div>
            <div class="list-tools">
              <template v-if="!batchMode">
                <button type="button" class="button button-white toolbar-action" :disabled="Boolean(listError)" @click="runAction(() => startOperation('new-folder'))"><FolderPlus :size="17" />新建文件夹</button>
                <button type="button" class="button button-white toolbar-action" :disabled="Boolean(listError)" @click="runAction(() => startOperation('new-file'))"><FilePlus2 :size="17" />新建文件</button>
              </template>
              <div v-if="!batchMode" class="menu-anchor" @click.stop>
                <div class="upload-button-group">
                  <button type="button" class="button button-white toolbar-action upload-main" :disabled="Boolean(upload || listError)" @click="runAction(() => startUpload('file'))"><Upload :size="17" />上传文件</button>
                  <button type="button" class="button button-white toolbar-action upload-toggle" :aria-label="menu?.kind === 'upload' ? '收起上传选项' : '展开上传选项'" :aria-expanded="menu?.kind === 'upload'" :disabled="Boolean(upload || listError)" @click="toggleMenu($event, { kind: 'upload' })"><ChevronDown :size="14" class="button-chevron" /></button>
                </div>
                <div v-if="menu?.kind === 'upload'" class="action-menu upload-menu" role="group" aria-label="上传项目">
                  <button type="button" @click="runAction(() => startUpload('folder'))"><FolderUp :size="17" />上传文件夹</button>
                </div>
              </div>
              <label v-if="!batchMode" class="search-box"><Search :size="17" aria-hidden="true" /><input :value="filter" type="search" placeholder="搜索当前目录" aria-label="搜索当前目录" @input="updateFilter" /></label>
              <div v-if="batchMode" id="batch-operations" class="selection-actions" role="group" aria-label="批量操作">
                <button type="button" class="button button-white select-visible" :aria-pressed="allSelected" :disabled="loading || selectingAll || Boolean(listError) || !visibleEntries.length" @click="selectAllResults">{{ selectingAll ? '正在读取全部结果…' : allSelected ? '取消全选' : '全选当前结果' }}</button>
                <span class="selection-count" role="status">已选 {{ selectedCount }} 项</span>
                <button type="button" class="button button-white" :disabled="loading || !selectionReady || !selectedCount" @click="startBatch('move')"><ArrowRight :size="16" />移动</button>
                <button type="button" class="button button-white" :disabled="loading || !selectionReady || !selectedCount" @click="startBatch('copy')"><Copy :size="15" />复制</button>
                <button type="button" class="button button-white selection-delete" :disabled="loading || !selectionReady || !selectedCount" @click="startBatch('delete')"><Trash2 :size="15" />删除</button>
                <button type="button" class="button button-soft" :disabled="archiveDisabled || !selectionReady || !selectedCount || selectedCount > archiveSelectionLimit" :aria-describedby="selectedCount > archiveSelectionLimit ? 'archive-selection-limit' : undefined" @click="startArchive()"><FileArchive :size="16" />打包下载</button>
                <span v-if="selectedCount > archiveSelectionLimit" id="archive-selection-limit" class="sr-only">打包下载每次最多选择 {{ archiveSelectionLimit }} 项。</span>
              </div>
              <template v-else>
                <div class="layout-switch" role="group" aria-label="文件排列">
                  <button v-for="layout in layouts" :key="layout.key" type="button" class="icon-button" :aria-label="`${layoutLabels[layout.key]}视图`" :title="`${layoutLabels[layout.key]}视图`" :aria-pressed="activeLayout === layout.key" @click="setLayout(layout.key)"><component :is="layout.icon" :size="17" /></button>
                </div>
                <button type="button" class="icon-button reload-button" aria-label="刷新列表" title="刷新列表" :disabled="loading" @click="load()"><RefreshCw :size="17" :class="{ spin: loading }" /></button>
              </template>
            </div>
          </header>
          <FileListing
            :surface="listingRefs.surface" :more-marker="listingRefs.moreMarker" :entries="entries" :visible-entries="visibleEntries"
            :window-entries="windowEntries" :window-start="windowStart" :top-spacer="topSpacer" :bottom-spacer="bottomSpacer"
            :virtual-styles="virtualStyles" :selection-rectangle="selectionRectangle" :skipped-paths="skippedPaths" :list-error="listError"
            :loading="loading" :filter="filter" :total-entries="totalEntries" :next-cursor="nextCursor" :loading-more="loadingMore"
            :load-more-error="loadMoreError" :path="path" :layout="activeLayout ?? 'list'" :batch-mode="batchMode"
            :selection-ready="selectionReady" :drop-target="dropTarget" :selected="isSelected" :can-drag="canDrag"
            :columns="columns" :sort="sort" :sort-direction="sortDirection" :entry-actions="entryActions"
            :format-size="formatSize" :format-date="formatDate" :type-label="typeLabel" :load-more="loadMore"
            :load="() => load()" :go-parent="() => load(parentPath(path))" :set-filter="setFilter"
            :start-operation="startOperation" :select-entry="selectEntry" :activate-entry="activateEntry"
            :change-sort="changeSort" :on-keydown="onEntryKey" :start-marquee="startMarquee"
            :start-entry-drag="startEntryDrag" :marquee-click="marqueeClick"
            @sort="changeSort"
          />
        </section>
        </template>
      </main>
    </div>
    <div v-if="dragPreview" class="entry-drag-preview" aria-hidden="true" :style="{ transform: `translate3d(${dragPreview.x + 14}px, ${dragPreview.y + 14}px, 0)` }">
      <FileIcon :entry="dragPreview.entry" />
      <span class="entry-drag-name">{{ dragPreview.entry.name }}</span>
      <span v-if="dragPreview.count > 1" class="count">{{ dragPreview.count }} 项</span>
    </div>

    <DialogFrame v-if="dialog" :title="dialogTitle" :subtitle="dialogSubtitle" :entry="dialogEntry" :busy="dialogBusy" :wide="fullscreenable" :fullscreenable="fullscreenable" :fullscreen="dialogFullscreen" @toggle-fullscreen="dialogFullscreen = !dialogFullscreen" @close="closeDialog()" @keydown.capture="dialogShortcut">
      <template v-if="(dialog.kind === 'preview' || dialog.kind === 'editor') && dialog.gated">
        <p class="notice notice-info" role="status"><Info :size="18" />此文件大小为 {{ formatSize(dialog.entry.size) }}，已达到自动打开阈值（{{ formatSize(preferences.autoBytes) }}）。继续后才会加载文件内容。</p>
        <p v-if="dialog.error" class="notice notice-error" role="alert">{{ dialog.error }}</p>
      </template>
      <template v-else-if="dialog.kind === 'details'">
        <p v-if="dialog.loading" class="dialog-loading" role="status"><LoaderCircle :size="20" class="spin" />正在读取详细信息…</p>
        <p v-else-if="dialog.error" class="notice notice-error" role="alert">{{ dialog.error }}</p>
        <template v-else>
          <p v-if="dialog.entry.kind === 'file' && dialog.entry.size > detailLimit(dialog.entry)" class="notice notice-info"><Info :size="18" />此文件超过在线预览或编辑上限（{{ formatSize(detailLimit(dialog.entry)) }}），可以下载后打开。</p>
          <p v-else-if="dialog.entry.kind === 'file' && !isPreviewable(dialog.entry) && !isEditable(dialog.entry)" class="notice notice-info"><Info :size="18" />此文件没有可用的预览，可以下载后打开。</p>
          <dl class="detail-grid">
            <div class="detail-path"><dt>路径</dt><dd><code>{{ dialog.entry.path || '/' }}</code></dd></div>
            <div><dt>类型</dt><dd>{{ typeLabel(dialog.entry) }}</dd></div>
            <div><dt>大小</dt><dd :title="`${dialog.entry.size} 字节`">{{ dialog.entry.kind === 'directory' ? '—' : formatSize(dialog.entry.size) }}</dd></div>
            <div><dt>修改时间</dt><dd>{{ formatDate(dialog.entry.modifiedAt) }}</dd></div>
            <div><dt>权限（八进制）</dt><dd><code>{{ dialog.entry.permissions }}</code></dd></div>
            <div v-if="dialog.entry.mime" class="detail-path"><dt>MIME 类型</dt><dd><code>{{ dialog.entry.mime }}</code></dd></div>
          </dl>
        </template>
      </template>
      <template v-else-if="dialog.kind === 'preview'">
        <p v-if="dialog.loading" class="dialog-loading" role="status"><LoaderCircle :size="20" class="spin" />正在加载预览…</p>
        <p v-else-if="dialog.error" class="notice notice-error" role="alert">{{ dialog.error }}</p>
        <template v-else-if="dialog.entry.preview === 'text'">
          <pre v-if="dialog.text.length" :key="dialog.page" class="text-preview" tabindex="0" aria-label="文本原文">{{ textPreview?.text }}</pre><p v-else class="preview-empty">此文件没有文本内容。</p>
          <nav v-if="dialog.page > 0 || textPreview?.hasNext" class="preview-pages" aria-label="文本预览分页">
            <button type="button" class="button button-white" :disabled="dialog.page === 0" @click="dialog.page--">上一段</button>
            <span aria-live="polite">第 {{ dialog.page + 1 }} 段</span>
            <button type="button" class="button button-white" :disabled="!textPreview?.hasNext" @click="dialog.page++">下一段</button>
          </nav>
        </template>
        <div v-else-if="dialog.entry.preview === 'image'" class="image-preview"><img :src="pathUrl('media', dialog.entry.path)" :alt="dialog.entry.name" @error="mediaFailed" /></div>
        <video v-else-if="dialog.entry.preview === 'video'" class="video-preview" controls preload="metadata" :aria-label="dialog.entry.name" :src="pathUrl('media', dialog.entry.path)" @error="mediaFailed"></video>
        <div v-else-if="dialog.entry.preview === 'audio'" class="audio-preview"><audio controls preload="metadata" :aria-label="dialog.entry.name" :src="pathUrl('media', dialog.entry.path)" @error="mediaFailed"></audio></div>
      </template>
      <template v-else-if="dialog.kind === 'editor'">
        <p v-if="dialog.error" class="notice notice-error" role="alert">{{ dialog.error }}</p>
        <p v-if="dialog.loading" class="dialog-loading" role="status"><LoaderCircle :size="20" class="spin" />{{ openingUnknown ? '正在检查文件是否为文本…' : '正在读取文本…' }}</p>
        <template v-else-if="dialog.version !== null || !dialog.error || dialog.text !== ''">
          <CodeEditor :key="dialog.entry.path" v-model="dialog.text" :path="dialog.entry.path" :dark="dark" :as-text="dialog.asText" :readonly="dialog.saving || dialog.discard || dialog.version === null" @error="dialog.error = 'Monaco 编辑器无法启动，请刷新页面后重试。'" />
          <p v-if="dialog.discard" class="notice notice-warning" role="alert"><AlertCircle :size="18" />你有未保存的更改。放弃后，这些更改将丢失。</p>
        </template>
      </template>
      <template v-else-if="dialog.kind === 'operation'">
        <form id="operation-form" class="operation-form" @submit.prevent="submitOperation">
          <label for="operation-value">{{ dialog.mode === 'new-folder' ? '文件夹名称' : dialog.mode === 'new-file' ? '文件名称' : '新名称' }}</label>
          <input id="operation-value" ref="dialogInput" v-model="dialog.value" :placeholder="dialog.mode === 'new-folder' ? '例如：工作资料' : '例如：记录.txt'" :disabled="dialog.pending" aria-describedby="operation-hint" autocomplete="off" spellcheck="false" />
          <p id="operation-hint" class="form-hint">位置：/{{ dialog.directory }}</p>
          <p v-if="dialog.error" class="notice notice-error" role="alert">{{ dialog.error }}</p>
        </form>
      </template>
      <UploadPicker v-else-if="dialog.kind === 'upload'" :mode="dialog.mode" @select="submitUpload" />
      <template v-else-if="dialog.kind === 'batch' || dialog.kind === 'transfer'">
        <template v-if="dialog.outcomes">
          <BatchOutcomes :outcomes="dialog.outcomes" :target="dialog.kind === 'transfer' ? dialog.target : undefined" />
        </template>
        <div v-else-if="dialog.pending" class="notice notice-info batch-progress" role="status">
          <div class="batch-progress-summary">
            <LoaderCircle :size="17" class="spin" aria-hidden="true" />
            <span v-if="batchProgress">{{ batchProgress.label }} {{ batchProgress.count }} / {{ batchProgress.total }} 项</span>
            <span v-else>正在检查目标和同名项目…</span>
            <progress :value="batchProgress?.count" :max="batchProgress?.total ?? dialog.entries.length" aria-label="操作进度" />
          </div>
          <p v-if="batchProgress" class="batch-progress-current" :title="batchProgress.name">正在处理：<strong>{{ batchProgress.name }}</strong></p>
        </div>
        <template v-else-if="dialog.kind === 'transfer' && transferConflict">
          <h3 ref="conflictHeading" tabindex="-1">名称冲突<template v-if="dialog.batch">（{{ transferConflicts.length - pendingTransferConflicts.length + 1 }} / {{ transferConflicts.length }}）</template></h3>
          <p class="transfer-path">源：<code>/{{ transferConflict.path }}</code><br />目标：<code>/{{ transferConflict.destination }}</code></p>
          <p class="notice notice-warning"><AlertCircle :size="18" aria-hidden="true" />{{ conflictChoices[transferConflict.conflict].message }}</p>
          <template v-if="dialog.batch && pendingTransferConflicts.length > 1">
            <label class="select-visible"><input v-model="dialog.applyToAll" type="checkbox" class="selection-checkbox" aria-describedby="transfer-apply-hint" />应用到全部同类冲突</label>
            <p id="transfer-apply-hint" class="form-hint">所选方式也会用于其余未确认的同类冲突；其他类型仍会单独询问。</p>
          </template>
          <p v-if="dialog.batch" class="form-hint">所有冲突都确认后才会开始操作；取消不会改动任何项目。</p>
        </template>
        <form v-else-if="dialog.kind === 'transfer'" id="transfer-form" class="operation-form" @submit.prevent="submitTransfer">
          <DirectoryPicker v-model="dialog.directory" :initial-directory="dialog.from" />
          <template v-if="!dialog.batch">
            <label for="transfer-name">目标名称</label>
            <input id="transfer-name" v-model="dialog.name" autocomplete="off" spellcheck="false" />
          </template>
          <p v-else class="form-hint">默认保留每个项目的原名；遇到同名项目时会先询问。</p>
        </form>
        <form v-else id="batch-form" class="operation-form" @submit.prevent="submitBatch">
          <p class="notice notice-error"><AlertCircle :size="19" /><span>将永久删除以下项目。所选文件夹及其所有内容都会被递归删除，<strong>无法撤销</strong>。</span></p>
          <ul class="batch-entries" aria-label="本次操作的项目"><li v-for="entry in dialog.entries" :key="entry.path"><code>{{ entry.path }}</code></li></ul>
        </form>
        <p v-if="dialog.error" :class="dialog.outcomes ? 'notice notice-warning' : 'notice notice-error'" role="alert">{{ dialog.error }}</p>
      </template>
      <template v-else-if="dialog.kind === 'archive'">
        <form id="archive-form" class="operation-form" @submit.prevent="submitArchive">
          <label for="archive-format">压缩格式</label>
          <select id="archive-format" ref="archiveFormatField" v-model="dialog.format" aria-describedby="archive-hint">
            <option value="zip">ZIP (.zip)</option>
            <option value="tar.gz">TAR.GZ (.tar.gz)</option>
          </select>
          <p id="archive-hint" class="form-hint">每次最多打包 {{ archiveSelectionLimit }} 项。服务器准备完成后，会在文件列表上方显示下载链接。</p>
          <p v-if="dialog.error" class="notice notice-error" role="alert">{{ dialog.error }}</p>
        </form>
      </template>
      <template v-else>
        <p class="notice notice-error"><AlertCircle :size="19" /><span v-if="dialog.entry.kind === 'directory'">此操作会<strong>递归删除</strong>此文件夹及其中的全部文件和子文件夹，无法撤销。</span><span v-else>此操作会永久删除该项目，无法撤销。</span></p>
        <p class="delete-path"><code>{{ dialog.entry.path }}</code></p>
        <p v-if="dialog.error" class="notice notice-error" role="alert">{{ dialog.error }}</p>
      </template>

      <template #footer>
        <template v-if="(dialog.kind === 'preview' || dialog.kind === 'editor') && dialog.gated">
          <button type="button" class="button button-white" @click="closeDialog()">关闭</button>
          <button type="button" class="button button-white" :disabled="downloading" @click="download(dialog.entry)"><Download :size="16" />下载</button>
          <button type="button" class="button button-primary" @click="confirmOpen"><Eye v-if="dialog.kind === 'preview' || openingUnknown" :size="17" /><Pencil v-else :size="16" />{{ openingUnknown ? '继续打开' : dialog.kind === 'preview' ? '继续预览' : '继续编辑' }}</button>
        </template>
        <template v-else-if="dialog.kind === 'details' || dialog.kind === 'preview'">
          <button type="button" class="button button-white" @click="closeDialog()">关闭</button>
          <template v-if="dialog.kind === 'preview' || (!dialog.loading && !dialog.error)">
            <button v-if="dialog.entry.kind === 'file'" type="button" class="button button-white" :disabled="downloading" @click="download(dialog.entry)"><Download :size="16" />下载</button>
            <button v-if="dialog.kind === 'details' && isPreviewable(dialog.entry)" type="button" class="button button-primary" @click="openEntry(dialog.entry, 'preview')"><Eye :size="17" />预览</button>
            <button v-if="isEditable(dialog.entry)" type="button" class="button" :class="dialog.kind === 'preview' || !isPreviewable(dialog.entry) ? 'button-primary' : 'button-soft'" @click="openEntry(dialog.entry, 'edit')"><Pencil :size="16" />编辑文本</button>
          </template>
        </template>
        <template v-else-if="dialog.kind === 'editor'">
          <template v-if="dialog.discard">
            <button type="button" class="button button-white" @click="dialog.discard = false">继续编辑</button><button type="button" class="button button-danger" @click="closeDialog(true)">放弃更改</button>
          </template>
          <template v-else>
            <span v-if="!dialog.loading && dialog.version !== null" class="editor-status" role="status"><i :class="{ 'unsaved-dot': dirty }"></i>{{ dirty ? '未保存' : '无未保存的更改' }}</span>
            <button type="button" class="button button-white" :disabled="dialog.saving" @click="closeDialog()">关闭</button>
            <button v-if="!openingUnknown" type="button" class="button button-primary" :disabled="!dirty || dialog.saving || dialog.writeBlocked || dialog.version === null" title="Ctrl / ⌘ + S" @click="saveEditor"><LoaderCircle v-if="dialog.saving" :size="16" class="spin" /><Save v-else :size="16" />{{ dialog.saving ? '正在保存…' : '保存更改' }}</button>
          </template>
        </template>
        <template v-else-if="dialog.kind === 'operation'">
          <button type="button" class="button button-white" :disabled="dialog.pending" @click="closeDialog()">取消</button><button type="submit" form="operation-form" class="button button-primary" :disabled="dialog.pending || dialog.writeBlocked"><LoaderCircle v-if="dialog.pending" :size="16" class="spin" />{{ dialog.pending ? '正在处理…' : dialogTitle }}</button>
        </template>
        <template v-else-if="dialog.kind === 'upload'">
          <button type="button" class="button button-white" @click="closeDialog()">取消</button>
        </template>
        <template v-else-if="dialog.kind === 'transfer'">
          <template v-if="dialog.outcomes">
            <button ref="batchCloseButton" type="button" class="button button-white" @click="closeDialog()">留在当前目录</button>
            <button type="button" class="button button-primary" @click="openTransferTarget">跳转到目标目录<ArrowRight :size="16" aria-hidden="true" /></button>
          </template>
          <template v-else-if="transferConflict && !dialog.pending">
            <button type="button" class="button button-white" @click="closeDialog()">取消</button>
            <button v-for="option in conflictChoices[transferConflict.conflict].options" :key="option.policy" type="button" class="button" :class="option.policy === 'overwrite' ? 'button-danger' : 'button-primary'" @click="resolveTransferConflict(option.policy)">{{ option.label }}</button>
          </template>
          <template v-else>
            <button type="button" class="button button-white" :disabled="dialog.pending" @click="closeDialog()">取消</button>
            <button type="submit" form="transfer-form" class="button button-primary" :disabled="dialog.pending"><LoaderCircle v-if="dialog.pending" :size="16" class="spin" />{{ dialog.pending ? '正在处理…' : dialogTitle }}</button>
          </template>
        </template>
        <template v-else-if="dialog.kind === 'batch'">
          <button v-if="dialog.outcomes" ref="batchCloseButton" type="button" class="button button-white" @click="closeDialog()">关闭</button>
          <template v-else>
            <button type="button" class="button button-white" :disabled="dialog.pending" @click="closeDialog()">取消</button>
            <button type="submit" form="batch-form" class="button button-danger" :disabled="dialog.pending || loading">
              <LoaderCircle v-if="dialog.pending" :size="16" class="spin" /><Trash2 v-else :size="16" />{{ dialog.pending ? '正在处理…' : '确认永久删除' }}
            </button>
          </template>
        </template>
        <template v-else-if="dialog.kind === 'archive'">
          <button type="button" class="button button-white" @click="closeDialog()">取消</button>
          <button type="submit" form="archive-form" class="button button-primary" :disabled="loading"><FileArchive :size="17" />开始打包</button>
        </template>
        <template v-else>
          <button type="button" class="button button-white" :disabled="dialog.pending" @click="closeDialog()">取消</button><button type="button" class="button button-danger" :disabled="dialog.pending || dialog.writeBlocked" @click="confirmDelete"><LoaderCircle v-if="dialog.pending" :size="16" class="spin" /><Trash2 v-else :size="16" />{{ dialog.pending ? '正在删除…' : dialog.entry.kind === 'directory' ? '确认递归删除' : '确认删除' }}</button>
        </template>
      </template>
    </DialogFrame>
  </div>
  <div v-if="toast" class="toast" :class="{ 'toast-error': toast.error }" :role="toast.error ? 'alert' : 'status'"><AlertCircle v-if="toast.error" :size="20" /><Check v-else :size="20" /><span>{{ toast.text }}</span><button type="button" class="icon-button" aria-label="关闭通知" @click="toast = null"><X :size="16" /></button></div>
</template>
