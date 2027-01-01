import { computed, ref, shallowRef, watch } from 'vue'
import { useArchiveDialog } from './useArchive.ts'
import { useDirectoryListing } from './useDirectoryListing.ts'
import { useFileContent } from './useFileContent.ts'
import { useFileOperations } from './useFileOperations.ts'
import { useUploadDialog } from './useUploads.ts'
import { useWorkspaceSelection } from './workspaceSelection.ts'
import { useWorkspaceSession } from './useWorkspaceSession.ts'
import { useWorkspaceSettings } from './useWorkspaceSettings.ts'
import type { Dialog } from './workspaceDialog.ts'

export { archiveSelectionLimit } from './useArchive.ts'
export { operationLabel } from './workspaceDialog.ts'
export type { ListSort as SortKey } from './api.ts'
export type { Operation } from './workspaceDialog.ts'

export function useWorkspace() {
  const dialog = shallowRef<Dialog | null>(null)
  const dialogBusy = computed(() => {
    const panel = dialog.value
    return panel?.kind === 'editor' ? panel.saving : Boolean(panel && 'pending' in panel && panel.pending)
  })
  const toast = ref<{ text: string; error: boolean } | null>(null)
  let timer: ReturnType<typeof setTimeout> | undefined
  function flash(text: string, error = false) {
    clearToast()
    toast.value = { text, error }
    if (!error) timer = setTimeout(clearToast, 4500)
  }
  function clearToast() {
    if (timer !== undefined) clearTimeout(timer)
    timer = undefined
    toast.value = null
  }

  const { active, revision, endSession, ...session } = useWorkspaceSession({
    flash,
    onStart: () => { void settings.loadSettings() },
    onEnd(expired) {
      const notice = endContentSession(expired)
      listing.reset(!expired)
      clearArchive()
      resetUploads()
      resetSettings()
      selection.clearSelection()
      dialog.value = null
      clearToast()
      return notice
    },
    onDispose() {
      listing.invalidate()
      clearArchive()
      clearToast()
    },
  })
  const { reset: resetSettings, ...settings } = useWorkspaceSettings({
    active, revision, onLoad() { void listing.load(); restoreDraft() },
  })
  const listing = useDirectoryListing(active, () => Boolean(settings.settings.value), revision, flash)
  const { entries, path, loading, listError, nextCursor, total: totalEntries } = listing
  const { selectAll, ...selection } = useWorkspaceSelection(
    () => entries.value, () => path.value, () => active() && !listError.value,
    () => !loading.value && !nextCursor.value, () => totalEntries.value,
  )
  // Restore selected paths from later pages of the new snapshot after a re-sort or refresh.
  watch(loading, pending => {
    if (!pending && !selection.selectionReady.value && !selection.selectingAll.value) {
      void listing.loadAll(() => !selection.selectionReady.value && !selection.selectingAll.value)
    }
  })
  const { confirmDiscard, endSession: endContentSession, restoreDraft, ...content } = useFileContent({
    dialog, settings: settings.settings, revision, flash,
    openDirectory: target => { void listing.load(target) }, refresh: listing.refresh,
  })
  const operations = useFileOperations({
    dialog, dialogBusy, active, revision, listing, selection, flash, openEntry: content.openEntry, closeDialog,
    expireSession: notice => endSession(true, notice),
  })
  const { clear: clearArchive, ...archive } = useArchiveDialog({ dialog, dialogBusy, active, revision, listing, selection, flash })
  const { reset: resetUploads, ...uploads } = useUploadDialog({
    dialog, active, revision, path: () => path.value, refresh: listing.refresh,
    refreshStorage: () => { void listing.loadStorage(true) }, flash,
  })
  const { reset: _reset, invalidate: _invalidate, refresh: _refresh, total: _total, loadAll, ...directory } = listing

  function closeDialog(discard = false) {
    if (dialogBusy.value || (!discard && confirmDiscard())) return
    const panel = dialog.value
    dialog.value = null
    if (panel?.kind === 'transfer' && panel.outcomes) listing.refresh()
  }

  function setFilter(value: string) {
    if (value !== listing.filter.value) selection.clearSelection()
    listing.setFilter(value)
  }

  async function selectAllResults(checked: boolean) {
    if (!checked) {
      selection.clearSelection()
      return true
    }
    return selectAll(loadAll)
  }

  return {
    ...session, ...settings, ...directory, ...content, ...operations, ...archive, ...uploads,
    ...selection, dialog, dialogBusy, closeDialog, setFilter, selectAllResults, loadAll: () => loadAll(() => true), totalEntries, visibleEntries: entries, toast, flash,
  }
}
