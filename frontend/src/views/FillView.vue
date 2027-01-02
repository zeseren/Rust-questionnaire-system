<!-- [入口在哪] 公开填写链接 /s/:id（支持 ?ch= 渠道参数）；先展示免登录问卷说明，再按定时开放、登录与口令门禁逐级解锁题面。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 门禁与重新登录弹窗常驻「返回首页」，题面底部固定栏左侧常驻「清空重填」。 -->
<!-- [主提交通道在哪] 门禁解锁与题面底部固定栏右侧各自保持唯一主按钮：「验证口令并进入 / 下一步 / 提交答卷 / 重试原提交」。 -->
<!-- 提交结果未知时冻结原载荷（含渠道标识）与幂等标识，重试不会悄悄创建第二次提交；未提交的填写进度按版本暂存在本地。 -->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef } from 'vue'
import { onBeforeRouteLeave, RouterLink, useRoute } from 'vue-router'
import { Button as TButton, Input as TInput } from 'tdesign-vue-next'
import { api, ApiError, message } from '../api'
import { dateTime, isUnknownArray, sanitizeChannel, shareLink } from '../format'
import { decode } from '../json'
import {
  ANONYMOUS_SCOPE,
  clampDurationMs,
  draftKeyFor,
  freezePending,
  isRestorablePendingScope,
  parseStoredDurationMs,
  pendingKeyFor,
  pendingScopeFromKey,
  scopeFor,
} from '../pending-submission'
import type { FrozenPending } from '../pending-submission'
import { useAuth } from '../stores'
import { newId } from '../uuid'
import type { Answer, PublicSurvey, PublicSurveyMeta, Receipt } from '../types'
import FlowFields from '../components/FlowFields.vue'
import AuthForm from '../components/AuthForm.vue'
import Modal from '../components/Modal.vue'
import Icon from '../components/Icon.vue'
import ErrorNotice from '../components/ErrorNotice.vue'
import LoadingState from '../components/LoadingState.vue'
const route = useRoute()
const auth = useAuth()
const id = String(route.params.id)
/** 从 URL 查询参数 ?ch= 提取并清洗后的分发渠道标识；首次冻结提交时固化进载荷。 */
const initialChannel = sanitizeChannel(route.query.ch)
/** 本地暂存按问卷与发布版本隔离，换版本后不会把旧输入带到新题面。 */
interface FillDraft {
  events?: unknown[]
  /** 跨刷新累计的页面活跃作答耗时（毫秒）。 */
  duration_ms?: number
}
/** 题面载入时的账号快照：草稿与未决提交都只使用这个作用域。 */
interface LoadedScope {
  scope: string
  versionId: string
}
const meta = shallowRef<PublicSurveyMeta | null>(null)
const survey = shallowRef<PublicSurvey | null>(null)
const receipt = shallowRef<Receipt | null>(null)
const receiptPanel = ref<HTMLElement | null>(null)
const flowDraft = ref<unknown[]>([])
const errors = ref<Record<string, string>>({})
const error = ref('')
const errorCode = ref('')
const loading = ref(true)
const busy = ref(false)
const loginNeeded = ref(false)
const uncertain = ref(false)
const versionChanged = ref(false)
/** 当前登录账号与冻结提交账号不一致：保留原提交，只提示切回原账号。 */
const accountMismatch = ref(false)
const replayed = ref<{ applied: number; total: number } | null>(null)
const pending = shallowRef<FrozenPending | null>(null)
const loadedScope = shallowRef<LoadedScope | null>(null)
const flowFields = ref<InstanceType<typeof FlowFields>>()
const flowAnswered = ref(0)
/** 服务端时间与本机时钟的偏移量（毫秒）：用于校准未开放倒计时，防止终端时钟不准。 */
const clockOffsetMs = ref(0)
const nowMs = ref(Date.now())
/** 已验证通过的访问口令仅驻留内存，绝不写入 localStorage。 */
const accessCode = ref('')
const accessCodeInput = ref('')
const accessCodeError = ref('')
const unlocking = ref(false)
const accessCodeModal = ref(false)
/** 口令门禁既来自 /meta，也可由题面 403 触发，避免 /meta 过期时永久停在加载态。 */
const accessCodeRequired = ref(false)
/** 本地存在账号作用域未决提交但当前未登录匹配账号：登录后单独恢复，不自动提交。 */
const pendingNeedsLogin = ref(false)
/** /meta 因满额失败时保留终态提示，供恢复本地未决并重试原提交。 */
const quotaReached = ref(false)
let saveTimer: ReturnType<typeof setTimeout> | undefined
let countdownTimer: ReturnType<typeof setInterval> | undefined
let disposed = false
let metaRequest = 0
let surveyRequest = 0
/** 跨刷新或页面隐藏前已累计的作答耗时（毫秒）。 */
let accumulatedDurationMs = 0
/** 当前页面可见作答片段的起始高精度时间戳；未就绪或切后台时为 null。 */
let activeStartAt: number | null = null
function nowPerf(): number {
  return typeof performance !== 'undefined' ? performance.now() : Date.now()
}
function currentDurationMs(): number {
  const live = activeStartAt == null ? 0 : Math.max(0, nowPerf() - activeStartAt)
  return clampDurationMs(accumulatedDurationMs + live)
}
function startDurationTimer(baseMs = 0) {
  if (disposed) return
  accumulatedDurationMs = clampDurationMs(baseMs)
  activeStartAt =
    typeof document !== 'undefined' && document.visibilityState === 'hidden' ? null : nowPerf()
}
function pauseDurationTimer() {
  if (activeStartAt == null) return
  accumulatedDurationMs = currentDurationMs()
  activeStartAt = null
}
function resumeDurationTimer() {
  if (disposed || !survey.value || receipt.value || activeStartAt != null) return
  activeStartAt = nowPerf()
}
function stopDurationTimer() {
  accumulatedDurationMs = 0
  activeStartAt = null
}
function onVisibilityChange() {
  if (disposed || !survey.value || receipt.value) return
  if (document.visibilityState === 'hidden') {
    pauseDurationTimer()
    writeDraft()
  } else {
    resumeDurationTimer()
  }
}
/**
 * 「登录限次」且本次加载时没有会话：先展示上下文与登录引导，不直接撞 401。
 * 显隐只在加载流程与登录成功回调里切换，不随 auth.user 立即隐藏——auth.login 一赋值就
 * 卸载面板，会让表单在 await 之后发出的 success 事件被 Vue 丢弃，题面便不再加载。
 */
const loginPanel = ref(false)
const draftKey = computed(() =>
  loadedScope.value ? draftKeyFor(id, loadedScope.value.versionId, loadedScope.value.scope) : '',
)
const openAtMs = computed(() => {
  const raw = meta.value?.open_at
  if (!raw) return null
  const parsed = Date.parse(raw)
  return Number.isNaN(parsed) ? null : parsed
})
const remainingOpenMs = computed(() =>
  openAtMs.value == null ? 0 : Math.max(0, openAtMs.value - (nowMs.value + clockOffsetMs.value)),
)
const notYetOpen = computed(() => !!meta.value && !survey.value && remainingOpenMs.value > 0)
const accessCodePanel = computed(
  () =>
    !!meta.value &&
    !survey.value &&
    !notYetOpen.value &&
    !loginPanel.value &&
    accessCodeRequired.value,
)
const countdown = computed(() => {
  const totalSeconds = Math.max(0, Math.ceil(remainingOpenMs.value / 1000))
  const days = Math.floor(totalSeconds / 86400)
  const hours = Math.floor((totalSeconds % 86400) / 3600)
  const minutes = Math.floor((totalSeconds % 3600) / 60)
  const seconds = totalSeconds % 60
  const pad = (value: number) => String(value).padStart(2, '0')
  const hms = `${pad(hours)}:${pad(minutes)}:${pad(seconds)}`
  return {
    days,
    hours: pad(hours),
    minutes: pad(minutes),
    seconds: pad(seconds),
    text: days > 0 ? `${days} 天 ${hms}` : hms,
  }
})
const maxResponses = computed(() =>
  survey.value ? survey.value.max_responses : (meta.value?.max_responses ?? null),
)
const remainingResponses = computed(() =>
  survey.value ? survey.value.remaining_responses : (meta.value?.remaining_responses ?? null),
)
const quotaTight = computed(() => {
  if (maxResponses.value == null || remainingResponses.value == null) return false
  return remainingResponses.value <= 10 || remainingResponses.value / maxResponses.value <= 0.2
})
const terminalStatus = computed(() => {
  if (meta.value || survey.value) return null
  if (quotaReached.value || errorCode.value === 'quota_reached') {
    return {
      eyebrow: '回收已满额 · QUOTA REACHED',
      title: '有效回收份数已满',
      detail: error.value || '这份问卷已达到设定的有效回收上限并自动停止采集，感谢你的关注。',
      retry: false,
    }
  }
  if (errorCode.value === 'not_yet_open') {
    return {
      eyebrow: '尚未开放 · NOT YET OPEN',
      title: '问卷尚未到达开放时间',
      detail: error.value || '当前未到发布者设定的开放时间，请稍后刷新状态。',
      retry: true,
    }
  }
  return null
})
function stopCountdown() {
  if (countdownTimer !== undefined) {
    clearInterval(countdownTimer)
    countdownTimer = undefined
  }
}
function startCountdown() {
  stopCountdown()
  if (disposed || !meta.value || survey.value) return
  nowMs.value = Date.now()
  if (remainingOpenMs.value <= 0) return
  countdownTimer = setInterval(() => {
    if (disposed) {
      stopCountdown()
      return
    }
    nowMs.value = Date.now()
    if (remainingOpenMs.value <= 0) {
      stopCountdown()
      void proceedAfterOpen()
    }
  }, 1000)
}
/** 当前要核对的账号：匿名始终 anonymous；登录限次缺账号时为 null，不降级为匿名。 */
function currentScope(): string | null {
  return scopeFor(survey.value?.mode, auth.user?.id ?? null)
}
/** 账号与冻结作用域不一致的唯一出口：保留原提交，锁定表单并引导切回原账号。 */
function rejectAccount() {
  accountMismatch.value = true
  loginNeeded.value = true
  error.value = '当前登录账号与原提交账号不一致，请切回原账号后重试；原回答与提交标识仍然保留。'
}
function flowChanged(count: number) {
  flowAnswered.value = count
  errors.value = {}
  releasePendingForEditing()
  clearTimeout(saveTimer)
  saveTimer = setTimeout(writeDraft, 400)
}
/** 0/0 表示本次没有可提示的暂存；全量、部分与全失败三种结果都必须明确告知。 */
const replayNotice = computed(() => {
  const info = replayed.value
  if (!info || info.total <= 0) return ''
  if (info.applied >= info.total) return '已恢复上次未提交的全部填写进度，可继续填写或清空重试。'
  if (info.applied <= 0)
    return '上次未提交的填写进度与当前题面不兼容，未能恢复；当前为空白，请重新填写或清空暂存。'
  return `已恢复上次未提交填写进度的前 ${info.applied} 项（共 ${info.total} 项），其余内容与当前题面不兼容，未恢复。可继续填写或清空重试。`
})
function replayedDraft(applied: number, total: number) {
  replayed.value = { applied, total }
  if (total > 0 && applied <= 0) startDurationTimer(0)
}
/** 本地存储是浏览器侧的不可信边界：读写失败或内容损坏一律当作“没有”，不打断填写。 */
function readStored(key: string): unknown {
  try {
    const raw = localStorage.getItem(key)
    return raw ? decode<unknown>(raw) : null
  } catch {
    return null
  }
}
function writeStored(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value))
  } catch {
    // 隐私模式等存储不可用时静默跳过，填写本身不受影响。
  }
}
function removeStored(key: string) {
  try {
    localStorage.removeItem(key)
  } catch {}
}
function readDraft(key: string): FillDraft | null {
  const draft = readStored(key)
  if (typeof draft !== 'object' || draft === null || !('events' in draft)) return null
  if (!isUnknownArray(draft.events)) return null
  const duration_ms = 'duration_ms' in draft ? parseStoredDurationMs(draft.duration_ms) : 0
  return { events: draft.events, duration_ms }
}
/** 立即写入当前进度；提交成功后回执已存在，不再改写本地暂存。 */
function writeDraft() {
  if (!draftKey.value || receipt.value) return
  const events = flowFields.value?.events() ?? []
  if (!events.length) {
    // 恢复失败时保留原暂存，等用户明确清空；不能让重放后的空事件把它悄悄删掉。
    const failedReplay = replayed.value && replayed.value.applied < replayed.value.total
    if (!failedReplay) clearDraft()
    return
  }
  writeStored(draftKey.value, { events, duration_ms: currentDurationMs() })
}
function readPending(scope: string): FrozenPending | null {
  // 作用域只来自存储键；本地载荷仍按不可信输入校验，形状完整才冻结。
  return freezePending(readStored(pendingKeyFor(id, scope)), scope)
}
function writePending(frozen: FrozenPending) {
  // 仅持久化提交载荷，访问口令只驻留内存绝不落盘。
  writeStored(pendingKeyFor(id, frozen.scope), frozen.payload)
}
/** 口令错误后取消重新验证并继续编辑：释放未入库的冻结载荷，下次提交按新答案重新冻结。 */
function releasePendingForEditing() {
  if (!pending.value || uncertain.value || busy.value) return
  const scope = pending.value.scope
  pending.value = null
  accessCodeModal.value = false
  removeStored(pendingKeyFor(id, scope))
}
function storedPendingScopes(): string[] {
  const scopes: string[] = []
  try {
    for (let index = 0; index < localStorage.length; index += 1) {
      const key = localStorage.key(index)
      if (!key) continue
      const scope = pendingScopeFromKey(id, key)
      if (scope && !scopes.includes(scope)) scopes.push(scope)
    }
  } catch {
    // 存储不可读时按没有未决提交处理。
  }
  return scopes
}
/** /meta 因满额失败时单独恢复本地未决：只认同匿名或当前匹配账号作用域，且不自动提交。 */
function restoreRecoveredPending() {
  const scopes = storedPendingScopes()
  const accountId = auth.user?.id ?? null
  for (const scope of scopes) {
    if (!isRestorablePendingScope(scope, accountId)) continue
    const stored = readPending(scope)
    if (!stored) continue
    pending.value = stored
    uncertain.value = true
    accountMismatch.value = false
    pendingNeedsLogin.value = false
    return
  }
  pending.value = null
  uncertain.value = false
  // 登录后才读取对应账号的提交正文。
  pendingNeedsLogin.value = scopes.some((scope) => scope !== ANONYMOUS_SCOPE && scope !== accountId)
}
function clearDraft() {
  clearTimeout(saveTimer)
  saveTimer = undefined
  if (draftKey.value) removeStored(draftKey.value)
}
/** 流程页「清空重填」：同时丢弃已回放的进度并归零耗时，避免下次初始化又被恢复。 */
function resetFlowDraft() {
  releasePendingForEditing()
  flowDraft.value = []
  replayed.value = null
  startDurationTimer(0)
  clearDraft()
}
function applyStoredDraft(result: PublicSurvey, scope: string): number {
  flowDraft.value = []
  replayed.value = null
  const draft = readDraft(draftKeyFor(id, result.version_id, scope))
  if (!draft?.events?.length) return 0
  // 只交付事件；是否真正恢复由 FlowFields 的 replayed 事件决定，父端不提前宣告成功。
  flowDraft.value = draft.events
  return draft.duration_ms ?? 0
}
async function proceedAfterOpen() {
  if (disposed || !meta.value) return
  loginPanel.value = meta.value.mode === 'login_once' && !auth.user
  if (loginPanel.value) return
  if ((meta.value.requires_access_code || accessCodeRequired.value) && !accessCode.value) return
  await loadSurvey()
}
async function load() {
  if (disposed) return
  writeDraft()
  const request = ++metaRequest
  surveyRequest += 1
  stopCountdown()
  stopDurationTimer()
  clearTimeout(saveTimer)
  saveTimer = undefined
  loading.value = true
  unlocking.value = false
  error.value = ''
  errorCode.value = ''
  accessCodeError.value = ''
  accessCodeRequired.value = false
  loginNeeded.value = false
  loginPanel.value = false
  accessCodeModal.value = false
  pending.value = null
  pendingNeedsLogin.value = false
  uncertain.value = false
  versionChanged.value = false
  accountMismatch.value = false
  loadedScope.value = null
  quotaReached.value = false
  survey.value = null
  receipt.value = null
  replayed.value = null
  flowDraft.value = []
  flowAnswered.value = 0
  try {
    const result = await api<PublicSurveyMeta>(`/api/public/surveys/${id}/meta`)
    if (disposed || request !== metaRequest) return
    meta.value = result
    accessCodeRequired.value = result.requires_access_code
    const serverMs = Date.parse(result.server_now)
    clockOffsetMs.value = Number.isNaN(serverMs) ? 0 : serverMs - Date.now()
    nowMs.value = Date.now()
  } catch (reason) {
    if (disposed || request !== metaRequest) return
    meta.value = null
    errorCode.value = reason instanceof ApiError ? reason.code : ''
    quotaReached.value = errorCode.value === 'quota_reached'
    error.value =
      reason instanceof ApiError && reason.code === 'quota_reached'
        ? '这份问卷的有效回收份数已达上限并自动结束采集，感谢你的关注。'
        : reason instanceof ApiError && reason.code === 'not_yet_open'
          ? '这份问卷尚未到达开放时间，请稍后点击刷新查看。'
          : message(reason)
    if (quotaReached.value) restoreRecoveredPending()
    loading.value = false
    return
  }
  loading.value = false
  if (notYetOpen.value) {
    loginPanel.value = false
    startCountdown()
    return
  }
  await proceedAfterOpen()
}
function cancelAccessCodeRevalidation() {
  accessCodeModal.value = false
  accessCodeError.value = ''
  accessCodeInput.value = ''
  if (survey.value) {
    error.value = ''
    errorCode.value = ''
  }
}
function setAccessCodeInput(value: string | number | null | undefined) {
  accessCodeInput.value = value == null ? '' : String(value)
}
async function unlockWithAccessCode() {
  if (disposed || unlocking.value || busy.value) return
  accessCodeError.value = ''
  const trimmed = accessCodeInput.value.trim()
  if (!trimmed) {
    accessCodeError.value = '请输入访问口令。'
    return
  }
  if (!/^[A-Za-z0-9]{4,16}$/.test(trimmed)) {
    accessCodeError.value = '访问口令应为 4–16 位英文字母或数字，请核对后重试。'
    return
  }
  accessCode.value = trimmed
  if (accessCodeModal.value) {
    if (pending.value) pending.value = { ...pending.value, accessCode: trimmed }
    accessCodeModal.value = false
    await submit()
    return
  }
  await loadSurvey({ silentLoading: true })
}
async function loadSurvey(options: { silentLoading?: boolean } = {}) {
  if (disposed) return
  const request = ++surveyRequest
  if (options.silentLoading) unlocking.value = true
  else loading.value = true
  survey.value = null
  loadedScope.value = null
  error.value = ''
  errorCode.value = ''
  accessCodeError.value = ''
  // 题面加载时冻结账号：此后即使 auth.user 变化，草稿与未决提交也不改作用域。
  const accountId = auth.user?.id ?? null
  const requestCode = accessCode.value || undefined
  try {
    const result = await api<PublicSurvey>(
      `/api/public/surveys/${id}`,
      'GET',
      undefined,
      requestCode ? { accessCode: requestCode } : undefined,
    )
    if (disposed || request !== surveyRequest) return
    const scope = scopeFor(result.mode, accountId)
    if (!scope) {
      // 登录限次缺少账号时不能把题面落到 anonymous 作用域。
      survey.value = null
      loadedScope.value = null
      loginNeeded.value = true
      return
    }
    survey.value = result
    loadedScope.value = { scope, versionId: result.version_id }
    accessCodeRequired.value = false
    quotaReached.value = false
    versionChanged.value = false
    uncertain.value = false
    pendingNeedsLogin.value = false
    accountMismatch.value = false
    pending.value = null
    receipt.value = null
    errors.value = {}
    flowAnswered.value = 0
    accessCodeInput.value = ''
    const restoredDurationMs = applyStoredDraft(result, loadedScope.value.scope)
    startDurationTimer(restoredDurationMs)
    // 未决提交只在版本一致时回放，保证“重试原提交”沿用原来的幂等键。
    const storedPending = readPending(loadedScope.value.scope)
    if (storedPending && storedPending.payload.version_id === result.version_id) {
      pending.value = requestCode ? { ...storedPending, accessCode: requestCode } : storedPending
      uncertain.value = true
    } else if (storedPending) {
      removeStored(pendingKeyFor(id, storedPending.scope))
    }
  } catch (reason) {
    if (disposed || request !== surveyRequest) return
    if (reason instanceof ApiError) {
      errorCode.value = reason.code
      if (reason.status === 401) {
        loginNeeded.value = true
      } else if (reason.code === 'invalid_access_code' || reason.status === 403) {
        accessCodeRequired.value = true
        accessCode.value = ''
        accessCodeInput.value = ''
        accessCodeError.value = '访问口令错误，请核对大小写或向发布者确认后重试。'
      } else if (reason.status === 429 || reason.code === 'rate_limited') {
        const rateMessage = '口令验证尝试过于频繁，请稍等 1 分钟后再试。'
        if (accessCodePanel.value || options.silentLoading) accessCodeError.value = rateMessage
        else error.value = rateMessage
      } else if (reason.code === 'not_yet_open') {
        error.value = '问卷尚未到达开放时间，请稍候片刻或点击重新检查状态。'
      } else if (reason.code === 'quota_reached') {
        meta.value = null
        quotaReached.value = true
        accessCode.value = ''
        accessCodeInput.value = ''
        error.value = '这份问卷的有效回收份数已达上限，现已停止收集。'
        restoreRecoveredPending()
      } else {
        error.value = message(reason)
      }
    } else {
      error.value = message(reason)
    }
  } finally {
    if (!disposed && request === surveyRequest) {
      loading.value = false
      unlocking.value = false
    }
  }
}
function resetFill() {
  if (busy.value || uncertain.value || versionChanged.value) return
  // 恢复提示存在时即使没有答案也允许明确清空损坏或不可恢复的暂存。
  if (flowAnswered.value && !window.confirm('确定清空当前已填写的回答吗？')) return
  releasePendingForEditing()
  error.value = ''
  errors.value = {}
  flowAnswered.value = 0
  replayed.value = null
  if (flowFields.value) flowFields.value.reset()
  else {
    flowDraft.value = []
    startDurationTimer(0)
  }
  clearDraft()
}
/** 放弃冻结的未决提交并解锁表单；只在用户明确接受重复提交风险后执行。 */
function abandonPending() {
  const quotaOnly = !survey.value
  if (
    !window.confirm(
      quotaOnly
        ? '放弃后若上次提交其实已成功，将无法在本页取回原回执。确定放弃恢复吗？'
        : '如果上次提交其实已经成功，放弃后重新填写可能再提交一次（登录限次问卷仍只计入首次）。确定放弃吗？',
    )
  )
    return
  const scope = pending.value?.scope
  pending.value = null
  pendingNeedsLogin.value = false
  uncertain.value = false
  accountMismatch.value = false
  error.value = ''
  if (scope) removeStored(pendingKeyFor(id, scope))
}
function requestPendingLogin() {
  if (!pendingNeedsLogin.value || busy.value) return
  error.value = ''
  accountMismatch.value = Boolean(auth.user)
  loginNeeded.value = true
}
async function loginSuccess() {
  loginPanel.value = false
  loginNeeded.value = false
  error.value = ''
  // 冻结作用域是唯一依据：B 登录后既不发送 A 的载荷，也不把幂等键迁到 B。
  if (pending.value && !isRestorablePendingScope(pending.value.scope, auth.user?.id ?? null)) {
    rejectAccount()
    return
  }
  accountMismatch.value = false
  if (!survey.value) {
    if (!meta.value) {
      if (!pending.value) restoreRecoveredPending()
      if (pendingNeedsLogin.value) rejectAccount()
      return
    }
    await proceedAfterOpen()
    return
  }
  // 登录限次换成另一个账号后重新载入题面，避免继续显示上一账号的草稿。
  if (loadedScope.value?.scope !== currentScope()) {
    writeDraft()
    await loadSurvey()
  }
}
async function focusError() {
  const first = survey.value?.document.questions.find((question) => errors.value[question.id])
  if (first) await flowFields.value?.focusQuestion(first.id)
}
async function submit(flowAnswers?: Answer[]) {
  if (busy.value || receipt.value || versionChanged.value) return
  error.value = ''
  errorCode.value = ''
  let frozen = pending.value
  if (survey.value) {
    // 登录限次必须在首次冻结载荷前已有账号；未登录输入继续留在草稿，不冻结为匿名作用域。
    if (survey.value.mode === 'login_once' && !auth.user) {
      loginNeeded.value = true
      return
    }
    const loaded = loadedScope.value
    // 冻结与发送只认题面载入时的作用域：当前账号已变，或未决提交属于另一账号，都不冻结也不发送。
    if (!loaded || loaded.scope !== currentScope() || (frozen && frozen.scope !== loaded.scope)) {
      rejectAccount()
      return
    }
    if (!frozen) {
      flowAnswers ??= flowFields.value?.submissionAnswers()
      if (!flowAnswers) return
      errors.value = {}
      const durationMs = currentDurationMs()
      frozen = pending.value = {
        scope: loaded.scope,
        accessCode: accessCode.value || undefined,
        payload: {
          version_id: survey.value.version_id,
          // UUIDv7 同样满足后端对幂等秘密的版本校验。
          idempotency_key: newId(),
          answers: flowAnswers,
          ...(initialChannel ? { channel: initialChannel } : {}),
          duration_ms: durationMs,
        },
      }
    }
  } else {
    // /meta 满额后单独恢复的未决提交：只允许匿名或当前匹配账号作用域原样重试。
    if (!frozen) return
    if (!isRestorablePendingScope(frozen.scope, auth.user?.id ?? null)) {
      if (!auth.user) loginNeeded.value = true
      else rejectAccount()
      return
    }
  }
  accountMismatch.value = false
  // 请求发出前先冻结载荷：请求途中关闭页面也能用原幂等键与原渠道载荷重试。
  writePending(frozen)
  busy.value = true
  try {
    // 匿名不声明账号；登录限次把冻结账号交给后端核对真实 Cookie 身份。
    const expectedAccount = frozen.scope === ANONYMOUS_SCOPE ? undefined : frozen.scope
    const requestAccessCode = frozen.accessCode || accessCode.value || undefined
    const result = await api<Receipt>(
      `/api/public/surveys/${id}/responses`,
      'POST',
      frozen.payload,
      { expectedAccount, accessCode: requestAccessCode },
    )
    if (result.status !== 'submitted')
      throw new ApiError(0, 'invalid_response', '尚未收到完整回执，请重试原提交。')
    stopDurationTimer()
    pending.value = null
    pendingNeedsLogin.value = false
    uncertain.value = false
    accountMismatch.value = false
    accessCodeModal.value = false
    accessCode.value = ''
    accessCodeInput.value = ''
    replayed.value = null
    quotaReached.value = false
    // 成功清理使用冻结作用域，不随此后 auth.user 或题面状态改变。
    clearDraft()
    removeStored(draftKeyFor(id, frozen.payload.version_id, frozen.scope))
    removeStored(pendingKeyFor(id, frozen.scope))
    if (disposed) return
    receipt.value = result
    window.scrollTo({ top: 0 })
    await nextTick()
    receiptPanel.value?.focus()
  } catch (reason) {
    error.value = message(reason)
    // 同一幂等键连同原载荷已经落库：这是明确结果，不再按“结果未知”锁定表单。
    const conflict = reason instanceof ApiError && reason.code === 'idempotency_conflict'
    const accountChanged = reason instanceof ApiError && reason.code === 'account_changed'
    const invalidAccessCode = reason instanceof ApiError && reason.code === 'invalid_access_code'
    if (conflict)
      error.value =
        '这次提交的标识此前已记录过另一份回答，原提交不会重复计入。请核对答案后重新提交。'
    if (reason instanceof ApiError) {
      errorCode.value = reason.code
      if (reason.question_id) {
        errors.value = { [reason.question_id]: reason.message }
        if (!disposed) await focusError()
      }
      if (reason.status === 401) loginNeeded.value = true
      if (reason.code === 'version_changed') versionChanged.value = true
      if (invalidAccessCode) {
        accessCode.value = ''
        accessCodeError.value = '访问口令无效或已被更新，请重新输入后提交；当前回答仍然保留。'
        error.value = accessCodeError.value
        accessCodeModal.value = true
        accessCodeInput.value = ''
        // 保留原始 payload、耗时与幂等键等待重新验证，仅清除错误口令。
        frozen.accessCode = undefined
      } else if (reason.status === 429 || reason.code === 'rate_limited') {
        error.value = '提交或口令校验过于频繁，请稍等片刻后重试。'
      } else if (reason.code === 'not_yet_open') {
        error.value = '这份问卷尚未到达开放时间，请稍后再试。'
      } else if (reason.code === 'quota_reached') {
        error.value = '很抱歉，这份问卷的有效回收份数刚刚已满并自动停止采集。'
      }
    }
    // account_changed 是拒绝写入但必须保留原提交；其它拿不到明确结果的情况同样锁定。
    uncertain.value =
      accountChanged ||
      (!conflict &&
        (reason instanceof ApiError
          ? reason.status === 0 ||
            reason.status >= 500 ||
            reason.status === 401 ||
            (uncertain.value &&
              (reason.status === 429 || (reason.status === 403 && !invalidAccessCode)))
          : true))
    if (accountChanged) rejectAccount()
    // 结果未知或口令待重新验证时保留请求前已写入的冻结载荷；明确失败才按冻结作用域丢弃。
    if (!uncertain.value && !invalidAccessCode) {
      pending.value = null
      removeStored(pendingKeyFor(id, frozen.scope))
    }
  } finally {
    busy.value = false
    if (!disposed) {
      await nextTick()
      if (!disposed && !uncertain.value && !versionChanged.value) await focusError()
    }
  }
}
function leave(event: BeforeUnloadEvent) {
  writeDraft()
  if (!receipt.value && (busy.value || flowAnswered.value > 0 || uncertain.value)) {
    event.preventDefault()
    event.returnValue = ''
  }
}
onBeforeRouteLeave(() => {
  writeDraft()
  return (
    !!receipt.value ||
    (!busy.value && !flowAnswered.value && !uncertain.value) ||
    window.confirm(
      survey.value
        ? '离开后可在同一版本继续填写，是否离开？'
        : '上次未决提交仍保存在本机，是否离开？',
    )
  )
})
onMounted(() => {
  disposed = false
  void load()
  window.addEventListener('beforeunload', leave)
  document.addEventListener('visibilitychange', onVisibilityChange)
})
onBeforeUnmount(() => {
  disposed = true
  metaRequest += 1
  surveyRequest += 1
  clearTimeout(saveTimer)
  saveTimer = undefined
  stopCountdown()
  stopDurationTimer()
  window.removeEventListener('beforeunload', leave)
  document.removeEventListener('visibilitychange', onVisibilityChange)
})
</script>
<template>
  <div class="public-container">
    <LoadingState v-if="loading" />
    <section
      v-else-if="receipt"
      ref="receiptPanel"
      class="panel receipt-panel"
      tabindex="-1"
      role="status"
      aria-live="polite"
    >
      <template v-if="receipt.outcome === 'screen_out'">
        <span class="success-mark is-screen-out"><Icon name="info" /></span>
        <h1>本次填写已结束</h1>
        <p class="plain-text subtle mt">
          {{ receipt.message }}
        </p>
        <code class="receipt">回执编号：{{ receipt.receipt_id }}</code>
        <p class="hint mt">回执已记录，本回答不会计入各题统计。</p>
      </template>
      <template v-else>
        <span class="success-mark"><Icon name="check" /></span>
        <h1>回答已收到</h1>
        <p class="plain-text subtle mt">
          {{ receipt.message }}
        </p>
        <code class="receipt">回执编号：{{ receipt.receipt_id }}</code>
        <p class="hint mt">你的回答已成功提交。</p>
      </template>
      <div class="actions receipt-actions mt">
        <RouterLink v-if="auth.user" class="button" to="/">返回工作台</RouterLink>
        <RouterLink class="text-button" to="/plaza">
          <Icon name="compass" />
          浏览校园问卷广场
        </RouterLink>
      </div>
      <p v-if="!auth.user" class="hint mt">无需其他操作，可以关闭此页面。</p>
    </section>
    <template v-else>
      <section v-if="terminalStatus" class="panel fill-status-panel" role="status">
        <p class="eyebrow">{{ terminalStatus.eyebrow }}</p>
        <h1>{{ terminalStatus.title }}</h1>
        <p class="plain-text subtle mt">{{ terminalStatus.detail }}</p>
        <div v-if="pending" class="notice mt">
          <div class="grow">
            检测到本机保存的上一次提交记录。重试会原样发送原载荷与幂等标识以取回原回执，不会再次占用名额。
          </div>
          <div class="actions">
            <TButton
              type="button"
              theme="danger"
              variant="text"
              :disabled="busy"
              @click="abandonPending"
            >
              放弃恢复
            </TButton>
            <TButton
              type="button"
              theme="primary"
              :disabled="busy"
              :loading="busy"
              @click="submit()"
            >
              {{ busy ? '正在提交…' : '重试原提交' }}
            </TButton>
          </div>
        </div>
        <div v-else-if="pendingNeedsLogin" class="notice mt">
          <div class="grow">
            检测到本机保存的上一次提交记录，需登录原提交账号后恢复；系统不会自动提交。
          </div>
          <TButton type="button" theme="primary" :disabled="busy" @click="requestPendingLogin">
            登录后恢复
          </TButton>
        </div>
        <div class="actions between mt">
          <RouterLink class="text-button" to="/">
            {{ auth.user ? '返回工作台' : '返回首页' }}
          </RouterLink>
          <TButton
            v-if="terminalStatus.retry"
            type="button"
            theme="default"
            variant="outline"
            @click="load"
          >
            立即刷新状态
          </TButton>
        </div>
      </section>
      <ErrorNotice
        v-else
        :message="error"
        :retry="!survey && !loginPanel && !notYetOpen && !accessCodePanel"
        @retry="load"
      />
      <section v-if="meta" class="panel public-survey-header">
        <p class="eyebrow">
          {{ meta.mode === 'anonymous' ? '匿名填写' : '登录限次' }} · 填写前须知
        </p>
        <h1>{{ meta.title }}</h1>
        <p class="plain-text subtle">{{ meta.description }}</p>
        <div class="mt">
          <strong class="hint">数据收集目的</strong>
          <p class="plain-text subtle">{{ meta.purpose }}</p>
        </div>
        <p v-if="meta.open_at && notYetOpen" class="hint mt">
          开放时间：{{ dateTime(meta.open_at) }}（北京时间）
        </p>
        <p v-if="meta.deadline" class="hint mt">
          截止时间：{{ dateTime(meta.deadline) }}（北京时间）
        </p>
        <div
          v-if="quotaTight && maxResponses != null && remainingResponses != null"
          class="quota-notice is-tight mt"
        >
          <Icon name="info" />
          <span>
            名额提醒：本问卷限量收集 {{ maxResponses }} 份有效答卷，当前仅剩
            <strong>{{ remainingResponses }}</strong>
            份名额，建议尽快完成提交。
          </span>
        </div>
        <p v-else-if="maxResponses != null && remainingResponses != null" class="hint mt">
          有效回收上限：{{ maxResponses }} 份（当前剩余 {{ remainingResponses }} 份）
        </p>
        <p class="hint mt">{{ meta.privacy.mode_notice }}</p>
        <details class="privacy-details">
          <summary>数据可见范围与填写须知</summary>
          <p class="hint">{{ meta.privacy.data_visibility }}</p>
          <p class="hint">{{ meta.privacy.sensitive_data_notice }}</p>
          <p class="hint">{{ meta.privacy.public_link_notice }}</p>
        </details>
      </section>
      <section
        v-if="notYetOpen && meta"
        class="panel countdown-stage mt"
        role="timer"
        aria-live="off"
      >
        <p class="eyebrow">定时开放 · OPENING COUNTDOWN</p>
        <h2>问卷即将开放</h2>
        <p class="subtle mt">倒计时归零后将自动解锁题面，请保持此页面开启。</p>
        <div class="countdown-board" :aria-label="`距离开放还有 ${countdown.text}`">
          <div v-if="countdown.days > 0" class="countdown-unit">
            <span class="countdown-digits">{{ countdown.days }}</span>
            <span class="countdown-label">天</span>
          </div>
          <div class="countdown-unit">
            <span class="countdown-digits">{{ countdown.hours }}</span>
            <span class="countdown-label">时</span>
          </div>
          <span class="countdown-sep" aria-hidden="true">:</span>
          <div class="countdown-unit">
            <span class="countdown-digits">{{ countdown.minutes }}</span>
            <span class="countdown-label">分</span>
          </div>
          <span class="countdown-sep" aria-hidden="true">:</span>
          <div class="countdown-unit">
            <span class="countdown-digits">{{ countdown.seconds }}</span>
            <span class="countdown-label">秒</span>
          </div>
        </div>
        <p class="hint countdown-meta">
          距离开放还有
          <strong class="mono">{{ countdown.text }}</strong>
          · 预计开放：{{ dateTime(meta.open_at) }}（北京时间）
        </p>
        <div class="actions between mt">
          <RouterLink class="text-button" to="/">
            {{ auth.user ? '返回工作台' : '返回首页' }}
          </RouterLink>
          <TButton type="button" theme="default" variant="outline" @click="load">
            立即刷新状态
          </TButton>
        </div>
      </section>
      <div v-else-if="loginPanel" class="panel mt">
        <h2>请先登录后填写</h2>
        <p class="subtle mt mb">
          这份问卷采用「登录限次」模式：需要登录，每个账号跨版本仅限一次，不属于完全匿名。登录后会自动进入下一步。
        </p>
        <AuthForm @success="loginSuccess" />
        <p class="auth-switch">
          还没有账号？
          <RouterLink :to="{ name: 'register', query: { redirect: route.fullPath } }">
            创建账号
          </RouterLink>
        </p>
      </div>
      <form
        v-else-if="accessCodePanel"
        class="panel access-gate mt"
        novalidate
        @submit.prevent="unlockWithAccessCode"
      >
        <p class="eyebrow">访问门禁 · ACCESS CODE</p>
        <h2>请输入访问口令</h2>
        <p class="subtle mt">
          发布者为这份问卷设置了口令保护，请输入 4–16
          位英文字母或数字口令以解锁题面。口令仅用于本次页面会话，不会被本地保存。
        </p>
        <ErrorNotice :message="accessCodeError" class="mt" />
        <label class="field mt access-code-field">
          访问口令
          <TInput
            :model-value="accessCodeInput"
            type="text"
            class="access-code-input"
            :maxlength="16"
            autocomplete="off"
            :spell-check="false"
            placeholder="请输入 4–16 位字母或数字"
            :disabled="unlocking"
            @change="setAccessCodeInput"
          />
        </label>
        <div class="actions between mt">
          <RouterLink class="text-button" to="/">
            {{ auth.user ? '返回工作台' : '返回首页' }}
          </RouterLink>
          <TButton type="submit" theme="primary" :disabled="unlocking" :loading="unlocking">
            {{ unlocking ? '正在验证…' : '验证口令并进入' }}
          </TButton>
        </div>
      </form>
      <!-- 保持挂载以保留 A 的草稿与冻结状态，但账号不一致时不能透过弹窗背景看到原答案。 -->
      <form v-else-if="survey" v-show="!accountMismatch" novalidate @submit.prevent="submit()">
        <div v-if="replayNotice" class="notice mt">
          <div class="grow">{{ replayNotice }}</div>
          <TButton
            type="button"
            theme="danger"
            variant="text"
            :disabled="busy || uncertain || versionChanged"
            @click="resetFill"
          >
            清空重填
          </TButton>
        </div>
        <div v-if="versionChanged" class="notice mt">
          <div>
            问卷已经更新，当前输入已保留供核对。
            <a :href="shareLink(id, initialChannel)" target="_blank" rel="noopener" class="accent">
              在新窗口打开最新题面
            </a>
            ，请按新题面重新填写。
          </div>
        </div>
        <div v-if="uncertain && !loginNeeded" class="notice mt">
          <div class="grow">
            上一次提交没有得到确认（网络或服务中断），回答已暂时锁定，避免重复提交。点「重试原提交」获取结果，或放弃这次提交重新填写。
          </div>
          <TButton
            type="button"
            theme="danger"
            variant="text"
            :disabled="busy"
            @click="abandonPending"
          >
            放弃并重新填写
          </TButton>
        </div>
        <FlowFields
          v-if="survey.document.questions.length"
          ref="flowFields"
          :document="survey.document"
          :restore="flowDraft"
          :errors="errors"
          :disabled="busy || uncertain || versionChanged || accountMismatch"
          :submit-disabled="loginNeeded"
          :hide-footer="uncertain || versionChanged || accountMismatch"
          @change="flowChanged"
          @reset="resetFlowDraft"
          @replayed="replayedDraft"
          @submit="submit"
        />
        <p v-else class="notice mt">本问卷没有需要回答的题目。</p>
        <div v-if="uncertain || versionChanged" class="fill-footer actions between">
          <div class="actions fill-footer-left">
            <a
              v-if="versionChanged"
              :href="shareLink(id, initialChannel)"
              target="_blank"
              rel="noopener"
              class="text-button accent"
            >
              打开新窗口核对
            </a>
            <span v-else class="hint">当前回答已锁定，请重试原提交以获取结果。</span>
          </div>
          <div class="actions fill-footer-right">
            <TButton
              v-if="versionChanged"
              type="button"
              theme="primary"
              size="large"
              :disabled="busy"
              @click="load"
            >
              加载最新题面重填
            </TButton>
            <TButton
              v-else
              type="submit"
              theme="primary"
              size="large"
              :disabled="busy || loginNeeded"
              :loading="busy"
            >
              {{ busy ? '正在提交…' : '重试原提交' }}
            </TButton>
          </div>
        </div>
      </form>
      <LoadingState v-else-if="!error && !terminalStatus" />
    </template>
  </div>
  <Modal v-if="loginNeeded" title="请重新登录后继续" :dismissible="false">
    <p v-if="accountMismatch" class="subtle mb">
      当前登录的不是原提交账号。原回答与提交标识仍然保留，请使用原账号登录后原样重试；系统不会把这份提交转给当前账号。
    </p>
    <p v-else-if="pendingNeedsLogin" class="subtle mb">
      检测到本机保存的上一次提交记录。请登录原提交账号后恢复，系统不会把这份提交转给当前账号，也不会自动提交。
    </p>
    <p v-else class="subtle mb">当前回答仍然保留。请登录后重试提交。</p>
    <ErrorNotice :message="error" />
    <AuthForm
      :initial-username="accountMismatch ? '' : auth.user?.username"
      @success="loginSuccess"
    />
    <div class="actions between mt">
      <RouterLink class="text-button" to="/">先返回首页</RouterLink>
    </div>
  </Modal>
  <Modal v-if="accessCodeModal" title="重新验证访问口令" @close="cancelAccessCodeRevalidation">
    <p class="subtle mb">
      {{
        survey
          ? '当前填写内容仍然保留，请输入最新访问口令后继续提交。'
          : '原提交载荷仍然保留，请输入访问口令后继续获取回执。'
      }}
    </p>
    <ErrorNotice :message="accessCodeError" />
    <form novalidate @submit.prevent="unlockWithAccessCode">
      <label class="field">
        访问口令
        <TInput
          :model-value="accessCodeInput"
          type="text"
          class="access-code-input"
          :maxlength="16"
          autocomplete="off"
          :spell-check="false"
          placeholder="请输入 4–16 位字母或数字"
          :disabled="busy"
          @change="setAccessCodeInput"
        />
      </label>
      <div class="actions between mt">
        <TButton type="button" theme="default" variant="text" @click="cancelAccessCodeRevalidation">
          取消
        </TButton>
        <TButton type="submit" theme="primary" :disabled="busy" :loading="busy">
          {{ busy ? '正在提交…' : '验证并继续提交' }}
        </TButton>
      </div>
    </form>
  </Modal>
</template>
<style scoped>
.access-code-input {
  width: 100%;
}
.access-code-input :deep(.t-input__inner) {
  font-family: var(--font-mono);
  font-size: 16px;
  font-weight: 400;
  letter-spacing: 0.14em;
  font-variant-numeric: tabular-nums;
}
</style>
