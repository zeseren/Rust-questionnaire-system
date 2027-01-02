<!-- [入口在哪] 规则编辑器中勾选显示/必填/校验后，条件即在对应规则卡片内展开。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 每条条件右侧常驻低饱和「删除条件」图标按钮，悬停变红；取消勾选规则项可整体退回默认条件。 -->
<!-- [主提交通道在哪] 条件编辑不设主按钮，修改即时写回规则模型；最终保存与发布由编辑器顶部固定栏完成。 -->
<!-- 常用条件使用题目和选项名称，切换高级编辑不会重建或丢弃原表达式。 -->
<script setup lang="ts">
import { computed, inject, ref } from 'vue'
import { Button as TButton, Select as TSelect } from 'tdesign-vue-next'
import type { ComputedVariable, Question } from '../types'
import {
  changeConditionOperator,
  conditionOperators,
  groupExpression,
  inputValue,
  isMatrixRowOperator,
  isMatrixScoreOperator,
  readConditionGroup,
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
const locked = inject(editorDisabledKey, ref(false))
const modes = ['always', 'never', 'all', 'any'] as const
function isMode(value: string): value is ConditionGroup['mode'] {
  return modes.some((mode) => mode === value)
}
const group = computed(() => readConditionGroup(expression.value))
const modeOptions = computed(() => [
  { value: 'always', label: '始终成立' },
  { value: 'never', label: '始终不成立' },
  { value: 'all', label: '满足以下全部条件', disabled: !props.questions.length },
  { value: 'any', label: '满足以下任一条件', disabled: !props.questions.length },
])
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
function setMode(value: unknown) {
  if (typeof value !== 'string' || !isMode(value)) return
  expression.value = groupExpression({
    mode: value,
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
function operatorOptions(condition: SimpleCondition) {
  const candidates = conditionOperators(questionOf(condition))
  if (candidates.some((item) => item.value === condition.operator)) return candidates
  return [{ value: condition.operator, label: '比较方式不可用', disabled: true }, ...candidates]
}
function operator(index: number, value: unknown) {
  if (typeof value !== 'string') return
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
      <TButton
        v-if="group"
        type="button"
        theme="default"
        variant="text"
        class="accent-action"
        :aria-pressed="advanced"
        :disabled="locked"
        @click="advanced = !advanced"
      >
        {{ advanced ? '返回简洁条件' : '高级表达式' }}
      </TButton>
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
        <TSelect
          class="mode-select"
          :model-value="group.mode"
          :options="modeOptions"
          :disabled="locked"
          @update:model-value="setMode"
        />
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
            <TSelect
              :model-value="condition.operator"
              :options="operatorOptions(condition)"
              :aria-label="`条件 ${index + 1} 的比较方式`"
              :disabled="locked"
              @update:model-value="operator(index, $event)"
            />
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
              class="condition-value"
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
          <TButton
            type="button"
            theme="default"
            variant="text"
            shape="square"
            class="danger-text condition-remove"
            :disabled="locked || group.conditions.length <= 1"
            :aria-label="`删除条件 ${index + 1}`"
            @click="remove(index)"
          >
            <template #icon><Icon name="close" /></template>
          </TButton>
        </div>
        <TButton
          type="button"
          theme="default"
          variant="text"
          class="accent-action"
          :disabled="locked || !questions.length || group.conditions.length >= 64"
          @click="add"
        >
          <template #icon><Icon name="plus" /></template>
          添加条件
        </TButton>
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

<style scoped>
.condition-builder .accent-action:not(:disabled) {
  color: var(--accent);
}
.condition-builder .accent-action:hover:not(:disabled),
.condition-builder .accent-action:focus-visible:not(:disabled) {
  color: var(--accent);
}
.mode-select {
  width: auto;
  min-width: 200px;
  max-width: 100%;
}
.condition-value {
  width: 100%;
  min-width: 0;
}
</style>
