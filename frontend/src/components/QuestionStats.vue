<!-- [入口在哪] 统计页逐题卡片；文本回答在卡片内按题分页拉取并带「查看答卷」。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 本组件只读；返回筛选与重置筛选在报表页顶栏/筛选栏。 -->
<!-- [主提交通道在哪] 本组件无提交行为，唯一主操作「应用筛选」留在报表页筛选栏右侧。 -->
<!-- 统计分母来自当前版本的完整答卷；文本原文按题独立分页，不随统计响应一次性返回。 -->
<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import {
  Button as TButton,
  RadioButton as TRadioButton,
  RadioGroup as TRadioGroup,
  Tag as TTag,
} from 'tdesign-vue-next'
import { api, query } from '../api'
import { dateTime, exact } from '../format'
import { useResource } from '../resource'
import type {
  MatrixRowStatistics,
  OptionFrequency,
  Page,
  QuestionStatistics,
  ReportSelection,
  TextResponse,
} from '../types'
import ErrorNotice from './ErrorNotice.vue'
import LoadingState from './LoadingState.vue'
import Pagination from './Pagination.vue'
const props = defineProps<{
  question: QuestionStatistics
  index: number
  surveyId: string
  selection: Pick<ReportSelection, 'version_id' | 'from' | 'to'> & {
    channel?: string | null
    min_duration_seconds?: number | null
  }
}>()
defineEmits<{ receipt: [id: string] }>()
type MatrixSort = 'original' | 'mean_desc'
const page = ref(1)
const matrixSort = ref<MatrixSort>('original')
const matrixSortOptions: { value: MatrixSort; label: string }[] = [
  { value: 'original', label: '原序' },
  { value: 'mean_desc', label: '按均分降序' },
]
const maximum = computed(() =>
  props.question.type === 'rating'
    ? props.question.distribution.reduce((max, item) => Math.max(max, item.count), 1)
    : 1,
)
const matrixScale = computed(() => {
  if (props.question.type !== 'matrix_single' || !props.question.columns.length) {
    return { min: 0, max: 1 }
  }
  const scores = props.question.columns.map((column) => column.score)
  const min = Math.min(...scores)
  const max = Math.max(...scores)
  return { min, max }
})
const sortedMatrixRows = computed<MatrixRowStatistics[]>(() => {
  if (props.question.type !== 'matrix_single') return []
  const indexed = props.question.rows.map((row, order) => ({ row, order }))
  if (matrixSort.value === 'mean_desc') {
    indexed.sort((a, b) => {
      const am = a.row.mean
      const bm = b.row.mean
      if (am == null && bm == null) return a.order - b.order
      if (am == null) return 1
      if (bm == null) return -1
      if (bm !== am) return bm - am
      return a.order - b.order
    })
  }
  return indexed.map((entry) => entry.row)
})
const topMatrixMean = computed<number | null>(() => {
  if (props.question.type !== 'matrix_single') return null
  const means = props.question.rows
    .map((row) => row.mean)
    .filter((value): value is number => value !== null)
  if (means.length < 2) return null
  const max = Math.max(...means)
  const min = Math.min(...means)
  return max > min ? max : null
})
function formatScore(value: number | null): string {
  return value === null ? '暂无数据' : value.toFixed(2)
}
function matrixMeanWidth(mean: number | null): string {
  if (mean === null) return '0%'
  const { min, max } = matrixScale.value
  if (min < 0) {
    const span = max - min
    const ratio = span > 0 ? ((mean - min) / span) * 100 : 100
    return `${Math.max(4, Math.min(100, ratio))}%`
  }
  const ceiling = Math.max(max, mean, 1)
  return `${Math.max(0, Math.min(100, (mean / ceiling) * 100))}%`
}
function matrixHeatLevel(option: OptionFrequency): number {
  if (option.count <= 0 || option.proportion === null || option.proportion <= 0) return 0
  const ratio = option.proportion
  if (ratio <= 0.15) return 1
  if (ratio <= 0.35) return 2
  if (ratio <= 0.55) return 3
  if (ratio <= 0.75) return 4
  return 5
}
const isText = computed(() => props.question.type === 'text' || props.question.type === 'textarea')
const responses = useResource(
  () =>
    isText.value
      ? api<Page<TextResponse>>(
          `/api/surveys/${props.surveyId}/questions/${props.question.question_id}/responses${query({
            ...props.selection,
            page: page.value,
            page_size: 20,
          })}`,
        )
      : Promise.resolve(null),
  [page, () => props.selection],
)
watch(
  () => props.selection,
  () => {
    page.value = 1
  },
)
function percent(value: number | null) {
  return value == null ? '暂无数据' : `${(value * 100).toFixed(1)}%`
}
function width(value: number | null) {
  return value == null ? '0%' : `${Math.max(0, Math.min(100, value * 100))}%`
}
function isMatrixSort(value: unknown): value is MatrixSort {
  return matrixSortOptions.some((option) => option.value === value)
}
function setMatrixSort(value: unknown) {
  if (isMatrixSort(value)) matrixSort.value = value
}
</script>
<template>
  <section class="panel stat-question">
    <div class="panel-header">
      <h2>
        <span class="accent">{{ index + 1 }}.</span>
        {{ question.title }}
      </h2>
      <span class="hint">{{ question.answered_count }} 份有效回答</span>
    </div>
    <p class="hint mb">
      适用 {{ question.applicable_count }} 份 · 适用未答 {{ question.unanswered_count }} 份 ·
      规则跳过 {{ question.skipped_count }} 份（仅统计完整答卷）
    </p>
    <template v-if="question.type === 'single_choice' || question.type === 'multiple_choice'">
      <div class="distribution">
        <div v-for="option in question.options" :key="option.option_id">
          <div class="distribution-label">
            <span>{{ option.label }}</span>
            <span>{{ option.count }} 份 · {{ percent(option.proportion) }}</span>
          </div>
          <div class="bar-track">
            <div class="bar-fill" :style="{ width: width(option.proportion) }"></div>
          </div>
        </div>
      </div>
      <p v-if="question.proportion_note" class="hint mt">
        {{ question.proportion_note }}
      </p>
    </template>
    <template v-else-if="question.type === 'rating'">
      <div class="number-stats">
        <div>
          <span class="hint">平均评分</span>
          <strong>{{ exact(question.mean) }}</strong>
        </div>
        <div>
          <span class="hint">评分范围</span>
          <strong>{{ question.min }}–{{ question.max }}</strong>
        </div>
      </div>
      <div class="distribution">
        <div v-for="item in question.distribution" :key="item.value">
          <div class="distribution-label">
            <span>{{ item.value }} 分</span>
            <span>{{ item.count }} 份</span>
          </div>
          <div class="bar-track">
            <div class="bar-fill" :style="{ width: `${(item.count / maximum) * 100}%` }"></div>
          </div>
        </div>
      </div>
    </template>
    <div v-else-if="question.type === 'number'" class="number-stats">
      <div>
        <span class="hint">平均值</span>
        <strong>{{ exact(question.mean) }}</strong>
      </div>
      <div>
        <span class="hint">最小值</span>
        <strong>{{ exact(question.min) }}</strong>
      </div>
      <div>
        <span class="hint">最大值</span>
        <strong>{{ exact(question.max) }}</strong>
      </div>
    </div>
    <template v-else-if="question.type === 'matrix_single'">
      <div class="number-stats matrix-stats-summary">
        <div>
          <span class="hint">整题总均分</span>
          <strong class="mono">{{ formatScore(question.overall_mean) }}</strong>
        </div>
        <div>
          <span class="hint">量表分值区间</span>
          <strong class="mono">{{ matrixScale.min }}–{{ matrixScale.max }} 分</strong>
        </div>
        <div>
          <span class="hint">子问题维度</span>
          <strong class="mono">{{ question.rows.length }} 项</strong>
        </div>
      </div>

      <div class="matrix-mean-section">
        <div class="matrix-subhead">
          <div>
            <h3>各维度均分对比</h3>
            <p class="hint">按量表列分值计算各子问题算术均分，支持按题面原序或均分降序对比。</p>
          </div>
          <div class="matrix-sort-toggle" role="group" aria-label="维度排序">
            <TRadioGroup
              theme="button"
              variant="outline"
              :model-value="matrixSort"
              @change="setMatrixSort"
            >
              <TRadioButton
                v-for="option in matrixSortOptions"
                :key="option.value"
                :value="option.value"
              >
                {{ option.label }}
              </TRadioButton>
            </TRadioGroup>
          </div>
        </div>

        <div class="matrix-mean-list">
          <div v-for="(row, rowIdx) in sortedMatrixRows" :key="row.row_id" class="matrix-mean-row">
            <div class="matrix-mean-label-row">
              <div class="matrix-mean-title">
                <span v-if="matrixSort === 'mean_desc'" class="matrix-rank-tag mono">
                  #{{ rowIdx + 1 }}
                </span>
                {{ row.label }}
                <TTag
                  v-if="topMatrixMean != null && row.mean === topMatrixMean"
                  class="metric-badge is-jade"
                  theme="success"
                  variant="light-outline"
                  size="small"
                >
                  均分最高
                </TTag>
              </div>
              <span class="matrix-mean-score mono">
                {{ formatScore(row.mean) }}
                <span class="hint">（{{ row.answered_count }} 份）</span>
              </span>
            </div>
            <div class="bar-track matrix-mean-track" aria-hidden="true">
              <div
                class="bar-fill"
                :class="{ 'is-top': topMatrixMean != null && row.mean === topMatrixMean }"
                :style="{ width: matrixMeanWidth(row.mean) }"
              ></div>
            </div>
          </div>
        </div>
      </div>

      <div class="matrix-heat-section">
        <div class="matrix-subhead">
          <div>
            <h3>选项分布热力明细表</h3>
            <p class="hint">各子行占比分母为该子行有效回答数，列头括号标注李克特计分值。</p>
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

        <div class="table-container matrix-heat-wrap">
          <table class="crosstab-table matrix-heat-table">
            <thead>
              <tr>
                <th class="crosstab-corner">子问题维度</th>
                <th v-for="col in question.columns" :key="col.option_id">
                  <div>{{ col.label }}</div>
                  <div class="matrix-col-score mono">{{ col.score }} 分</div>
                </th>
                <th class="crosstab-total-col">均分</th>
                <th class="crosstab-total-col">有效答卷</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in sortedMatrixRows" :key="row.row_id">
                <th scope="row" class="crosstab-row-head">{{ row.label }}</th>
                <td
                  v-for="(option, colIndex) in row.options"
                  :key="option.option_id"
                  class="crosstab-cell"
                  :class="`is-heat-${matrixHeatLevel(option)}`"
                  :title="`${row.label} · ${option.label}（${question.columns[colIndex]!.score} 分）：${option.count} 份 · ${percent(option.proportion)}`"
                >
                  <span class="crosstab-cell-main mono">{{ percent(option.proportion) }}</span>
                  <span class="crosstab-cell-sub mono">{{ option.count }} 份</span>
                </td>
                <td class="crosstab-total-cell mono">{{ formatScore(row.mean) }}</td>
                <td class="crosstab-total-cell mono">{{ row.answered_count }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </template>
    <template v-else>
      <ErrorNotice :message="responses.error.value" retry @retry="responses.refresh" />
      <LoadingState v-if="responses.loading.value" />
      <template v-if="responses.data.value">
        <p v-if="!responses.data.value.items.length" class="hint">当前范围内暂无回答。</p>
        <div
          v-for="answer in responses.data.value.items"
          :key="answer.receipt_id"
          class="text-answer"
        >
          <div class="actions between">
            <span class="hint">{{ dateTime(answer.submitted_at) }}</span>
            <TButton
              type="button"
              theme="default"
              variant="text"
              @click="$emit('receipt', answer.receipt_id)"
            >
              查看答卷
            </TButton>
          </div>
          <p class="plain-text">{{ answer.value }}</p>
        </div>
        <Pagination
          :page="page"
          :total="responses.data.value.total"
          :disabled="responses.loading.value"
          @change="page = $event"
        />
      </template>
    </template>
  </section>
</template>
