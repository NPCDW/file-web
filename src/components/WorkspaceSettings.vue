<script setup lang="ts">
import { computed, reactive, ref } from 'vue'
import { AlertCircle, Folder, LoaderCircle, Plus, Save, X } from 'lucide-vue-next'
import { messageOf } from '../api'
import type { Settings, SettingsPatch, StartupField } from '../api'
import type { StorageInfo } from '../api'
import { MIB, TEXT_LIMIT } from '../files'
import { layoutLabels, parseMib } from '../preferences'
import type { Preferences } from '../preferences'
import type { ThemePreference } from '../useTheme'
import StoragePanel from './StoragePanel.vue'

const theme = defineModel<ThemePreference>('theme', { required: true })
const props = defineProps<{
  path: string; settings: Settings; saving: boolean; storage: StorageInfo | null
  updateSettings: (changes: SettingsPatch) => Promise<Settings>
  addShortcut: (path: string) => Promise<Settings>
}>()

const startupFields = [
  { key: 'root', label: '文件根目录', placeholder: '例如：/data' },
  { key: 'webRoot', label: '网页资源目录', placeholder: '例如：dist' },
  { key: 'bind', label: '监听地址', placeholder: '例如：127.0.0.1:8080' },
] as const
const envNames: Record<StartupField, string> = {
  root: 'FILE_WEB_ROOT', webRoot: 'FILE_WEB_UI', bind: 'FILE_WEB_BIND',
  uploadLimit: 'FILE_WEB_UPLOAD_LIMIT', secureCookies: 'FILE_WEB_SECURE_COOKIE', token: 'FILE_WEB_TOKEN',
}
const locked = (key: StartupField) => props.settings.overridden.includes(key)
function startupDraft({ root, webRoot, bind, uploadLimit, secureCookies }: Settings) {
  return { root, webRoot, bind, uploadLimit: String(uploadLimit), secureCookies }
}
const startup = reactive(startupDraft(props.settings))
const newToken = ref('')
const startupSaving = ref(false)
const startupError = ref('')
const startupStatus = ref('')
const preferences = computed(() => props.settings.preferences)
const shortcut = ref('')
const adding = ref(false)
const shortcutError = ref('')
const mibValue = (bytes: number | null) => bytes === null ? '' : String(bytes / MIB)
const maxMib = ref(mibValue(preferences.value.maxBytes))
const autoMib = ref(mibValue(preferences.value.autoBytes))
const layout = ref(preferences.value.layout)
const prefsSaving = ref(false)
const prefsError = ref('')
const prefsStatus = ref('')

function resetStartupFeedback() {
  startupError.value = ''
  startupStatus.value = ''
}

async function saveStartup() {
  if (props.saving || startupSaving.value) return
  resetStartupFeedback()
  const { settings } = props
  const changes: SettingsPatch = {}
  for (const { key, label } of startupFields) {
    if (locked(key) || startup[key] === settings[key]) continue
    if (!startup[key].trim()) { startupError.value = `请输入${label}。`; return }
    changes[key] = startup[key]
  }
  if (!locked('uploadLimit') && startup.uploadLimit !== String(settings.uploadLimit)) {
    const input = startup.uploadLimit.trim()
    const bytes = Number(input)
    if (!/^\d+$/.test(input) || !Number.isSafeInteger(bytes) || bytes <= 0) {
      startupError.value = '上传上限必须是大于 0 的整数（字节）。'
      return
    }
    if (bytes !== settings.uploadLimit) changes.uploadLimit = bytes
  }
  if (!locked('secureCookies') && startup.secureCookies !== settings.secureCookies) changes.secureCookies = startup.secureCookies
  if (!locked('token') && newToken.value) changes.token = newToken.value
  if (!Object.keys(changes).length) { startupStatus.value = '没有需要保存的更改。'; return }
  startupSaving.value = true
  try {
    const result = await props.updateSettings(changes)
    Object.assign(startup, startupDraft(result))
    newToken.value = ''
    startupStatus.value = '启动参数已保存。'
  } catch (reason) {
    startupError.value = messageOf(reason)
  } finally {
    startupSaving.value = false
  }
}

async function add(target: string) {
  if (props.saving || adding.value) return
  adding.value = true
  shortcutError.value = ''
  try {
    await props.addShortcut(target)
    if (shortcut.value === target) shortcut.value = ''
  } catch (reason) {
    shortcutError.value = messageOf(reason)
  } finally {
    adding.value = false
  }
}

async function remove(target: string) {
  if (props.saving) return
  shortcutError.value = ''
  try {
    await props.updateSettings({ preferences: { removeShortcut: target } })
  } catch (reason) {
    shortcutError.value = messageOf(reason)
  }
}

function resetPrefsFeedback() {
  prefsStatus.value = ''
  prefsError.value = ''
}

async function savePreferences() {
  if (props.saving || prefsSaving.value) return
  resetPrefsFeedback()
  const maxBytes = parseMib(maxMib.value)
  const autoBytes = parseMib(autoMib.value)
  if ((maxMib.value.trim() && maxBytes === undefined) || autoBytes === undefined) {
    prefsError.value = '请输入有效的非负大小。预览和编辑上限可以留空。'
    return
  }
  const changes: Partial<Preferences> = {}
  if ((maxBytes ?? null) !== preferences.value.maxBytes) changes.maxBytes = maxBytes ?? null
  if (autoBytes !== preferences.value.autoBytes) changes.autoBytes = autoBytes
  if (layout.value !== preferences.value.layout) changes.layout = layout.value
  if (!Object.keys(changes).length) { prefsStatus.value = '没有需要保存的更改。'; return }
  prefsSaving.value = true
  try {
    const result = await props.updateSettings({ preferences: changes })
    maxMib.value = mibValue(result.preferences.maxBytes)
    autoMib.value = mibValue(result.preferences.autoBytes)
    layout.value = result.preferences.layout
    prefsStatus.value = '已保存。'
  } catch (reason) {
    prefsError.value = messageOf(reason)
  } finally {
    prefsSaving.value = false
  }
}
</script>

<template>
  <section class="page-intro" aria-labelledby="page-title">
    <div class="intro-text">
      <div class="eyebrow"><span></span> 文件管理</div>
      <h1 id="page-title">设置</h1>
      <p>管理外观、服务器启动参数、快捷目录和文件偏好。</p>
    </div>
  </section>

  <div class="settings-panels">
    <p v-if="settings.configError" class="notice notice-error" role="alert">待重启配置当前无法验证：{{ settings.configError }}。运行中的目录仍可使用，修正启动参数后再重启。</p>
    <section v-if="storage" class="file-panel settings-panel" aria-label="存储空间"><StoragePanel :storage="storage" /></section>
    <section class="file-panel settings-panel" aria-labelledby="appearance-heading">
      <h2 id="appearance-heading">外观</h2>
      <p id="theme-hint">主题立即生效，仅保存在当前浏览器。</p>
      <div class="settings-form">
        <label for="theme-preference">主题</label>
        <select id="theme-preference" v-model="theme" aria-describedby="theme-hint">
          <option value="system">跟随系统</option>
          <option value="light">浅色</option>
          <option value="dark">深色</option>
        </select>
      </div>
    </section>

    <section class="file-panel settings-panel" aria-labelledby="startup-heading">
      <h2 id="startup-heading">服务器启动参数</h2>
      <p>启动参数在服务重启后生效。由环境变量覆盖的项目为只读。</p>
      <p v-if="settings.pendingRestart" class="notice notice-warning" role="status"><AlertCircle :size="18" />已保存的启动参数尚未生效，请重启服务。</p>
      <form class="settings-form" novalidate @input="resetStartupFeedback" @submit.prevent="saveStartup">
        <div class="settings-fields">
          <div v-for="field in startupFields" :key="field.key">
            <label :for="`startup-${field.key}`">{{ field.label }}<span v-if="locked(field.key)" class="settings-lock" :title="envNames[field.key]">环境变量覆盖 · 只读</span></label>
            <input :id="`startup-${field.key}`" v-model="startup[field.key]" :placeholder="field.placeholder" :readonly="locked(field.key)" :disabled="saving" autocomplete="off" spellcheck="false" />
          </div>
          <div>
            <label for="startup-upload">单个文件上传上限（字节）<span v-if="locked('uploadLimit')" class="settings-lock" :title="envNames.uploadLimit">环境变量覆盖 · 只读</span></label>
            <input id="startup-upload" v-model="startup.uploadLimit" inputmode="numeric" :readonly="locked('uploadLimit')" :disabled="saving" />
          </div>
          <div>
            <label for="startup-cookies">Secure Cookie<span v-if="locked('secureCookies')" class="settings-lock" :title="envNames.secureCookies">环境变量覆盖 · 只读</span></label>
            <select id="startup-cookies" v-model="startup.secureCookies" :disabled="saving || locked('secureCookies')" aria-describedby="startup-cookies-hint">
              <option :value="true">开启（仅 HTTPS）</option>
              <option :value="false">关闭</option>
            </select>
            <p id="startup-cookies-hint" class="form-hint">通过 HTTPS 部署时，建议开启。</p>
          </div>
          <div>
            <label for="startup-token">访问令牌<span v-if="locked('token')" class="settings-lock" :title="envNames.token">环境变量覆盖 · 只读</span></label>
            <input id="startup-token" v-model="newToken" type="password" placeholder="留空，不更改令牌" :readonly="locked('token')" :disabled="saving" autocomplete="new-password" spellcheck="false" aria-describedby="startup-token-hint" />
            <p id="startup-token-hint" class="form-hint">现有令牌不会显示。输入新令牌可在重启后替换它。</p>
          </div>
        </div>
        <p v-if="startupError" class="notice notice-error" role="alert">{{ startupError }}</p>
        <div class="settings-actions">
          <button type="submit" class="button button-primary" :disabled="saving || settings.overridden.length === Object.keys(envNames).length"><LoaderCircle v-if="startupSaving" :size="16" class="spin" /><Save v-else :size="16" />{{ startupSaving ? '正在保存…' : '保存启动参数' }}</button>
          <span v-if="startupStatus" class="form-hint" role="status">{{ startupStatus }}</span>
        </div>
      </form>
    </section>

    <section class="file-panel settings-panel" aria-labelledby="shortcut-heading">
      <h2 id="shortcut-heading">快捷目录</h2>
      <p>添加相对于根目录的文件夹路径，例如「工作资料/草稿」。</p>
      <form class="settings-form" @input="shortcutError = ''" @submit.prevent="add(shortcut)">
        <label for="shortcut-path">目录路径</label>
        <div class="settings-actions">
          <input id="shortcut-path" v-model="shortcut" type="text" placeholder="输入目录路径" :disabled="saving" required autocomplete="off" spellcheck="false" />
          <button type="submit" class="button button-primary" :disabled="saving"><LoaderCircle v-if="adding" :size="16" class="spin" /><Plus v-else :size="16" />{{ adding ? '正在添加…' : '添加' }}</button>
          <button v-if="path && !preferences.shortcuts.includes(path)" type="button" class="button button-white" :disabled="saving" @click="add(path)">添加当前目录</button>
        </div>
        <p v-if="shortcutError" class="notice notice-error" role="alert">{{ shortcutError }}</p>
      </form>
      <ul v-if="preferences.shortcuts.length" class="shortcut-list">
        <li v-for="target in preferences.shortcuts" :key="target">
          <Folder :size="17" aria-hidden="true" /><code>{{ target }}</code>
          <button type="button" class="icon-button" :aria-label="`移除快捷目录：${target}`" title="移除快捷目录" :disabled="saving" @click="remove(target)"><X :size="17" /></button>
        </li>
      </ul>
      <p v-else class="settings-empty">还没有快捷目录。</p>
    </section>

    <section class="file-panel settings-panel" aria-labelledby="preferences-heading">
      <h2 id="preferences-heading">文件偏好</h2>
      <form class="settings-form" novalidate @input="resetPrefsFeedback" @submit.prevent="savePreferences">
        <div class="settings-fields">
          <div>
            <label for="max-mib">预览和编辑上限（MiB）</label>
            <input id="max-mib" v-model="maxMib" inputmode="decimal" placeholder="留空，不额外限制" aria-describedby="max-mib-hint" :disabled="saving" />
            <p id="max-mib-hint" class="form-hint">超过上限仍可查看详情和下载。文本始终受服务端 {{ TEXT_LIMIT / MIB }} MiB 上限约束。</p>
          </div>
          <div>
            <label for="auto-mib">自动打开阈值（MiB）</label>
            <input id="auto-mib" v-model="autoMib" inputmode="decimal" aria-describedby="auto-mib-hint" :disabled="saving" />
            <p id="auto-mib-hint" class="form-hint">达到此大小时，在编辑框或预览框中确认后才会加载内容。设为 0 则总是先确认。</p>
          </div>
          <div>
            <label for="preferred-layout">默认文件列表布局</label>
            <select id="preferred-layout" v-model="layout" aria-describedby="preferred-layout-hint" :disabled="saving">
              <option v-for="(label, key) in layoutLabels" :key="key" :value="key">{{ label }}</option>
            </select>
            <p id="preferred-layout-hint" class="form-hint">仅在浏览器未保存布局时使用。文件列表工具栏的切换只保存在当前浏览器。</p>
          </div>
        </div>
        <p v-if="prefsError" class="notice notice-error" role="alert">{{ prefsError }}</p>
        <div class="settings-actions">
          <button type="submit" class="button button-primary" :disabled="saving"><LoaderCircle v-if="prefsSaving" :size="16" class="spin" /><Save v-else :size="16" />{{ prefsSaving ? '正在保存…' : '保存文件偏好' }}</button>
          <span v-if="prefsStatus" class="form-hint" role="status">{{ prefsStatus }}</span>
        </div>
      </form>
    </section>
  </div>
</template>
