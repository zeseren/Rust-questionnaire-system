//! 编纂闭环：校园模板、拓扑插入、矩阵与规则复制、文本往返后仍可实际填写。
import assert from 'node:assert/strict'
import test from 'node:test'
import { conditionExpression } from '../../src/condition-builder.ts'
import { duplicateQuestion } from '../../src/documents.ts'
import { documentDiagnostic } from '../../src/editor-logic.ts'
import { FlowInputs } from '../../src/flow-inputs.ts'
import { insertFlowNode } from '../../src/flow-tools.ts'
import { createSurveyTemplate } from '../../src/survey-templates.ts'
import { formatLogicText, parseLogicText } from '../../src/wasm/index.ts'

// 从学术实证模板到可填写问卷的完整编纂闭环（含矩阵题复制与 DSL 往返）
test('full authoring loop from template to fillable survey', () => {
  const document = createSurveyTemplate('academic_research')
  const [consent, depth, heavyRating, , scale, grade] = document.questions
  const flow = document.logic.flow
  const pageOf = (question) =>
    document.logic.flow.nodes.find(
      (node) => node.type === 'page' && node.question_ids.includes(question.id),
    )

  // 为汇合页矩阵题配置显隐条件；文本往返必须保留这条规则。
  document.logic.rules.push({
    question_id: scale.id,
    visible_if: conditionExpression({ questionId: consent.id, operator: 'answered', value: '' }),
  })

  // 复制矩阵题连同自身规则，新矩阵题先落在同一汇合页。
  const copied = duplicateQuestion(scale, document)
  const join = pageOf(scale)
  assert.deepEqual(join.question_ids, [scale.id, copied.id, grade.id])
  const copiedRule = document.logic.rules.filter((rule) => rule.question_id === copied.id)
  assert.equal(copiedRule.length, 1)
  assert.deepEqual(copiedRule[0].visible_if, { op: 'answered', question_id: consent.id })

  // 在汇合页后插入新页面，把复制矩阵题与年级题移入新页面。
  const pageId = insertFlowNode(flow, flow.nodes.indexOf(join), 'page')
  const inserted = flow.nodes.find((node) => node.id === pageId)
  assert.ok(inserted)
  join.question_ids = [scale.id]
  inserted.question_ids = [copied.id, grade.id]

  const restored = parseLogicText(
    formatLogicText(document.logic, document.questions),
    document.questions,
  )
  document.logic = restored
  assert.equal(documentDiagnostic(document), null)

  // 编纂后的问卷仍可实际填写：高频用户分支汇合到矩阵量表页与新页面。
  const form = new FlowInputs(document)
  assert.deepEqual(form.snapshot().visible, [consent.id])
  form.change(consent.id, consent.options[0].id)
  assert.deepEqual(form.snapshot().visible, [consent.id, depth.id])
  form.change(depth.id, depth.options[0].id)
  form.next()
  assert.equal(form.snapshot().current_node, pageOf(heavyRating).id)
  form.change(heavyRating.id, '4')
  form.next()
  assert.equal(form.snapshot().current_node, pageOf(scale).id)
  assert.ok(form.snapshot().visible.includes(scale.id))
  const scaleAnswer = Object.fromEntries(scale.rows.map((row) => [row.id, scale.columns[3].id]))
  form.change(scale.id, scaleAnswer)
  form.next()
  assert.equal(form.snapshot().current_node, pageOf(copied).id)
  const copiedAnswer = Object.fromEntries(copied.rows.map((row) => [row.id, copied.columns[4].id]))
  form.change(copied.id, copiedAnswer)
  form.change(grade.id, grade.options[1].id)
  form.next()
  assert.equal(form.snapshot().outcome, 'complete')

  const values = Object.fromEntries(
    form.submissionAnswers().map((answer) => [answer.question_id, answer.value]),
  )
  assert.deepEqual(values, {
    [consent.id]: consent.options[0].id,
    [depth.id]: depth.options[0].id,
    [heavyRating.id]: 4,
    [scale.id]: scaleAnswer,
    [copied.id]: copiedAnswer,
    [grade.id]: grade.options[1].id,
  })
})
