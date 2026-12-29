import { ref, shallowRef } from 'vue'
import { api, messageOf } from './api.ts'
import type { Settings, SettingsPatch } from './api.ts'
import { validatePath } from './files.ts'

export function useWorkspaceSettings(options: { active(): boolean; revision(): number; onLoad(): void }) {
  const { active, revision: currentRevision } = options
  const settings = shallowRef<Settings | null>(null)
  const settingsLoading = ref(false)
  const settingsError = ref('')
  const settingsSaving = ref(false)

  async function loadSettings() {
    if (!active() || settings.value || settingsLoading.value) return
    const revision = currentRevision()
    settingsLoading.value = true
    settingsError.value = ''
    try {
      const result = await api.settings()
      if (revision !== currentRevision()) return
      settings.value = result
      options.onLoad()
    } catch (reason) {
      if (revision === currentRevision()) settingsError.value = messageOf(reason)
    } finally {
      if (revision === currentRevision()) settingsLoading.value = false
    }
  }

  async function persistSettings(build: (current: Settings) => SettingsPatch | Promise<SettingsPatch>) {
    const current = settings.value
    if (!current || !active()) throw new Error('尚未加载设置，请重试。')
    if (settingsSaving.value) throw new Error('正在保存其他设置，请稍后重试。')
    const revision = currentRevision()
    settingsSaving.value = true
    try {
      const changes = await build(current)
      if (revision !== currentRevision()) throw new Error('会话已更改，请重试。')
      const result = await api.patchSettings(changes)
      if (revision !== currentRevision()) throw new Error('会话已更改，请重试。')
      settings.value = result
      return result
    } finally {
      if (revision === currentRevision()) settingsSaving.value = false
    }
  }

  function updateSettings(changes: SettingsPatch) {
    return persistSettings(() => changes)
  }

  function addShortcut(target: string) {
    return persistSettings(async ({ preferences: { shortcuts } }) => {
      const problem = validatePath(target)
      if (problem) throw new Error(problem)
      if (shortcuts.includes(target)) throw new Error('此目录已在快捷目录中。')
      const entry = await api.info(target)
      if (entry.kind !== 'directory') throw new Error('只能将文件夹添加到快捷目录。')
      if (shortcuts.includes(entry.path)) throw new Error('此目录已在快捷目录中。')
      return { preferences: { addShortcut: entry.path } }
    })
  }

  function reset() {
    settings.value = null
    settingsLoading.value = false
    settingsError.value = ''
    settingsSaving.value = false
  }

  return { settings, settingsLoading, settingsError, settingsSaving, loadSettings, updateSettings, addShortcut, reset }
}
