import { onMounted, onUnmounted, ref } from 'vue'
import { api, ApiError, messageOf, renewAuthEpoch, setUnauthorizedHandler } from './api.ts'

export function useWorkspaceSession(options: {
  onStart(): void
  onEnd(expired: boolean): string
  onDispose(): void
  flash(message: string, error?: boolean): void
}) {
  const session = ref<'checking' | 'login' | 'active'>('checking')
  const token = ref('')
  const loginBusy = ref(false)
  const loginError = ref('')
  const logoutBusy = ref(false)
  const loginNotice = ref('')
  let currentRevision = 0
  const active = () => session.value === 'active'
  const revision = () => currentRevision

  function endSession(expired = false, operationNotice = '') {
    currentRevision++
    renewAuthEpoch()
    const notice = options.onEnd(expired)
    loginError.value = ''
    loginNotice.value = expired ? notice + operationNotice : ''
    session.value = 'login'
  }

  function beginSession() {
    currentRevision++
    renewAuthEpoch()
    session.value = 'active'
    loginNotice.value = ''
    options.onStart()
  }

  async function connect() {
    const value = token.value.trim()
    if (!value || loginBusy.value) return
    loginBusy.value = true
    loginError.value = ''
    try {
      await api.login(value)
      token.value = ''
      beginSession()
    } catch (reason) {
      loginError.value = reason instanceof ApiError && reason.status === 401
        ? '访问令牌不正确，请确认后重试。' : messageOf(reason)
    } finally {
      loginBusy.value = false
    }
  }

  async function disconnect() {
    if (logoutBusy.value) return
    logoutBusy.value = true
    try {
      await api.logout()
      if (active()) endSession()
    } catch (reason) {
      if (active()) options.flash(messageOf(reason), true)
    } finally {
      logoutBusy.value = false
    }
  }

  onMounted(async () => {
    setUnauthorizedHandler(() => { if (active()) endSession(true) })
    const revision = currentRevision
    try {
      await api.session(false)
      if (revision === currentRevision) beginSession()
    } catch (reason) {
      if (revision !== currentRevision) return
      session.value = 'login'
      if (!(reason instanceof ApiError && reason.status === 401)) loginError.value = messageOf(reason)
    }
  })
  onUnmounted(() => {
    currentRevision++
    setUnauthorizedHandler()
    options.onDispose()
  })

  return { session, token, loginBusy, loginError, logoutBusy, loginNotice, active, revision, connect, disconnect, endSession }
}
