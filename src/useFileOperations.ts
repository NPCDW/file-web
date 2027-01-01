import { computed, reactive } from 'vue'
import type { Ref } from 'vue'
import { api, ApiError, messageOf, writeNotice, writeOutcome } from './api.ts'
import type { Entry, TransferMode, TransferPolicy } from './api.ts'
import { joinPath, navigationPath, parentPath, validateName } from './files.ts'
import { canMoveEntries, isAncestorDirectory } from './useEntryDrag.ts'
import type { EntryTarget } from './useEntryDrag.ts'
import { batchSummary, runBatch } from './workspaceBatch.ts'
import type { BatchMode } from './workspaceBatch.ts'
import { operationLabel } from './workspaceDialog.ts'
import type { BatchForm, DeleteForm, DialogRef, Operation, OperationForm, TransferForm } from './workspaceDialog.ts'
import type { useDirectoryListing } from './useDirectoryListing.ts'
import type { useWorkspaceSelection } from './workspaceSelection.ts'
import { applyConflictPolicy, checkTransfers, runCheckedTransfers } from './workspaceTransfer.ts'

export function useFileOperations(options: {
  dialog: DialogRef
  dialogBusy: Ref<boolean>
  listing: Pick<ReturnType<typeof useDirectoryListing>, 'path' | 'loading' | 'listError' | 'load' | 'loadStorage' | 'refresh'>
  selection: Pick<ReturnType<typeof useWorkspaceSelection>, 'entryFor' | 'selectedEntries' | 'matchesSelection' | 'selectionReady' | 'clearSelection'>
  active(): boolean
  revision(): number
  expireSession(notice: string): void
  openEntry(entry: Entry): void
  closeDialog(): void
  flash(message: string, error?: boolean): void
}) {
  const { dialog, dialogBusy, selection, active, revision: currentRevision, openEntry, closeDialog, flash } = options
  const { path, loading, listError, load, loadStorage, refresh: refreshDirectory } = options.listing
  const transferConflicts = computed(() => {
    const panel = dialog.value
    return panel?.kind === 'transfer' ? panel.checks.filter(item => item.state === 'conflict') : []
  })
  const pendingTransferConflicts = computed(() => transferConflicts.value.filter(item => !item.policy))
  const transferConflict = computed(() => pendingTransferConflicts.value[0])

  function startOperation(mode: Operation, entry?: Entry) {
    if (mode === 'move' || mode === 'copy') {
      if (entry) startTransfer(mode, [entry], false)
      return
    }
    const directory = entry ? parentPath(entry.path) : path.value
    dialog.value = reactive<OperationForm>({ kind: 'operation', mode, directory, entry, pending: false, error: '', value: mode === 'rename' ? entry?.name ?? '' : '' })
  }

  async function submitOperation() {
    const panel = dialog.value
    if (panel?.kind !== 'operation' || panel.pending || panel.writeBlocked) return
    const form = panel.mode
    const value = panel.value
    panel.error = validateName(value)
    if (panel.error) return
    const entry = panel.entry
    const destination = joinPath(panel.directory, value)
    if (entry && destination === entry.path) { panel.error = '请输入不同于原位置的名称或路径。'; return }
    panel.pending = true
    try {
      const result = form === 'rename' ? await api.move(entry!.path, destination)
        : await api.create(destination, form === 'new-folder' ? 'directory' : 'file')
      if (dialog.value !== panel) return
      dialog.value = null
      if (form === 'new-file') openEntry(result)
      flash(`${operationLabel[form]}成功：${result.name}`)
      refreshDirectory()
    } catch (reason) {
      if (dialog.value !== panel) return
      panel.writeBlocked = writeOutcome(reason) !== 'notApplied'
      if (panel.writeBlocked) {
        panel.error = writeNotice(reason, entry ? [destination, entry.path] : [destination])
        refreshDirectory()
      } else panel.error = reason instanceof ApiError && reason.status === 409 ? `目标已存在，没有覆盖原文件。 ${reason.message}` : messageOf(reason)
    } finally {
      panel.pending = false
    }
  }

  function startDelete(entry: Entry) {
    dialog.value = reactive<DeleteForm>({ kind: 'delete', entry, pending: false, error: '' })
  }

  async function confirmDelete() {
    const panel = dialog.value
    if (panel?.kind !== 'delete' || panel.pending || panel.writeBlocked) return
    panel.pending = true
    panel.error = ''
    try {
      await api.remove(panel.entry.path)
      if (dialog.value !== panel) return
      dialog.value = null
      flash(`已删除：${panel.entry.name}`)
      refreshDirectory()
    } catch (reason) {
      if (dialog.value !== panel) return
      panel.writeBlocked = writeOutcome(reason) !== 'notApplied'
      panel.error = writeNotice(reason, [panel.entry.path])
      if (active() && dialog.value === panel && path.value === parentPath(panel.entry.path)) refreshDirectory()
    } finally {
      panel.pending = false
    }
  }

  function startBatch(mode: BatchMode) {
    const selected = selection.selectedEntries.value
    if (!active() || loading.value || listError.value || !selected.length || !selection.selectionReady.value || dialogBusy.value) return
    if (mode !== 'delete') {
      startTransfer(mode, selected, true)
      return
    }
    dialog.value = reactive<BatchForm>({ kind: 'batch', entries: selected, pending: false, error: '', progress: null, outcomes: null })
  }

  async function submitBatch() {
    const panel = dialog.value
    if (panel?.kind !== 'batch' || panel.pending || panel.outcomes || !active() || loading.value) return
    panel.error = ''
    if (listError.value || !selection.matchesSelection(panel.entries)) {
      panel.error = '部分项目已不可用，请关闭后重新选择。'
      return
    }
    const revision = currentRevision()
    const from = path.value
    const isCurrent = () => active() && revision === currentRevision() && dialog.value === panel
    panel.pending = true
    const { outcomes, stop } = await runBatch(panel.entries, {
      active: isCurrent,
      progress: current => { panel.progress = current },
      // Report the queue's counts before taking the user to sign in again on a 401.
      execute: entry => api.remove(entry.path, false),
    })
    if (!isCurrent()) return
    if (stop === 'unauthorized') {
      options.expireSession(` 批量操作已停止：${batchSummary(outcomes)}。`)
      return
    }
    if (stop === 'unknown' || stop === 'partial') panel.error = '已停止后续操作，不会自动重试。请核对实际文件后再操作。'
    panel.outcomes = outcomes
    panel.pending = false
    selection.clearSelection()
    if (from === path.value) refreshDirectory()
    else void loadStorage(true)
  }

  async function moveEntriesTo(items: Entry[], target: EntryTarget, batch: boolean) {
    if (!active() || loading.value || listError.value || dialog.value || !items.length) return
    const moving = items.flatMap(item => {
      const entry = selection.entryFor(item.path)
      return entry?.kind === item.kind ? [entry] : []
    })
    const ancestor = target.kind === 'directory' && isAncestorDirectory(path.value, target.path)
    if ((!ancestor && selection.entryFor(target.path)?.kind !== target.kind) || moving.length !== items.length) return
    if (!canMoveEntries(moving, target) || new Set(moving.map(entry => entry.path)).size !== moving.length) return
    if (!batch && moving.length !== 1) return
    if (batch && (!selection.matchesSelection(moving))) return
    startTransfer('move', moving, batch, target.path, true)
    await submitTransfer()
  }

  function startTransfer(mode: TransferMode, items: Entry[], batch: boolean, directory = path.value, dropped = false) {
    dialog.value = reactive<TransferForm>({
      kind: 'transfer', mode, entries: items, from: path.value, batch, directory: '/' + directory,
      name: batch ? '' : items[0].name, pending: false, error: '', target: '', progress: null, outcomes: null, checks: [], applyToAll: true, dropped,
    })
  }

  async function submitTransfer() {
    const panel = dialog.value
    if (panel?.kind !== 'transfer' || panel.pending || panel.checks.length || panel.outcomes || !active()) return
    panel.error = ''
    if (panel.batch && (listError.value || !selection.matchesSelection(panel.entries))) {
      panel.error = '部分项目已不可用，请关闭后重新选择。'
      return
    }
    try {
      if (!panel.directory) throw new Error('请输入目标目录，根目录请填 /。')
      panel.target = navigationPath(panel.directory)
      const error = panel.batch ? '' : validateName(panel.name)
      if (error) throw new Error(error)
    } catch (reason) {
      panel.error = messageOf(reason)
      return
    }
    const items = panel.entries.map(({ path, name }) => ({
      path, name, destination: joinPath(panel.target, panel.batch ? name : panel.name),
    }))
    const isCurrent = () => active() && dialog.value === panel
    panel.pending = true
    const checks = await checkTransfers(items, {
      active: isCurrent,
      check: item => api.checkTransfer(panel.mode, item.path, item.destination),
    })
    if (!isCurrent()) return
    panel.checks = checks
    panel.pending = false
    if (!transferConflict.value) await executeTransfer(panel)
  }

  function resolveTransferConflict(policy: TransferPolicy) {
    const panel = dialog.value
    if (panel?.kind !== 'transfer' || panel.pending) return
    if (!applyConflictPolicy(panel.checks, policy, panel.batch && panel.applyToAll)) return
    panel.applyToAll = true
    if (!transferConflict.value) void executeTransfer(panel)
  }

  async function executeTransfer(panel: TransferForm) {
    if (panel.batch && (loading.value || !selection.matchesSelection(panel.entries))) {
      panel.error = '部分项目已不可用，请关闭后重新选择。'
      return
    }
    const isCurrent = () => active() && dialog.value === panel
    panel.pending = true
    const result = await runCheckedTransfers(panel.checks, {
      active: isCurrent,
      progress: current => { panel.progress = current },
      execute: (item, policy, report) => {
        if (panel.mode === 'move' || !report || (item.itemCount ?? 1) <= 1) {
          return api[panel.mode](item.path, item.destination, false, policy)
        }
        const progressId = crypto.randomUUID()
        let polling = true
        let timer: ReturnType<typeof setTimeout> | undefined
        const poll = async () => {
          if (!polling || !isCurrent()) return
          try {
            const current = await api.copyProgress(progressId)
            if (polling && isCurrent()) report(current.copied)
          } catch { /* The copy request owns the final result. */ }
          if (polling) timer = setTimeout(() => { void poll() }, 120)
        }
        const copy = api.copy(item.path, item.destination, false, policy, progressId)
        timer = setTimeout(() => { void poll() }, 120)
        return copy.finally(() => {
          polling = false
          if (timer !== undefined) clearTimeout(timer)
        })
      },
    })
    if (!isCurrent()) return
    panel.pending = false
    if (!result) return
    const { outcomes, stop } = result
    if (stop === 'unauthorized') {
      options.expireSession(` 操作已停止：${batchSummary(outcomes)}。`)
      return
    }
    if (stop === 'unknown' || stop === 'partial') panel.error = '已停止后续操作，不会自动重试。请核对实际文件后再操作。'
    panel.outcomes = outcomes
    if (outcomes.some(item => item.state === 'succeeded' || item.state === 'published' || item.state === 'partial' || item.state === 'unknown')) {
      void loadStorage(true)
    }
    if (panel.batch) selection.clearSelection()
    if (panel.dropped && outcomes.every(item => item.state === 'succeeded')) {
      flash(`已移动 ${outcomes.length} 项到 ${panel.directory}。`)
      closeDialog()
    }
  }

  function openTransferTarget() {
    const panel = dialog.value
    if (panel?.kind !== 'transfer' || !panel.outcomes || panel.pending) return
    // Start navigation first so closeDialog's refresh waits for its outcome.
    if (panel.target !== path.value) void load(panel.target, false, true)
    closeDialog()
  }

  return {
    startOperation, submitOperation, startDelete, confirmDelete, startBatch, submitBatch, moveEntriesTo,
    submitTransfer, transferConflicts, pendingTransferConflicts, transferConflict, resolveTransferConflict, openTransferTarget,
  }
}
