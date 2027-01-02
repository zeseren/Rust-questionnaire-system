<!-- [入口在哪] 账户设置页：个人账户面板右侧就地提供「退出当前登录」，密码表单独立成卡。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 密码表单底部左侧「清空输入」随时撤销本次编辑；退出登录无需进入任何子流程。 -->
<!-- [主提交通道在哪] 密码表单底部右侧全页唯一主按钮「更新密码」；退出登录使用低饱和幽灵按钮。 -->
<!-- 修改密码成功后撤销前端登录态，与后端的全设备会话失效保持一致。 -->
<script setup lang="ts">
import { ref } from 'vue'
import { useRouter } from 'vue-router'
import {
  Button as TButton,
  Input as TInput,
  RadioGroup as TRadioGroup,
  type RadioValue,
} from 'tdesign-vue-next'
import { api, message } from '../api'
import { passwordProblem, themeOptions, useAppearance, useAuth, useNotice } from '../stores'
import ErrorNotice from '../components/ErrorNotice.vue'
const auth = useAuth()
const appearance = useAppearance()
const notice = useNotice()
const router = useRouter()
const oldPassword = ref('')
const newPassword = ref('')
const confirmation = ref('')
const error = ref('')
const accountError = ref('')
const busy = ref(false)
const themes = themeOptions('跟随系统').map(({ value, label }) => ({ value, label }))
function selectTheme(value: RadioValue) {
  if (value === 'light' || value === 'dark' || value === 'system') appearance.setTheme(value)
}
function resetForm() {
  oldPassword.value = ''
  newPassword.value = ''
  confirmation.value = ''
  error.value = ''
}
async function logoutCurrent() {
  accountError.value = ''
  try {
    await auth.logout()
  } catch (reason) {
    accountError.value = message(reason)
    return
  }
  await router.replace('/login')
}
async function changePassword() {
  error.value = ''
  const problem = passwordProblem(newPassword.value, confirmation.value)
  if (problem === 'length') {
    error.value = '新密码长度需为 8–128 个字符。'
    return
  }
  if (problem === 'mismatch') {
    error.value = '两次输入的新密码不一致。'
    return
  }
  busy.value = true
  try {
    await api('/api/auth/password', 'PUT', {
      old_password: oldPassword.value,
      new_password: newPassword.value,
    })
    auth.user = null
    auth.expired = false
    oldPassword.value = ''
    newPassword.value = ''
    confirmation.value = ''
    notice.show('密码已修改，所有设备需重新登录。')
    await router.replace('/login')
  } catch (reason) {
    error.value = message(reason)
  } finally {
    busy.value = false
  }
}
</script>
<template>
  <div class="page-heading">
    <div>
      <p class="eyebrow">ACCOUNT &amp; APPEARANCE</p>
      <h1>账户设置</h1>
      <p class="heading-note">让工作区更适合你。</p>
    </div>
  </div>
  <div class="settings-layout">
    <section class="panel">
      <div class="panel-header">
        <h2>个人账户</h2>
        <TButton
          theme="default"
          variant="text"
          class="danger-text"
          type="button"
          @click="logoutCurrent"
        >
          退出当前登录
        </TButton>
      </div>
      <ErrorNotice :message="accountError" />
      <div class="account-grid">
        <div>
          <span class="hint">用户名</span>
          <strong>{{ auth.user?.username }}</strong>
        </div>
        <div>
          <span class="hint">账户角色</span>
          <strong>{{ auth.user?.role === 'admin' ? '平台管理员' : '普通用户' }}</strong>
        </div>
      </div>
    </section>
    <section class="panel">
      <h2>外观</h2>
      <p class="subtle mt">温润纸本与松烟墨排版，让问卷编纂与阅读保持专注。</p>
      <div class="settings-themes" role="group" aria-label="选择外观主题">
        <TRadioGroup
          :value="appearance.preference"
          :options="themes"
          theme="button"
          variant="outline"
          @change="selectTheme"
        />
      </div>
    </section>
    <section class="panel">
      <h2>修改密码</h2>
      <p class="hint mt mb">修改成功后，所有设备（包括当前设备）都需要重新登录。</p>
      <form class="form-stack" @submit.prevent="changePassword">
        <ErrorNotice :message="error" />
        <label class="field">
          当前密码
          <TInput
            v-model="oldPassword"
            type="password"
            autocomplete="current-password"
            :disabled="busy"
          />
        </label>
        <div class="field-row">
          <label class="field">
            新密码
            <TInput
              v-model="newPassword"
              type="password"
              autocomplete="new-password"
              :disabled="busy"
            />
          </label>
          <label class="field">
            确认新密码
            <TInput
              v-model="confirmation"
              type="password"
              autocomplete="new-password"
              :disabled="busy"
            />
          </label>
        </div>
        <div class="actions between">
          <TButton
            theme="default"
            variant="text"
            class="danger-text"
            type="button"
            :disabled="busy || (!oldPassword && !newPassword && !confirmation)"
            @click="resetForm"
          >
            清空输入
          </TButton>
          <TButton theme="primary" size="large" type="submit" :disabled="busy">
            {{ busy ? '正在修改…' : '更新密码' }}
          </TButton>
        </div>
      </form>
    </section>
  </div>
</template>
<style scoped>
.settings-themes :deep(.t-radio-group) {
  width: 100%;
  flex-wrap: nowrap;
}
.settings-themes :deep(.t-radio-button) {
  flex: 1;
  justify-content: center;
}
</style>
