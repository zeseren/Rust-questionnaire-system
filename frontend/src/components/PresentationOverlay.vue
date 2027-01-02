<!-- [入口在哪] 统计页顶栏「课堂投屏」按钮开启全屏专注统计舞台。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 舞台顶栏最左侧常驻「← 退出投屏（Esc）」，退出立即停止自动轮询并恢复原滚动位置。 -->
<!-- [主提交通道在哪] 舞台顶栏右侧唯一主按钮「揭晓本题分布 / 隐藏结果防跟风」，底部辅以「上一题 / 下一题」翻页。 -->
<!-- 课堂投屏舞台严格隐藏单份答卷回执编号与详情入口，主观文本题默认折叠，保护受访学生隐私。 -->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { Button as TButton, Input as TInput, Tag as TTag } from 'tdesign-vue-next'
import { api, message, query } from '../api'
import { dateTime, exact, questionNames, sanitizeChannel, shareLink } from '../format'
import { encodeQr, qrPathData, type QrMatrix } from '../qr'
import type { Page, QuestionStatistics, ReportSelection, Statistics, TextResponse } from '../types'
import Icon from './Icon.vue'

const POLL_INTERVAL_MS = 5000
const QR_MARGIN = 4

const props = defineProps<{
  surveyId: string
  title: string
  statistics: Statistics
  refreshing?: boolean
  openAt?: string | null
  deadline?: string | null
  maxResponses?: number | null
  hasAccessCode?: boolean
  selection: Pick<ReportSelection, 'version_id' | 'from' | 'to'> & {
    channel: string | null
    min_duration_seconds: number | null
  }
}>()

const emit = defineEmits<{
  close: []
  refresh: []
}>()

const stageEl = ref<HTMLElement | null>(null)
const currentIndex = ref(0)
/** 已揭晓的题目 ID 集合：默认空集，切至新题自动进入防跟风遮罩态。 */
const revealedIds = ref<Set<string>>(new Set())
const autoRefresh = ref(true)
const lastUpdatedAt = ref(new Date().toLocaleTimeString('zh-CN', { hour12: false }))
const qrChannelInput = ref(
  props.selection.channel && props.selection.channel !== '__direct__'
    ? props.selection.channel
    : '',
)
function setQrChannelInput(value: unknown) {
  if (typeof value === 'string') qrChannelInput.value = value
}
const textExpanded = ref(false)
const textLoading = ref(false)
const textError = ref('')
const textSamples = shallowRef<string[]>([])
const textTotal = ref(0)
let pollTimer: ReturnType<typeof setInterval> | undefined
let prevScrollY = 0
let prevBodyOverflow = ''
let textRequestSeq = 0

const questions = computed(() => props.statistics.questions)
const currentQuestion = computed<QuestionStatistics | null>(
  () => questions.value[currentIndex.value] ?? null,
)
const isRevealed = computed(() =>
  currentQuestion.value ? revealedIds.value.has(currentQuestion.value.question_id) : false,
)
const isCurrentText = computed(
  () => currentQuestion.value?.type === 'text' || currentQuestion.value?.type === 'textarea',
)

const cleanQrChannel = computed(() => sanitizeChannel(qrChannelInput.value))
const qrUrl = computed(() => shareLink(props.surveyId, cleanQrChannel.value))
const qrState = computed<{ matrix: QrMatrix | null; error: string }>(() => {
  try {
    return { matrix: encodeQr(qrUrl.value), error: '' }
  } catch (reason) {
    return {
      matrix: null,
      error: reason instanceof Error ? reason.message : '链接过长，无法生成二维码。',
    }
  }
})
const qrViewSize = computed(() =>
  qrState.value.matrix ? qrState.value.matrix.size + QR_MARGIN * 2 : 21 + QR_MARGIN * 2,
)
const qrPath = computed(() =>
  qrState.value.matrix ? qrPathData(qrState.value.matrix, QR_MARGIN) : '',
)

const remainingQuota = computed(() => {
  if (props.maxResponses == null) return null
  return Math.max(0, props.maxResponses - props.statistics.complete_count)
})
const quotaPercent = computed(() => {
  if (props.maxResponses == null) return 0
  return Math.min(100, Math.max(0, (props.statistics.complete_count / props.maxResponses) * 100))
})

const ratingMaxCount = computed(() =>
  currentQuestion.value?.type === 'rating'
    ? currentQuestion.value.distribution.reduce((max, item) => Math.max(max, item.count), 1)
    : 1,
)

const matrixBounds = computed(() => {
  const question = currentQuestion.value
  if (!question || question.type !== 'matrix_single' || !question.columns.length) {
    return { min: 0, max: 1 }
  }
  const scores = question.columns.map((column) => column.score)
  return { min: Math.min(...scores), max: Math.max(...scores) }
})

const sortedMatrixRows = computed(() => {
  const question = currentQuestion.value
  if (!question || question.type !== 'matrix_single') return []
  return [...question.rows].sort((a, b) => {
    if (a.mean == null && b.mean == null) return 0
    if (a.mean == null) return 1
    if (b.mean == null) return -1
    return b.mean - a.mean
  })
})

function formatRate(value: number | null): string {
  return value === null ? '暂无' : `${(value * 100).toFixed(1)}%`
}

function barWidth(proportion: number | null): string {
  return proportion === null ? '0%' : `${Math.max(0, Math.min(100, proportion * 100))}%`
}

function matrixMeanWidth(mean: number | null): string {
  if (mean === null) return '0%'
  const { min, max } = matrixBounds.value
  if (min < 0) {
    const span = max - min
    return `${Math.max(4, Math.min(100, span > 0 ? ((mean - min) / span) * 100 : 100))}%`
  }
  const ceiling = Math.max(max, mean, 1)
  return `${Math.max(0, Math.min(100, (mean / ceiling) * 100))}%`
}

function toggleReveal() {
  const q = currentQuestion.value
  if (!q) return
  const next = new Set(revealedIds.value)
  if (next.has(q.question_id)) {
    next.delete(q.question_id)
    textExpanded.value = false
  } else {
    next.add(q.question_id)
  }
  revealedIds.value = next
}

function prevQuestion() {
  if (currentIndex.value > 0) currentIndex.value -= 1
}

function nextQuestion() {
  if (currentIndex.value < questions.value.length - 1) currentIndex.value += 1
}

function triggerRefresh() {
  emit('refresh')
}

async function loadAnonymousTextSamples() {
  const q = currentQuestion.value
  if (!q || (q.type !== 'text' && q.type !== 'textarea')) return
  const seq = ++textRequestSeq
  textLoading.value = true
  textError.value = ''
  try {
    const result = await api<Page<TextResponse>>(
      `/api/surveys/${props.surveyId}/questions/${q.question_id}/responses${query({
        ...props.selection,
        page: 1,
        page_size: 10,
      })}`,
    )
    if (seq !== textRequestSeq) return
    // 严格剔除 receipt_id 与提交时间，仅保留纯文本内容供课堂讨论。
    textSamples.value = result.items.map((item) => item.value)
    textTotal.value = result.total
  } catch (reason) {
    if (seq !== textRequestSeq) return
    textError.value = message(reason)
  } finally {
    if (seq === textRequestSeq) textLoading.value = false
  }
}

function toggleTextExpand() {
  if (!isRevealed.value || !isCurrentText.value) return
  textExpanded.value = !textExpanded.value
  if (textExpanded.value) void loadAnonymousTextSamples()
}

function stopPolling() {
  if (pollTimer !== undefined) {
    clearInterval(pollTimer)
    pollTimer = undefined
  }
}

function syncPolling() {
  stopPolling()
  if (!autoRefresh.value) return
  pollTimer = setInterval(() => {
    emit('refresh')
  }, POLL_INTERVAL_MS)
}

watch(autoRefresh, syncPolling)

watch(
  () => props.statistics,
  (stats) => {
    lastUpdatedAt.value = new Date().toLocaleTimeString('zh-CN', { hour12: false })
    if (currentIndex.value >= stats.questions.length) {
      currentIndex.value = Math.max(0, stats.questions.length - 1)
    }
    if (textExpanded.value && isRevealed.value && isCurrentText.value) {
      void loadAnonymousTextSamples()
    }
  },
)

watch(currentIndex, () => {
  // 切换题目时强制重新折叠文本回答，防止翻页瞬间意外投影学生主观作答。
  textExpanded.value = false
  textSamples.value = []
  textTotal.value = 0
  textError.value = ''
  textRequestSeq += 1
})

function onKeydown(event: KeyboardEvent) {
  const target = event.target as HTMLElement | null
  const inInput =
    target instanceof HTMLInputElement ||
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement

  if (event.key === 'Escape') {
    event.preventDefault()
    emit('close')
    return
  }
  if (inInput) return
  if (event.key === 'ArrowLeft') {
    event.preventDefault()
    prevQuestion()
  } else if (event.key === 'ArrowRight') {
    event.preventDefault()
    nextQuestion()
  } else if (event.key === ' ' || event.code === 'Space') {
    event.preventDefault()
    toggleReveal()
  } else if (
    (event.key === 'r' || event.key === 'R') &&
    !event.ctrlKey &&
    !event.metaKey &&
    !event.altKey
  ) {
    event.preventDefault()
    triggerRefresh()
  }
}

onMounted(() => {
  prevScrollY = window.scrollY
  prevBodyOverflow = document.body.style.overflow
  document.body.style.overflow = 'hidden'
  window.addEventListener('keydown', onKeydown)
  syncPolling()
  stageEl.value?.focus()
})

onBeforeUnmount(() => {
  stopPolling()
  textRequestSeq += 1
  window.removeEventListener('keydown', onKeydown)
  document.body.style.overflow = prevBodyOverflow
  window.scrollTo({ top: prevScrollY })
})
</script>
<template>
  <div
    ref="stageEl"
    class="present-overlay"
    role="dialog"
    aria-modal="true"
    :aria-label="`${title || '问卷'} 课堂投屏实时统计`"
    tabindex="-1"
  >
    <header class="present-topbar">
      <TButton
        type="button"
        theme="default"
        variant="outline"
        class="present-exit-btn"
        @click="emit('close')"
      >
        <template #icon><Icon name="chevron-left" /></template>
        退出投屏（Esc）
      </TButton>

      <div class="present-heading-center">
        <TTag class="edition-tag mono" theme="default" variant="light-outline" size="small">
          V{{ statistics.version_number }}
        </TTag>
        <strong class="present-survey-title truncate">{{ title || '未命名问卷' }}</strong>
        <TTag
          v-if="questions.length"
          class="present-step-pill mono"
          theme="default"
          variant="light-outline"
          size="small"
        >
          第 {{ currentIndex + 1 }} / {{ questions.length }} 题
        </TTag>
      </div>

      <div class="actions present-top-actions">
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :aria-pressed="autoRefresh"
          @click="autoRefresh = !autoRefresh"
        >
          <span
            class="present-poll-dot"
            :class="{ 'is-on': autoRefresh }"
            aria-hidden="true"
          ></span>
          自动刷新 5s：{{ autoRefresh ? '开' : '关' }}
        </TButton>
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :disabled="refreshing"
          @click="triggerRefresh"
        >
          <template #icon><Icon name="refresh" /></template>
          {{ refreshing ? '同步中…' : '刷新（R）' }}
        </TButton>
        <TButton type="button" theme="primary" :disabled="!currentQuestion" @click="toggleReveal">
          <template #icon>
            <Icon :name="isRevealed ? 'eye-off' : 'eye'" />
          </template>
          {{ isRevealed ? '隐藏结果防跟风（Space）' : '揭晓本题分布（Space）' }}
        </TButton>
      </div>
    </header>

    <div class="present-body">
      <aside class="present-sidebar" aria-label="扫码入口与实时回收态势">
        <div class="present-qr-card">
          <p class="eyebrow">扫码参与 · LIVE POLL</p>
          <div v-if="qrState.matrix" class="present-qr-frame">
            <svg
              class="present-qr-svg"
              :viewBox="`0 0 ${qrViewSize} ${qrViewSize}`"
              shape-rendering="crispEdges"
              role="img"
              :aria-label="`${title || '问卷'} 扫码二维码`"
            >
              <rect :width="qrViewSize" :height="qrViewSize" fill="#fdfcfa" />
              <path fill="#181715" :d="qrPath" />
            </svg>
          </div>
          <p v-else class="hint danger-text">{{ qrState.error }}</p>
          <TTag
            v-if="hasAccessCode"
            class="present-lock-note"
            theme="warning"
            variant="light-outline"
            size="small"
          >
            <Icon name="lock" />
            已启用访问口令保护
          </TTag>
          <label class="present-channel-field">
            <span class="hint">投屏渠道标签（可选）</span>
            <TInput
              :model-value="qrChannelInput"
              maxlength="32"
              placeholder="如：302教室投屏"
              autocomplete="off"
              @change="setQrChannelInput"
            />
          </label>
        </div>

        <div class="present-live-card">
          <p class="eyebrow">实时有效份数</p>
          <div class="present-hero-count serif">{{ statistics.complete_count }}</div>
          <div class="present-live-sub mono">
            <span>总收卷 {{ statistics.total_count }}</span>
            <span>·</span>
            <span>有效率 {{ formatRate(statistics.completion_rate) }}</span>
            <template v-if="statistics.screen_out_count > 0">
              <span>·</span>
              <span>甄别 {{ statistics.screen_out_count }}</span>
            </template>
          </div>

          <div v-if="maxResponses != null && remainingQuota != null" class="present-quota">
            <div class="plaza-quota-head mono">
              <span>名额进度</span>
              <span>剩余 {{ remainingQuota }} / {{ maxResponses }}</span>
            </div>
            <div class="plaza-quota-track" aria-hidden="true">
              <div class="plaza-quota-fill" :style="{ width: `${quotaPercent}%` }"></div>
            </div>
          </div>

          <div v-if="openAt || deadline" class="present-schedule mono hint">
            <div v-if="openAt">开放：{{ dateTime(openAt) }}</div>
            <div v-if="deadline">截止：{{ dateTime(deadline) }}</div>
          </div>

          <div class="present-sync-note mono hint">
            <span>最近同步 {{ lastUpdatedAt }}</span>
          </div>
        </div>
      </aside>

      <section class="present-stage-main" aria-label="单题专注统计舞台">
        <div v-if="!currentQuestion" class="empty-state">
          <h3>当前版本暂无可投屏的题目</h3>
        </div>

        <template v-else>
          <div class="present-question-head">
            <div class="present-question-tags">
              <span class="question-number">Q{{ currentIndex + 1 }}</span>
              <span class="edition-tag">{{ questionNames[currentQuestion.type] }}</span>
              <span class="hint mono">有效回答 {{ currentQuestion.answered_count }} 份</span>
            </div>
            <h2 class="present-question-title">{{ currentQuestion.title }}</h2>
          </div>

          <!-- 防跟风遮罩态 -->
          <div v-if="!isRevealed" class="present-curtain" role="status">
            <span class="present-curtain-icon">
              <Icon name="eye-off" />
            </span>
            <h3>等待作答中 · 本题结果已隐藏</h3>
            <p class="subtle">
              为防止先提交同学影响课堂判断，本题分布默认处于防跟风遮罩态。
              学生扫码作答后，点击右上角主按钮或按
              <kbd>Space</kbd>
              键揭晓分布。
            </p>
            <div class="present-curtain-count mono">
              本题已收到
              <strong>{{ currentQuestion.answered_count }}</strong>
              份有效作答
            </div>
          </div>

          <!-- 揭晓分布态 -->
          <div v-else class="present-results">
            <template
              v-if="
                currentQuestion.type === 'single_choice' ||
                currentQuestion.type === 'multiple_choice'
              "
            >
              <div class="present-bars">
                <div
                  v-for="option in currentQuestion.options"
                  :key="option.option_id"
                  class="present-bar-item"
                >
                  <div class="present-bar-head">
                    <span class="present-bar-label">{{ option.label }}</span>
                    <span class="present-bar-stat mono">
                      <strong>{{ formatRate(option.proportion) }}</strong>
                      <span class="hint">（{{ option.count }} 份）</span>
                    </span>
                  </div>
                  <div class="present-bar-track">
                    <div
                      class="present-bar-fill"
                      :style="{ width: barWidth(option.proportion) }"
                    ></div>
                  </div>
                </div>
              </div>
              <p v-if="currentQuestion.proportion_note" class="hint mt">
                {{ currentQuestion.proportion_note }}
              </p>
            </template>

            <template v-else-if="currentQuestion.type === 'rating'">
              <div class="present-kpi-row">
                <div class="present-kpi-card">
                  <span class="hint">平均评分</span>
                  <strong class="serif">{{ exact(currentQuestion.mean) }}</strong>
                </div>
                <div class="present-kpi-card">
                  <span class="hint">评分范围</span>
                  <strong class="mono">
                    {{ currentQuestion.min }} – {{ currentQuestion.max }}
                  </strong>
                </div>
              </div>
              <div class="present-bars mt">
                <div
                  v-for="item in currentQuestion.distribution"
                  :key="item.value"
                  class="present-bar-item"
                >
                  <div class="present-bar-head">
                    <span class="present-bar-label mono">{{ item.value }} 分</span>
                    <span class="present-bar-stat mono">{{ item.count }} 份</span>
                  </div>
                  <div class="present-bar-track">
                    <div
                      class="present-bar-fill"
                      :style="{ width: `${(item.count / ratingMaxCount) * 100}%` }"
                    ></div>
                  </div>
                </div>
              </div>
            </template>

            <template v-else-if="currentQuestion.type === 'number'">
              <div class="present-kpi-row">
                <div class="present-kpi-card">
                  <span class="hint">平均值</span>
                  <strong class="serif">{{ exact(currentQuestion.mean) }}</strong>
                </div>
                <div class="present-kpi-card">
                  <span class="hint">最小值</span>
                  <strong class="serif">{{ exact(currentQuestion.min) }}</strong>
                </div>
                <div class="present-kpi-card">
                  <span class="hint">最大值</span>
                  <strong class="serif">{{ exact(currentQuestion.max) }}</strong>
                </div>
              </div>
            </template>

            <template v-else-if="currentQuestion.type === 'matrix_single'">
              <div class="present-kpi-row">
                <div class="present-kpi-card">
                  <span class="hint">整题总均分</span>
                  <strong class="serif">
                    {{
                      currentQuestion.overall_mean != null
                        ? currentQuestion.overall_mean.toFixed(2)
                        : '暂无'
                    }}
                  </strong>
                </div>
                <div class="present-kpi-card">
                  <span class="hint">量表区间</span>
                  <strong class="mono">{{ matrixBounds.min }} – {{ matrixBounds.max }} 分</strong>
                </div>
                <div class="present-kpi-card">
                  <span class="hint">维度数量</span>
                  <strong class="mono">{{ currentQuestion.rows.length }} 项</strong>
                </div>
              </div>
              <div class="present-bars mt">
                <div
                  v-for="(row, rowIdx) in sortedMatrixRows"
                  :key="row.row_id"
                  class="present-bar-item"
                >
                  <div class="present-bar-head">
                    <span class="present-bar-label">
                      <span class="matrix-rank-tag mono">#{{ rowIdx + 1 }}</span>
                      {{ row.label }}
                    </span>
                    <span class="present-bar-stat mono">
                      <strong>{{ row.mean != null ? row.mean.toFixed(2) : '暂无' }}</strong>
                      <span class="hint">（{{ row.answered_count }} 份）</span>
                    </span>
                  </div>
                  <div class="present-bar-track">
                    <div
                      class="present-bar-fill"
                      :class="{ 'is-top': rowIdx === 0 && row.mean != null }"
                      :style="{ width: matrixMeanWidth(row.mean) }"
                    ></div>
                  </div>
                </div>
              </div>
            </template>

            <template v-else>
              <div class="present-privacy-box">
                <div class="present-privacy-head">
                  <div>
                    <h3>主观文本回答（隐私保护默认折叠）</h3>
                    <p class="hint">
                      本题已收集 {{ currentQuestion.answered_count }}
                      份主观回答。为防止课堂投屏暴露学生隐私，默认折叠原文且永不展示回执号或个人明细。
                    </p>
                  </div>
                  <TButton
                    type="button"
                    theme="default"
                    variant="outline"
                    @click="toggleTextExpand"
                  >
                    <template #icon>
                      <Icon :name="textExpanded ? 'eye-off' : 'eye'" />
                    </template>
                    {{ textExpanded ? '折叠文本回答' : '展开匿名文本精选（前 10 条）' }}
                  </TButton>
                </div>

                <div v-if="textExpanded" class="present-text-list mt">
                  <p v-if="textLoading" class="hint">正在加载匿名文本…</p>
                  <p v-else-if="textError" class="danger-text hint">{{ textError }}</p>
                  <p v-else-if="!textSamples.length" class="hint">当前筛选范围内暂无文本回答。</p>
                  <template v-else>
                    <article
                      v-for="(item, idx) in textSamples"
                      :key="idx"
                      class="present-text-card"
                    >
                      <span class="mono hint">匿名回答 #{{ idx + 1 }}</span>
                      <p class="plain-text">{{ item }}</p>
                    </article>
                    <p v-if="textTotal > textSamples.length" class="hint mono">
                      仅展示前 {{ textSamples.length }} 条（共
                      {{ textTotal }} 条），完整记录请退出投屏后查看。
                    </p>
                  </template>
                </div>
              </div>
            </template>
          </div>
        </template>
      </section>
    </div>

    <footer class="present-footer">
      <TButton
        type="button"
        theme="default"
        variant="outline"
        :disabled="currentIndex <= 0"
        @click="prevQuestion"
      >
        <template #icon><Icon name="chevron-left" /></template>
        上一题（←）
      </TButton>

      <div class="present-shortcuts mono hint">
        <span>← / → 翻题</span>
        <span>·</span>
        <span>Space 揭晓 / 隐藏</span>
        <span>·</span>
        <span>R 立即刷新</span>
        <span>·</span>
        <span>Esc 退出投屏</span>
      </div>

      <TButton
        type="button"
        theme="default"
        variant="outline"
        :disabled="currentIndex >= questions.length - 1"
        @click="nextQuestion"
      >
        下一题（→）
        <template #suffix><Icon name="chevron-right" /></template>
      </TButton>
    </footer>
  </div>
</template>

<style scoped>
.present-topbar {
  min-height: var(--topbar-height, 58px);
}
.present-poll-dot {
  display: inline-block;
  align-self: center;
  margin-right: 7px;
}
.present-channel-field :deep(.t-input__inner) {
  padding: 0;
  font-size: 12px;
}
</style>
