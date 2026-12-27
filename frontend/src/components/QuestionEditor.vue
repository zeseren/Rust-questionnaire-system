<!-- [入口在哪] 编辑器「题目设计」工作区逐题渲染，也可从右侧「题目大纲」定位到指定题目卡片。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 每张题目卡片工具栏最右侧常驻「删除题目」幽灵按钮，悬停变红；删除前由编辑器父级弹窗确认，误删可放弃修改。 -->
<!-- [主提交通道在哪] 题目卡片内不设主按钮；保存与发布统一由编辑器顶部固定栏承担，卡片内「设置规则」为次级操作。 -->
<!-- 题型配置按契约编辑，服务器负责草稿容量和发布规则的最终校验。 -->
<script setup lang="ts">
import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, watch, type Ref } from 'vue'
import {
  MATRIX_SCALE_PRESETS,
  MAX_MATRIX_COLUMNS,
  MAX_MATRIX_ROWS,
  MAX_MATRIX_SCORE,
  TEXT_ANSWER_LIMITS,
  buildMatrixColumns,
  editWithPiping,
  newQuestion,
  type MatrixScalePreset,
} from '../documents'
import { editorDraftKey, type PipingCandidate } from '../editor-logic'
import { questionNames } from '../format'
import { newId } from '../uuid'
import type { Choice, MatrixColumn, MatrixRow, Question, SurveyDocument } from '../types'
import Icon from './Icon.vue'
const question = defineModel<Question>({ required: true })
const draft = inject<Ref<SurveyDocument | null>>(editorDraftKey)
const props = defineProps<{
  index: number
  total: number
  disabled?: boolean
  error?: string
  hasRule?: boolean
  pipingOptions: (questionId: string) => readonly PipingCandidate[]
}>()
defineEmits<{ move: [direction: number]; duplicate: []; remove: []; rule: [] }>()
/** 数字输入的本地草稿：允许暂时为空或只有负号，不立即回写模型。 */
const drafts = ref<Record<string, string>>({})
/** 最近一次单选/多选选项，切到文本或数字题后仍可在切回时恢复。 */
const lastOptions = ref<Choice[]>([])
/** 最近一次矩阵行列配置，临时切换题型后切回可恢复。 */
const lastMatrix = ref<{ rows: MatrixRow[]; columns: MatrixColumn[] } | null>(null)
/** 矩阵列分值输入草稿，允许输入负号或临时清空而不立即跳回。 */
const columnScoreDrafts = ref<Record<string, string>>({})
const descriptionOpen = ref(Boolean(question.value.description))
const openPipingMenu = ref<'title' | 'description' | null>(null)
const candidates = computed(() =>
  openPipingMenu.value ? props.pipingOptions(question.value.id) : [],
)
const titleInput = ref<HTMLInputElement>()
const descriptionInput = ref<HTMLTextAreaElement>()
const cardRef = ref<HTMLElement>()

watch(
  () => question.value.description,
  (value) => {
    if (value) descriptionOpen.value = true
  },
)

function closePipingMenu() {
  openPipingMenu.value = null
}

function handleDocumentPointerDown(event: PointerEvent) {
  if (!openPipingMenu.value) return
  if (cardRef.value && event.target instanceof Node && !cardRef.value.contains(event.target)) {
    openPipingMenu.value = null
  }
}

function handleDocumentKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && openPipingMenu.value) openPipingMenu.value = null
}

onMounted(() => {
  document.addEventListener('pointerdown', handleDocumentPointerDown)
  document.addEventListener('keydown', handleDocumentKeydown)
})

onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', handleDocumentPointerDown)
  document.removeEventListener('keydown', handleDocumentKeydown)
})

function togglePipingMenu(field: 'title' | 'description') {
  openPipingMenu.value = openPipingMenu.value === field ? null : field
}

function updateDescription(value: string) {
  if (value === '') delete question.value.description
  else question.value.description = value
}

function toggleDescription() {
  if (descriptionOpen.value && !question.value.description) {
    descriptionOpen.value = false
    if (openPipingMenu.value === 'description') openPipingMenu.value = null
    return
  }
  descriptionOpen.value = true
  void nextTick(() => descriptionInput.value?.focus())
}

async function insertPiping(field: 'title' | 'description', candidate: PipingCandidate) {
  const input = field === 'title' ? titleInput.value : descriptionInput.value
  const current = field === 'title' ? question.value.title : (question.value.description ?? '')
  const start = input?.selectionStart ?? current.length
  const end = input?.selectionEnd ?? start
  const nextText = `${current.slice(0, start)}${candidate.snippet}${current.slice(end)}`
  if (field === 'title') {
    question.value.title = nextText
  } else {
    descriptionOpen.value = true
    updateDescription(nextText)
  }
  closePipingMenu()
  await nextTick()
  const caret = start + candidate.snippet.length
  const target = field === 'title' ? titleInput.value : descriptionInput.value
  if (target) {
    target.focus()
    target.setSelectionRange(caret, caret)
  }
}

function isQuestionType(value: string): value is Question['type'] {
  return Object.hasOwn(questionNames, value)
}
function changeType(event: Event) {
  if (!(event.currentTarget instanceof HTMLSelectElement)) return
  const value = event.currentTarget.value
  if (!isQuestionType(value)) return
  const before = question.value
  const next = newQuestion(value)
  next.id = before.id
  next.title = before.title
  if (before.description) next.description = before.description
  next.required = before.required
  // 只有当前题型确实带选项或矩阵结构时才覆盖缓存，避免空列表冲掉已有配置。
  if ('options' in before && before.options.length)
    lastOptions.value = before.options.map((option) => ({ ...option }))
  if (before.type === 'matrix_single' && before.rows.length && before.columns.length) {
    lastMatrix.value = {
      rows: before.rows.map((row) => ({ ...row })),
      columns: before.columns.map((column) => ({ ...column })),
    }
  }
  if ('options' in next && lastOptions.value.length)
    next.options = lastOptions.value.map((option) => ({ ...option }))
  if (next.type === 'matrix_single' && lastMatrix.value) {
    next.rows = lastMatrix.value.rows.map((row) => ({ ...row }))
    next.columns = lastMatrix.value.columns.map((column) => ({ ...column }))
  }
  drafts.value = {}
  columnScoreDrafts.value = {}
  if (draft?.value)
    editWithPiping(draft.value, () => {
      question.value = next
    })
  else question.value = next
}
function removeOption(index: number) {
  const item = question.value
  if (draft?.value && 'options' in item)
    editWithPiping(draft.value, () => item.options.splice(index, 1))
}
function addOption() {
  if ('options' in question.value) question.value.options.push({ id: newId(), label: '' })
}
function addMatrixRow() {
  const item = question.value
  if (item.type !== 'matrix_single' || item.rows.length >= MAX_MATRIX_ROWS) return
  item.rows.push({ id: newId(), label: `维度 ${item.rows.length + 1}` })
}
function moveMatrixRow(index: number, direction: number) {
  const item = question.value
  if (item.type !== 'matrix_single') return
  const next = index + direction
  if (index < 0 || index >= item.rows.length || next < 0 || next >= item.rows.length) return
  const swap = () => {
    const [moved] = item.rows.splice(index, 1)
    if (moved) item.rows.splice(next, 0, moved)
  }
  if (draft?.value) editWithPiping(draft.value, swap)
  else swap()
}
function removeMatrixRow(index: number) {
  const item = question.value
  if (item.type !== 'matrix_single' || item.rows.length <= 1) return
  const drop = () => {
    item.rows.splice(index, 1)
  }
  if (draft?.value) editWithPiping(draft.value, drop)
  else drop()
}
function addMatrixColumn() {
  const item = question.value
  if (item.type !== 'matrix_single' || item.columns.length >= MAX_MATRIX_COLUMNS) return
  const lastScore = item.columns[item.columns.length - 1]?.score ?? 0
  const nextScore = Math.min(MAX_MATRIX_SCORE, lastScore + 1)
  item.columns.push({ id: newId(), label: `等级 ${item.columns.length + 1}`, score: nextScore })
}
function moveMatrixColumn(index: number, direction: number) {
  const item = question.value
  if (item.type !== 'matrix_single') return
  const next = index + direction
  if (index < 0 || index >= item.columns.length || next < 0 || next >= item.columns.length) return
  const [moved] = item.columns.splice(index, 1)
  if (moved) item.columns.splice(next, 0, moved)
}
function removeMatrixColumn(index: number) {
  const item = question.value
  if (item.type !== 'matrix_single' || item.columns.length <= 2) return
  const removed = item.columns[index]
  if (removed) delete columnScoreDrafts.value[removed.id]
  item.columns.splice(index, 1)
}
function applyMatrixPreset(preset: MatrixScalePreset) {
  const item = question.value
  if (item.type !== 'matrix_single') return
  columnScoreDrafts.value = {}
  item.columns = buildMatrixColumns(preset)
}
function columnScoreText(column: MatrixColumn): string {
  return columnScoreDrafts.value[column.id] ?? String(column.score)
}
function inputColumnScore(column: MatrixColumn, event: Event) {
  if (!(event.currentTarget instanceof HTMLInputElement)) return
  const raw = event.currentTarget.value
  columnScoreDrafts.value[column.id] = raw
  const trimmed = raw.trim()
  if (trimmed === '' || trimmed === '-' || trimmed === '+') return
  const parsed = Number(trimmed)
  if (Number.isInteger(parsed) && parsed >= -MAX_MATRIX_SCORE && parsed <= MAX_MATRIX_SCORE) {
    column.score = parsed
  }
}
function commitColumnScore(column: MatrixColumn, event: Event) {
  if (!(event.currentTarget instanceof HTMLInputElement)) return
  const input = event.currentTarget
  const raw = (columnScoreDrafts.value[column.id] ?? input.value).trim()
  delete columnScoreDrafts.value[column.id]
  const parsed = Number(raw)
  const valid =
    raw !== '' &&
    raw !== '-' &&
    raw !== '+' &&
    Number.isInteger(parsed) &&
    parsed >= -MAX_MATRIX_SCORE &&
    parsed <= MAX_MATRIX_SCORE
  if (valid) {
    column.score = parsed
    input.value = String(parsed)
    return
  }
  input.value = String(column.score)
}

type IntegerField = 'min_choices' | 'max_choices' | 'max_length' | 'rating_min' | 'rating_max'
type NumberBoundField = 'number_min' | 'number_max'
type NumericField = IntegerField | NumberBoundField

type NumericDescriptor =
  | { allowEmpty: false; read: number; write: (value: number) => void }
  | { allowEmpty: true; read: number | null; write: (value: number | null) => void }

/** 按字段定位当前题目的数值配置；题型不匹配时返回 null。 */
function numericField(field: NumericField): NumericDescriptor | null {
  const current = question.value
  switch (field) {
    case 'min_choices':
      return current.type === 'multiple_choice'
        ? { allowEmpty: false, read: current.min_choices, write: (v) => (current.min_choices = v) }
        : null
    case 'max_choices':
      return current.type === 'multiple_choice'
        ? { allowEmpty: false, read: current.max_choices, write: (v) => (current.max_choices = v) }
        : null
    case 'max_length':
      return current.type === 'text' || current.type === 'textarea'
        ? { allowEmpty: false, read: current.max_length, write: (v) => (current.max_length = v) }
        : null
    case 'rating_min':
      return current.type === 'rating'
        ? { allowEmpty: false, read: current.min, write: (v) => (current.min = v) }
        : null
    case 'rating_max':
      return current.type === 'rating'
        ? { allowEmpty: false, read: current.max, write: (v) => (current.max = v) }
        : null
    case 'number_min':
      return current.type === 'number'
        ? { allowEmpty: true, read: current.min, write: (v) => (current.min = v) }
        : null
    case 'number_max':
      return current.type === 'number'
        ? { allowEmpty: true, read: current.max, write: (v) => (current.max = v) }
        : null
  }
}

/** 输入中展示草稿原文，未编辑时展示模型值；空上下限渲染为空串以保留占位符。 */
function draftText(field: NumericField, current: number | null): string {
  return drafts.value[field] ?? (current === null ? '' : String(current))
}

/** 输入过程中仅在合法数值时回写；空串与过渡正负号留在草稿里。 */
function inputNumeric(field: NumericField, event: Event) {
  const target = numericField(field)
  if (!target || !(event.currentTarget instanceof HTMLInputElement)) return
  const raw = event.currentTarget.value
  drafts.value[field] = raw
  const text = raw.trim()
  if (text === '' || text === '-' || text === '+') return
  const parsed = Number(text)
  if (target.allowEmpty) {
    if (Number.isFinite(parsed)) target.write(parsed)
  } else if (Number.isInteger(parsed)) {
    target.write(parsed)
  }
}

/** 失焦时结算草稿：可选上下限空串回写 null，非法过渡文本恢复模型值。 */
function commitNumeric(field: NumericField, event: Event) {
  const target = numericField(field)
  if (!target || !(event.currentTarget instanceof HTMLInputElement)) return
  const input = event.currentTarget
  const raw = (drafts.value[field] ?? input.value).trim()
  delete drafts.value[field]
  if (raw === '' && target.allowEmpty) {
    target.write(null)
    input.value = ''
    return
  }
  const parsed = Number(raw)
  const valid =
    raw !== '' &&
    raw !== '-' &&
    raw !== '+' &&
    (target.allowEmpty ? Number.isFinite(parsed) : Number.isInteger(parsed))
  if (valid) {
    target.write(parsed)
    input.value = String(parsed)
    return
  }
  input.value = target.read === null ? '' : String(target.read)
}
</script>
<template>
  <article
    :id="`question-${question.id}`"
    ref="cardRef"
    class="panel question-editor"
    :class="{ 'panel-error': error }"
    tabindex="-1"
  >
    <fieldset :disabled="disabled">
      <div class="question-toolbar">
        <span class="question-number">{{ String(index + 1).padStart(2, '0') }}</span>
        <label class="sr-only" :for="`type-${question.id}`">第 {{ index + 1 }} 题题型</label>
        <select :id="`type-${question.id}`" :value="question.type" @change="changeType">
          <option v-for="(label, type) in questionNames" :key="type" :value="type">
            {{ label }}
          </option>
        </select>
        <div class="grow"></div>
        <label class="check-label">
          <input v-model="question.required" type="checkbox" />
          必填
        </label>
        <button
          type="button"
          class="icon-button"
          :disabled="index === 0"
          :aria-label="`上移第 ${index + 1} 题`"
          @click="$emit('move', -1)"
        >
          <Icon name="up" />
        </button>
        <button
          type="button"
          class="icon-button"
          :disabled="index === total - 1"
          :aria-label="`下移第 ${index + 1} 题`"
          @click="$emit('move', 1)"
        >
          <Icon name="down" />
        </button>
        <button
          type="button"
          class="icon-button"
          :disabled="total >= 100"
          :aria-label="`复制第 ${index + 1} 题`"
          @click="$emit('duplicate')"
        >
          <Icon name="copy" />
        </button>
        <button
          type="button"
          class="icon-button danger-text"
          style="margin-left: 8px"
          :aria-label="`删除第 ${index + 1} 题`"
          @click="$emit('remove')"
        >
          <Icon name="trash" />
        </button>
      </div>
      <div class="field">
        <div class="field-head">
          <label :for="`question-title-${question.id}`">题目标题</label>
          <div class="piping-picker">
            <button
              type="button"
              class="piping-trigger"
              :disabled="disabled"
              :aria-expanded="openPipingMenu === 'title'"
              aria-haspopup="menu"
              @click="togglePipingMenu('title')"
            >
              ＋ 插入引用
              <code>&#123;&#123;…&#125;&#125;</code>
            </button>
            <div v-if="openPipingMenu === 'title'" class="piping-menu" role="menu">
              <template v-if="candidates.length">
                <button
                  v-for="item in candidates"
                  :key="`${item.category}-${item.id}`"
                  type="button"
                  class="piping-menu-item"
                  role="menuitem"
                  @click="insertPiping('title', item)"
                >
                  <span class="piping-menu-top">
                    <code>{{ item.snippet }}</code>
                    <span v-if="item.needsFallback" class="piping-fallback-tag">
                      跨分支 · 自动兜底
                    </span>
                  </span>
                  <span class="piping-menu-label">{{ item.label }}</span>
                </button>
              </template>
              <p v-else class="piping-menu-empty">暂无可引用的前置题目或计算变量。</p>
            </div>
          </div>
        </div>
        <input
          :id="`question-title-${question.id}`"
          ref="titleInput"
          v-model="question.title"
          placeholder="输入你想问的问题，可用 {{q1}} 引用前题答案"
        />
      </div>
      <div class="form-stack">
        <button
          v-if="!descriptionOpen || !question.description"
          type="button"
          class="text-button question-desc-toggle"
          :disabled="disabled"
          @click="toggleDescription"
        >
          {{ descriptionOpen ? '收起题目补充说明' : '＋ 添加题目补充说明（可选）' }}
        </button>
        <div v-if="descriptionOpen" class="field question-desc-box">
          <div class="field-head">
            <label :for="`question-desc-${question.id}`">题目补充说明（可选，最多 1000 字）</label>
            <div class="piping-picker">
              <button
                type="button"
                class="piping-trigger"
                :disabled="disabled"
                :aria-expanded="openPipingMenu === 'description'"
                aria-haspopup="menu"
                @click="togglePipingMenu('description')"
              >
                ＋ 插入引用
                <code>&#123;&#123;…&#125;&#125;</code>
              </button>
              <div v-if="openPipingMenu === 'description'" class="piping-menu" role="menu">
                <template v-if="candidates.length">
                  <button
                    v-for="item in candidates"
                    :key="`${item.category}-${item.id}`"
                    type="button"
                    class="piping-menu-item"
                    role="menuitem"
                    @click="insertPiping('description', item)"
                  >
                    <span class="piping-menu-top">
                      <code>{{ item.snippet }}</code>
                      <span v-if="item.needsFallback" class="piping-fallback-tag">
                        跨分支 · 自动兜底
                      </span>
                    </span>
                    <span class="piping-menu-label">{{ item.label }}</span>
                  </button>
                </template>
                <p v-else class="piping-menu-empty">暂无可引用的前置题目或计算变量。</p>
              </div>
            </div>
          </div>
          <textarea
            :id="`question-desc-${question.id}`"
            ref="descriptionInput"
            :value="question.description ?? ''"
            rows="2"
            maxlength="1000"
            placeholder="补充背景说明或填写提示，支持使用 {{alias}} 动态带入前题答案"
            @input="updateDescription(($event.target as HTMLTextAreaElement).value)"
          />
        </div>
      </div>
      <p v-if="error" class="field-error" role="alert">{{ error }}</p>
      <div v-if="'options' in question" class="option-editor">
        <div v-for="(option, optionIndex) in question.options" :key="option.id" class="option-row">
          <span
            class="option-marker"
            :class="{ square: question.type === 'multiple_choice' }"
          ></span>
          <label class="sr-only" :for="option.id">选项 {{ optionIndex + 1 }}</label>
          <input :id="option.id" v-model="option.label" :placeholder="`选项 ${optionIndex + 1}`" />
          <button
            type="button"
            class="icon-button danger-text"
            :aria-label="`删除选项 ${optionIndex + 1}`"
            @click="removeOption(optionIndex)"
          >
            <Icon name="close" />
          </button>
        </div>
        <button
          type="button"
          class="text-button accent"
          :disabled="question.options.length >= 50"
          @click="addOption"
        >
          <Icon name="plus" />
          添加选项
        </button>
      </div>
      <div v-if="question.type === 'multiple_choice'" class="field-row">
        <label class="field">
          最少选择
          <input
            :value="draftText('min_choices', question.min_choices)"
            type="number"
            min="0"
            max="50"
            step="1"
            required
            @input="inputNumeric('min_choices', $event)"
            @blur="commitNumeric('min_choices', $event)"
          />
        </label>
        <label class="field">
          最多选择
          <input
            :value="draftText('max_choices', question.max_choices)"
            type="number"
            min="1"
            max="50"
            step="1"
            required
            @input="inputNumeric('max_choices', $event)"
            @blur="commitNumeric('max_choices', $event)"
          />
        </label>
      </div>
      <label
        v-if="question.type === 'text' || question.type === 'textarea'"
        class="field compact-field"
      >
        字数上限
        <input
          :value="draftText('max_length', question.max_length)"
          type="number"
          min="1"
          :max="TEXT_ANSWER_LIMITS[question.type]"
          step="1"
          required
          @input="inputNumeric('max_length', $event)"
          @blur="commitNumeric('max_length', $event)"
        />
        <span class="hint">最多可设置为 {{ TEXT_ANSWER_LIMITS[question.type] }} 个字符。</span>
      </label>
      <template v-if="question.type === 'number'">
        <div class="field-row">
          <label class="field">
            最小值
            <input
              type="number"
              step="any"
              :value="draftText('number_min', question.min)"
              placeholder="不限"
              @input="inputNumeric('number_min', $event)"
              @blur="commitNumeric('number_min', $event)"
            />
          </label>
          <label class="field">
            最大值
            <input
              type="number"
              step="any"
              :value="draftText('number_max', question.max)"
              placeholder="不限"
              @input="inputNumeric('number_max', $event)"
              @blur="commitNumeric('number_max', $event)"
            />
          </label>
        </div>
        <label class="check-label">
          <input v-model="question.integer" type="checkbox" />
          只接受整数
        </label>
      </template>
      <template v-if="question.type === 'rating'">
        <div class="field-row">
          <label class="field">
            最低分
            <input
              :value="draftText('rating_min', question.min)"
              type="number"
              step="1"
              min="-2147483648"
              max="2147483647"
              required
              @input="inputNumeric('rating_min', $event)"
              @blur="commitNumeric('rating_min', $event)"
            />
          </label>
          <label class="field">
            最高分
            <input
              :value="draftText('rating_max', question.max)"
              type="number"
              step="1"
              min="-2147483648"
              max="2147483647"
              required
              @input="inputNumeric('rating_max', $event)"
              @blur="commitNumeric('rating_max', $event)"
            />
          </label>
        </div>
        <div class="field-row">
          <label class="field">
            最低分说明
            <input v-model="question.min_label" placeholder="可选" />
          </label>
          <label class="field">
            最高分说明
            <input v-model="question.max_label" placeholder="可选" />
          </label>
        </div>
      </template>
      <template v-if="question.type === 'matrix_single'">
        <div class="matrix-editor">
          <div class="matrix-presets">
            <span class="hint">一键量表预设：</span>
            <button
              v-for="preset in MATRIX_SCALE_PRESETS"
              :key="preset.id"
              type="button"
              class="matrix-preset-btn"
              @click="applyMatrixPreset(preset)"
            >
              {{ preset.label }}
            </button>
          </div>
          <div class="matrix-section">
            <div class="matrix-section-head">
              <strong>子问题行（维度）</strong>
              <span class="hint mono">{{ question.rows.length }} / {{ MAX_MATRIX_ROWS }}</span>
            </div>
            <div v-for="(row, rowIndex) in question.rows" :key="row.id" class="matrix-row-item">
              <span class="matrix-row-code mono">R{{ rowIndex + 1 }}</span>
              <label class="sr-only" :for="`matrix-row-${row.id}`">
                子问题行 {{ rowIndex + 1 }}
              </label>
              <input
                :id="`matrix-row-${row.id}`"
                v-model="row.label"
                maxlength="500"
                :placeholder="`输入子问题 ${rowIndex + 1}`"
              />
              <button
                type="button"
                class="icon-button"
                :disabled="rowIndex === 0"
                :aria-label="`上移子问题 ${rowIndex + 1}`"
                @click="moveMatrixRow(rowIndex, -1)"
              >
                <Icon name="up" />
              </button>
              <button
                type="button"
                class="icon-button"
                :disabled="rowIndex === question.rows.length - 1"
                :aria-label="`下移子问题 ${rowIndex + 1}`"
                @click="moveMatrixRow(rowIndex, 1)"
              >
                <Icon name="down" />
              </button>
              <button
                type="button"
                class="icon-button danger-text"
                :disabled="question.rows.length <= 1"
                :aria-label="`删除子问题 ${rowIndex + 1}`"
                @click="removeMatrixRow(rowIndex)"
              >
                <Icon name="close" />
              </button>
            </div>
            <button
              type="button"
              class="text-button accent"
              :disabled="question.rows.length >= MAX_MATRIX_ROWS"
              @click="addMatrixRow"
            >
              <Icon name="plus" />
              添加子问题行
            </button>
          </div>
          <div class="matrix-section">
            <div class="matrix-section-head">
              <strong>量表等级列与整数分值</strong>
              <span class="hint mono">
                {{ question.columns.length }} / {{ MAX_MATRIX_COLUMNS }}
              </span>
            </div>
            <div
              v-for="(column, colIndex) in question.columns"
              :key="column.id"
              class="matrix-col-item"
            >
              <span class="matrix-row-code mono">C{{ colIndex + 1 }}</span>
              <label class="sr-only" :for="`matrix-col-${column.id}`">
                量表列 {{ colIndex + 1 }} 标签
              </label>
              <input
                :id="`matrix-col-${column.id}`"
                v-model="column.label"
                maxlength="200"
                :placeholder="`等级 ${colIndex + 1}`"
              />
              <label class="matrix-score-wrap" :for="`matrix-score-${column.id}`">
                <span class="hint">分值</span>
                <input
                  :id="`matrix-score-${column.id}`"
                  class="matrix-score-input mono"
                  type="number"
                  step="1"
                  :min="-MAX_MATRIX_SCORE"
                  :max="MAX_MATRIX_SCORE"
                  :value="columnScoreText(column)"
                  required
                  @input="inputColumnScore(column, $event)"
                  @blur="commitColumnScore(column, $event)"
                />
              </label>
              <button
                type="button"
                class="icon-button"
                :disabled="colIndex === 0"
                :aria-label="`前移量表列 ${colIndex + 1}`"
                @click="moveMatrixColumn(colIndex, -1)"
              >
                <Icon name="up" />
              </button>
              <button
                type="button"
                class="icon-button"
                :disabled="colIndex === question.columns.length - 1"
                :aria-label="`后移量表列 ${colIndex + 1}`"
                @click="moveMatrixColumn(colIndex, 1)"
              >
                <Icon name="down" />
              </button>
              <button
                type="button"
                class="icon-button danger-text"
                :disabled="question.columns.length <= 2"
                :aria-label="`删除量表列 ${colIndex + 1}`"
                @click="removeMatrixColumn(colIndex)"
              >
                <Icon name="close" />
              </button>
            </div>
            <button
              type="button"
              class="text-button accent"
              :disabled="question.columns.length >= MAX_MATRIX_COLUMNS"
              @click="addMatrixColumn"
            >
              <Icon name="plus" />
              添加量表列
            </button>
            <p class="hint">
              支持整数分值（含 0 与负数，范围 -{{ MAX_MATRIX_SCORE }} 至
              {{ MAX_MATRIX_SCORE }}），可在规则中通过
              <code>row_score</code>
              /
              <code>matrix_score</code>
              算分。
            </p>
          </div>
        </div>
      </template>
      <div class="question-logic-footer">
        <span class="hint">
          {{ hasRule ? '此题已配置条件规则' : '可以按前面的回答设置显示与必填' }}
        </span>
        <button type="button" class="text-button" @click="$emit('rule')">
          <Icon name="grid" />
          {{ hasRule ? '编辑规则' : '设置规则' }}
        </button>
      </div>
    </fieldset>
  </article>
</template>
