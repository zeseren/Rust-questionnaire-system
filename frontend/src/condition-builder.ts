//! 简洁条件只接受可无损表达的节点，复杂表达式继续交给高级编辑器。
import type { Question } from './types'

export type ComparisonOperator = 'eq' | 'ne' | 'gt' | 'ge' | 'lt' | 'le'
export type MatrixRowScoreOperator = `row_score_${ComparisonOperator}`
export type MatrixTotalScoreOperator = `matrix_score_${ComparisonOperator}`
export type ConditionOperator =
  | 'answered'
  | 'not_answered'
  | 'selected'
  | 'not_selected'
  | 'row_answered'
  | 'row_not_answered'
  | 'row_selected'
  | 'row_not_selected'
  | MatrixRowScoreOperator
  | MatrixTotalScoreOperator
  | ComparisonOperator
export interface SimpleCondition {
  questionId: string
  operator: ConditionOperator
  value: string
  valueType?: 'number' | 'text'
  /** 矩阵子行条件目标行 ID（仅 `row_*` 运算符携带）。 */
  rowId?: string
}
export interface ConditionGroup {
  mode: 'always' | 'never' | 'all' | 'any'
  conditions: SimpleCondition[]
}
export const comparisonNames = {
  eq: '等于',
  ne: '不等于',
  gt: '大于',
  ge: '大于或等于',
  lt: '小于',
  le: '小于或等于',
} as const
export const comparisonOperators = [
  'eq',
  'ne',
  'gt',
  'ge',
  'lt',
  'le',
] as const satisfies readonly ComparisonOperator[]
function isComparisonOperator(value: string): value is ComparisonOperator {
  return comparisonOperators.some((operator) => operator === value)
}
/** 判定运算符是否针对矩阵单个子行（需要选择 `rowId`）。 */
export function isMatrixRowOperator(operator: ConditionOperator): boolean {
  return (
    operator === 'row_answered' ||
    operator === 'row_not_answered' ||
    operator === 'row_selected' ||
    operator === 'row_not_selected' ||
    operator.startsWith('row_score_')
  )
}
/** 判定运算符是否为矩阵子行或整题总分的数值比较。 */
export function isMatrixScoreOperator(operator: ConditionOperator): boolean {
  return operator.startsWith('row_score_') || operator.startsWith('matrix_score_')
}
function scoreComparison(
  operator: ConditionOperator,
  prefix: 'row_score_' | 'matrix_score_',
): ComparisonOperator | null {
  if (!operator.startsWith(prefix)) return null
  const suffix = operator.slice(prefix.length)
  return isComparisonOperator(suffix) ? suffix : null
}
/** 简洁与高级条件编辑器共用的事件取值，元素类型不符时返回空串。 */
export function selectValue(event: Event): string {
  return event.currentTarget instanceof HTMLSelectElement ? event.currentTarget.value : ''
}
export function inputValue(event: Event): string {
  return event.currentTarget instanceof HTMLInputElement ? event.currentTarget.value : ''
}

export function changeConditionOperator(
  condition: SimpleCondition,
  operator: ConditionOperator,
  question?: Question,
): SimpleCondition {
  const questionId = condition.questionId
  const defaultRowId =
    condition.rowId ?? (question?.type === 'matrix_single' ? (question.rows[0]?.id ?? '') : '')
  if (operator === 'answered' || operator === 'not_answered')
    return { questionId, operator, value: '' }
  if (operator === 'row_answered' || operator === 'row_not_answered')
    return { questionId, rowId: defaultRowId, operator, value: '' }
  if (operator === 'selected' || operator === 'not_selected') {
    const value =
      condition.operator === 'selected' || condition.operator === 'not_selected'
        ? condition.value
        : question && 'options' in question
          ? (question.options[0]?.id ?? '')
          : ''
    return { questionId, operator, value }
  }
  if (operator === 'row_selected' || operator === 'row_not_selected') {
    const value =
      condition.operator === 'row_selected' || condition.operator === 'row_not_selected'
        ? condition.value
        : question?.type === 'matrix_single'
          ? (question.columns[0]?.id ?? '')
          : ''
    return { questionId, rowId: defaultRowId, operator, value }
  }
  if (operator.startsWith('row_score_')) {
    const compatible = isMatrixScoreOperator(condition.operator)
    return {
      questionId,
      rowId: defaultRowId,
      operator,
      valueType: 'number',
      value: compatible ? condition.value : '0',
    }
  }
  if (operator.startsWith('matrix_score_')) {
    const compatible = isMatrixScoreOperator(condition.operator)
    return {
      questionId,
      operator,
      valueType: 'number',
      value: compatible ? condition.value : '0',
    }
  }
  const valueType = question?.type === 'text' || question?.type === 'textarea' ? 'text' : 'number'
  const compatible =
    Object.hasOwn(comparisonNames, condition.operator) &&
    (condition.valueType ?? 'number') === valueType
  return {
    questionId,
    operator,
    valueType,
    value: compatible ? condition.value : valueType === 'number' ? '0' : '',
  }
}

function isRecord(raw: unknown): raw is Record<string, unknown> {
  return typeof raw === 'object' && raw !== null && !Array.isArray(raw)
}
function record(raw: unknown): Record<string, unknown> {
  return isRecord(raw) ? raw : {}
}
function keys(node: Record<string, unknown>, names: readonly string[]) {
  return names.every((key) => key in node)
}
function readCondition(raw: unknown): SimpleCondition | null {
  const node = record(raw)
  if (node.op === 'not' && keys(node, ['op', 'expression'])) {
    const child = readCondition(node.expression)
    if (child?.operator === 'answered') return { ...child, operator: 'not_answered' }
    if (child?.operator === 'selected') return { ...child, operator: 'not_selected' }
    if (child?.operator === 'row_answered') return { ...child, operator: 'row_not_answered' }
    if (child?.operator === 'row_selected') return { ...child, operator: 'row_not_selected' }
  }
  if (
    node.op === 'answered' &&
    keys(node, ['op', 'question_id']) &&
    typeof node.question_id === 'string'
  )
    return { questionId: node.question_id, operator: 'answered', value: '' }
  if (
    node.op === 'selected' &&
    keys(node, ['op', 'question_id', 'option_id']) &&
    typeof node.question_id === 'string' &&
    typeof node.option_id === 'string'
  )
    return { questionId: node.question_id, operator: 'selected', value: node.option_id }
  if (
    node.op === 'row_answered' &&
    keys(node, ['op', 'question_id', 'row_id']) &&
    typeof node.question_id === 'string' &&
    typeof node.row_id === 'string'
  )
    return { questionId: node.question_id, rowId: node.row_id, operator: 'row_answered', value: '' }
  if (
    node.op === 'row_selected' &&
    keys(node, ['op', 'question_id', 'row_id', 'option_id']) &&
    typeof node.question_id === 'string' &&
    typeof node.row_id === 'string' &&
    typeof node.option_id === 'string'
  )
    return {
      questionId: node.question_id,
      rowId: node.row_id,
      operator: 'row_selected',
      value: node.option_id,
    }
  const left = record(node.left),
    right = record(node.right)
  if (
    node.op === 'compare' &&
    keys(node, ['op', 'comparison', 'left', 'right']) &&
    typeof node.comparison === 'string' &&
    isComparisonOperator(node.comparison)
  ) {
    if (
      left.op === 'answer' &&
      keys(left, ['op', 'question_id']) &&
      typeof left.question_id === 'string' &&
      (right.op === 'number' || right.op === 'text') &&
      keys(right, ['op', 'value']) &&
      typeof right.value === 'string'
    )
      return {
        questionId: left.question_id,
        operator: node.comparison,
        value: right.value,
        valueType: right.op,
      }
    if (
      left.op === 'row_score' &&
      keys(left, ['op', 'question_id', 'row_id']) &&
      typeof left.question_id === 'string' &&
      typeof left.row_id === 'string' &&
      right.op === 'number' &&
      keys(right, ['op', 'value']) &&
      typeof right.value === 'string'
    )
      return {
        questionId: left.question_id,
        rowId: left.row_id,
        operator: `row_score_${node.comparison}`,
        value: right.value,
        valueType: 'number',
      }
    if (
      left.op === 'matrix_score' &&
      keys(left, ['op', 'question_id']) &&
      typeof left.question_id === 'string' &&
      right.op === 'number' &&
      keys(right, ['op', 'value']) &&
      typeof right.value === 'string'
    )
      return {
        questionId: left.question_id,
        operator: `matrix_score_${node.comparison}`,
        value: right.value,
        valueType: 'number',
      }
  }
  return null
}

export function readConditionGroup(raw: unknown): ConditionGroup | null {
  const node = record(raw)
  if (node.op === 'boolean' && keys(node, ['op', 'value']) && typeof node.value === 'boolean')
    return { mode: node.value ? 'always' : 'never', conditions: [] }
  if (
    (node.op === 'all' || node.op === 'any') &&
    keys(node, ['op', 'expressions']) &&
    Array.isArray(node.expressions)
  ) {
    const conditions = node.expressions.map(readCondition)
    if (conditions.every((condition) => condition !== null)) return { mode: node.op, conditions }
    return null
  }
  const condition = readCondition(node)
  return condition ? { mode: 'all', conditions: [condition] } : null
}

export function conditionExpression(condition: SimpleCondition): unknown {
  const question_id = condition.questionId
  const row_id = condition.rowId ?? ''
  switch (condition.operator) {
    case 'answered':
      return { op: 'answered', question_id }
    case 'not_answered':
      return { op: 'not', expression: { op: 'answered', question_id } }
    case 'selected':
      return { op: 'selected', question_id, option_id: condition.value }
    case 'not_selected':
      return { op: 'not', expression: { op: 'selected', question_id, option_id: condition.value } }
    case 'row_answered':
      return { op: 'row_answered', question_id, row_id }
    case 'row_not_answered':
      return { op: 'not', expression: { op: 'row_answered', question_id, row_id } }
    case 'row_selected':
      return { op: 'row_selected', question_id, row_id, option_id: condition.value }
    case 'row_not_selected':
      return {
        op: 'not',
        expression: { op: 'row_selected', question_id, row_id, option_id: condition.value },
      }
    default: {
      const rowComp = scoreComparison(condition.operator, 'row_score_')
      if (rowComp)
        return {
          op: 'compare',
          comparison: rowComp,
          left: { op: 'row_score', question_id, row_id },
          right: { op: 'number', value: condition.value },
        }
      const matrixComp = scoreComparison(condition.operator, 'matrix_score_')
      if (matrixComp)
        return {
          op: 'compare',
          comparison: matrixComp,
          left: { op: 'matrix_score', question_id },
          right: { op: 'number', value: condition.value },
        }
      return {
        op: 'compare',
        comparison: condition.operator,
        left: { op: 'answer', question_id },
        right: { op: condition.valueType ?? 'number', value: condition.value },
      }
    }
  }
}

export function groupExpression(group: ConditionGroup): unknown {
  if (group.mode === 'always' || group.mode === 'never')
    return { op: 'boolean', value: group.mode === 'always' }
  const expressions = group.conditions.map(conditionExpression)
  return { op: group.mode, expressions }
}

export function conditionOperators(
  question?: Question,
): { value: ConditionOperator; label: string }[] {
  const options: { value: ConditionOperator; label: string }[] = [
    { value: 'answered', label: '已回答' },
    { value: 'not_answered', label: '未回答' },
  ]
  if (question?.type === 'matrix_single') {
    options.push(
      { value: 'row_answered', label: '子行已回答' },
      { value: 'row_not_answered', label: '子行未回答' },
      { value: 'row_selected', label: '子行选中了' },
      { value: 'row_not_selected', label: '子行未选中' },
    )
    for (const value of comparisonOperators)
      options.push({ value: `row_score_${value}`, label: `子行分值${comparisonNames[value]}` })
    for (const value of comparisonOperators)
      options.push({ value: `matrix_score_${value}`, label: `矩阵总分${comparisonNames[value]}` })
    return options
  }
  if (question && 'options' in question)
    options.push({ value: 'selected', label: '选中了' }, { value: 'not_selected', label: '未选中' })
  else if (question)
    for (const value of comparisonOperators) {
      if (
        (question.type === 'text' || question.type === 'textarea') &&
        value !== 'eq' &&
        value !== 'ne'
      )
        continue
      options.push({ value, label: comparisonNames[value] })
    }
  return options
}
