<!-- [入口在哪] 顶部横栏左侧「问序」方印返回工作台；桌面横向导航直达工作台/我的问卷/问卷广场/已归档/平台管理/账户设置，移动端收入原生 dialog；公开路由与未登录访客广场共用同一顶栏的公共操作区 -->
<!-- [用户在第 1 步后悔了怎么删/退] 头像直达账户设置，桌面顶栏与移动导航常驻退出登录；退出经路由 beforeResolve 守卫成功后才撤销会话，会话过期弹窗保留「退出并稍后处理」 -->
<!-- [主提交通道在哪] 各视图页头与固定底栏的页面主按钮；未登录访客广场顶栏提供「登录 / 发布问卷」，重新登录弹窗由表单主按钮提交 -->
<!-- 纸本与松烟墨布局共用浅深主题；会话过期时保留当前页面与未保存输入。 -->
<script setup lang="ts">
import { computed, defineAsyncComponent, onBeforeUnmount, ref, watch } from 'vue'
import { RouterLink, RouterView, useRoute, useRouter } from 'vue-router'
import { Button as TButton, Message as TMessage } from 'tdesign-vue-next'
import { themeOptions, useAppearance, useAuth, useNotice } from './stores'
import type { Theme } from './stores'
import { message } from './api'
import Icons from './components/Icons.vue'
import Icon from './components/Icon.vue'
import Modal from './components/Modal.vue'

const AuthForm = defineAsyncComponent(() => import('./components/AuthForm.vue'))

const route = useRoute()
const router = useRouter()
const appearance = useAppearance()
const auth = useAuth()
const notice = useNotice()
const mobileOpen = ref(false)
const mobileDialog = ref<HTMLDialogElement>()
const themeMenu = ref<HTMLDetailsElement>()
/** 未登录访客访问免登录公开路由（如 /plaza）时与 standalone 共用公共外壳；已登录师生保留工作台导航。 */
const publicShell = computed(
  () => Boolean(route.meta.standalone) || (Boolean(route.meta.public) && !auth.user),
)
/** 引擎状态来自真实加载结果；只在工作台外壳按需动态导入，登录页与访客广场不为顶栏提前拉取 wasm。 */
const wasmReady = ref(false)
let engineRequested = false
async function loadEngineStatus() {
  if (engineRequested) return
  engineRequested = true
  try {
    wasmReady.value = (await import('./wasm/index')).wasmReady
  } catch {
    wasmReady.value = false
  }
}
watch(
  [() => route.matched.length, publicShell],
  ([matched, value]) => {
    if (matched && !value) void loadEngineStatus()
  },
  { immediate: true },
)
const links = computed(() => [
  { to: '/', label: '工作台', icon: 'home' },
  { to: '/surveys', label: '我的问卷', icon: 'forms' },
  { to: '/plaza', label: '问卷广场', icon: 'compass' },
  { to: '/archive', label: '已归档', icon: 'archive' },
  ...(auth.user?.role === 'admin' ? [{ to: '/admin', label: '平台管理', icon: 'people' }] : []),
  { to: '/settings', label: '账户设置', icon: 'person' },
])
const themes = themeOptions('系统')
const fallbackTheme = { value: 'system', label: '系统', icon: 'desktop' } as const
const currentTheme = computed(
  () => themes.find((theme) => theme.value === appearance.preference) ?? fallbackTheme,
)
const engineStatus = computed(() => (wasmReady.value ? 'WASM 已就绪' : 'WASM 未就绪'))
const engineTitle = computed(() =>
  wasmReady.value ? '规则引擎已就绪。' : '规则引擎尚未就绪，编辑或填报时会重新加载。',
)
const usernameInitial = computed(() => auth.user?.username.slice(0, 1).toUpperCase() ?? '')
const wideMain = computed(() => route.name === 'editor' || route.name === 'reports')
function selected(path: string) {
  return path === '/' ? route.path === '/' : route.path.startsWith(path)
}
function closeThemeMenu() {
  themeMenu.value?.removeAttribute('open')
}
function chooseTheme(theme: Theme) {
  appearance.setTheme(theme)
  closeThemeMenu()
}
function expired() {
  if (route.meta.auth) auth.expired = true
}
window.addEventListener('session-expired', expired)
onBeforeUnmount(() => window.removeEventListener('session-expired', expired))
async function logout(): Promise<void> {
  closeMobile()
  closeThemeMenu()
  let logoutError: unknown = null
  // 在离开守卫放行后、路由提交前撤销会话：取消离开不破坏当前会话，登出失败也不切去登录页。
  const stop = router.beforeResolve(async (to) => {
    if (to.name !== 'login') return true
    stop()
    try {
      await auth.logout()
    } catch (error) {
      logoutError = error
      return false
    }
    return true
  })
  try {
    const failure = await router.push('/login')
    if (logoutError) {
      notice.show(message(logoutError))
      return
    }
    if (!failure) notice.show('已退出登录。')
  } finally {
    stop()
  }
}
function closeMobile() {
  mobileOpen.value = false
  mobileDialog.value?.close()
}
function openMobile() {
  closeThemeMenu()
  mobileOpen.value = true
  mobileDialog.value?.showModal()
}
watch(
  () => route.fullPath,
  () => {
    closeMobile()
    closeThemeMenu()
  },
)
</script>
<template>
  <Icons />
  <a class="skip-link" href="#main-content">跳至主要内容</a>
  <template v-if="route.matched.length">
    <dialog
      v-if="!publicShell"
      ref="mobileDialog"
      class="mobile-nav mobile-nav-dialog"
      aria-label="工作区导航"
      @close="mobileOpen = false"
      @cancel="mobileOpen = false"
    >
      <div class="mobile-nav-inner">
        <div class="actions between">
          <RouterLink class="text-button brand" to="/" aria-label="问序工作台" @click="closeMobile">
            <span class="brand-mark" aria-hidden="true">问</span>
            <strong class="brand-name">问序</strong>
          </RouterLink>
          <TButton variant="text" shape="square" aria-label="关闭导航" @click="closeMobile">
            <Icon name="close" />
          </TButton>
        </div>
        <nav class="mobile-nav-list" aria-label="工作区导航">
          <RouterLink
            v-for="link in links"
            :key="link.to"
            class="text-button nav-link"
            :class="{ 'is-active': selected(link.to) }"
            :aria-current="selected(link.to) ? 'page' : undefined"
            :to="link.to"
            @click="closeMobile"
          >
            <Icon :name="link.icon" />
            <span>{{ link.label }}</span>
          </RouterLink>
        </nav>
        <div class="mobile-nav-footer">
          <span class="edition-tag" :class="{ accent: wasmReady }" :title="engineTitle">
            {{ engineStatus }}
          </span>
          <span class="subtle">{{ auth.user?.username }}</span>
          <TButton class="ghost-danger" variant="text" type="button" @click="logout">
            <span class="button-content">
              <Icon name="logout" />
              <span>退出登录</span>
            </span>
          </TButton>
        </div>
      </div>
    </dialog>
    <div class="app" :class="{ 'public-shell': publicShell }">
      <header class="topbar">
        <RouterLink
          class="text-button brand"
          :to="publicShell && !auth.user ? '/plaza' : '/'"
          aria-label="问序"
        >
          <span class="brand-mark" aria-hidden="true">问</span>
          <strong class="brand-name">问序</strong>
        </RouterLink>
        <nav v-if="!publicShell" class="site-nav" aria-label="工作区导航">
          <RouterLink
            v-for="link in links"
            :key="link.to"
            class="text-button nav-link"
            :class="{ 'is-active': selected(link.to) }"
            :aria-current="selected(link.to) ? 'page' : undefined"
            :to="link.to"
          >
            <Icon :name="link.icon" />
            <span>{{ link.label }}</span>
          </RouterLink>
        </nav>
        <div class="topbar-actions">
          <template v-if="publicShell">
            <RouterLink v-if="auth.user" class="text-button" to="/">
              <Icon name="home" />
              <span>返回工作台</span>
            </RouterLink>
            <RouterLink
              v-if="!auth.user && (route.name === 'login' || route.name === 'register')"
              class="text-button"
              to="/plaza"
            >
              <Icon name="compass" />
              <span>问卷广场</span>
            </RouterLink>
            <RouterLink
              v-if="!auth.user && route.name === 'plaza'"
              class="button public-cta"
              to="/login"
            >
              登录 / 发布问卷
            </RouterLink>
          </template>
          <template v-else>
            <span class="edition-tag" :class="{ accent: wasmReady }" :title="engineTitle">
              {{ engineStatus }}
            </span>
            <RouterLink class="text-button" to="/settings" title="账户设置">
              <span class="brand-mark" aria-hidden="true">{{ usernameInitial }}</span>
              <span class="truncate account-name">{{ auth.user?.username }}</span>
            </RouterLink>
            <TButton
              class="ghost-danger"
              variant="text"
              shape="square"
              aria-label="退出登录"
              @click="logout"
            >
              <Icon name="logout" />
            </TButton>
            <TButton
              class="nav-trigger"
              variant="text"
              shape="square"
              type="button"
              aria-label="打开导航"
              :aria-expanded="mobileOpen"
              @click="openMobile"
            >
              <Icon name="menu" />
            </TButton>
          </template>
          <details ref="themeMenu" class="theme-menu">
            <summary
              class="text-button theme-trigger"
              :aria-label="`外观主题：${currentTheme.label}`"
              :title="`外观主题：${currentTheme.label}`"
            >
              <Icon :name="currentTheme.icon" />
              <span class="theme-label">{{ currentTheme.label }}</span>
            </summary>
            <div class="panel theme-panel" role="group" aria-label="选择外观主题">
              <TButton
                v-for="theme in themes"
                :key="theme.value"
                class="theme-option"
                :theme="appearance.preference === theme.value ? 'primary' : 'default'"
                variant="text"
                :aria-pressed="appearance.preference === theme.value"
                @click="chooseTheme(theme.value)"
              >
                <span class="button-content">
                  <Icon :name="theme.icon" />
                  <span>{{ theme.label }}</span>
                </span>
              </TButton>
            </div>
          </details>
        </div>
      </header>
      <main
        id="main-content"
        class="main-content"
        :class="{
          home: !publicShell && route.name === 'home',
          wide: wideMain,
          'public-main': publicShell,
        }"
        tabindex="-1"
      >
        <RouterView :key="String(route.name) + String(route.params.id || '')" />
      </main>
    </div>
  </template>
  <div v-if="notice.text" class="notice-host no-print" role="status">
    <TMessage theme="info" :duration="0" :close-btn="true" @close="notice.text = ''">
      <template #icon><Icon name="info" /></template>
      {{ notice.text }}
    </TMessage>
  </div>
  <Modal v-if="auth.expired && route.meta.auth" title="请重新登录" :dismissible="false">
    <p class="subtle mb">会话已过期，当前页面的输入仍然保留。登录后可继续操作。</p>
    <AuthForm :initial-username="auth.user?.username" />
    <template #footer>
      <TButton class="ghost-danger" variant="text" @click="logout">退出并稍后处理</TButton>
    </template>
  </Modal>
</template>
<style scoped>
.app {
  display: flex;
  flex-direction: column;
  min-height: 100dvh;
}
.topbar {
  position: sticky;
  top: 0;
  z-index: 50;
  display: flex;
  align-items: center;
  gap: 20px;
  height: var(--topbar-height);
  padding: 0 max(4%, calc((100% - 1280px) / 2));
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border-hairline);
}
.brand {
  gap: 10px;
  flex-shrink: 0;
  color: var(--text-primary);
}
.brand-name {
  font-family: var(--font-serif);
  font-size: 20px;
}
.site-nav {
  display: flex;
  align-self: stretch;
  gap: 2px;
  min-width: 0;
}
.nav-link {
  justify-content: flex-start;
  padding: 0 10px;
}
.nav-link.is-active {
  color: var(--text-primary);
  box-shadow: inset 0 -2px 0 var(--accent);
}
.topbar-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
  min-width: 0;
}
.account-name {
  max-width: 9em;
}
.public-cta {
  border-color: var(--accent);
  background: var(--accent);
  color: var(--accent-on-fill);
}
.public-cta:hover {
  border-color: var(--accent-hover);
  background: var(--accent-hover);
}
.theme-menu {
  position: relative;
}
.theme-trigger {
  list-style: none;
  cursor: pointer;
}
.theme-trigger::-webkit-details-marker {
  display: none;
}
.theme-panel {
  position: absolute;
  top: calc(100% + 8px);
  right: 0;
  z-index: 60;
  min-width: 156px;
  padding: 6px;
}
.theme-option {
  display: flex;
  justify-content: flex-start;
  margin-top: 2px;
}
.button-content {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.nav-trigger {
  display: none;
}
.main-content {
  flex: 1;
  min-width: 0;
  padding: 36px max(5%, calc((100% - 1184px) / 2)) 56px;
}
.main-content.wide {
  padding-inline: max(3%, calc((100% - 1400px) / 2));
}
.main-content.home,
.main-content.public-main {
  padding: 0;
}
.mobile-nav {
  position: fixed;
  inset: 0 auto 0 0;
  width: min(320px, 86vw);
  max-height: 100dvh;
  margin: 0;
  padding: 0;
  border: 0;
  background: var(--bg-surface);
}
.mobile-nav::backdrop {
  background: rgba(24, 23, 21, 0.42);
}
.mobile-nav-inner {
  display: flex;
  flex-direction: column;
  gap: 14px;
  height: 100%;
  padding: 18px 16px;
  overflow-y: auto;
}
.mobile-nav-list {
  display: grid;
  gap: 4px;
}
.mobile-nav-list .nav-link {
  min-height: 42px;
}
.mobile-nav-list .nav-link.is-active {
  background: var(--accent-soft);
  color: var(--accent);
  box-shadow: none;
}
.mobile-nav-footer {
  display: grid;
  justify-items: start;
  gap: 10px;
  margin-top: auto;
}
.notice-host {
  position: fixed;
  right: 16px;
  bottom: 16px;
  z-index: 6000;
  max-width: min(420px, calc(100vw - 32px));
}
@media (max-width: 1120px) {
  .site-nav {
    display: none;
  }
  .nav-trigger {
    display: inline-flex;
  }
}
@media (max-width: 760px) {
  .topbar {
    padding: 0 12px;
  }
  .account-name,
  .theme-label {
    display: none;
  }
}
</style>
