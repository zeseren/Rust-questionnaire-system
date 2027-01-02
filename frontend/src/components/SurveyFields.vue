<!-- [入口在哪] 填写页/预览页逐题渲染的题面卡片，每题自带「清除此题回答」。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 非必填题可就地清除本题回答；整卷退出与重置由外层固定栏负责。 -->
<!-- [主提交通道在哪] 本组件不提交，唯一主提交在页面底部固定栏右侧。 -->
<!-- 同一题型组件用于预览和填写，文本始终通过 Vue 转义展示。 -->
<script setup lang="ts">
import { Button as TButton } from 'tdesign-vue-next'
import type { Question, SurveyDocument } from '../types'
import { isAnswered, isMatrixAnswer } from '../answers'
import type { Inputs, InputValue, MatrixAnswer } from '../answers'
import '../matrix.css'
const values = defineModel<Inputs>({ required: true })
const emit = defineEmits<{ change: [id: string, value: InputValue]; commit: [id: string] }>()
const props = withDefaults(
  defineProps<{
    document: SurveyDocument
    errors?: Record<string, string>
    disabled?: boolean
    numbers?: Record<string, number>
    renderedTitles?: Record<string, string>
    renderedDescriptions?: Record<string, string>
  }>(),
  {
    errors: () => ({}),
    numbers: () => ({}),
    renderedTitles: () => ({}),
    renderedDescriptions: () => ({}),
  },
)
function questionTitle(question: Question) {
  return props.renderedTitles[question.id] ?? question.title
}
function questionDescription(question: Question) {
  const text = props.renderedDescriptions[question.id] ?? question.description ?? ''
  return text.trim() ? text : ''
}
function describedBy(question: Question) {
  const ids: string[] = []
  if (questionDescription(question)) ids.push(`desc-${question.id}`)
  if (props.errors[question.id]) ids.push(`error-${question.id}`)
  return ids.length ? ids.join(' ') : undefined
}
function textValue(question: Question) {
  return String(values.value[question.id] ?? '')
}
function update(question: Question, event: Event) {
  const target = event.currentTarget
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement)
    change(question, target.value)
}
function change(question: Question, value: InputValue) {
  values.value = { ...values.value, [question.id]: value }
  emit('change', question.id, value)
}
function toggle(question: Question, value: string) {
  const current = values.value[question.id]
  const list = Array.isArray(current) ? [...current] : []
  change(question, list.includes(value) ? list.filter((item) => item !== value) : [...list, value])
}
function selected(value: InputValue | undefined, id: string) {
  return Array.isArray(value) && value.includes(id)
}
function scores(question: Question) {
  return question.type === 'rating' &&
    question.max >= question.min &&
    question.max - question.min <= 10
    ? Array.from({ length: question.max - question.min + 1 }, (_, index) => question.min + index)
    : []
}
function matrixMap(question: Question): MatrixAnswer {
  const current = values.value[question.id]
  return isMatrixAnswer(current) ? current : {}
}
function matrixAnsweredCount(question: Extract<Question, { type: 'matrix_single' }>): number {
  const current = matrixMap(question)
  return question.rows.filter((row) => Boolean(current[row.id])).length
}
function selectMatrixRow(question: Question, rowId: string, colId: string) {
  change(question, { ...matrixMap(question), [rowId]: colId })
}
function clearMatrixRow(question: Question, rowId: string) {
  const next = { ...matrixMap(question) }
  delete next[rowId]
  change(question, Object.keys(next).length ? next : null)
}
</script>
<template>
  <section
    v-for="(question, index) in document.questions"
    :id="`answer-${question.id}`"
    :key="question.id"
    class="panel survey-question"
    :class="{ 'panel-error': errors[question.id] }"
    tabindex="-1"
  >
    <fieldset :disabled="disabled" :aria-describedby="describedBy(question)">
      <legend :id="`label-${question.id}`" class="question-legend">
        <span>{{ String(numbers[question.id] ?? index + 1).padStart(2, '0') }}</span>
        <span class="grow">{{ questionTitle(question) || '未填写题目标题' }}</span>
        <span class="required">{{ question.required ? '必填' : '选填' }}</span>
      </legend>
      <p
        v-if="questionDescription(question)"
        :id="`desc-${question.id}`"
        class="question-description plain-text"
      >
        {{ questionDescription(question) }}
      </p>
      <div v-if="question.type === 'single_choice'" class="answer-options">
        <label v-for="option in question.options" :key="option.id" class="answer-option">
          <input
            :checked="values[question.id] === option.id"
            @change="change(question, option.id)"
            type="radio"
            :name="question.id"
            :value="option.id"
          />
          <span>{{ option.label || '未填写选项' }}</span>
        </label>
      </div>
      <template v-else-if="question.type === 'multiple_choice'">
        <p class="hint mb">选择 {{ question.min_choices }}–{{ question.max_choices }} 项</p>
        <div class="answer-options">
          <label v-for="option in question.options" :key="option.id" class="answer-option">
            <input
              type="checkbox"
              :checked="selected(values[question.id], option.id)"
              @change="toggle(question, option.id)"
            />
            <span>{{ option.label || '未填写选项' }}</span>
          </label>
        </div>
      </template>
      <template v-else-if="question.type === 'text' || question.type === 'textarea'">
        <textarea
          v-if="question.type === 'textarea'"
          class="answer-input"
          :aria-labelledby="`label-${question.id}`"
          :aria-invalid="!!errors[question.id]"
          :value="textValue(question)"
          placeholder="写下你的想法…"
          @input="update(question, $event)"
        />
        <input
          v-else
          class="answer-input"
          type="text"
          :aria-labelledby="`label-${question.id}`"
          :aria-invalid="!!errors[question.id]"
          :value="textValue(question)"
          placeholder="请输入回答"
          @input="update(question, $event)"
        />
        <p class="hint mt">
          {{ [...textValue(question)].length }} / {{ question.max_length }} 字符
        </p>
      </template>
      <template v-else-if="question.type === 'number'">
        <input
          class="answer-input"
          type="text"
          inputmode="decimal"
          :aria-labelledby="`label-${question.id}`"
          :aria-invalid="!!errors[question.id]"
          :value="textValue(question)"
          placeholder="请输入数字"
          @input="update(question, $event)"
          @blur="emit('commit', question.id)"
        />
        <p class="hint mt">
          {{ question.integer ? '仅限整数' : '支持整数和小数'
          }}{{ question.min != null ? `，最小 ${question.min}` : ''
          }}{{ question.max != null ? `，最大 ${question.max}` : '' }}
        </p>
      </template>
      <template v-else-if="question.type === 'rating'">
        <div v-if="scores(question).length" class="rating-options">
          <label v-for="score in scores(question)" :key="score" class="rating-option">
            <input
              :checked="values[question.id] === score"
              @change="change(question, score)"
              type="radio"
              :name="question.id"
              :value="score"
              :aria-label="`${score} 分`"
            />
            <span>{{ score }}</span>
          </label>
        </div>
        <input
          v-else
          class="answer-input"
          type="number"
          step="1"
          :min="question.min"
          :max="question.max"
          :aria-labelledby="`label-${question.id}`"
          :aria-invalid="!!errors[question.id]"
          :value="textValue(question)"
          @input="update(question, $event)"
          @blur="emit('commit', question.id)"
        />
        <div class="rating-labels">
          <span>{{ question.min_label || `${question.min} 分` }}</span>
          <span>{{ question.max_label || `${question.max} 分` }}</span>
        </div>
      </template>
      <template v-else-if="question.type === 'matrix_single'">
        <div class="matrix-field">
          <div class="matrix-meta">
            <span class="hint mono">
              已答 {{ matrixAnsweredCount(question) }} / {{ question.rows.length }} 行
            </span>
            <span class="hint">
              {{ question.required ? '每行均为必选' : '选填，可仅作答部分子行' }}
            </span>
          </div>
          <div class="matrix-desktop">
            <table class="matrix-table">
              <thead>
                <tr>
                  <th scope="col" class="matrix-corner">评价维度</th>
                  <th v-for="column in question.columns" :key="column.id" scope="col">
                    <span class="matrix-col-title">{{ column.label || '未命名等级' }}</span>
                    <span class="matrix-col-score">{{ column.score }} 分</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="row in question.rows" :key="row.id">
                  <th scope="row" class="matrix-row-head">
                    <div class="matrix-row-head-inner">
                      <span>{{ row.label || '未命名子行' }}</span>
                      <button
                        v-if="!question.required && matrixMap(question)[row.id]"
                        type="button"
                        class="matrix-row-clear"
                        @click="clearMatrixRow(question, row.id)"
                      >
                        清除
                      </button>
                    </div>
                  </th>
                  <td v-for="column in question.columns" :key="column.id" class="matrix-cell">
                    <label
                      class="matrix-cell-label"
                      :class="{ 'is-selected': matrixMap(question)[row.id] === column.id }"
                    >
                      <input
                        type="radio"
                        :name="`${question.id}-${row.id}-table`"
                        :value="column.id"
                        :checked="matrixMap(question)[row.id] === column.id"
                        :aria-label="`${row.label || '子行'}：${column.label || '选项'}（${column.score} 分）`"
                        @change="selectMatrixRow(question, row.id, column.id)"
                      />
                    </label>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
          <div class="matrix-mobile-cards">
            <fieldset
              v-for="(row, rowIndex) in question.rows"
              :key="row.id"
              class="matrix-mobile-card"
            >
              <legend class="matrix-mobile-head">
                <span class="matrix-mobile-title">
                  <span class="matrix-mobile-index">
                    {{ String(rowIndex + 1).padStart(2, '0') }}
                  </span>
                  <span>{{ row.label || '未命名子行' }}</span>
                </span>
                <button
                  v-if="!question.required && matrixMap(question)[row.id]"
                  type="button"
                  class="matrix-row-clear"
                  @click="clearMatrixRow(question, row.id)"
                >
                  清除
                </button>
              </legend>
              <div class="matrix-mobile-options">
                <label
                  v-for="column in question.columns"
                  :key="column.id"
                  class="matrix-mobile-option"
                  :class="{ 'is-selected': matrixMap(question)[row.id] === column.id }"
                >
                  <input
                    type="radio"
                    :name="`${question.id}-${row.id}-card`"
                    :value="column.id"
                    :checked="matrixMap(question)[row.id] === column.id"
                    @change="selectMatrixRow(question, row.id, column.id)"
                  />
                  <span class="matrix-mobile-option-label">{{ column.label || '未命名等级' }}</span>
                  <span class="matrix-mobile-option-score">{{ column.score }} 分</span>
                </label>
              </div>
            </fieldset>
          </div>
        </div>
      </template>
      <TButton
        v-if="!question.required && isAnswered(values[question.id])"
        type="button"
        theme="danger"
        variant="text"
        class="mt"
        :disabled="disabled"
        @click="change(question, null)"
      >
        清除此题回答
      </TButton>
      <p v-if="errors[question.id]" :id="`error-${question.id}`" class="field-error" role="alert">
        {{ errors[question.id] }}
      </p>
    </fieldset>
  </section>
</template>
