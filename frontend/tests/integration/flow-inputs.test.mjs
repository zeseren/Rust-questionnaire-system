//! 流程输入适配器：界面原文与引擎原生值之间的边界协作。
import assert from 'node:assert/strict'
import test from 'node:test'
import { newQuestion } from '../../src/documents.ts'
import { FlowInputs, replayEvents } from '../../src/flow-inputs.ts'
import { LogicError } from '../../src/logic.ts'
import {
  ANONYMOUS_SCOPE,
  MAX_DURATION_MS,
  clampDurationMs,
  freezePending,
  isValidDurationMs,
  parseStoredDurationMs,
} from '../../src/pending-submission.ts'
import { readFlowDocument } from '../helpers/fixtures.mjs'
import {
  numberQuestion,
  ratingQuestion,
  singleChoiceQuestion,
  surveyDocument,
  textQuestion,
} from '../helpers/documents.mjs'

/** @type {(code: import('../../src/logic.ts').LogicErrorCode, questionId: string) => (error: unknown) => boolean} */
const logicFailure = (code, questionId) => (error) => {
  assert.ok(error instanceof LogicError)
  assert.equal(error.code, code)
  assert.equal(error.question_id, questionId)
  return true
}

// 评分原文转成原生数字，非法整数交给引擎报错
test('rating raw text converts to native numbers and invalid integers are reported by the engine', () => {
  const question = ratingQuestion({ required: false })
  const form = new FlowInputs(surveyDocument([question]))
  form.change(question.id, '4')
  assert.equal(form.values()[question.id], '4', '界面保留原始字符串')
  assert.equal(form.snapshot().answers[question.id], 4)
  form.change(question.id, '4.5')
  assert.equal(form.snapshot().errors[question.id], 'invalid_answer')
})

// 空串转成缺失值，非法数字原文透传给引擎
test('empty string becomes missing value and invalid numeric raw text passes through to the engine', () => {
  const question = numberQuestion({ required: false })
  const form = new FlowInputs(surveyDocument([question]))
  form.change(question.id, '   ')
  assert.equal(form.values()[question.id], '   ')
  assert.equal(Object.hasOwn(form.snapshot().answers, question.id), false)
  assert.equal(form.snapshot().errors[question.id], undefined)
  form.change(question.id, 'abc')
  assert.equal(form.values()[question.id], 'abc')
  assert.equal(form.snapshot().errors[question.id], 'invalid_answer')
})

// 数字过渡前缀暂不判错，失焦结算后才显示校验结果
test('numeric transitional prefixes are not errors until blur settlement shows validation results', () => {
  const question = numberQuestion({ required: false })
  const form = new FlowInputs(surveyDocument([question]))
  for (const prefix of ['-', '12.', '1e', '1e-', '1.5e+']) {
    form.change(question.id, prefix)
    assert.equal(form.values()[question.id], prefix, `${prefix}：界面保留原文`)
    assert.equal(form.snapshot().errors[question.id], undefined, `${prefix}：击键中途不报错`)
    assert.equal(
      Object.hasOwn(form.snapshot().answers, question.id),
      false,
      `${prefix}：尚未成为正式答案`,
    )
    assert.ok(form.unsettled().has(question.id), `${prefix}：标记为未结算`)
  }
  form.change(question.id, '12.')
  form.commit(question.id)
  assert.equal(form.snapshot().errors[question.id], 'invalid_answer')
  assert.equal(form.unsettled().has(question.id), false, '结算后错误属于当前输入，不再隐藏')
  // 完整数字继续正常写回原生数字，负评分可以从单独负号继续输入。
  form.change(question.id, '-')
  form.change(question.id, '-3')
  assert.equal(form.snapshot().answers[question.id], -3)
  assert.equal(form.snapshot().errors[question.id], undefined)
})

// 永远补不成合法数字的写法不算输入中，立即交给引擎判错
test('text that can never become a valid number is not treated as input and is reported by the engine immediately', () => {
  const question = numberQuestion({ required: false })
  for (const raw of ['.', '.5', '-.5', '00', '01', '1.e']) {
    const form = new FlowInputs(surveyDocument([question]))
    form.change(question.id, raw)
    assert.equal(form.values()[question.id], raw, `${raw}：界面保留原文`)
    assert.equal(form.snapshot().errors[question.id], 'invalid_answer', raw)
    assert.equal(form.unsettled().size, 0, `${raw}：错误不被当作输入中隐藏`)
  }
})

// 翻页前自动结算过渡前缀，残缺输入给出题目级错误
test('transitional prefixes settle automatically before paging and incomplete input yields question-level errors', () => {
  const question = numberQuestion({ required: false })
  const form = new FlowInputs(surveyDocument([question]))
  form.change(question.id, '12.')
  assert.throws(() => form.next(), logicFailure('invalid_answer', question.id))
  assert.equal(form.snapshot().errors[question.id], 'invalid_answer')

  form.change(question.id, '12.5')
  form.next()
  assert.equal(form.snapshot().outcome, 'complete')
  assert.equal(form.submissionAnswers()[0].value, 12.5)
})

// 切换分支后镜像里的已跳过输入一并清理
test('skipped mirror inputs are cleared after switching branches', () => {
  const document = readFlowDocument('diamond')
  const [choice, number, text, merge] = document.questions
  const [first, second] = choice.options
  const form = new FlowInputs(document)
  form.change(choice.id, first.id)
  form.next()
  form.change(number.id, '2')
  form.previous()
  form.change(choice.id, second.id)
  assert.deepEqual(form.snapshot().cleared, [number.id])
  assert.equal(form.values()[number.id], undefined)

  form.next()
  form.change(text.id, '乙路径')
  form.previous()
  form.change(choice.id, first.id)
  assert.deepEqual(form.snapshot().cleared, [text.id])
  form.next()
  assert.equal(form.values()[text.id], undefined)
  form.change(number.id, '1e20')
  form.next()
  form.change(merge.id, '汇合')
  form.next()
  assert.equal(form.snapshot().outcome, 'complete')
  const answers = form.submissionAnswers()
  assert.equal(answers.find((answer) => answer.question_id === number.id).value, 1e20)
})

// 最终答案按题目字典序导出且数组彼此隔离
test('final answers export in question dictionary order with isolated arrays', () => {
  const document = readFlowDocument('plain')
  const [, multiple, text, , , rating] = document.questions
  const reversed = [multiple.options[1].id, multiple.options[0].id]
  const form = new FlowInputs(document)
  form.change(multiple.id, reversed)
  form.change(text.id, '正文')
  form.change(rating.id, '5')
  assert.deepEqual(form.values()[multiple.id], reversed, '界面镜像保留输入顺序')
  form.next()
  assert.equal(form.snapshot().outcome, 'complete')
  const answers = form.submissionAnswers()
  assert.deepEqual(
    answers.map((answer) => answer.question_id),
    [multiple.id, text.id, rating.id],
  )
  assert.equal(answers[2].value, 5)
  const exported = [...answers[0].value]
  answers[0].value.push('mutated')
  assert.deepEqual(form.submissionAnswers()[0].value, exported, '多选答案数组彼此隔离')
})

// 未配置流程的问卷缺必填时拒绝前进，补全后可提交并退回编辑页
test('survey without configured flow refuses to advance while required answers are missing and can submit after completion', () => {
  const required = textQuestion()
  const optional = numberQuestion({ required: false })
  const form = new FlowInputs(surveyDocument([required, optional]))
  assert.throws(() => form.next(), logicFailure('required_answer', required.id))
  assert.equal(form.snapshot().outcome, null, '校验失败留在原页')

  form.change(required.id, '补全后的回答')
  form.next()
  assert.equal(form.snapshot().outcome, 'complete')
  assert.deepEqual(form.submissionAnswers(), [{ question_id: required.id, value: '补全后的回答' }])

  form.previous()
  assert.equal(form.snapshot().outcome, null, '提交后回到可编辑页')
  assert.equal(form.values()[required.id], '补全后的回答')
})

// 合法暂存进度按真实会话完整回放
test('valid staged progress replays completely against a real session', () => {
  const document = readFlowDocument('diamond')
  const [choice, number, , merge] = document.questions
  const form = new FlowInputs(document)
  const events = [
    { type: 'change', question_id: choice.id, value: choice.options[0].id },
    { type: 'next' },
    { type: 'change', question_id: number.id, value: '2' },
    { type: 'next' },
    { type: 'change', question_id: merge.id, value: '汇合' },
  ]
  const result = replayEvents(form, events, false)
  assert.equal(result.applied, events.length)
  assert.equal(result.total, events.length)
  assert.deepEqual(result.events, events)
  assert.equal(form.snapshot().outcome, null, '回放不替用户确认终点')
  assert.equal(form.values()[merge.id], '汇合')
})

// 回放在首个不可应用事件处停止并保留成功前缀
test('replay stops at the first non-applicable event and keeps the successful prefix', () => {
  const document = readFlowDocument('diamond')
  const [choice, number, skipped] = document.questions
  const form = new FlowInputs(document)
  const result = replayEvents(
    form,
    [
      { type: 'change', question_id: choice.id, value: choice.options[0].id },
      { type: 'next' },
      { type: 'change', question_id: number.id, value: '2' },
      { type: 'change', question_id: skipped.id, value: '被分支跳过' },
      { type: 'next' },
    ],
    false,
  )
  assert.equal(result.applied, 3, '跳过页的改答不能算成功')
  assert.equal(result.total, 5)
  assert.deepEqual(
    result.events.map((event) => event.type),
    ['change', 'next', 'change'],
  )
  assert.equal(form.values()[skipped.id], undefined)
})

// 过渡数字前缀只接受当前页的题目
test('transitional numeric prefixes are accepted only for questions on the current page', () => {
  const document = readFlowDocument('diamond')
  const [choice, number] = document.questions
  const future = new FlowInputs(document)
  const rejected = replayEvents(
    future,
    [
      { type: 'change', question_id: choice.id, value: choice.options[0].id },
      { type: 'change', question_id: number.id, value: '-' },
    ],
    false,
  )
  assert.ok(
    future.snapshot().visible.includes(number.id),
    '分支已解析时后续页题目仍可能出现在投影里',
  )
  assert.equal(rejected.applied, 1, '尚未到达的数字题不能借过渡前缀早退绕过引擎')
  assert.equal(future.values()[number.id], undefined)
  assert.equal(future.unsettled().size, 0)

  const current = new FlowInputs(document)
  const accepted = replayEvents(
    current,
    [
      { type: 'change', question_id: choice.id, value: choice.options[0].id },
      { type: 'next' },
      { type: 'change', question_id: number.id, value: '-' },
    ],
    false,
  )
  assert.equal(accepted.applied, 3, '合法当前页的负号仍作为过渡输入恢复')
  assert.equal(current.values()[number.id], '-')
  assert.equal(current.unsettled().has(number.id), true)
})

// 首个事件不可应用时 applied 为 0 且不改变会话
test('applied is zero and the session is unchanged when the first event is not applicable', () => {
  const document = readFlowDocument('diamond')
  const form = new FlowInputs(document)
  const before = form.snapshot()
  const result = replayEvents(
    form,
    [
      { type: 'next' },
      {
        type: 'change',
        question_id: document.questions[0].id,
        value: document.questions[0].options[0].id,
      },
    ],
    false,
  )
  assert.equal(result.applied, 0, '必填未答的导航失败不算回放')
  assert.equal(result.total, 2)
  assert.deepEqual(result.events, [])
  assert.deepEqual(form.snapshot(), before, '失败事件不修改会话')

  const malformed = replayEvents(
    new FlowInputs(document),
    [{ type: 'change', question_id: document.questions[0].id, value: ['not', 'a', 1] }],
    false,
  )
  assert.equal(malformed.applied, 0, '数组里混入非字符串时拒绝整个值')
})

// 普通问卷只接受改答，非法导航与损坏事件不计数
test('plain surveys accept only answer changes and do not count invalid navigation or corrupted events', () => {
  const document = readFlowDocument('plain')
  const text = document.questions[2].id
  const form = new FlowInputs(document)
  const result = replayEvents(
    form,
    [
      { type: 'change', question_id: text, value: '保留' },
      { type: 'next' },
      { type: 'change', question_id: text, value: '丢弃' },
    ],
    true,
  )
  assert.equal(result.applied, 1)
  assert.equal(result.total, 3)
  assert.equal(form.values()[text], '保留', '失败后的事件不再应用')

  const broken = new FlowInputs(readFlowDocument('plain'))
  const damaged = replayEvents(
    broken,
    [
      { type: 'change', question_id: text, value: '有效' },
      { type: 'change', question_id: text },
      { type: 'change', question_id: text, value: { nested: true } },
    ],
    true,
  )
  assert.equal(damaged.applied, 1, '形状无效的事件立即停止')
  assert.deepEqual(damaged.events, [{ type: 'change', question_id: text, value: '有效' }])
})

// 无答案但成功回放与领域标错的有效输入都算已回放
test('successful answerless replay and valid input with domain errors both count as replayed', () => {
  const number = numberQuestion({ required: false })
  const form = new FlowInputs(surveyDocument([number]))
  const transient = replayEvents(
    form,
    [{ type: 'change', question_id: number.id, value: '12.' }],
    true,
  )
  assert.equal(transient.applied, 1)
  assert.equal(form.unsettled().has(number.id), true)
  assert.deepEqual(form.snapshot().answers, {}, '过渡前缀不产生正式答案')

  const short = textQuestion({ max_length: 3 })
  const wrong = new FlowInputs(surveyDocument([short]))
  const marked = replayEvents(
    wrong,
    [{ type: 'change', question_id: short.id, value: '四个字符' }],
    true,
  )
  assert.equal(marked.applied, 1, '领域标错不是事件形状损坏')
  assert.equal(wrong.snapshot().errors[short.id], 'invalid_answer')
})

// 快照为题级限制给出可直接展示的修正文案
test('snapshots provide displayable correction text for question-level restrictions', () => {
  const text = textQuestion({ max_length: 3 })
  const number = numberQuestion({ min: 1, max: 5 })
  const form = new FlowInputs(surveyDocument([text, number]))
  form.change(text.id, '四个字符')
  assert.equal(form.snapshot().errors[text.id], 'invalid_answer')
  const textMessage = form.snapshot().error_messages[text.id]
  assert.match(textMessage, /3/, '超长文案带上真实上限')
  form.change(number.id, '6')
  assert.equal(form.snapshot().errors[number.id], 'invalid_answer')
  assert.match(form.snapshot().error_messages[number.id], /范围|介于|之间|1|5/)
})

// 动态插值随前置改答实时更新题干、说明与终点结束语
test('dynamic piping updates rendered titles, descriptions and end messages as earlier answers change', () => {
  const choice = singleChoiceQuestion({
    title: '你最常使用的校园设施',
    options: [
      { id: '00000000-0000-4000-8000-000000000101', label: '主图书馆' },
      { id: '00000000-0000-4000-8000-000000000102', label: '体育馆' },
    ],
  })
  const followUp = textQuestion({
    required: false,
    title: '请评价{{ q1 | "所选场所" }}的开放时长',
    description: '你选择了{{ q1 | "未选" }}，欢迎补充具体建议（转义示例 \\{{原样}}）。',
  })
  const document = surveyDocument([choice, followUp], {
    thank_you: '感谢反馈，已记录你对{{ q1 | "校园设施" }}的建议。',
  })
  const form = new FlowInputs(document)

  assert.equal(
    form.snapshot().rendered_titles[followUp.id],
    '请评价所选场所的开放时长',
    '未答前展示兜底文案',
  )
  assert.equal(
    form.snapshot().rendered_descriptions[followUp.id],
    '你选择了未选，欢迎补充具体建议（转义示例 {{原样}}）。',
    '说明插值支持兜底与字面转义',
  )

  form.change(choice.id, choice.options[0].id)
  assert.equal(form.snapshot().rendered_titles[followUp.id], '请评价主图书馆的开放时长')
  assert.equal(
    form.snapshot().rendered_descriptions[followUp.id],
    '你选择了主图书馆，欢迎补充具体建议（转义示例 {{原样}}）。',
  )

  form.change(choice.id, choice.options[1].id)
  assert.equal(form.snapshot().rendered_titles[followUp.id], '请评价体育馆的开放时长')

  form.next()
  assert.equal(form.snapshot().outcome, 'complete')
  assert.equal(
    form.snapshot().rendered_end_message,
    '感谢反馈，已记录你对体育馆的建议。',
    '抵达终点后插值渲染结束语',
  )
})

// 填答耗时裁剪、草稿恢复解析与冻结载荷校验严格守住合法区间
test('fill duration clamping, draft parsing and frozen pending validation enforce valid bounds', () => {
  assert.equal(clampDurationMs(-100), 0)
  assert.equal(clampDurationMs(Number.NaN), 0)
  assert.equal(clampDurationMs(Number.POSITIVE_INFINITY), 0)
  assert.equal(clampDurationMs(1234.6), 1235)
  assert.equal(clampDurationMs(MAX_DURATION_MS + 9999), MAX_DURATION_MS)

  assert.equal(parseStoredDurationMs(undefined), 0)
  assert.equal(parseStoredDurationMs('12000'), 0)
  assert.equal(parseStoredDurationMs(-5), 0)
  assert.equal(parseStoredDurationMs(4520.2), 4520)
  assert.equal(parseStoredDurationMs(MAX_DURATION_MS * 2), MAX_DURATION_MS)

  assert.equal(isValidDurationMs(0), true)
  assert.equal(isValidDurationMs(MAX_DURATION_MS), true)
  assert.equal(isValidDurationMs(-1), false)
  assert.equal(isValidDurationMs(12.5), false)
  assert.equal(isValidDurationMs(MAX_DURATION_MS + 1), false)

  const base = {
    version_id: '00000000-0000-4000-8000-000000000002',
    idempotency_key: '00000000-0000-4000-8000-000000000003',
    answers: [],
  }
  const withDuration = { ...base, duration_ms: 18500 }
  assert.deepEqual(
    freezePending(withDuration, ANONYMOUS_SCOPE),
    { scope: ANONYMOUS_SCOPE, payload: withDuration },
    '合法整数毫秒耗时随未决载荷原样冻结',
  )
  assert.deepEqual(freezePending({ ...base, duration_ms: null }, ANONYMOUS_SCOPE), {
    scope: ANONYMOUS_SCOPE,
    payload: { ...base, duration_ms: null },
  })
  for (const invalidDuration of [-1, 1.5, MAX_DURATION_MS + 1, '18500', Number.NaN]) {
    assert.equal(
      freezePending({ ...base, duration_ms: invalidDuration }, ANONYMOUS_SCOPE),
      null,
      `非法耗时 ${String(invalidDuration)} 必须拒绝恢复`,
    )
  }
})

// 矩阵量表题必填全行校验、选填部分行、克隆隔离与本地进度回放
test('matrix_single enforces full rows when required, allows partial when optional, and replays safely', () => {
  const requiredMatrix = newQuestion('matrix_single')
  requiredMatrix.title = '必填课程评教'
  const optionalMatrix = newQuestion('matrix_single')
  optionalMatrix.title = '选填补充评价'
  optionalMatrix.required = false

  const form = new FlowInputs(surveyDocument([requiredMatrix, optionalMatrix]))
  // 必填矩阵漏选行应拦截前进并报告 required_answer
  const partial = { [requiredMatrix.rows[0].id]: requiredMatrix.columns[4].id }
  form.change(requiredMatrix.id, partial)
  assert.equal(form.snapshot().errors[requiredMatrix.id], 'required_answer')
  assert.throws(() => form.next(), logicFailure('required_answer', requiredMatrix.id))

  // 补齐必填矩阵所有行，并为选填矩阵仅选 1 行
  const full = Object.fromEntries(
    requiredMatrix.rows.map((row, idx) => [row.id, requiredMatrix.columns[idx].id]),
  )
  const optionalPartial = { [optionalMatrix.rows[1].id]: optionalMatrix.columns[3].id }
  form.change(requiredMatrix.id, full)
  form.change(optionalMatrix.id, optionalPartial)
  assert.equal(form.snapshot().errors[requiredMatrix.id], undefined)
  assert.equal(form.snapshot().errors[optionalMatrix.id], undefined)

  form.next()
  assert.equal(form.snapshot().outcome, 'complete')
  const exported = form.submissionAnswers()
  const exportedRequired = exported.find((item) => item.question_id === requiredMatrix.id)
  assert.deepEqual(exportedRequired.value, full)
  // 导出对象与内部快照隔离
  exportedRequired.value[requiredMatrix.rows[0].id] = 'mutated'
  assert.deepEqual(
    form.submissionAnswers().find((item) => item.question_id === requiredMatrix.id).value,
    full,
  )

  // 回放合法矩阵进度与拦截含非字符串值的损坏矩阵事件
  const replayedForm = new FlowInputs(surveyDocument([requiredMatrix, optionalMatrix]))
  const ok = replayEvents(
    replayedForm,
    [
      { type: 'change', question_id: requiredMatrix.id, value: full },
      {
        type: 'change',
        question_id: optionalMatrix.id,
        value: { [optionalMatrix.rows[0].id]: 123 },
      },
    ],
    true,
  )
  assert.equal(ok.applied, 1)
  assert.deepEqual(replayedForm.values()[requiredMatrix.id], full)
})
