//! 问卷编辑原语：新题默认值、题目身份重写与删除后的引用清理。
import assert from 'node:assert/strict'
import test from 'node:test'
import {
  TEXT_ANSWER_LIMITS,
  duplicateQuestion,
  editWithPiping,
  moveQuestion,
  newQuestion,
  removeQuestion,
} from '../../src/documents.ts'
import { compileDocument, compileDocumentLogic, FlowSession } from '../../src/wasm/index.ts'
import { readFlowDocument } from '../helpers/fixtures.mjs'
import {
  multipleChoiceQuestion,
  singleChoiceQuestion,
  surveyDocument,
  textQuestion,
  textareaQuestion,
} from '../helpers/documents.mjs'

const questionTypes = [
  'single_choice',
  'multiple_choice',
  'text',
  'textarea',
  'number',
  'rating',
  'matrix_single',
]

// newQuestion 生成各题型的独立身份与默认约束
test('newQuestion creates distinct identities and default constraints per question type', () => {
  const ids = []
  for (const type of questionTypes) {
    const first = newQuestion(type)
    const second = newQuestion(type)
    assert.equal(first.type, type)
    assert.equal(first.title, '')
    assert.equal(first.required, true)
    ids.push(first.id, second.id)
    if ('options' in first) {
      assert.equal(first.options.length, 2)
      assert.deepEqual(
        first.options.map((option) => option.label),
        ['选项 1', '选项 2'],
      )
      assert.equal(new Set(first.options.map((option) => option.id)).size, 2)
    }
  }
  assert.equal(new Set(ids).size, ids.length, '新题身份不得重复')

  const multiple = newQuestion('multiple_choice')
  assert.equal(multiple.min_choices, 1)
  assert.equal(multiple.max_choices, 2)
  assert.equal(newQuestion('text').max_length, TEXT_ANSWER_LIMITS.text)
  assert.equal(newQuestion('textarea').max_length, TEXT_ANSWER_LIMITS.textarea)
  const number = newQuestion('number')
  assert.deepEqual(
    { integer: number.integer, min: number.min, max: number.max },
    { integer: false, min: null, max: null },
  )
  const rating = newQuestion('rating')
  assert.deepEqual(
    { min: rating.min, max: rating.max, min_label: rating.min_label, max_label: rating.max_label },
    { min: 1, max: 5, min_label: '很不满意', max_label: '非常满意' },
  )
  const matrix = newQuestion('matrix_single')
  assert.equal(matrix.rows.length, 3)
  assert.equal(matrix.columns.length, 5)
  assert.deepEqual(
    matrix.columns.map((col) => col.score),
    [1, 2, 3, 4, 5],
  )
  assert.equal(
    new Set([matrix.id, ...matrix.rows.map((r) => r.id), ...matrix.columns.map((c) => c.id)]).size,
    1 + 3 + 5,
    '矩阵题本身与默认行列身份均须唯一',
  )
})

// newQuestion 拒绝未知题型
test('newQuestion rejects unknown question types', () => {
  assert.throws(() => newQuestion('unknown'), { message: '未知题型' })
})

// duplicateQuestion 重写身份且不污染原题
test('duplicateQuestion rewrites identities without mutating the original', () => {
  const source = singleChoiceQuestion()
  const document = surveyDocument([source])
  const before = structuredClone(source)
  const duplicated = duplicateQuestion(source, document)
  assert.deepEqual(source, before)
  assert.notEqual(duplicated.id, source.id)
  const originalIds = new Set([source.id, ...source.options.map((option) => option.id)])
  for (const id of [duplicated.id, ...duplicated.options.map((option) => option.id)])
    assert.ok(!originalIds.has(id), '复制出的题目与选项必须使用全新身份')
  duplicated.options[0].label = '改写'
  assert.equal(source.options[0].label, '甲', '复制结果必须与原题完全隔离')
})

// 调整题序、插入副本和删除引用源不得让插值悄悄读取别人的答案。
test('piping keeps the original source through move, copy and deletion', () => {
  const name = textQuestion({ title: '姓名' })
  const phone = textareaQuestion({ title: '手机号' })
  const target = textQuestion({
    id: '00000000-0000-4000-8000-000000000009',
    title: '你好 {{q1}}',
    description: '\\{{q1}} {{ q1 | "{{q1}}" }}',
  })
  const document = surveyDocument([name, phone, target], { thank_you: '感谢 {{q1}}' })
  moveQuestion(document, 0, 1)
  assert.equal(target.description, '\\{{q1}} {{ q2 | "{{q1}}" }}')
  duplicateQuestion(phone, document)
  assert.equal(document.thank_you, '感谢 {{q3}}')
  const session = new FlowSession(document)
  session.dispatch({ type: 'change', question_id: phone.id, value: '123' })
  session.dispatch({ type: 'change', question_id: name.id, value: '张三' })
  assert.equal(session.snapshot().rendered_titles[target.id], '你好 张三')
  removeQuestion(document, name.id)
  assert.throws(() => compileDocument(document), { code: 'invalid_reference' })
})

// 移除规则后，即使重新创建了同名默认变量也不能接管旧文案。
test('removing logic invalidates references before a new variable can reuse the alias', () => {
  /** @type {import('../../src/types.ts').DocumentLogic} */
  const logic = {
    dsl_version: 1,
    semantics_version: 1,
    rules: [],
    variables: [
      {
        id: '00000000-0000-4000-8000-000000000011',
        value_type: 'boolean',
        expression: { op: 'boolean', value: true },
      },
    ],
  }
  const document = surveyDocument([textQuestion()], { logic, thank_you: '{{v1}}' })
  editWithPiping(document, () => {
    document.logic = null
  })
  document.logic = {
    ...logic,
    variables: [
      {
        id: '00000000-0000-4000-8000-000000000012',
        value_type: 'boolean',
        expression: { op: 'boolean', value: false },
      },
    ],
  }
  assert.throws(() => compileDocument(document), { code: 'invalid_reference', path: '$.thank_you' })
})

// moveQuestion 同步流程页面与题目顺序
test('moveQuestion keeps flow pages and question order in sync', () => {
  const document = readFlowDocument('diamond')
  document.logic.flow.nodes[0].question_ids.push(document.questions[1].id)
  document.logic.flow.nodes[2].question_ids = [document.questions[2].id]
  document.logic.rules = []
  document.logic.variables = []
  document.logic.flow.nodes[1].branches[0].when = { op: 'boolean', value: true }
  const original = document.questions.map((question) => question.id)
  moveQuestion(document, 0, 1)
  assert.deepEqual(
    document.questions.map((question) => question.id),
    [original[1], original[0], ...original.slice(2)],
  )
  const pages = document.logic.flow.nodes.filter((node) => node.type === 'page')
  assert.deepEqual(
    pages.flatMap((page) => page.question_ids),
    document.questions.map((question) => question.id),
    '所有页面按节点顺序拼接后必须等于题目顺序',
  )
  const compiled = compileDocumentLogic(document.logic, document.questions)
  assert.deepEqual(compiled.variableOrder, [], '移动题目后流程仍应通过编译')
})

// removeQuestion 清理题目、规则与流程归属
test('removeQuestion cleans up questions, rules, and flow ownership', () => {
  const keep = textQuestion()
  const drop = textareaQuestion()
  const page = '00000000-0000-4000-8000-0000000000b1'
  const end = '00000000-0000-4000-8000-0000000000b2'
  const rule = (question_id) => ({
    question_id,
    required_if: { op: 'boolean', value: true },
  })
  const document = surveyDocument([keep, drop], {
    logic: {
      dsl_version: 1,
      semantics_version: 1,
      variables: [],
      rules: [rule(keep.id), rule(drop.id)],
      flow: {
        entry: page,
        nodes: [
          { type: 'page', id: page, question_ids: [keep.id, drop.id], next: end },
          { type: 'end', id: end, outcome: 'complete' },
        ],
      },
    },
  })
  removeQuestion(document, drop.id)
  assert.deepEqual(document.questions, [keep])
  assert.deepEqual(document.logic.rules, [rule(keep.id)])
  assert.deepEqual(document.logic.flow.nodes[0].question_ids, [keep.id])
})

// removeQuestion 对未知身份与无规则文档保持无副作用
test('removeQuestion is a no-op for unknown identities and rule-free documents', () => {
  const question = textQuestion()
  const document = surveyDocument([question])
  const snapshot = structuredClone(document)
  removeQuestion(document, '00000000-0000-4000-8000-00000000ffff')
  assert.deepEqual(document, snapshot)
  removeQuestion(document, question.id)
  assert.deepEqual(document.questions, [], '没有规则时仍删除题目本身')
})

// duplicateQuestionRule 重写自身引用并保留上游依赖
test('duplicateQuestionRule rewrites self references and keeps upstream dependencies', () => {
  const other = singleChoiceQuestion({ id: '00000000-0000-4000-8000-0000000000a1' })
  const source = multipleChoiceQuestion({
    id: '00000000-0000-4000-8000-0000000000a2',
    title: '多选来源',
  })
  const page = '00000000-0000-4000-8000-0000000000b1'
  const end = '00000000-0000-4000-8000-0000000000b2'
  const sourceRule = {
    question_id: source.id,
    visible_if: { op: 'answered', question_id: other.id },
    required_if: { op: 'selected', question_id: other.id, option_id: other.options[0].id },
    validate: {
      op: 'any',
      expressions: [
        {
          op: 'contains_all',
          question_id: source.id,
          option_ids: source.options.map((option) => option.id),
        },
        {
          op: 'coalesce',
          value: {
            op: 'all',
            expressions: [
              {
                op: 'compare',
                comparison: 'gt',
                left: {
                  op: 'length',
                  value: { op: 'answer', question_id: source.id },
                },
                right: { op: 'number', value: '0' },
              },
            ],
          },
          fallback: { op: 'boolean', value: false },
        },
      ],
    },
  }
  const document = surveyDocument([other, source], {
    logic: {
      dsl_version: 1,
      semantics_version: 1,
      variables: [],
      rules: [structuredClone(sourceRule)],
      flow: {
        entry: page,
        nodes: [
          { type: 'page', id: page, question_ids: [other.id, source.id], next: end },
          { type: 'end', id: end, outcome: 'complete' },
        ],
      },
    },
  })
  const sourceBefore = structuredClone(source)
  const duplicated = duplicateQuestion(source, document)

  assert.deepEqual(source, sourceBefore)
  assert.deepEqual(document.logic.rules[0], sourceRule, '原规则不得被改写')
  const copied = document.logic.rules.at(-1)
  assert.equal(document.logic.rules.length, 2)
  assert.notEqual(copied, sourceRule)
  assert.equal(copied.question_id, duplicated.id)
  assert.deepEqual(copied.visible_if, sourceRule.visible_if, '上游题目引用保持原样')
  assert.deepEqual(copied.required_if, sourceRule.required_if, '上游选项引用保持原样')

  const [contains, coalesce] = copied.validate.expressions
  assert.equal(copied.validate.op, 'any')
  assert.deepEqual(contains, {
    op: 'contains_all',
    question_id: duplicated.id,
    option_ids: duplicated.options.map((option) => option.id),
  })
  assert.equal(coalesce.value.op, 'all')
  assert.equal(coalesce.value.expressions[0].left.value.question_id, duplicated.id)
  assert.equal(coalesce.value.expressions[0].right.value, '0')
  assert.deepEqual(coalesce.fallback, { op: 'boolean', value: false })
  assert.deepEqual(document.logic.flow.nodes[0].question_ids, [other.id, source.id, duplicated.id])
  const compiled = compileDocumentLogic(document.logic, document.questions)
  assert.equal(compiled.variableOrder.length, 0, '该文档没有计算变量')
})

// 复制矩阵量表题时重写行列身份与自身规则引用，同时保留上游依赖
test('duplicateQuestion rewrites matrix row and column identities and self rules', () => {
  const upstream = singleChoiceQuestion({ id: '00000000-0000-4000-8000-0000000000a1' })
  const matrix = newQuestion('matrix_single')
  matrix.title = '教学维度评价'
  const matrixRule = {
    question_id: matrix.id,
    visible_if: { op: 'answered', question_id: upstream.id },
    validate: {
      op: 'all',
      expressions: [
        {
          op: 'row_selected',
          question_id: matrix.id,
          row_id: matrix.rows[0].id,
          option_id: matrix.columns[4].id,
        },
        {
          op: 'compare',
          comparison: 'ge',
          left: { op: 'matrix_score', question_id: matrix.id },
          right: { op: 'number', value: '3' },
        },
      ],
    },
  }
  const document = surveyDocument([upstream, matrix], {
    logic: {
      dsl_version: 1,
      semantics_version: 1,
      variables: [],
      rules: [structuredClone(matrixRule)],
    },
  })
  const copied = duplicateQuestion(matrix, document)
  assert.notEqual(copied.id, matrix.id)
  const originalIds = new Set([
    matrix.id,
    ...matrix.rows.map((r) => r.id),
    ...matrix.columns.map((c) => c.id),
  ])
  for (const id of [copied.id, ...copied.rows.map((r) => r.id), ...copied.columns.map((c) => c.id)])
    assert.ok(!originalIds.has(id), '复制矩阵题的题目与行列必须拥有全新身份')
  const copiedRule = document.logic.rules.at(-1)
  assert.equal(copiedRule.question_id, copied.id)
  assert.deepEqual(copiedRule.visible_if, matrixRule.visible_if, '上游依赖不得被改写')
  assert.deepEqual(copiedRule.validate.expressions[0], {
    op: 'row_selected',
    question_id: copied.id,
    row_id: copied.rows[0].id,
    option_id: copied.columns[4].id,
  })
  assert.equal(copiedRule.validate.expressions[1].left.question_id, copied.id)
  compileDocumentLogic(document.logic, document.questions)
})

// 矩阵子行插值在移位、重排与删行后仍能保持正确归属或及时失效
test('matrix row piping follows question move, row reorder, and invalidates deleted rows', () => {
  const matrix = newQuestion('matrix_single')
  matrix.title = '课程评价'
  const intro = textQuestion({ title: '课程名称' })
  const follow = textQuestion({
    id: '00000000-0000-4000-8000-000000000099',
    title: '你对维度 1 的评价是 {{q1_r1}}，维度 2 是 {{q1_r2}}',
  })
  const document = surveyDocument([matrix, intro, follow], {
    thank_you: '记录：{{q1_r1}}',
  })
  moveQuestion(document, 0, 1)
  assert.equal(follow.title, '你对维度 1 的评价是 {{q2_r1}}，维度 2 是 {{q2_r2}}')
  assert.equal(document.thank_you, '记录：{{q2_r1}}')

  // 交换前两行，插值别名必须跟着原子行迁移
  editWithPiping(document, () => {
    const [first] = matrix.rows.splice(0, 1)
    matrix.rows.splice(1, 0, first)
  })
  assert.equal(follow.title, '你对维度 1 的评价是 {{q2_r2}}，维度 2 是 {{q2_r1}}')
  assert.equal(document.thank_you, '记录：{{q2_r2}}')

  // 删除原第一行后，编译必须报错而非悄悄读取新移上来的行
  editWithPiping(document, () => {
    matrix.rows.splice(1, 1)
  })
  assert.throws(() => compileDocument(document), { code: 'invalid_reference' })
})
