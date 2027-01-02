<!-- [入口在哪] 报表页「交叉分析」工作区，顶部就地选择自变量（行题）、因变量（列题）与百分比口径，右上角提供「导出交叉表 CSV」。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 随时可切换行/列题、一键互换行列或切回「统计概览」「答卷明细」，外层筛选栏常驻「重置筛选」。 -->
<!-- [主提交通道在哪] 本工作区为只读分析，选定行/列题后自动拉取交叉矩阵；唯一主操作「应用筛选」留在外层报表筛选栏右侧。 -->
<!-- 双题交叉列联分析：严格排除规则跳过样本，支持热力矩阵、分组均值对比与 Pearson 卡方独立性检验解读。 -->
<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import {
  Button as TButton,
  RadioButton as TRadioButton,
  RadioGroup as TRadioGroup,
  Select as TSelect,
  Tag as TTag,
} from 'tdesign-vue-next'
import { api, download, message, query } from '../api'
import { questionNames } from '../format'
import { useResource } from '../resource'
import { useNotice } from '../stores'
import type { CrossTabCell, CrossTabResponse, QuestionStatistics, ReportSelection } from '../types'
import ErrorNotice from './ErrorNotice.vue'
import Icon from './Icon.vue'
import LoadingState from './LoadingState.vue'

type MetricMode = 'row' | 'col' | 'total' | 'count'
type Choice = { label: string; value: string; disabled?: boolean }

const props = defineProps<{
  surveyId: string
  selection: Pick<ReportSelection, 'version_id' | 'from' | 'to'> & {
    channel: string | null
    min_duration_seconds: number | null
  }
  questions: QuestionStatistics[]
}>()

const notice = useNotice()
const rowQuestionId = ref('')
const colQuestionId = ref('')
const rowSubId = ref('')
const colSubId = ref('')
const metricMode = ref<MetricMode>('row')
const exporting = ref(false)
const exportError = ref('')
const selectPopupProps = {
  overlayInnerStyle: { maxWidth: 'calc(100vw - 32px)' },
}

const modeOptions: { value: MetricMode; label: string }[] = [
  { value: 'row', label: '行占比' },
  { value: 'col', label: '列占比' },
  { value: 'total', label: '总占比' },
  { value: 'count', label: '频次' },
]

function isCategoricalEligible(question: QuestionStatistics): boolean {
  if (question.type === 'single_choice' || question.type === 'multiple_choice') return true
  if (question.type === 'matrix_single') return question.rows.length > 0
  if (question.type === 'rating') {
    return question.max >= question.min && question.max - question.min <= 20
  }
  return false
}

function canSelfCross(question: QuestionStatistics): boolean {
  return question.type === 'matrix_single' && question.rows.length >= 2
}

const questionOrder = computed(() => {
  const map = new Map<string, number>()
  props.questions.forEach((question, index) => {
    map.set(question.question_id, index + 1)
  })
  return map
})

const rowCandidates = computed(() => props.questions.filter(isCategoricalEligible))
const colCandidates = computed(() =>
  props.questions.filter(
    (question) => isCategoricalEligible(question) || question.type === 'number',
  ),
)

const rowQuestion = computed(
  () => props.questions.find((question) => question.question_id === rowQuestionId.value) ?? null,
)
const colQuestion = computed(
  () => props.questions.find((question) => question.question_id === colQuestionId.value) ?? null,
)
const rowMatrixRows = computed(() =>
  rowQuestion.value?.type === 'matrix_single' ? rowQuestion.value.rows : [],
)
const colMatrixRows = computed(() =>
  colQuestion.value?.type === 'matrix_single' ? colQuestion.value.rows : [],
)
const sameMatrixQuestion = computed(
  () =>
    Boolean(rowQuestionId.value) &&
    rowQuestionId.value === colQuestionId.value &&
    rowQuestion.value?.type === 'matrix_single',
)

const hasEnoughQuestions = computed(
  () =>
    rowCandidates.value.some(canSelfCross) ||
    (rowCandidates.value.length >= 1 &&
      colCandidates.value.some((q) =>
        rowCandidates.value.some((r) => r.question_id !== q.question_id),
      )),
)

function syncSubRows() {
  const rRows = rowMatrixRows.value
  const cRows = colMatrixRows.value
  if (!rRows.length) {
    rowSubId.value = ''
  } else if (!rRows.some((row) => row.row_id === rowSubId.value)) {
    rowSubId.value = rRows[0]?.row_id ?? ''
  }

  if (!cRows.length) {
    colSubId.value = ''
  } else if (
    !cRows.some((row) => row.row_id === colSubId.value) ||
    (sameMatrixQuestion.value && colSubId.value === rowSubId.value)
  ) {
    colSubId.value = sameMatrixQuestion.value
      ? (cRows.find((row) => row.row_id !== rowSubId.value)?.row_id ?? '')
      : (cRows[0]?.row_id ?? '')
  }
}

watch(
  () => props.questions,
  () => {
    const rows = rowCandidates.value
    const cols = colCandidates.value
    if (!rows.some((question) => question.question_id === rowQuestionId.value)) {
      rowQuestionId.value = rows[0]?.question_id ?? ''
    }
    const currentRow = rows.find((question) => question.question_id === rowQuestionId.value)
    const allowSame = currentRow ? canSelfCross(currentRow) : false
    if (
      !cols.some((question) => question.question_id === colQuestionId.value) ||
      (colQuestionId.value === rowQuestionId.value && !allowSame)
    ) {
      colQuestionId.value =
        cols.find((question) => question.question_id !== rowQuestionId.value)?.question_id ??
        (allowSame ? rowQuestionId.value : '')
    }
    syncSubRows()
  },
  { immediate: true },
)

watch([rowQuestionId, colQuestionId], () => {
  syncSubRows()
})

const sameDimension = computed(() => {
  if (!rowQuestionId.value || !colQuestionId.value) return true
  if (rowQuestionId.value !== colQuestionId.value) return false
  if (rowQuestion.value?.type === 'matrix_single') {
    return !rowSubId.value || !colSubId.value || rowSubId.value === colSubId.value
  }
  return true
})

const canQuery = computed(
  () =>
    Boolean(props.selection.version_id) &&
    Boolean(rowQuestionId.value) &&
    Boolean(colQuestionId.value) &&
    (!rowMatrixRows.value.length || Boolean(rowSubId.value)) &&
    (!colMatrixRows.value.length || Boolean(colSubId.value)) &&
    !sameDimension.value,
)

const canSwap = computed(
  () =>
    canQuery.value &&
    rowCandidates.value.some((question) => question.question_id === colQuestionId.value) &&
    colCandidates.value.some((question) => question.question_id === rowQuestionId.value),
)

function swapQuestions() {
  if (!canSwap.value) return
  const prevRow = rowQuestionId.value
  const prevRowSub = rowSubId.value
  rowQuestionId.value = colQuestionId.value
  colQuestionId.value = prevRow
  rowSubId.value = colSubId.value
  colSubId.value = prevRowSub
}

const crossTab = useResource(
  () =>
    canQuery.value
      ? api<CrossTabResponse>(
          `/api/surveys/${props.surveyId}/cross-tab${query({
            ...props.selection,
            row_question_id: rowQuestionId.value,
            col_question_id: colQuestionId.value,
            row_sub_id: rowSubId.value || undefined,
            col_sub_id: colSubId.value || undefined,
          })}`,
        )
      : Promise.resolve(null),
  [() => props.selection, rowQuestionId, colQuestionId, rowSubId, colSubId],
)

const data = computed(() => crossTab.data.value)

function questionOptionLabel(question: QuestionStatistics): string {
  const index = questionOrder.value.get(question.question_id)
  const prefix = index == null ? '' : `Q${index} · `
  return `${prefix}${question.title}（${questionNames[question.type]}）`
}

const rowOptions = computed<Choice[]>(() =>
  rowCandidates.value.map((question) => {
    const unavailable = question.question_id === colQuestionId.value && !canSelfCross(question)
    return {
      label: `${questionOptionLabel(question)}${unavailable ? '（已选为列题）' : ''}`,
      value: question.question_id,
      disabled: unavailable,
    }
  }),
)

const colOptions = computed<Choice[]>(() =>
  colCandidates.value.map((question) => {
    const unavailable = question.question_id === rowQuestionId.value && !canSelfCross(question)
    return {
      label: `${questionOptionLabel(question)}${unavailable ? '（已选为行题）' : ''}`,
      value: question.question_id,
      disabled: unavailable,
    }
  }),
)

const rowSubOptions = computed<Choice[]>(() =>
  rowMatrixRows.value.map((sub) => {
    const unavailable = sameMatrixQuestion.value && sub.row_id === colSubId.value
    return {
      label: `${sub.label}${unavailable ? '（已选为列子维度）' : ''}`,
      value: sub.row_id,
      disabled: unavailable,
    }
  }),
)

const colSubOptions = computed<Choice[]>(() =>
  colMatrixRows.value.map((sub) => {
    const unavailable = sameMatrixQuestion.value && sub.row_id === rowSubId.value
    return {
      label: `${sub.label}${unavailable ? '（已选为行子维度）' : ''}`,
      value: sub.row_id,
      disabled: unavailable,
    }
  }),
)

function setRowQuestionId(value: unknown) {
  if (typeof value === 'string') rowQuestionId.value = value
}

function setColQuestionId(value: unknown) {
  if (typeof value === 'string') colQuestionId.value = value
}

function setRowSubId(value: unknown) {
  if (typeof value === 'string') rowSubId.value = value
}

function setColSubId(value: unknown) {
  if (typeof value === 'string') colSubId.value = value
}

function isMetricMode(value: unknown): value is MetricMode {
  return modeOptions.some((option) => option.value === value)
}

function setMetricMode(value: unknown) {
  if (isMetricMode(value)) metricMode.value = value
}

function formatPercent(value: number | null): string {
  return value === null ? '—' : `${(value * 100).toFixed(1)}%`
}

function formatNumber(value: number | null, digits = 2): string {
  return value === null ? '—' : value.toFixed(digits)
}

function formatPValue(p: number): string {
  if (p < 0.0001) return '< 0.0001'
  return p.toFixed(4)
}

function significanceOf(p: number): {
  stars: string
  label: string
  tone: 'is-jade' | 'is-neutral'
} {
  if (p < 0.001) return { stars: '***', label: '极显著相关（p < 0.001）', tone: 'is-jade' }
  if (p < 0.01) return { stars: '**', label: '高度显著相关（p < 0.01）', tone: 'is-jade' }
  if (p < 0.05) return { stars: '*', label: '统计显著相关（p < 0.05）', tone: 'is-jade' }
  return { stars: 'ns', label: '未达显著水平（p ≥ 0.05）', tone: 'is-neutral' }
}

function cramersLabel(v: number | null): string {
  if (v === null) return '暂不可计算'
  if (v < 0.1) return '极弱关联'
  if (v < 0.3) return '弱关联'
  if (v < 0.5) return '中等关联'
  return '强关联'
}

const funnelSegments = computed(() => {
  const summary = data.value?.sample_summary
  if (!summary || summary.complete_count <= 0) {
    return { joint: 0, unanswered: 0, skipped: 0 }
  }
  const base = summary.complete_count
  return {
    joint: (summary.joint_answered_count / base) * 100,
    unanswered: (summary.unanswered_either_count / base) * 100,
    skipped: (summary.excluded_skipped_count / base) * 100,
  }
})

const maxCellCount = computed(() => {
  const current = data.value
  if (!current) return 1
  let max = 0
  for (const row of current.rows) {
    for (const cell of row.cells) {
      if (cell.count > max) max = cell.count
    }
  }
  return Math.max(1, max)
})

function cellPrimary(cell: CrossTabCell): string {
  if (metricMode.value === 'row') return formatPercent(cell.row_proportion)
  if (metricMode.value === 'col') return formatPercent(cell.col_proportion)
  if (metricMode.value === 'total') return formatPercent(cell.total_proportion)
  return String(cell.count)
}

function cellSecondary(cell: CrossTabCell): string {
  if (metricMode.value === 'count') return `行 ${formatPercent(cell.row_proportion)}`
  return `${cell.count} 份`
}

function cellHeatLevel(cell: CrossTabCell): number {
  if (cell.count <= 0) return 0
  let ratio = 0
  if (metricMode.value === 'row') ratio = cell.row_proportion ?? 0
  else if (metricMode.value === 'col') ratio = cell.col_proportion ?? 0
  else if (metricMode.value === 'total') ratio = cell.total_proportion ?? 0
  else ratio = cell.count / maxCellCount.value
  if (ratio <= 0) return 0
  if (ratio <= 0.15) return 1
  if (ratio <= 0.35) return 2
  if (ratio <= 0.55) return 3
  if (ratio <= 0.75) return 4
  return 5
}

function cellTooltip(rowLabel: string, colLabel: string, cell: CrossTabCell): string {
  const parts = [
    `${rowLabel} × ${colLabel}`,
    `频次 ${cell.count} 份`,
    `行占比 ${formatPercent(cell.row_proportion)}`,
    `列占比 ${formatPercent(cell.col_proportion)}`,
    `总占比 ${formatPercent(cell.total_proportion)}`,
  ]
  if (cell.expected_count != null) {
    parts.push(`期望频次 ${cell.expected_count.toFixed(2)}`)
  }
  return parts.join(' · ')
}

const hasNumericSummary = computed(() =>
  Boolean(data.value?.rows.some((row) => row.numeric_summary != null)),
)

const ratingScaleMax = computed(() => {
  const question = colQuestion.value
  if (question?.type === 'rating' && question.max > 0) return question.max
  if (question?.type === 'matrix_single' && question.columns.length) {
    const scores = question.columns.map((column) => column.score)
    const min = Math.min(...scores)
    const max = Math.max(...scores)
    if (min >= 0 && max > 0) return max
  }
  return null
})

const meanScale = computed(() => {
  const means = (data.value?.rows ?? [])
    .map((row) => row.numeric_summary?.mean ?? null)
    .filter((value): value is number => value !== null)
  if (!means.length) return { min: 0, max: 1, highest: null as number | null, hasNegative: false }
  const minVal = Math.min(...means)
  const maxVal = Math.max(...means)
  const highest = means.length >= 2 && maxVal > minVal ? maxVal : null
  if (minVal < 0) {
    return { min: minVal, max: maxVal, highest, hasNegative: true }
  }
  const ceiling = Math.max(maxVal, ratingScaleMax.value ?? 0, 1)
  return { min: 0, max: ceiling, highest, hasNegative: false }
})

function meanBarWidth(mean: number | null): string {
  if (mean === null) return '0%'
  const { min, max, hasNegative } = meanScale.value
  if (hasNegative) {
    const span = max - min
    const ratio = span > 0 ? ((mean - min) / span) * 100 : 100
    return `${Math.max(4, Math.min(100, ratio))}%`
  }
  const ratio = max > 0 ? (mean / max) * 100 : 0
  return `${Math.max(0, Math.min(100, ratio))}%`
}

const chiSquareSummary = computed(() => {
  const chi = data.value?.chi_square
  if (!chi) return null
  const sig = significanceOf(chi.p_value)
  const effect = cramersLabel(chi.cramers_v)
  const conclusion =
    chi.p_value < 0.05
      ? `在 α = 0.05 水平下拒绝独立性原假设，两题之间存在${sig.stars === '***' ? '极显著' : sig.stars === '**' ? '高度显著' : '统计显著'}关联（效应量：${effect}）。`
      : `在 α = 0.05 水平下未见统计显著差异（p = ${formatPValue(chi.p_value)}），尚不足以说明两题分布存在系统性关联。`
  return { chi, sig, effect, conclusion }
})

async function exportCrossTabCsv() {
  if (!canQuery.value || !data.value || exporting.value || crossTab.loading.value) return
  exporting.value = true
  exportError.value = ''
  try {
    await download(
      `/api/surveys/${props.surveyId}/cross-tab.csv${query({
        ...props.selection,
        row_question_id: rowQuestionId.value,
        col_question_id: colQuestionId.value,
        row_sub_id: rowSubId.value || undefined,
        col_sub_id: colSubId.value || undefined,
      })}`,
      `crosstab-${props.surveyId}-${props.selection.version_id}.csv`,
    )
    notice.show('交叉表 CSV 文件已下载。')
  } catch (reason) {
    exportError.value = message(reason)
  } finally {
    exporting.value = false
  }
}

defineExpose({ refresh: crossTab.refresh })
</script>
<template>
  <section class="panel crosstab-panel">
    <div class="panel-header">
      <div>
        <p class="eyebrow">双题交叉分析 · CROSS-TABULATION</p>
        <h2>列联分布、分组均值与独立性检验</h2>
        <p class="hint">继承当前版本、时间区间、渠道与最短耗时废卷过滤；仅基于有效完成答卷计算。</p>
      </div>
      <div class="actions">
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :disabled="!canQuery || !data || exporting || crossTab.loading.value"
          @click="exportCrossTabCsv"
        >
          <template #icon><Icon name="download" /></template>
          {{ exporting ? '正在导出…' : '导出交叉表 CSV' }}
        </TButton>
      </div>
    </div>

    <ErrorNotice :message="exportError" />

    <div v-if="!hasEnoughQuestions" class="empty-state">
      <Icon name="chart" />
      <h3>当前版本暂无可用于交叉分析的题目组合</h3>
      <p>
        自变量（行题）支持单选、多选、矩阵量表题与跨度 ≤ 20
        的评分题；因变量（列题）支持上述题型及数字题，且至少需要两个不同题目或矩阵子维度。
      </p>
    </div>

    <template v-else>
      <div class="crosstab-controls">
        <div class="crosstab-axis-group">
          <label class="field crosstab-select-field">
            自变量（行题 · 分组维度）
            <TSelect
              :model-value="rowQuestionId"
              :options="rowOptions"
              :popup-props="selectPopupProps"
              @change="setRowQuestionId"
            />
          </label>
          <label v-if="rowMatrixRows.length" class="field crosstab-sub-field">
            矩阵行题子维度
            <TSelect
              :model-value="rowSubId"
              :options="rowSubOptions"
              :popup-props="selectPopupProps"
              @change="setRowSubId"
            />
          </label>
        </div>

        <TButton
          type="button"
          theme="default"
          variant="outline"
          class="crosstab-swap-btn"
          :disabled="!canSwap"
          title="互换自变量与因变量"
          @click="swapQuestions"
        >
          互换行列
        </TButton>

        <div class="crosstab-axis-group">
          <label class="field crosstab-select-field">
            因变量（列题 · 观测维度）
            <TSelect
              :model-value="colQuestionId"
              :options="colOptions"
              :popup-props="selectPopupProps"
              @change="setColQuestionId"
            />
          </label>
          <label v-if="colMatrixRows.length" class="field crosstab-sub-field">
            矩阵列题子维度
            <TSelect
              :model-value="colSubId"
              :options="colSubOptions"
              :popup-props="selectPopupProps"
              @change="setColSubId"
            />
          </label>
        </div>
      </div>

      <ErrorNotice :message="crossTab.error.value" retry @retry="crossTab.refresh" />
      <LoadingState v-if="crossTab.loading.value" />

      <template v-if="data">
        <!-- 三态样本漏斗条 -->
        <section class="crosstab-section" aria-label="三态样本漏斗">
          <div class="crosstab-section-head">
            <h3>三态样本漏斗</h3>
            <span class="hint mono">
              V{{ data.version_number }} · 共同有效作答
              {{ data.sample_summary.joint_answered_count }} /
              {{ data.sample_summary.complete_count }} 份
            </span>
          </div>
          <div class="crosstab-funnel-grid">
            <div class="crosstab-funnel-item">
              <span class="hint">有效完成</span>
              <strong class="mono">{{ data.sample_summary.complete_count }}</strong>
              <span class="hint">分析基数</span>
            </div>
            <div class="crosstab-funnel-item is-amber">
              <span class="hint">排除规则跳过</span>
              <strong class="mono">{{ data.sample_summary.excluded_skipped_count }}</strong>
              <span class="hint">任一题被逻辑跳过</span>
            </div>
            <div class="crosstab-funnel-item is-muted">
              <span class="hint">单题未答</span>
              <strong class="mono">{{ data.sample_summary.unanswered_either_count }}</strong>
              <span class="hint">双题适用但缺答</span>
            </div>
            <div class="crosstab-funnel-item is-jade">
              <span class="hint">共同有效作答</span>
              <strong class="mono">{{ data.sample_summary.joint_answered_count }}</strong>
              <span class="hint">进入交叉统计分母</span>
            </div>
          </div>
          <div
            class="crosstab-funnel-bar"
            role="img"
            :aria-label="`有效完成 ${data.sample_summary.complete_count} 份：共同有效作答 ${data.sample_summary.joint_answered_count} 份，单题未答 ${data.sample_summary.unanswered_either_count} 份，排除规则跳过 ${data.sample_summary.excluded_skipped_count} 份`"
          >
            <span
              v-if="funnelSegments.joint > 0"
              class="crosstab-funnel-seg is-jade"
              :style="{ width: `${funnelSegments.joint}%` }"
            ></span>
            <span
              v-if="funnelSegments.unanswered > 0"
              class="crosstab-funnel-seg is-muted"
              :style="{ width: `${funnelSegments.unanswered}%` }"
            ></span>
            <span
              v-if="funnelSegments.skipped > 0"
              class="crosstab-funnel-seg is-amber"
              :style="{ width: `${funnelSegments.skipped}%` }"
            ></span>
          </div>
          <p class="hint mt-sm">
            恒等核验：有效完成（{{ data.sample_summary.complete_count }}）= 共同有效作答（{{
              data.sample_summary.joint_answered_count
            }}）+ 单题未答（{{ data.sample_summary.unanswered_either_count }}）+ 排除规则跳过（{{
              data.sample_summary.excluded_skipped_count
            }}）；规则跳过样本严格剔除，不混入未答或分母。
          </p>
        </section>

        <!-- 热力列联矩阵表 -->
        <section v-if="data.columns.length" class="crosstab-section">
          <div class="crosstab-section-head">
            <div>
              <h3>列联热力交叉矩阵</h3>
              <p class="hint">
                行：{{ data.row_question.title }} × 列：{{ data.col_question.title }}
              </p>
            </div>
            <div class="crosstab-mode-bar">
              <div class="crosstab-mode-group" role="group" aria-label="单元格显示口径">
                <TRadioGroup
                  theme="button"
                  variant="outline"
                  :model-value="metricMode"
                  @change="setMetricMode"
                >
                  <TRadioButton
                    v-for="option in modeOptions"
                    :key="option.value"
                    :value="option.value"
                  >
                    {{ option.label }}
                  </TRadioButton>
                </TRadioGroup>
              </div>
              <div class="crosstab-heat-legend" aria-hidden="true">
                <span>低</span>
                <i class="heat-swatch is-heat-1"></i>
                <i class="heat-swatch is-heat-2"></i>
                <i class="heat-swatch is-heat-3"></i>
                <i class="heat-swatch is-heat-4"></i>
                <i class="heat-swatch is-heat-5"></i>
                <span>高</span>
              </div>
            </div>
          </div>

          <div
            v-if="data.sample_summary.joint_answered_count === 0"
            class="notice mt-sm"
            role="status"
          >
            当前筛选条件下暂无双题共同有效作答的样本，列联矩阵频次均为 0。
          </div>

          <div class="table-container crosstab-table-wrap">
            <table class="crosstab-table">
              <thead>
                <tr>
                  <th class="crosstab-corner">行题 \ 列题</th>
                  <th v-for="col in data.columns" :key="col.key">{{ col.label }}</th>
                  <th class="crosstab-total-col">行有效样本</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="row in data.rows" :key="row.key">
                  <th scope="row" class="crosstab-row-head">{{ row.label }}</th>
                  <td
                    v-for="(cell, colIndex) in row.cells"
                    :key="cell.col_key"
                    class="crosstab-cell"
                    :class="`is-heat-${cellHeatLevel(cell)}`"
                    :title="cellTooltip(row.label, data.columns[colIndex]!.label, cell)"
                  >
                    <span class="crosstab-cell-main mono">{{ cellPrimary(cell) }}</span>
                    <span class="crosstab-cell-sub mono">{{ cellSecondary(cell) }}</span>
                  </td>
                  <td class="crosstab-total-cell mono">{{ row.row_answered_count }}</td>
                </tr>
              </tbody>
              <tfoot>
                <tr>
                  <th scope="row" class="crosstab-row-head">列合计</th>
                  <td
                    v-for="total in data.column_totals"
                    :key="total.col_key"
                    class="crosstab-foot-cell"
                  >
                    <span class="crosstab-cell-main mono">{{ total.count }}</span>
                    <span class="crosstab-cell-sub mono">
                      {{ formatPercent(total.proportion) }}
                    </span>
                  </td>
                  <td class="crosstab-total-cell mono">
                    {{ data.sample_summary.joint_answered_count }}
                  </td>
                </tr>
              </tfoot>
            </table>
          </div>
          <p v-if="data.row_question.multiple || data.col_question.multiple" class="hint mt-sm">
            提示：当前包含多选题，单份答卷可勾选多个选项，因此各行/列占比之和可能超过 100%。
          </p>
        </section>

        <!-- 数字/评分题分组均值对比条形图 -->
        <section v-if="hasNumericSummary" class="crosstab-section">
          <div class="crosstab-section-head">
            <div>
              <h3>分组均值对比</h3>
              <p class="hint">
                按「{{ data.row_question.title }}」分组统计「{{
                  data.col_question.title
                }}」的均值、样本标准差（SD）、中位数与极值范围。
              </p>
            </div>
            <TTag
              v-if="!data.columns.length"
              class="metric-badge is-indigo"
              theme="primary"
              variant="light-outline"
              size="small"
            >
              连续数值因变量
            </TTag>
          </div>
          <div class="crosstab-mean-list">
            <div v-for="row in data.rows" :key="row.key" class="crosstab-mean-row">
              <div class="crosstab-mean-head">
                <div class="crosstab-mean-label">
                  {{ row.label }}
                  <TTag
                    v-if="
                      meanScale.highest != null && row.numeric_summary?.mean === meanScale.highest
                    "
                    class="metric-badge is-jade"
                    theme="success"
                    variant="light-outline"
                    size="small"
                  >
                    均值最高
                  </TTag>
                </div>
                <span class="crosstab-mean-value mono">
                  <template v-if="row.numeric_summary && row.numeric_summary.mean != null">
                    均值 {{ formatNumber(row.numeric_summary.mean) }}
                  </template>
                  <template v-else>暂无有效数值</template>
                </span>
              </div>
              <div class="bar-track crosstab-mean-track" aria-hidden="true">
                <div
                  class="bar-fill crosstab-mean-fill"
                  :class="{
                    'is-top':
                      meanScale.highest != null && row.numeric_summary?.mean === meanScale.highest,
                  }"
                  :style="{ width: meanBarWidth(row.numeric_summary?.mean ?? null) }"
                ></div>
              </div>
              <div class="crosstab-mean-meta mono hint">
                <span>n = {{ row.numeric_summary?.count ?? 0 }}</span>
                <span>SD = {{ formatNumber(row.numeric_summary?.std_dev ?? null) }}</span>
                <span>中位数 = {{ formatNumber(row.numeric_summary?.median ?? null) }}</span>
                <span>
                  区间 =
                  {{
                    row.numeric_summary?.min != null && row.numeric_summary?.max != null
                      ? `${row.numeric_summary.min} – ${row.numeric_summary.max}`
                      : '—'
                  }}
                </span>
              </div>
            </div>
          </div>
        </section>

        <!-- Pearson χ² 与 Cramér's V 显著性解读卡片 -->
        <section class="crosstab-section">
          <div class="crosstab-section-head">
            <div>
              <h3>Pearson 卡方独立性检验与效应量解读</h3>
              <p class="hint">检验行题与列题的分布是否存在统计显著关联。</p>
            </div>
            <TTag
              v-if="chiSquareSummary"
              class="metric-badge"
              :class="chiSquareSummary.sig.tone"
              :theme="chiSquareSummary.sig.tone === 'is-jade' ? 'success' : 'default'"
              variant="light-outline"
              size="small"
            >
              {{ chiSquareSummary.sig.stars }} · {{ chiSquareSummary.sig.label }}
            </TTag>
          </div>

          <template v-if="chiSquareSummary">
            <div class="crosstab-chi-grid">
              <div class="crosstab-chi-metric">
                <span class="hint">Pearson χ²</span>
                <strong class="mono">{{ chiSquareSummary.chi.value.toFixed(3) }}</strong>
              </div>
              <div class="crosstab-chi-metric">
                <span class="hint">自由度 df</span>
                <strong class="mono">{{ chiSquareSummary.chi.degrees_of_freedom }}</strong>
              </div>
              <div class="crosstab-chi-metric">
                <span class="hint">显著性 p 值</span>
                <strong class="mono">
                  {{ formatPValue(chiSquareSummary.chi.p_value) }}
                  <span class="crosstab-stars">{{ chiSquareSummary.sig.stars }}</span>
                </strong>
              </div>
              <div class="crosstab-chi-metric">
                <span class="hint">效应量 Cramér's V</span>
                <strong class="mono">
                  {{
                    chiSquareSummary.chi.cramers_v != null
                      ? chiSquareSummary.chi.cramers_v.toFixed(3)
                      : '—'
                  }}
                </strong>
                <span class="hint">{{ chiSquareSummary.effect }}</span>
              </div>
            </div>

            <p class="crosstab-conclusion">{{ chiSquareSummary.conclusion }}</p>

            <div
              v-if="chiSquareSummary.chi.warning"
              class="notice notice-amber mt-sm"
              role="status"
            >
              <Icon name="info" />
              <div>
                <p>
                  <strong>Cochran 稀疏表提醒：</strong>
                  {{ chiSquareSummary.chi.warning }}
                </p>
                <p class="mono">
                  最小期望频次 {{ chiSquareSummary.chi.min_expected.toFixed(2) }} · 期望频次 &lt; 5
                  的单元格占比 {{ formatPercent(chiSquareSummary.chi.low_expected_ratio) }}
                </p>
              </div>
            </div>

            <p v-if="data.chi_square_note" class="notice mt-sm">{{ data.chi_square_note }}</p>

            <p class="hint mt-sm mono">
              最小期望频次 {{ chiSquareSummary.chi.min_expected.toFixed(2) }} · 期望频次 &lt; 5 占比
              {{ formatPercent(chiSquareSummary.chi.low_expected_ratio) }} · 显著性星号：* p &lt;
              0.05，** p &lt; 0.01，*** p &lt; 0.001
            </p>
          </template>

          <div v-else class="notice mt-sm" role="status">
            <Icon name="info" />
            <div class="grow">
              {{
                data.chi_square_note ||
                '当前题型组合或有效非零行列不足，暂不适用 Pearson 卡方独立性检验。'
              }}
            </div>
          </div>
        </section>
      </template>
    </template>
  </section>
</template>

<style scoped>
.crosstab-mode-group {
  gap: 0;
  padding: 0;
  border: 0;
  border-radius: var(--radius-control);
  background: transparent;
}
</style>
