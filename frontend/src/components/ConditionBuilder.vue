<!-- [入口在哪] 规则编辑器中勾选显示/必填/校验后，条件即在对应规则卡片内展开。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 每条条件右侧常驻低饱和「删除条件」图标按钮，悬停变红；取消勾选规则项可整体退回默认条件。 -->
<!-- [主提交通道在哪] 条件编辑不设主按钮，修改即时写回规则模型；最终保存与发布由编辑器顶部固定栏完成。 -->
<!-- 常用条件使用题目和选项名称，切换高级编辑不会重建或丢弃原表达式。 -->
<script setup lang="ts">
import { computed, inject, ref, useId } from 'vue'
import type { ComputedVariable, Question } from '../types'
import {
  changeConditionOperator,
  conditionOperators,
  groupExpression,
  inputValue,
  isMatrixRowOperator,
  isMatrixScoreOperator,
  readConditionGroup,
  selectValue,
} from '../condition-builder'
import type { ConditionGroup, SimpleCondition } from '../condition-builder'
import { editorDisabledKey } from '../editor-context'
import { numberedQuestionLabel } from '../flow-tools'
import ExpressionEditor from './ExpressionEditor.vue'
import SearchSelect from './SearchSelect.vue'
import Icon from './Icon.vue'
const expression = defineModel<unknown>({ required: true })
const props = defineProps<{ questions: Question[]; variables: ComputedVariable[] }>()
const advanced = ref(false)
const id = useId()
const locked = inject(editorDisabledKey, ref(false))
const modes = ['always', 'never', 'all', 'any'] as const
function isMode(value: string): value is ConditionGroup['mode'] {
  return modes.some((mode) => mode === value)
}
const group = computed(() => readConditionGroup(expression.value))
const questionOptions = computed(() =>
  props.questions.map((question, index) => ({
    value: question.id,
    label: numberedQuestionLabel(question, index),
  })),
)
const questionOf = (condition: SimpleCondition) =>
  props.questions.find((question) => question.id === condition.questionId)
function optionChoices(condition: SimpleCondition) {
  const question = questionOf(condition)
  if (question?.type === 'matrix_single') {
    return question.columns.map((column) => ({
      value: column.id,
      label: `${column.label || '未命名等级'}（${column.score} 分）`,
    }))
  }
  return question && 'options' in question
    ? question.options.map((option) => ({ value: option.id, label: option.label || '未命名选项' }))
    : []
}
function rowChoices(condition: SimpleCondition) {
  const question = questionOf(condition)
  return question?.type === 'matrix_single'
    ? question.rows.map((row, index) => ({
        value: row.id,
        label: row.label || `子问题 ${index + 1}`,
      }))
    : []
}
function needsOptionChoice(condition: SimpleCondition) {
  return (
    condition.operator === 'selected' ||
    condition.operator === 'not_selected' ||
    condition.operator === 'row_selected' ||
    condition.operator === 'row_not_selected'
  )
}
function needsTextOrNumberInput(condition: SimpleCondition) {
  return (
    condition.operator !== 'answered' &&
    condition.operator !== 'not_answered' &&
    condition.operator !== 'row_answered' &&
    condition.operator !== 'row_not_answered' &&
    !needsOptionChoice(condition)
  )
}
function selectQuestion(index: number, questionId: string) {
  edit(index, { questionId, operator: 'answered', value: '', rowId: undefined })
}
function defaultCondition(): SimpleCondition {
  return { questionId: props.questions[0]?.id ?? '', operator: 'answered', value: '' }
}
function setMode(event: Event) {
  if (!(event.currentTarget instanceof HTMLSelectElement)) return
  const mode = event.currentTarget.value
  if (!isMode(mode)) return
  expression.value = groupExpression({
    mode,
    conditions: group.value?.conditions.length ? group.value.conditions : [defaultCondition()],
  })
}
function edit(index: number, change: Partial<SimpleCondition>) {
  if (!group.value) return
  expression.value = groupExpression({
    ...group.value,
    conditions: group.value.conditions.map((condition, i) =>
      i === index ? { ...condition, ...change } : condition,
    ),
  })
}
function operator(index: number, value: string) {
  const condition = group.value?.conditions[index]
  if (!condition) return
  const candidates = conditionOperators(questionOf(condition))
  const next = candidates.find((item) => item.value === value)
  if (!next) return
  edit(index, changeConditionOperator(condition, next.value, questionOf(condition)))
}
function add() {
  if (group.value)
    expression.value = groupExpression({
      ...group.value,
      conditions: [...group.value.conditions, defaultCondition()],
    })
}
function remove(index: number) {
  if (group.value)
    expression.value = groupExpression({
      ...group.value,
      conditions: group.value.conditions.filter((_, i) => i !== index),
    })
}
</script>
<template>
  <div class="condition-builder">
    <div class="actions between">
      <span class="hint">{{ !group ? '此条件使用变量或嵌套计算' : '按回答设置条件' }}</span>
      <button
        v-if="group"
        type="button"
        class="text-button accent"
        :aria-pressed="advanced"
        :disabled="locked"
        @click="advanced = !advanced"
      >
        {{ advanced ? '返回简洁条件' : '高级表达式' }}
      </button>
    </div>
    <ExpressionEditor
      v-if="advanced || !group"
      v-model="expression"
      :questions="questions"
      :variables="variables"
    />
    <template v-else>
      <label class="condition-mode">
        条件成立方式
        <select :value="group.mode" :disabled="locked" @change="setMode">
          <option value="always">始终成立</option>
          <option value="never">始终不成立</option>
          <option value="all" :disabled="!questions.length">满足以下全部条件</option>
          <option value="any" :disabled="!questions.length">满足以下任一条件</option>
        </select>
      </label>
      <template v-if="group.mode === 'all' || group.mode === 'any'">
        <div v-for="(condition, index) in group.conditions" :key="index" class="condition-row">
          <span class="condition-join">
            {{ index === 0 ? '当' : group.mode === 'all' ? '且' : '或' }}
          </span>
          <div
            class="condition-inputs"
            :class="{ 'has-matrix-row': isMatrixRowOperator(condition.operator) }"
          >
            <SearchSelect
              :model-value="condition.questionId"
              :options="questionOptions"
              :label="`条件 ${index + 1} 的题目`"
              placeholder="搜索题目"
              :disabled="locked"
              @update:model-value="selectQuestion(index, $event)"
            />
            <SearchSelect
              v-if="isMatrixRowOperator(condition.operator)"
              :model-value="condition.rowId ?? ''"
              :options="rowChoices(condition)"
              :label="`条件 ${index + 1} 的矩阵子行`"
              placeholder="选择子行"
              :disabled="locked"
              @update:model-value="edit(index, { rowId: $event })"
            />
            <label class="sr-only" :for="`operator-${id}-${index}`">
              条件 {{ index + 1 }} 的比较方式
            </label>
            <select
              :id="`operator-${id}-${index}`"
              :value="condition.operator"
              :disabled="locked"
              @change="operator(index, selectValue($event))"
            >
              <option
                v-if="
                  !conditionOperators(questionOf(condition)).some(
                    (item) => item.value === condition.operator,
                  )
                "
                :value="condition.operator"
                disabled
              >
                比较方式不可用
              </option>
              <option
                v-for="item in conditionOperators(questionOf(condition))"
                :key="item.value"
                :value="item.value"
              >
                {{ item.label }}
              </option>
            </select>
            <SearchSelect
              v-if="needsOptionChoice(condition)"
              :model-value="condition.value"
              :options="optionChoices(condition)"
              :label="
                condition.operator === 'row_selected' || condition.operator === 'row_not_selected'
                  ? `条件 ${index + 1} 的量表列`
                  : `条件 ${index + 1} 的选项`
              "
              :placeholder="
                condition.operator === 'row_selected' || condition.operator === 'row_not_selected'
                  ? '选择量表列'
                  : '选择选项'
              "
              :disabled="locked"
              @update:model-value="edit(index, { value: $event })"
            />
            <input
              v-else-if="needsTextOrNumberInput(condition)"
              :value="condition.value"
              :aria-label="`条件 ${index + 1} 的比较值`"
              :inputmode="
                condition.valueType === 'number' || isMatrixScoreOperator(condition.operator)
                  ? 'decimal'
                  : 'text'
              "
              :placeholder="
                condition.valueType === 'number' || isMatrixScoreOperator(condition.operator)
                  ? '输入数字'
                  : '输入文本'
              "
              :disabled="locked"
              @input="edit(index, { value: inputValue($event) })"
            />
          </div>
          <button
            type="button"
            class="icon-button danger-text"
            :disabled="locked || group.conditions.length <= 1"
            :aria-label="`删除条件 ${index + 1}`"
            @click="remove(index)"
          >
            <Icon name="close" />
          </button>
        </div>
        <button
          type="button"
          class="text-button accent"
          :disabled="locked || !questions.length || group.conditions.length >= 64"
          @click="add"
        >
          <Icon name="plus" />
          添加条件
        </button>
      </template>
      <p v-else class="hint">
        {{
          group.mode === 'always'
            ? '这条规则会直接生效。选择条件成立方式，可以按回答判断。'
            : '这条规则不会生效，可以随时调整条件。'
        }}
      </p>
    </template>
  </div>
</template>
