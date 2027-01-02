<!-- [入口在哪] 问卷的答卷与统计页；顶栏常驻「课堂投屏 / 打印 PDF / 刷新数据 / 查看问卷 / 导出 CSV」，页签支持「统计概览 / 交叉分析 / 答卷明细」。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 筛选栏与空结果区都有「重置筛选」，一次清空时间、渠道、最短耗时与状态条件并恢复最新版本；投屏舞台左侧常驻「退出投屏（Esc）」。 -->
<!-- [主提交通道在哪] 筛选栏右侧唯一主按钮「应用筛选」；长答卷详情弹窗底部固定「关闭」。 -->
<!-- 统计、交叉分析、答卷列表与 CSV 共用已应用的版本、时间、渠道与最短耗时筛选；答卷状态筛选仅作用于答卷明细与 CSV 导出。 -->
<script setup lang="ts">
import { computed, nextTick, ref, shallowRef, watch } from 'vue'
import { RouterLink, useRoute } from 'vue-router'
import {
  Button as TButton,
  Select as TSelect,
  Table as TTable,
  Tag as TTag,
} from 'tdesign-vue-next'
import { api, download, message, query } from '../api'
import { answerText, dateTime, toTimestamp } from '../format'
import { useResource } from '../resource'
import { useNotice } from '../stores'
import type {
  DailyCount,
  FlowOutcome,
  Page,
  ReportSelection,
  ResponseDetail,
  ResponseSummary,
  Statistics,
  SurveyDetail,
  Version,
} from '../types'
import QuestionStats from '../components/QuestionStats.vue'
import CrossTabPanel from '../components/CrossTabPanel.vue'
import PresentationOverlay from '../components/PresentationOverlay.vue'
import ErrorNotice from '../components/ErrorNotice.vue'
import LoadingState from '../components/LoadingState.vue'
import Pagination from '../components/Pagination.vue'
import Modal from '../components/Modal.vue'
import Icon from '../components/Icon.vue'
import SurveyTime from '../components/SurveyTime.vue'

const DIRECT_CHANNEL = '__direct__'
type DurationPreset = 'none' | '5' | '15' | '30' | 'custom'
const durationOptions: { label: string; value: DurationPreset }[] = [
  { label: '不过滤', value: 'none' },
  { label: '排除 < 5 秒', value: '5' },
  { label: '排除 < 15 秒', value: '15' },
  { label: '排除 < 30 秒', value: '30' },
  { label: '自定义秒数', value: 'custom' },
]
const outcomeOptions = [
  { label: '全部状态', value: '' },
  { label: '仅有效完成', value: 'complete' },
  { label: '仅甄别结束', value: 'screen_out' },
]
const responseColumns = [
  { colKey: 'receipt_id', title: '回执编号', width: 220 },
  { colKey: 'outcome', title: '状态', width: 110 },
  { colKey: 'channel', title: '分发渠道', width: 150 },
  { colKey: 'duration_ms', title: '填答耗时', width: 120 },
  { colKey: 'submitted_at', title: '提交时间（北京时间）', width: 210 },
  { colKey: 'actions', title: '操作', width: 100 },
]

const route = useRoute()
const id = String(route.params.id)
const notice = useNotice()
const tab = ref<'statistics' | 'crosstab' | 'responses'>('statistics')
const page = ref(1)
const selectedVersion = ref('')
const from = ref('')
const to = ref('')
const selectedChannel = ref('')
const selectedOutcome = ref<'' | FlowOutcome>('')
const durationPreset = ref<DurationPreset>('none')
const customDurationSeconds = ref('')
const actionError = ref('')
const exporting = ref(false)
const presenting = ref(false)
const silentRefreshing = ref(false)
const printedAt = ref('')
const crossTabPanel = ref<InstanceType<typeof CrossTabPanel>>()
/** 保留最近一份统计快照，确保课堂投屏静默轮询期间不闪烁、不卸载舞台。 */
const liveStatistics = shallowRef<Statistics | null>(null)
let silentRequestSeq = 0
/** 统计、交叉分析与逐题接口共用的筛选（不含 outcome，避免扭曲全局完成/甄别漏斗概览）。 */
const selection = ref<
  Pick<ReportSelection, 'version_id' | 'from' | 'to'> & {
    channel: string | null
    min_duration_seconds: number | null
  }
>({
  version_id: '',
  from: null,
  to: null,
  channel: null,
  min_duration_seconds: null,
})
/** 仅作用于答卷明细与 CSV 导出的结果筛选。 */
const appliedOutcome = ref<FlowOutcome | null>(null)
/** 已观测到的具名渠道列表，避免筛选单一渠道后下拉框丢失其它渠道选项。 */
const knownChannels = ref<string[]>([])
/** 同版本刷新或筛选时保留交叉分析题面，避免面板卸载丢失行列与百分比口径。 */
const crossTabSnapshot = shallowRef<Pick<Statistics, 'version_id' | 'questions'> | null>(null)
const crossTabContext = computed(() => {
  const snapshot = crossTabSnapshot.value
  return snapshot && snapshot.version_id === selection.value.version_id ? snapshot : null
})

async function versions() {
  const items: Version[] = []
  let number = 1
  while (true) {
    const result = await api<Page<Version>>(
      `/api/surveys/${id}/versions${query({ page: number, page_size: 100 })}`,
    )
    items.push(...result.items)
    if (items.length >= result.total || !result.items.length) return items
    number += 1
  }
}
const metadata = useResource(async () => {
  const [survey, history] = await Promise.all([api<SurveyDetail>(`/api/surveys/${id}`), versions()])
  return { survey, history }
})
watch(metadata.data, (value) => {
  if (value?.survey.current_version_id) {
    selectedVersion.value = value.survey.current_version_id
    selection.value = {
      version_id: selectedVersion.value,
      from: null,
      to: null,
      channel: null,
      min_duration_seconds: null,
    }
    appliedOutcome.value = null
  }
})
watch(
  () => selection.value.version_id,
  () => {
    knownChannels.value = []
  },
)
const statistics = useResource(
  () =>
    selection.value.version_id
      ? api<Statistics>(`/api/surveys/${id}/statistics${query(selection.value)}`)
      : Promise.resolve(null),
  [selection],
)
watch(statistics.data, (value) => {
  if (!value) return
  liveStatistics.value = value
  crossTabSnapshot.value = { version_id: value.version_id, questions: value.questions }
  if (!value.channels.length) return
  const merged = new Set(knownChannels.value)
  for (const item of value.channels) {
    if (item.channel) merged.add(item.channel)
  }
  knownChannels.value = [...merged]
})
const presentationStats = computed(() => statistics.data.value ?? liveStatistics.value)
const printPeriodLabel = computed(() => {
  const start = selection.value.from ? dateTime(selection.value.from) : ''
  const end = selection.value.to ? dateTime(selection.value.to) : ''
  if (start && end) return `${start} 至 ${end}（北京时间）`
  if (start) return `${start} 起（北京时间）`
  if (end) return `截至 ${end}（北京时间）`
  return '全时段（北京时间 Asia/Shanghai）'
})
const printTimestamp = computed(() => printedAt.value || dateTime(new Date().toISOString()))
async function silentRefreshStatistics() {
  if (!selection.value.version_id || silentRefreshing.value) return
  const seq = ++silentRequestSeq
  silentRefreshing.value = true
  try {
    const latest = await api<Statistics>(`/api/surveys/${id}/statistics${query(selection.value)}`)
    if (seq !== silentRequestSeq) return
    statistics.data.value = latest
    liveStatistics.value = latest
  } catch {
    // 课堂轮询偶发抖动静默忽略，保留上次有效数据，待下一轮自动恢复。
  } finally {
    if (seq === silentRequestSeq) silentRefreshing.value = false
  }
}
function printReport() {
  printedAt.value = dateTime(new Date().toISOString())
  void nextTick(() => window.print())
}
const responses = useResource(
  () =>
    selection.value.version_id
      ? api<Page<ResponseSummary> & ReportSelection>(
          `/api/surveys/${id}/responses${query({
            ...selection.value,
            outcome: appliedOutcome.value,
            page: page.value,
            page_size: 20,
          })}`,
        )
      : Promise.resolve(null),
  [selection, appliedOutcome, page],
)
const channelOptions = computed(() => {
  const set = new Set(knownChannels.value)
  if (selectedChannel.value && selectedChannel.value !== DIRECT_CHANNEL)
    set.add(selectedChannel.value)
  return [...set]
})
const versionOptions = computed(() =>
  (metadata.data.value?.history ?? []).map((version) => ({
    label: `V${version.number}${version.is_current ? '（当前）' : ''} · ${dateTime(version.published_at)}`,
    value: version.id,
  })),
)
const channelSelectOptions = computed(() => [
  { label: '全部渠道', value: '' },
  { label: '直接访问（无渠道参数）', value: DIRECT_CHANNEL },
  ...channelOptions.value.map((channel) => ({ label: channel, value: channel })),
])
const maximum = computed(
  () => statistics.data.value?.trend.reduce((max, day) => Math.max(max, day.count), 1) ?? 1,
)
const channelTotal = computed(() => {
  const stats = statistics.data.value
  if (!stats) return 1
  return Math.max(
    1,
    stats.total_count || stats.channels.reduce((sum, item) => sum + item.total_count, 0),
  )
})
const exportLabel = computed(() => {
  const number = metadata.data.value?.history.find(
    (version) => version.id === selection.value.version_id,
  )?.number
  return number == null ? '导出 CSV' : `导出 V${number} CSV`
})
const detailId = ref('')
const detail = shallowRef<ResponseDetail | null>(null)
const detailError = ref('')
const detailBusy = ref(false)
function formatRate(rate: number | null): string {
  return rate === null ? '暂无' : `${(rate * 100).toFixed(1)}%`
}
function formatDuration(ms: number | null, empty = '暂无'): string {
  if (ms === null) return empty
  const seconds = ms / 1000
  if (seconds < 60) {
    return seconds < 10 ? `${seconds.toFixed(1)} 秒` : `${Math.round(seconds)} 秒`
  }
  const totalSeconds = Math.round(seconds)
  const hours = Math.floor(totalSeconds / 3600)
  const minutes = Math.floor((totalSeconds % 3600) / 60)
  const remain = totalSeconds % 60
  if (hours > 0) return `${hours} 时 ${minutes} 分 ${remain} 秒`
  return remain > 0 ? `${minutes} 分 ${remain} 秒` : `${minutes} 分`
}
function clearDurationFilter() {
  durationPreset.value = 'none'
  customDurationSeconds.value = ''
  apply()
}
function channelDisplay(channel: string | null): string {
  if (!channel || channel === DIRECT_CHANNEL) return '直接访问'
  return channel
}
function setSelectedVersion(value: unknown) {
  if (typeof value === 'string') selectedVersion.value = value
}
function setSelectedChannel(value: unknown) {
  if (typeof value === 'string') selectedChannel.value = value
}
function setDurationPreset(value: unknown) {
  if (typeof value !== 'string') return
  const preset = durationOptions.find((option) => option.value === value)
  if (preset) durationPreset.value = preset.value
}
function setSelectedOutcome(value: unknown) {
  if (value === '' || value === 'complete' || value === 'screen_out') selectedOutcome.value = value
}
function segmentHeight(count: number): string {
  if (count <= 0) return '0px'
  return `${Math.max(2, Math.round((count / maximum.value) * 92))}px`
}
function trendTitle(day: DailyCount): string {
  return `${day.date}：总计 ${day.count} 份（有效完成 ${day.complete_count} 份，甄别结束 ${day.screen_out_count} 份）`
}
function channelWidth(count: number): string {
  return `${Math.max(0, Math.min(100, (count / channelTotal.value) * 100))}%`
}
function isChannelActive(channel: string | null): boolean {
  const target = channel ?? DIRECT_CHANNEL
  return selection.value.channel === target
}
function selectChannel(channel: string | null) {
  const target = channel ?? DIRECT_CHANNEL
  selectedChannel.value = selection.value.channel === target ? '' : target
  apply()
}
function clearChannelFilter() {
  selectedChannel.value = ''
  apply()
}
function refresh() {
  statistics.refresh()
  responses.refresh()
  crossTabPanel.value?.refresh()
}
function apply() {
  actionError.value = ''
  const start = toTimestamp(from.value)
  const end = toTimestamp(to.value)
  if (start && end && Date.parse(start) >= Date.parse(end)) {
    actionError.value = '结束时间必须晚于开始时间。'
    return
  }
  let minDurationSeconds: number | null = null
  if (durationPreset.value === 'custom') {
    const raw = customDurationSeconds.value.trim()
    if (!raw || !/^\d+$/.test(raw)) {
      actionError.value = '自定义最短耗时需为 1–86400 之间的整数秒。'
      return
    }
    const parsed = Number(raw)
    if (!Number.isInteger(parsed) || parsed < 1 || parsed > 86_400) {
      actionError.value = '自定义最短耗时需为 1–86400 之间的整数秒。'
      return
    }
    minDurationSeconds = parsed
  } else if (durationPreset.value !== 'none') {
    minDurationSeconds = Number(durationPreset.value)
  }
  const next: typeof selection.value = {
    version_id: selectedVersion.value,
    from: start,
    to: end,
    channel: selectedChannel.value || null,
    min_duration_seconds: minDurationSeconds,
  }
  page.value = 1
  if (
    selection.value.version_id !== next.version_id ||
    selection.value.from !== next.from ||
    selection.value.to !== next.to ||
    selection.value.channel !== next.channel ||
    selection.value.min_duration_seconds !== next.min_duration_seconds
  ) {
    selection.value = next
  }
  appliedOutcome.value = selectedOutcome.value || null
}
function resetFilters() {
  actionError.value = ''
  from.value = ''
  to.value = ''
  selectedChannel.value = ''
  selectedOutcome.value = ''
  durationPreset.value = 'none'
  customDurationSeconds.value = ''
  selectedVersion.value = metadata.data.value?.survey.current_version_id ?? ''
  apply()
}
async function exportCsv() {
  exporting.value = true
  actionError.value = ''
  try {
    await download(
      `/api/surveys/${id}/export.csv${query({
        ...selection.value,
        outcome: appliedOutcome.value,
      })}`,
      `survey-${id}-${selection.value.version_id}.csv`,
    )
    notice.show('CSV 文件已下载。')
  } catch (error) {
    actionError.value = message(error)
  } finally {
    exporting.value = false
  }
}
async function openReceipt(receipt: string) {
  if (detailBusy.value) return
  detailId.value = receipt
  detail.value = null
  detailBusy.value = true
  detailError.value = ''
  try {
    detail.value = await api<ResponseDetail>(`/api/surveys/${id}/responses/${receipt}`)
  } catch (error) {
    detailError.value = message(error)
  } finally {
    detailBusy.value = false
  }
}
</script>
<template>
  <div class="page-heading editor-heading reports-screen-heading">
    <div>
      <p class="eyebrow">答卷与统计</p>
      <h1>{{ metadata.data.value?.survey.draft.title || '回收数据' }}</h1>
      <p class="heading-note">按发布版本查看，每一份回答都有自己的来处。</p>
    </div>
    <div class="actions">
      <TButton
        type="button"
        theme="default"
        variant="outline"
        :disabled="!presentationStats"
        @click="presenting = true"
      >
        <template #icon><Icon name="present" /></template>
        课堂投屏
      </TButton>
      <TButton
        type="button"
        theme="default"
        variant="outline"
        :disabled="!presentationStats"
        @click="printReport"
      >
        <template #icon><Icon name="printer" /></template>
        打印 / 导出 PDF
      </TButton>
      <TButton
        type="button"
        theme="default"
        variant="outline"
        :disabled="metadata.loading.value"
        @click="refresh"
      >
        刷新数据
      </TButton>
      <RouterLink class="button" :to="`/surveys/${id}/edit`">查看问卷</RouterLink>
      <TButton
        type="button"
        theme="default"
        variant="outline"
        :disabled="!selection.version_id || exporting"
        @click="exportCsv"
      >
        <template #icon><Icon name="collect" /></template>
        {{ exporting ? '正在导出…' : exportLabel }}
      </TButton>
    </div>
  </div>
  <header v-if="presentationStats && metadata.data.value" class="print-masthead">
    <div class="print-masthead-top">
      <div class="print-brand">
        <span class="brand-mark" aria-hidden="true">问</span>
        <div>
          <p class="eyebrow">WENXU · 学术级统计分析报告</p>
          <strong>问序动态问卷系统</strong>
        </div>
      </div>
      <span class="edition-tag mono">
        版本 V{{ presentationStats.version_number }} · 共
        {{ presentationStats.questions.length }} 题
      </span>
    </div>
    <h1 class="print-masthead-title">
      {{ metadata.data.value.survey.draft.title || '未命名问卷统计报告' }}
    </h1>
    <dl class="print-masthead-meta mono">
      <div>
        <dt>统计时间范围</dt>
        <dd>{{ printPeriodLabel }}</dd>
      </div>
      <div>
        <dt>样本口径</dt>
        <dd>
          总收卷 {{ presentationStats.total_count }} 份 · 有效完成
          {{ presentationStats.complete_count }} 份（{{
            formatRate(presentationStats.completion_rate)
          }}）· 甄别 {{ presentationStats.screen_out_count }} 份（{{
            formatRate(presentationStats.screen_out_rate)
          }}）
        </dd>
      </div>
      <div>
        <dt>渠道与废卷过滤</dt>
        <dd>
          渠道：{{ selection.channel ? channelDisplay(selection.channel) : '全部渠道' }} ·
          {{
            selection.min_duration_seconds
              ? `排除 < ${selection.min_duration_seconds} 秒（已剔除 ${presentationStats.excluded_fast_count} 份）`
              : '未启用最短耗时过滤'
          }}
        </dd>
      </div>
      <div>
        <dt>报告生成时间</dt>
        <dd>{{ printTimestamp }}（北京时间）</dd>
      </div>
    </dl>
  </header>
  <ErrorNotice :message="metadata.error.value" retry @retry="metadata.refresh" />
  <ErrorNotice :message="actionError" />
  <LoadingState v-if="metadata.loading.value" />
  <section
    v-if="metadata.data.value && !metadata.data.value.survey.current_version_id"
    class="empty-state"
  >
    <Icon name="chart" />
    <h3>发布之后，回答会汇聚在这里</h3>
    <p>这份问卷尚未发布，暂时没有答卷与统计。</p>
    <RouterLink class="button button-primary" :to="`/surveys/${id}/edit`">继续编辑问卷</RouterLink>
  </section>
  <template v-if="metadata.data.value?.survey.current_version_id">
    <form class="panel report-filter" @submit.prevent="apply">
      <label class="field">
        发布版本
        <TSelect
          :model-value="selectedVersion"
          :options="versionOptions"
          @update:model-value="setSelectedVersion"
        />
      </label>
      <SurveyTime v-model="from" label="开始时间（含）" />
      <SurveyTime v-model="to" label="结束时间（不含）" />
      <label class="field">
        分发渠道
        <TSelect
          :model-value="selectedChannel"
          :options="channelSelectOptions"
          @update:model-value="setSelectedChannel"
        />
      </label>
      <label class="field">
        废卷过滤（最短耗时）
        <TSelect
          :model-value="durationPreset"
          :options="durationOptions"
          @update:model-value="setDurationPreset"
        />
      </label>
      <label v-if="durationPreset === 'custom'" class="field duration-custom-field">
        最短耗时阈值（秒）
        <input
          v-model="customDurationSeconds"
          type="text"
          inputmode="numeric"
          placeholder="1–86400"
        />
      </label>
      <label class="field">
        答卷状态（明细/导出）
        <TSelect
          :model-value="selectedOutcome"
          :options="outcomeOptions"
          @update:model-value="setSelectedOutcome"
        />
      </label>
      <TButton type="button" theme="default" variant="text" @click="resetFilters">重置筛选</TButton>
      <TButton type="submit" theme="primary">应用筛选</TButton>
      <p class="hint" style="flex-basis: 100%">
        时间均为北京时间（Asia/Shanghai）。「分发渠道」与「废卷过滤」同步作用于统计、交叉分析、明细与导出；「答卷状态」仅用于答卷明细与
        CSV 导出，不改变统计概览漏斗。
      </p>
    </form>
    <div class="toolbar">
      <div class="tabs" role="group" aria-label="报表视图">
        <button
          type="button"
          class="tab"
          :aria-pressed="tab === 'statistics'"
          @click="tab = 'statistics'"
        >
          统计概览
        </button>
        <button
          type="button"
          class="tab"
          :aria-pressed="tab === 'crosstab'"
          @click="tab = 'crosstab'"
        >
          交叉分析
        </button>
        <button
          type="button"
          class="tab"
          :aria-pressed="tab === 'responses'"
          @click="tab = 'responses'"
        >
          答卷明细
        </button>
      </div>
    </div>
    <div
      v-if="
        selection.min_duration_seconds &&
        statistics.data.value &&
        statistics.data.value.excluded_fast_count > 0
      "
      class="notice notice-amber mb"
      role="status"
    >
      <Icon name="info" />
      <div class="grow">
        已自动排除
        <strong class="mono">{{ statistics.data.value.excluded_fast_count }}</strong>
        份耗时低于
        <strong class="mono">{{ selection.min_duration_seconds }}</strong>
        秒的疑似秒填答卷
      </div>
      <TButton
        type="button"
        theme="default"
        variant="text"
        class="notice-action"
        @click="clearDurationFilter"
      >
        取消耗时过滤
      </TButton>
    </div>
    <template v-if="tab === 'statistics'">
      <ErrorNotice :message="statistics.error.value" retry @retry="statistics.refresh" />
      <LoadingState v-if="statistics.loading.value" />
      <template v-if="statistics.data.value">
        <section class="panel">
          <div class="report-summary">
            <div class="metric">
              <span class="hint">总收卷</span>
              <strong class="metric-value">{{ statistics.data.value.total_count }}</strong>
              <span class="hint">全部有效与甄别回执</span>
            </div>
            <div class="metric">
              <div class="metric-head">
                <span class="hint">有效完成</span>
                <TTag
                  class="metric-badge is-jade"
                  theme="success"
                  variant="light-outline"
                  size="small"
                >
                  {{ formatRate(statistics.data.value.completion_rate) }}
                </TTag>
              </div>
              <strong class="metric-value">{{ statistics.data.value.complete_count }}</strong>
              <span class="hint">有效完成率</span>
            </div>
            <div class="metric">
              <div class="metric-head">
                <span class="hint">甄别结束</span>
                <TTag
                  class="metric-badge is-amber"
                  theme="warning"
                  variant="light-outline"
                  size="small"
                >
                  {{ formatRate(statistics.data.value.screen_out_rate) }}
                </TTag>
              </div>
              <strong class="metric-value">{{ statistics.data.value.screen_out_count }}</strong>
              <span class="hint">甄别淘汰率</span>
            </div>
            <div class="metric metric-duration">
              <div class="metric-head">
                <span class="hint">平均填答耗时</span>
                <TTag
                  v-if="statistics.data.value.duration_summary.count > 0"
                  class="metric-badge is-indigo"
                  theme="primary"
                  variant="light-outline"
                  size="small"
                >
                  {{ statistics.data.value.duration_summary.count }} 份有记录
                </TTag>
              </div>
              <strong class="metric-value metric-value-compact">
                {{ formatDuration(statistics.data.value.duration_summary.mean_ms) }}
              </strong>
              <span class="hint mono">
                中位 {{ formatDuration(statistics.data.value.duration_summary.median_ms) }}
                <template
                  v-if="
                    statistics.data.value.duration_summary.min_ms != null &&
                    statistics.data.value.duration_summary.max_ms != null
                  "
                >
                  · 区间 {{ formatDuration(statistics.data.value.duration_summary.min_ms) }}–{{
                    formatDuration(statistics.data.value.duration_summary.max_ms)
                  }}
                </template>
              </span>
            </div>
            <div class="metric">
              <span class="hint">当前版本</span>
              <strong class="metric-value">V{{ statistics.data.value.version_number }}</strong>
              <span class="hint">共 {{ statistics.data.value.questions.length }} 题</span>
            </div>
          </div>
          <p class="hint">
            总收卷 = 有效完成 + 甄别结束；下方逐题分布、均值与文本回答仅统计有效完成答卷。
          </p>
          <div class="trend-header mt">
            <div>
              <h2>回收趋势</h2>
              <p class="hint">按北京时间自然日统计，未列出的日期回收数为 0。</p>
            </div>
            <div class="trend-legend" aria-label="图例">
              <span class="legend-item">
                <i class="legend-swatch is-jade" aria-hidden="true"></i>
                有效完成
              </span>
              <span class="legend-item">
                <i class="legend-swatch is-amber" aria-hidden="true"></i>
                甄别结束
              </span>
            </div>
          </div>
          <div
            v-if="statistics.data.value.trend.length"
            class="trend-chart"
            aria-label="每日有效完成与甄别结束叠柱趋势"
          >
            <div
              v-for="day in statistics.data.value.trend"
              :key="day.date"
              class="trend-day"
              :title="trendTitle(day)"
              :aria-label="trendTitle(day)"
            >
              <span class="trend-total">{{ day.count }}</span>
              <div class="trend-stack" aria-hidden="true">
                <span
                  v-if="day.screen_out_count > 0"
                  class="trend-seg is-screen-out"
                  :style="{ height: segmentHeight(day.screen_out_count) }"
                ></span>
                <span
                  v-if="day.complete_count > 0"
                  class="trend-seg is-complete"
                  :style="{ height: segmentHeight(day.complete_count) }"
                ></span>
              </div>
              <span>{{ day.date.slice(5) }}</span>
            </div>
          </div>
          <div v-else class="actions mt">
            <span class="hint">当前版本和筛选条件下暂无答卷。</span>
            <TButton type="button" theme="default" variant="text" @click="resetFilters">
              重置筛选
            </TButton>
          </div>
        </section>
        <section class="panel channel-panel">
          <div class="panel-header">
            <div>
              <h2>分发渠道统计</h2>
              <p class="hint">统计各 ?ch= 渠道及直接访问的回收构成，点击渠道一键带入筛选。</p>
            </div>
            <div v-if="selection.channel" class="actions">
              <TTag class="channel-tag is-active" size="small">
                当前筛选：{{ channelDisplay(selection.channel) }}
              </TTag>
              <TButton type="button" theme="default" variant="text" @click="clearChannelFilter">
                查看全部渠道
              </TButton>
            </div>
          </div>
          <div v-if="statistics.data.value.channels.length" class="channel-list">
            <button
              v-for="item in statistics.data.value.channels"
              :key="item.channel ?? DIRECT_CHANNEL"
              type="button"
              class="channel-row"
              :class="{ 'is-active': isChannelActive(item.channel) }"
              :aria-pressed="isChannelActive(item.channel)"
              @click="selectChannel(item.channel)"
            >
              <div class="channel-row-head">
                <span class="channel-name">
                  <TTag class="channel-tag" :class="{ 'is-direct': !item.channel }" size="small">
                    {{ channelDisplay(item.channel) }}
                  </TTag>
                </span>
                <span class="channel-stats mono">
                  总计 {{ item.total_count }} 份 · 有效 {{ item.complete_count }} · 甄别
                  {{ item.screen_out_count }} ·
                  {{ formatRate(item.total_count / channelTotal) }}
                </span>
              </div>
              <div class="channel-bar-track" aria-hidden="true">
                <span
                  v-if="item.complete_count > 0"
                  class="channel-bar-seg is-complete"
                  :style="{ width: channelWidth(item.complete_count) }"
                ></span>
                <span
                  v-if="item.screen_out_count > 0"
                  class="channel-bar-seg is-screen-out"
                  :style="{ width: channelWidth(item.screen_out_count) }"
                ></span>
              </div>
            </button>
          </div>
          <p v-else class="hint">当前筛选范围内暂无渠道统计数据。</p>
        </section>
        <QuestionStats
          v-for="(question, index) in statistics.data.value.questions"
          :key="`${statistics.data.value.version_id}-${question.question_id}`"
          :question="question"
          :index="index"
          :survey-id="id"
          :selection="selection"
          @receipt="openReceipt"
        />
      </template>
    </template>
    <template v-else-if="tab === 'crosstab'">
      <ErrorNotice :message="statistics.error.value" retry @retry="statistics.refresh" />
      <LoadingState v-if="statistics.loading.value && !crossTabContext" />
      <CrossTabPanel
        v-if="crossTabContext"
        ref="crossTabPanel"
        :survey-id="id"
        :selection="selection"
        :questions="crossTabContext.questions"
      />
    </template>
    <template v-else>
      <ErrorNotice :message="responses.error.value" retry @retry="responses.refresh" />
      <LoadingState v-if="responses.loading.value" />
      <template v-if="responses.data.value">
        <p class="hint mb">
          V{{ responses.data.value.version_number }} · {{ responses.data.value.total }} 份回执
          <template v-if="appliedOutcome">
            （{{ appliedOutcome === 'screen_out' ? '仅甄别结束' : '仅有效完成' }}）
          </template>
          <template v-else>（含甄别结束）</template>
          <template v-if="selection.channel">
            · 渠道：{{ channelDisplay(selection.channel) }}
          </template>
          <template v-if="selection.min_duration_seconds">
            · 耗时 ≥ {{ selection.min_duration_seconds }} 秒
          </template>
          · 时间包含开始、不包含结束
        </p>
        <div v-if="responses.data.value.items.length" class="table-container">
          <TTable
            class="reports-responses-table"
            row-key="receipt_id"
            :data="responses.data.value.items"
            :columns="responseColumns"
            :disable-data-page="true"
          >
            <template #receipt_id="{ row }: { row: ResponseSummary }">
              <code>{{ row.receipt_id }}</code>
            </template>
            <template #outcome="{ row }: { row: ResponseSummary }">
              <TTag
                class="outcome-badge"
                :class="row.outcome === 'screen_out' ? 'is-screen-out' : 'is-complete'"
                :theme="row.outcome === 'screen_out' ? 'warning' : 'success'"
                variant="light-outline"
                size="small"
              >
                {{ row.outcome === 'screen_out' ? '甄别结束' : '有效完成' }}
              </TTag>
            </template>
            <template #channel="{ row }: { row: ResponseSummary }">
              <TTag class="channel-tag" :class="{ 'is-direct': !row.channel }" size="small">
                {{ channelDisplay(row.channel) }}
              </TTag>
            </template>
            <template #duration_ms="{ row }: { row: ResponseSummary }">
              <span class="mono">{{ formatDuration(row.duration_ms, '未记录') }}</span>
            </template>
            <template #submitted_at="{ row }: { row: ResponseSummary }">
              {{ dateTime(row.submitted_at) }}
            </template>
            <template #actions="{ row }: { row: ResponseSummary }">
              <TButton
                type="button"
                theme="default"
                variant="text"
                size="small"
                :disabled="detailBusy"
                @click="openReceipt(row.receipt_id)"
              >
                查看答卷
              </TButton>
            </template>
          </TTable>
        </div>
        <div v-else class="empty-state">
          <h3>当前范围内暂无答卷</h3>
          <p>可以调整版本、时间范围、渠道或状态筛选后再查看。</p>
          <TButton type="button" theme="default" variant="text" @click="resetFilters">
            重置筛选
          </TButton>
        </div>
        <Pagination :page="page" :total="responses.data.value.total" @change="page = $event" />
      </template>
    </template>
  </template>
  <Modal v-if="detailId" title="答卷详情" wide @close="detailId = ''">
    <LoadingState v-if="detailBusy" />
    <ErrorNotice :message="detailError" />
    <template v-if="detail">
      <p class="eyebrow">
        V{{ detail.version_number }} · {{ dateTime(detail.submitted_at) }}（北京时间） ·
        {{ detail.outcome === 'screen_out' ? '甄别结束（已作为正式记录计入总收卷）' : '有效完成' }}
      </p>
      <h2>{{ detail.document.title }}</h2>
      <div class="actions detail-meta mt">
        <code class="receipt">回执：{{ detail.receipt_id }}</code>
        <TTag class="channel-tag" :class="{ 'is-direct': !detail.channel }" size="small">
          渠道：{{ channelDisplay(detail.channel) }}
        </TTag>
        <TTag class="duration-tag mono" size="small">
          填答耗时：{{ formatDuration(detail.duration_ms, '未记录') }}
        </TTag>
      </div>
      <div
        v-for="(question, index) in detail.document.questions"
        :key="question.id"
        class="text-answer"
      >
        <h3>{{ index + 1 }}. {{ question.title }}</h3>
        <p class="plain-text">
          {{
            detail.question_states[question.id] === 'skipped'
              ? '规则跳过'
              : detail.question_states[question.id] === 'unanswered'
                ? '适用未答'
                : answerText(question, detail.answers[question.id])
          }}
        </p>
      </div>
    </template>
    <template #footer>
      <div class="actions between">
        <span class="hint">回执号：{{ detail?.receipt_id || detailId }}</span>
        <TButton type="button" theme="default" variant="outline" @click="detailId = ''">
          关闭
        </TButton>
      </div>
    </template>
  </Modal>
  <PresentationOverlay
    v-if="presenting && presentationStats && metadata.data.value"
    :survey-id="id"
    :title="metadata.data.value.survey.draft.title"
    :statistics="presentationStats"
    :refreshing="silentRefreshing"
    :open-at="metadata.data.value.survey.open_at"
    :deadline="metadata.data.value.survey.deadline"
    :max-responses="metadata.data.value.survey.max_responses"
    :has-access-code="metadata.data.value.survey.has_access_code"
    :selection="selection"
    @close="presenting = false"
    @refresh="silentRefreshStatistics"
  />
</template>
<style scoped>
.reports-responses-table {
  min-width: 910px;
}
.notice-action {
  height: auto;
  padding: 0;
  color: inherit;
}
.channel-tag {
  height: auto;
  min-height: 24px;
  line-height: 1.4;
  white-space: normal;
  overflow-wrap: anywhere;
}
</style>
