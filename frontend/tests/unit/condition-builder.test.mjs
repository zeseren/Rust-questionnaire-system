//! 简洁条件与表达式树之间的双向映射，只接受可无损表达的节点。
import assert from 'node:assert/strict'
import test from 'node:test'
import {
  changeConditionOperator,
  conditionExpression,
  conditionOperators,
  groupExpression,
  isMatrixRowOperator,
  isMatrixScoreOperator,
  readConditionGroup,
} from '../../src/condition-builder.ts'
import {
  numberQuestion,
  ratingQuestion,
  singleChoiceQuestion,
  textQuestion,
} from '../helpers/documents.mjs'

const describe = (operators) => operators.map((entry) => entry.value)

// conditionOperators 按题型提供可用运算符
test('conditionOperators offers operators by question type', () => {
  const text = textQuestion()
  const cases = [
    { name: '未指定题型', question: undefined, operators: ['answered', 'not_answered'] },
    {
      name: '单选题',
      question: singleChoiceQuestion(),
      operators: ['answered', 'not_answered', 'selected', 'not_selected'],
    },
    {
      name: '单行文本',
      question: text,
      operators: ['answered', 'not_answered', 'eq', 'ne'],
    },
    {
      name: '数字题',
      question: numberQuestion(),
      operators: ['answered', 'not_answered', 'eq', 'ne', 'gt', 'ge', 'lt', 'le'],
    },
    {
      name: '评分题',
      question: ratingQuestion(),
      operators: ['answered', 'not_answered', 'eq', 'ne', 'gt', 'ge', 'lt', 'le'],
    },
  ]
  for (const { name, question, operators } of cases)
    assert.deepEqual(describe(conditionOperators(question)), operators, name)
  assert.deepEqual(conditionOperators(text)[2], { value: 'eq', label: '等于' })
})

// changeConditionOperator 清空不适用的操作数并保留兼容值
test('changeConditionOperator clears inapplicable operands and keeps compatible values', () => {
  const number = numberQuestion()
  const choice = singleChoiceQuestion()
  const text = textQuestion()
  assert.deepEqual(
    changeConditionOperator(
      { questionId: number.id, operator: 'ge', value: '18.00', valueType: 'number' },
      'answered',
      number,
    ),
    { questionId: number.id, operator: 'answered', value: '' },
  )
  assert.deepEqual(
    changeConditionOperator(
      { questionId: choice.id, operator: 'answered', value: '' },
      'selected',
      choice,
    ),
    { questionId: choice.id, operator: 'selected', value: choice.options[0].id },
  )
  assert.deepEqual(
    changeConditionOperator(
      { questionId: choice.id, operator: 'selected', value: choice.options[1].id },
      'not_selected',
      choice,
    ),
    { questionId: choice.id, operator: 'not_selected', value: choice.options[1].id },
  )
  assert.deepEqual(
    changeConditionOperator({ questionId: choice.id, operator: 'eq', value: 'x' }, 'selected'),
    { questionId: choice.id, operator: 'selected', value: '' },
  )
  assert.deepEqual(
    changeConditionOperator(
      { questionId: number.id, operator: 'ge', value: '18.00', valueType: 'number' },
      'gt',
      number,
    ),
    { questionId: number.id, operator: 'gt', value: '18.00', valueType: 'number' },
  )
  assert.deepEqual(
    changeConditionOperator(
      { questionId: text.id, operator: 'eq', value: '001', valueType: 'text' },
      'ne',
      text,
    ),
    { questionId: text.id, operator: 'ne', value: '001', valueType: 'text' },
  )
  assert.deepEqual(
    changeConditionOperator(
      { questionId: choice.id, operator: 'selected', value: choice.options[0].id },
      'gt',
      number,
    ),
    { questionId: choice.id, operator: 'gt', valueType: 'number', value: '0' },
  )
  assert.deepEqual(
    changeConditionOperator(
      { questionId: text.id, operator: 'ge', value: '5', valueType: 'number' },
      'ne',
      text,
    ),
    { questionId: text.id, operator: 'ne', valueType: 'text', value: '' },
  )
  assert.deepEqual(
    changeConditionOperator({ questionId: 'q', operator: 'answered', value: '' }, 'le'),
    { questionId: 'q', operator: 'le', valueType: 'number', value: '0' },
  )
})

// conditionExpression 生成四类原始节点
test('conditionExpression builds four kinds of primitive nodes', () => {
  assert.deepEqual(conditionExpression({ questionId: 'q', operator: 'answered', value: '' }), {
    op: 'answered',
    question_id: 'q',
  })
  assert.deepEqual(conditionExpression({ questionId: 'q', operator: 'not_answered', value: '' }), {
    op: 'not',
    expression: { op: 'answered', question_id: 'q' },
  })
  assert.deepEqual(conditionExpression({ questionId: 'q', operator: 'selected', value: 'o' }), {
    op: 'selected',
    question_id: 'q',
    option_id: 'o',
  })
  assert.deepEqual(conditionExpression({ questionId: 'q', operator: 'not_selected', value: 'o' }), {
    op: 'not',
    expression: { op: 'selected', question_id: 'q', option_id: 'o' },
  })
  assert.deepEqual(conditionExpression({ questionId: 'q', operator: 'eq', value: '1' }), {
    op: 'compare',
    comparison: 'eq',
    left: { op: 'answer', question_id: 'q' },
    right: { op: 'number', value: '1' },
  })
  assert.deepEqual(
    conditionExpression({ questionId: 'q', operator: 'le', value: '001', valueType: 'text' }),
    {
      op: 'compare',
      comparison: 'le',
      left: { op: 'answer', question_id: 'q' },
      right: { op: 'text', value: '001' },
    },
  )
})

// groupExpression 保留作者选择的组合方式
test('groupExpression preserves the author-chosen combination', () => {
  assert.deepEqual(groupExpression({ mode: 'always', conditions: [] }), {
    op: 'boolean',
    value: true,
  })
  assert.deepEqual(groupExpression({ mode: 'never', conditions: [] }), {
    op: 'boolean',
    value: false,
  })
  const condition = { questionId: 'q', operator: 'answered', value: '' }
  assert.deepEqual(groupExpression({ mode: 'any', conditions: [condition] }), {
    op: 'any',
    expressions: [{ op: 'answered', question_id: 'q' }],
  })
  assert.deepEqual(groupExpression({ mode: 'all', conditions: [condition] }), {
    op: 'all',
    expressions: [{ op: 'answered', question_id: 'q' }],
  })
})

// readConditionGroup 识别可无损表达的节点
test('readConditionGroup recognizes losslessly expressible nodes', () => {
  assert.deepEqual(readConditionGroup({ op: 'boolean', value: true }), {
    mode: 'always',
    conditions: [],
  })
  assert.deepEqual(readConditionGroup({ op: 'boolean', value: false }), {
    mode: 'never',
    conditions: [],
  })
  assert.deepEqual(readConditionGroup({ op: 'answered', question_id: 'q' }), {
    mode: 'all',
    conditions: [{ questionId: 'q', operator: 'answered', value: '' }],
  })
  assert.deepEqual(
    readConditionGroup({ op: 'not', expression: { op: 'answered', question_id: 'q' } }),
    {
      mode: 'all',
      conditions: [{ questionId: 'q', operator: 'not_answered', value: '' }],
    },
  )
  assert.deepEqual(
    readConditionGroup({
      op: 'not',
      expression: { op: 'selected', question_id: 'q', option_id: 'o' },
    }),
    { mode: 'all', conditions: [{ questionId: 'q', operator: 'not_selected', value: 'o' }] },
  )
  assert.deepEqual(readConditionGroup({ op: 'selected', question_id: 'q', option_id: 'o' }), {
    mode: 'all',
    conditions: [{ questionId: 'q', operator: 'selected', value: 'o' }],
  })
  const compare = {
    op: 'compare',
    comparison: 'ge',
    left: { op: 'answer', question_id: 'q' },
    right: { op: 'text', value: '001' },
  }
  assert.deepEqual(readConditionGroup(compare), {
    mode: 'all',
    conditions: [{ questionId: 'q', operator: 'ge', value: '001', valueType: 'text' }],
  })
  assert.deepEqual(
    readConditionGroup({
      op: 'any',
      expressions: [
        { op: 'answered', question_id: 'q' },
        { op: 'selected', question_id: 'q', option_id: 'o' },
      ],
    }),
    {
      mode: 'any',
      conditions: [
        { questionId: 'q', operator: 'answered', value: '' },
        { questionId: 'q', operator: 'selected', value: 'o' },
      ],
    },
  )
  assert.deepEqual(readConditionGroup({ op: 'all', expressions: [] }), {
    mode: 'all',
    conditions: [],
  })
  assert.deepEqual(readConditionGroup({ op: 'answered', question_id: 'q', extra: true }), {
    mode: 'all',
    conditions: [{ questionId: 'q', operator: 'answered', value: '' }],
  })
})

// readConditionGroup 拒绝无法无损表达的节点
test('readConditionGroup rejects nodes that cannot be expressed losslessly', () => {
  const rejected = [
    { op: 'all', expressions: [{ op: 'all', expressions: [] }] },
    { op: 'all', expressions: [{ op: 'boolean', value: true }] },
    { op: 'all' },
    { op: 'answered' },
    { op: 'selected', question_id: 'q' },
    {
      op: 'not',
      expression: {
        op: 'compare',
        comparison: 'eq',
        left: { op: 'answer', question_id: 'q' },
        right: { op: 'number', value: '1' },
      },
    },
    {
      op: 'compare',
      comparison: 'unknown',
      left: { op: 'answer', question_id: 'q' },
      right: { op: 'number', value: '1' },
    },
    {
      op: 'compare',
      comparison: 'eq',
      left: { op: 'value', question_id: 'q' },
      right: { op: 'number', value: '1' },
    },
    {
      op: 'compare',
      comparison: 'eq',
      left: { op: 'answer', question_id: 'q' },
      right: { op: 'number', value: 1 },
    },
  ]
  for (const raw of rejected) assert.equal(readConditionGroup(raw), null, JSON.stringify(raw))
})

// 矩阵量表题简洁条件支持子行已答、选中列、子行分值与总分比较的双向映射
test('matrix simple conditions round-trip row presence, row selection, row score, and matrix score', () => {
  const matrix = {
    id: '00000000-0000-4000-8000-000000000007',
    title: '课堂评价',
    required: true,
    type: 'matrix_single',
    rows: [
      { id: 'r1', label: '教学准备' },
      { id: 'r2', label: '作业反馈' },
    ],
    columns: [
      { id: 'c1', label: '很不满意', score: 1 },
      { id: 'c5', label: '非常满意', score: 5 },
    ],
  }
  const ops = describe(conditionOperators(matrix))
  assert.ok(ops.includes('row_answered'))
  assert.ok(ops.includes('row_not_answered'))
  assert.ok(ops.includes('row_selected'))
  assert.ok(ops.includes('row_not_selected'))
  assert.ok(ops.includes('row_score_le'))
  assert.ok(ops.includes('matrix_score_ge'))
  assert.equal(isMatrixRowOperator('row_selected'), true)
  assert.equal(isMatrixRowOperator('row_score_eq'), true)
  assert.equal(isMatrixRowOperator('matrix_score_ge'), false)
  assert.equal(isMatrixScoreOperator('row_score_le'), true)
  assert.equal(isMatrixScoreOperator('matrix_score_gt'), true)
  assert.equal(isMatrixScoreOperator('row_selected'), false)

  // 切换矩阵运算符时自动填充默认子行和默认列或数值
  const picked = changeConditionOperator(
    { questionId: matrix.id, operator: 'answered', value: '' },
    'row_selected',
    matrix,
  )
  assert.deepEqual(picked, {
    questionId: matrix.id,
    rowId: 'r1',
    operator: 'row_selected',
    value: 'c1',
  })
  const scored = changeConditionOperator(picked, 'row_score_le', matrix)
  assert.deepEqual(scored, {
    questionId: matrix.id,
    rowId: 'r1',
    operator: 'row_score_le',
    valueType: 'number',
    value: '0',
  })
  const totalScored = changeConditionOperator({ ...scored, value: '12' }, 'matrix_score_ge', matrix)
  assert.deepEqual(totalScored, {
    questionId: matrix.id,
    operator: 'matrix_score_ge',
    valueType: 'number',
    value: '12',
  })

  // 6 种矩阵简洁条件双向往返
  const pairs = [
    [
      { questionId: matrix.id, rowId: 'r1', operator: 'row_answered', value: '' },
      { op: 'row_answered', question_id: matrix.id, row_id: 'r1' },
    ],
    [
      { questionId: matrix.id, rowId: 'r1', operator: 'row_not_answered', value: '' },
      { op: 'not', expression: { op: 'row_answered', question_id: matrix.id, row_id: 'r1' } },
    ],
    [
      { questionId: matrix.id, rowId: 'r2', operator: 'row_selected', value: 'c5' },
      { op: 'row_selected', question_id: matrix.id, row_id: 'r2', option_id: 'c5' },
    ],
    [
      { questionId: matrix.id, rowId: 'r2', operator: 'row_not_selected', value: 'c1' },
      {
        op: 'not',
        expression: { op: 'row_selected', question_id: matrix.id, row_id: 'r2', option_id: 'c1' },
      },
    ],
    [
      {
        questionId: matrix.id,
        rowId: 'r1',
        operator: 'row_score_lt',
        value: '3',
        valueType: 'number',
      },
      {
        op: 'compare',
        comparison: 'lt',
        left: { op: 'row_score', question_id: matrix.id, row_id: 'r1' },
        right: { op: 'number', value: '3' },
      },
    ],
    [
      { questionId: matrix.id, operator: 'matrix_score_ge', value: '10', valueType: 'number' },
      {
        op: 'compare',
        comparison: 'ge',
        left: { op: 'matrix_score', question_id: matrix.id },
        right: { op: 'number', value: '10' },
      },
    ],
  ]
  for (const [condition, ast] of pairs) {
    assert.deepEqual(conditionExpression(condition), ast)
    assert.deepEqual(readConditionGroup(ast), { mode: 'all', conditions: [condition] })
  }
})
