import { computed, ref, shallowRef, triggerRef } from 'vue'
import { api, ApiError, messageOf } from './api.ts'
import type { Entry, ListingPage, ListOptions, ListSort, StorageInfo } from './api.ts'
import { joinPath, navigationPath } from './files.ts'

const pageSize = 100

export function useDirectoryListing(
  active: () => boolean,
  ready: () => boolean,
  revision: () => number,
  flash: (message: string, error?: boolean) => void,
) {
  const path = ref('')
  const entries = shallowRef<Entry[]>([])
  const storage = shallowRef<StorageInfo | null>(null)
  const loading = ref(false)
  const listError = ref('')
  const filter = ref('')
  const sort = ref<{ key: ListSort; descending: boolean }>({ key: 'name', descending: false })
  const total = ref(0)
  const skippedPaths = ref(0)
  const nextCursor = ref<string | null>(null)
  const loadingMore = ref(false)
  const loadMoreError = ref<'retry' | 'expired'>()
  const crumbs = computed(() => {
    let current = ''
    return path.value ? path.value.split('/').map(name => ({ name, path: current = joinPath(current, name) })) : []
  })
  let listSequence = 0
  let storageSequence = 0
  let controller: AbortController | undefined
  let moreRequest: Promise<boolean> | undefined
  let filterTimer: ReturnType<typeof setTimeout> | undefined
  let navigating = false
  let refreshPending = false
  let lastStorageRefresh = 0
  let pageOptions: ListOptions = {}

  function cancelRequests() {
    if (filterTimer !== undefined) clearTimeout(filterTimer)
    filterTimer = undefined
    listSequence++
    controller?.abort()
    controller = undefined
    moreRequest = undefined
    loadingMore.value = false
    navigating = false
  }

  function invalidate() {
    cancelRequests()
    refreshPending = false
    storageSequence++
  }

  function reset(clearPath: boolean) {
    invalidate()
    if (clearPath) path.value = ''
    entries.value = []
    storage.value = null
    loading.value = false
    listError.value = ''
    filter.value = ''
    total.value = 0
    skippedPaths.value = 0
    nextCursor.value = null
    loadMoreError.value = undefined
    lastStorageRefresh = 0
  }

  async function loadStorage(force = false) {
    if (!active() || !ready()) return
    if (!force && Date.now() - lastStorageRefresh < 30_000) return
    const currentRevision = revision()
    const sequence = ++storageSequence
    try {
      const result = await api.storage()
      if (currentRevision === revision() && sequence === storageSequence) {
        storage.value = result
        lastStorageRefresh = Date.now()
      }
    } catch {
      // Disk usage is non-critical. Keep the last successful value.
    }
  }

  function selectDirectory(next: string) {
    if (next === path.value) return
    path.value = next
    entries.value = []
    filter.value = ''
    total.value = 0
    skippedPaths.value = 0
    nextCursor.value = null
    loadMoreError.value = undefined
  }

  function acceptPage(page: ListingPage) {
    nextCursor.value = page.nextCursor ?? null
    skippedPaths.value = page.skippedPaths ?? 0
    total.value = page.total ?? entries.value.length
    loadMoreError.value = undefined
  }

  async function load(next = path.value, nearest = false, stayOnError = false) {
    if (!active() || !ready()) return
    loading.value = true
    cancelRequests()
    const sequence = listSequence
    const currentRevision = revision()
    const isCurrent = () => sequence === listSequence && currentRevision === revision()
    const deferDirectory = nearest || stayOnError
    navigating = deferDirectory
    const options: ListOptions = {
      limit: pageSize,
      filter: next === path.value ? filter.value : '',
      sort: sort.value.key,
      descending: sort.value.descending,
    }
    controller = new AbortController()
    if (!deferDirectory) {
      refreshPending = false
      selectDirectory(next)
      listError.value = ''
    }
    void loadStorage()
    try {
      const page = await api.list(next, nearest, controller.signal, options)
      if (!isCurrent()) return
      if (nearest && next !== page.directory.path) flash('已打开最近的父目录。')
      if (deferDirectory) {
        if (refreshPending && page.directory.path === path.value) {
          await load()
          return
        }
        refreshPending = false
        selectDirectory(page.directory.path)
        filter.value = options.filter ?? ''
      }
      pageOptions = options
      listError.value = ''
      entries.value = page.entries
      acceptPage(page)
    } catch (reason) {
      if (!isCurrent()) return
      if (deferDirectory) {
        flash(messageOf(reason), true)
        if (refreshPending) await load()
      } else listError.value = messageOf(reason)
    } finally {
      if (isCurrent()) {
        loading.value = false
        navigating = false
        controller = undefined
      }
    }
  }

  function loadMore(): Promise<boolean> {
    if (moreRequest) return moreRequest
    const cursor = nextCursor.value
    if (!cursor || loading.value || listError.value || !active() || !ready() || loadMoreError.value === 'expired') {
      return Promise.resolve(false)
    }
    const sequence = listSequence
    const currentRevision = revision()
    const isCurrent = () => sequence === listSequence && currentRevision === revision()
    const request = new AbortController()
    controller = request
    loadingMore.value = true
    loadMoreError.value = undefined
    const result = api.list(path.value, false, request.signal, { ...pageOptions, cursor }).then(page => {
      if (!isCurrent()) return false
      // A new snapshot replaces the array. Continuations only append to it.
      entries.value.push(...page.entries)
      triggerRef(entries)
      acceptPage(page)
      return true
    }).catch(reason => {
      if (isCurrent()) {
        loadMoreError.value = reason instanceof ApiError && [400, 409].includes(reason.status) ? 'expired' : 'retry'
        flash(messageOf(reason), true)
      }
      return false
    }).finally(() => {
      if (controller === request) {
        controller = undefined
        moreRequest = undefined
        loadingMore.value = false
      }
    })
    moreRequest = result
    return result
  }

  async function loadAll(continueLoading: () => boolean = () => true) {
    const sequence = listSequence
    const currentRevision = revision()
    const isCurrent = () => active() && !loading.value && !listError.value && sequence === listSequence
      && currentRevision === revision() && continueLoading()
    while (isCurrent() && nextCursor.value) {
      const cursor = nextCursor.value
      if (!await loadMore() || nextCursor.value === cursor) return false
    }
    return isCurrent()
  }

  function setFilter(value: string) {
    if (value === filter.value) return
    loading.value = true
    cancelRequests()
    filter.value = value
    listError.value = ''
    entries.value = []
    total.value = 0
    skippedPaths.value = 0
    nextCursor.value = null
    loadMoreError.value = undefined
    filterTimer = setTimeout(() => {
      filterTimer = undefined
      void load()
    }, 180)
  }

  function changeSort(key: ListSort) {
    sort.value = { key, descending: sort.value.key === key ? !sort.value.descending : key === 'date' }
    void load()
  }

  function refresh() {
    // Defer the refresh until we know whether navigation leaves this directory.
    if (navigating) refreshPending = true
    else void load()
  }

  function navigate(input: string) {
    try {
      return load(navigationPath(input), true)
    } catch (reason) {
      flash(messageOf(reason), true)
    }
  }

  return {
    path, entries, storage, loading, loadingMore, loadMoreError, listError, filter, sort, total, skippedPaths, nextCursor, crumbs,
    load, loadMore, loadAll, loadStorage, refresh, navigate, setFilter, changeSort, reset, invalidate,
  }
}
