//! 会话仅保存在内存，只有外观偏好写入本地存储。
import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { api, ApiError, message } from './api.ts'
import type { User } from './types.ts'

export const useAuth = defineStore('auth', () => {
  const user = ref<User | null>(null)
  // 仅在本 store 内记录恢复是否已完成，外部不读取，因此不需要响应式。
  let initialized = false
  const expired = ref(false)
  const restoreError = ref('')
  let restoring: Promise<void> | null = null
  async function restore() {
    if (initialized) return
    if (restoring) return restoring
    restoring = (async () => {
      try {
        user.value = await api<User>('/api/auth/me')
        restoreError.value = ''
        initialized = true
      } catch (error) {
        // 只有明确的未登录才是终态；瞬时故障保留未初始化，下次导航或重试会再请求。
        if (error instanceof ApiError && error.status === 401) {
          initialized = true
          restoreError.value = ''
        } else restoreError.value = message(error)
      } finally {
        restoring = null
      }
    })()
    return restoring
  }
  async function login(username: string, password: string) {
    user.value = await api<User>('/api/auth/login', 'POST', { username, password })
    expired.value = false
    initialized = true
    restoreError.value = ''
  }
  async function logout() {
    await api('/api/auth/logout', 'POST')
    user.value = null
    expired.value = false
  }
  return { user, expired, restoreError, restore, login, logout }
})

// 与 styles.css 的 --bg-canvas 一一对应；改动主题底色时同步 index.html 的首绘脚本。
const CANVAS_COLORS = { light: '#f5f2eb', dark: '#121210' } as const

export type Theme = 'light' | 'dark' | 'system'
export type ThemeOption = { value: Theme; label: string; icon: string }
/** 侧栏与账户设置共享浅色/深色选项；系统项文案由各自入口保留。 */
export function themeOptions(systemLabel: string): ThemeOption[] {
  return [
    { value: 'light', label: '浅色', icon: 'sun' },
    { value: 'dark', label: '深色', icon: 'moon' },
    { value: 'system', label: systemLabel, icon: 'desktop' },
  ]
}
export const useAppearance = defineStore('appearance', () => {
  const preference = ref<Theme>('system')
  const systemDark = ref(matchMedia('(prefers-color-scheme: dark)').matches)
  try {
    const saved = localStorage.getItem('wenxu-theme')
    if (saved === 'light' || saved === 'dark' || saved === 'system') preference.value = saved
  } catch {}
  const dark = computed(
    () => preference.value === 'dark' || (preference.value === 'system' && systemDark.value),
  )
  function apply() {
    const root = document.documentElement
    const mode = dark.value ? 'dark' : 'light'
    root.dataset.theme = mode
    // TDesign 设计令牌与数据属性共用同一份深浅偏好。
    root.setAttribute('theme-mode', mode)
    document
      .querySelector('meta[name="theme-color"]')
      ?.setAttribute('content', dark.value ? CANVAS_COLORS.dark : CANVAS_COLORS.light)
  }
  function setTheme(theme: Theme) {
    preference.value = theme
    apply()
    try {
      localStorage.setItem('wenxu-theme', theme)
    } catch {}
  }
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', (event) => {
    systemDark.value = event.matches
    apply()
  })
  apply()
  return { preference, dark, setTheme }
})

export const useNotice = defineStore('notice', () => {
  const text = ref('')
  let timer: ReturnType<typeof setTimeout>
  function show(value: string) {
    text.value = value
    clearTimeout(timer)
    timer = setTimeout(() => {
      text.value = ''
    }, 4500)
  }
  return { text, show }
})

export type PasswordProblem = 'length' | 'mismatch'
/** 登录、注册与改密共用的密码规则；具体错误文案由各表单按场景提供。 */
export function passwordProblem(password: string, confirmation?: string): PasswordProblem | null {
  const length = [...password].length
  if (length < 8 || length > 128) return 'length'
  if (confirmation !== undefined && password !== confirmation) return 'mismatch'
  return null
}
