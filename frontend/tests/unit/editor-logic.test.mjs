//! 编辑期诊断：结构前置检查先于编译器，编译错误仍映射到可聚焦的编辑器目标。
import assert from 'node:assert/strict'
import test from 'node:test'
import {
  documentDiagnostic,
  flowErrorNodeIds,
  logicDiagnostic,
  pipingCandidates,
} from '../../src/editor-logic.ts'
import { surveyDocument, textQuestion } from '../helpers/documents.mjs'
import { readFlowDocument } from '../helpers/fixtures.mjs'

/** @typedef {import('../../src/editor-logic.ts').LogicDiagnostic} LogicDiagnostic */
/** @typedef {import('../../src/types.ts').SurveyDocument & { logic: import('../../src/types.ts').DocumentLogic & { flow: import('../../src/types.ts').FlowDefinition } }} FlowFixtureDocument */
/** @typedef {{ name: string; mutate: (document: FlowFixtureDocument) => { target: string; path: string } }} StructuralCase */

/** @returns {FlowFixtureDocument} */
function document() {
  return readFlowDocument('diamond')
}

/**
 * 诊断只需定位到可聚焦目标；文案本身由领域错误测试覆盖，这里不逐字镜像。
 * @type {(diagnostic: LogicDiagnostic | null) => { target: string; path: string }}
 */
const focusOf = (diagnostic) => {
  if (!diagnostic) throw new Error('缺少诊断')
  return { target: diagnostic.target, path: diagnostic.path }
}

// 无流程规则与合法流程都不产生诊断
test('rule-free and valid flows produce no diagnostics', () => {
  assert.equal(
    logicDiagnostic({ dsl_version: 1, semantics_version: 1, variables: [], rules: [] }, []),
    null,
  )
  const valid = document()
  assert.equal(logicDiagnostic(valid.logic, valid.questions), null)
})

// 结构错误返回题目归属、节点或整体流程的精确目标
test('structural errors report precise targets for question ownership, nodes, or the whole flow', () => {
  /** @type {StructuralCase[]} */
  const cases = [
    {
      name: '入口不是第一个页面',
      mutate: (document) => {
        document.logic.flow.entry = document.logic.flow.nodes[2].id
        return {
          target: `logic-node-${document.logic.flow.nodes[0].id}`,
          path: '$.logic.flow.nodes[0]',
        }
      },
    },
    {
      name: '页面没有题目',
      mutate: (document) => {
        document.logic.flow.nodes[0].question_ids = []
        return {
          target: `logic-node-${document.logic.flow.nodes[0].id}`,
          path: '$.logic.flow.nodes[0]',
        }
      },
    },
    {
      name: '页面包含已删除题目',
      mutate: (document) => {
        const node = document.logic.flow.nodes[3]
        node.question_ids.push('00000000-0000-4000-8000-000000009999')
        return {
          target: `logic-node-${node.id}`,
          path: '$.logic.flow.nodes[3]',
        }
      },
    },
    {
      // 指向前方节点、指向自身与指向不存在的节点命中同一守卫，保留一个代表。
      name: '出口指向非后续节点',
      mutate: (document) => {
        const node = document.logic.flow.nodes[2]
        node.next = node.id
        return {
          target: `logic-node-${node.id}`,
          path: '$.logic.flow.nodes[2]',
        }
      },
    },
    {
      name: '存在不可达节点',
      mutate: (document) => {
        const flow = document.logic.flow
        flow.nodes[1].otherwise = flow.nodes[2].id
        return {
          target: `logic-node-${flow.nodes[3].id}`,
          path: '$.logic.flow.nodes[3]',
        }
      },
    },
    {
      name: '页面题目归属顺序与问卷题目列表不一致',
      mutate: (document) => {
        const flow = document.logic.flow
        const left = flow.nodes[3].question_ids
        flow.nodes[3].question_ids = flow.nodes[4].question_ids
        flow.nodes[4].question_ids = left
        return {
          target: 'logic-membership',
          path: '$.logic.flow',
        }
      },
    },
  ]
  for (const item of cases) {
    const current = document()
    const expected = item.mutate(current)
    const diagnostic = logicDiagnostic(current.logic, current.questions)
    assert.deepEqual(focusOf(diagnostic), expected, item.name)
    assert.ok(
      typeof diagnostic.message === 'string' && diagnostic.message.length > 0,
      `${item.name} 必须给出可读文案`,
    )
  }
})

// 编译错误按路径映射到变量、规则、节点、题目或编辑器兜底
test('compile errors map paths to variables, rules, nodes, questions, or the editor fallback', () => {
  const variable = document()
  const variableId = variable.logic.variables[0].id
  variable.logic.variables[0].expression = {
    op: 'answer',
    question_id: '00000000-0000-4000-8000-000000009999',
  }
  assert.deepEqual(focusOf(logicDiagnostic(variable.logic, variable.questions)), {
    target: `logic-variable-${variableId}`,
    path: '$.logic.variables[0].expression',
  })

  const rule = document()
  rule.logic.rules[0].validate = {
    op: 'answer',
    question_id: rule.questions[1].id,
  }
  assert.deepEqual(focusOf(logicDiagnostic(rule.logic, rule.questions)), {
    target: 'logic-rule-0',
    path: '$.logic.rules[0].validate',
  })

  const node = document()
  node.logic.flow.nodes[1].branches[0].when.option_id = '00000000-0000-4000-8000-000000009999'
  assert.deepEqual(focusOf(logicDiagnostic(node.logic, node.questions)), {
    target: `logic-node-${node.logic.flow.nodes[1].id}`,
    path: '$.logic.flow.nodes[1].branches[0].when',
  })

  const question = document()
  question.questions[1].id = question.questions[0].id
  question.logic.flow.nodes[2].question_ids = [question.questions[0].id]
  assert.deepEqual(focusOf(logicDiagnostic(question.logic, question.questions)), {
    target: `question-${question.questions[0].id}`,
    path: '$.questions',
  })

  const fallback = document()
  fallback.logic.dsl_version = 2
  assert.deepEqual(focusOf(logicDiagnostic(fallback.logic, fallback.questions)), {
    target: 'logic-editor',
    path: '$',
  })
})

// 非领域异常原样重抛
test('non-domain exceptions are rethrown unchanged', () => {
  /** @type {import('../../src/types.ts').DocumentLogic & { self?: unknown }} */
  const logic = { dsl_version: 1, semantics_version: 1, variables: [], rules: [] }
  logic.self = logic
  assert.throws(() => logicDiagnostic(logic, []), TypeError)
})

// Piping 编译错误生成精准中文诊断与跳转定位（含无 logic 普通问卷与分支合流场景）
test('piping compilation errors report precise Chinese diagnostics and focus targets', () => {
  // 1. 题干语法错误（无 logic 普通问卷）
  const plain = surveyDocument([
    textQuestion({ id: '00000000-0000-4000-8000-000000000011', title: '姓名' }),
    textQuestion({
      id: '00000000-0000-4000-8000-000000000012',
      title: '你好，{{ q1 | }}',
    }),
  ])
  const syntaxDiag = documentDiagnostic(plain)
  assert.ok(syntaxDiag)
  assert.equal(syntaxDiag.target, 'question-00000000-0000-4000-8000-000000000012')
  assert.equal(syntaxDiag.path, '$.questions[1].title')
  assert.equal(syntaxDiag.workspace, 'questions')
  assert.match(syntaxDiag.message, /题目标题.*语法无效/)

  // 2. 题目补充说明前向引用错误
  const forward = surveyDocument([
    textQuestion({
      id: '00000000-0000-4000-8000-000000000011',
      title: '第一题',
      description: '不可引用后题 {{ q2 }}',
    }),
    textQuestion({ id: '00000000-0000-4000-8000-000000000012', title: '第二题' }),
  ])
  const forwardDiag = documentDiagnostic(forward)
  assert.ok(forwardDiag)
  assert.equal(forwardDiag.target, 'question-00000000-0000-4000-8000-000000000011')
  assert.equal(forwardDiag.path, '$.questions[0].description')
  assert.match(forwardDiag.message, /题目补充说明.*不能引用当前题目或后续题目/)

  // 3. 菱形合流页未带兜底的跨分支引用触发 UnavailableDependency
  const mergeDoc = document()
  mergeDoc.questions[3].title = '合流页引用左支 {{ q2 }}'
  const unavailableDiag = documentDiagnostic(mergeDoc)
  assert.ok(unavailableDiag)
  assert.equal(unavailableDiag.target, `question-${mergeDoc.questions[3].id}`)
  assert.equal(unavailableDiag.path, '$.questions[3].title')
  assert.match(unavailableDiag.message, /题目标题.*分支绕过.*兜底/)

  // 补充兜底后应通过编译
  mergeDoc.questions[3].title = '合流页引用左支 {{ q2 | "未填写" }}'
  assert.equal(documentDiagnostic(mergeDoc), null)

  // 4. 结束节点自定义文案触发 UnavailableDependency 定位到该流程节点并供 DAG 标红
  const endDoc = document()
  const endNode = endDoc.logic.flow.nodes[5]
  endNode.message = '感谢反馈，你的左支分值为 {{ q2 }}'
  const endDiag = documentDiagnostic(endDoc)
  assert.ok(endDiag)
  assert.equal(endDiag.target, `logic-node-${endNode.id}`)
  assert.equal(endDiag.nodeId, endNode.id)
  assert.equal(endDiag.path, '$.logic.flow.nodes[5].message')
  assert.equal(endDiag.workspace, 'logic')
  assert.match(endDiag.message, /结束节点文案.*分支绕过/)

  const errNodes = flowErrorNodeIds(
    endDoc.logic.flow,
    endDoc.questions,
    endDoc.logic.variables,
    endDoc.logic,
  )
  assert.ok(errNodes.has(endNode.id))

  // 5. 问卷级 thank_you 插值错误定位到 survey-thank-you
  const thankYouDoc = document()
  thankYouDoc.thank_you = '感谢提交，左支分值 {{ q2 }}'
  const thankYouDiag = documentDiagnostic(thankYouDoc)
  assert.ok(thankYouDiag)
  assert.equal(thankYouDiag.target, 'survey-thank-you')
  assert.equal(thankYouDiag.path, '$.thank_you')
  assert.equal(thankYouDiag.workspace, 'questions')
  assert.match(thankYouDiag.message, /提交结束语.*分支绕过/)
})

// pipingCandidates 仅列严格前置项，并在跨分支时自动生成带兜底的插值片段
test('pipingCandidates lists only strictly preceding items and adds fallback across non-dominating branches', () => {
  const diamond = document()
  const [q1, q2, q3, q4] = diamond.questions
  diamond.logic.aliases = { [q1.id]: 'campus_role' }

  // 第 1 题无前置题目，且依赖 q1 的变量 v1 被过滤；无题目依赖的常量变量 v2 允许引用
  const forQ1 = pipingCandidates(diamond, { kind: 'question', questionId: q1.id })
  assert.deepEqual(
    forQ1.filter((item) => item.category === 'question'),
    [],
  )
  assert.equal(
    forQ1.some((item) => item.id === diamond.logic.variables[0].id),
    false,
    '依赖第 1 题自身的变量不得出现在第 1 题候选中',
  )

  // 第 2 题仅可引用 q1（且在入口必经页上，不需要兜底）
  const forQ2 = pipingCandidates(diamond, { kind: 'question', questionId: q2.id })
  const q2QuestionItems = forQ2.filter((item) => item.category === 'question')
  assert.equal(q2QuestionItems.length, 1)
  assert.equal(q2QuestionItems[0].alias, 'campus_role')
  assert.equal(q2QuestionItems[0].needsFallback, false)
  assert.equal(q2QuestionItems[0].snippet, '{{campus_role}}')

  // 合流页 q4：q1 在支配页（无兜底），q2 与 q3 在互斥分支页（自动兜底）
  const forQ4 = pipingCandidates(diamond, { kind: 'question', questionId: q4.id })
  const byId = new Map(forQ4.map((item) => [item.id, item]))
  assert.equal(byId.get(q1.id).needsFallback, false)
  assert.equal(byId.get(q1.id).snippet, '{{campus_role}}')
  assert.equal(byId.get(q2.id).needsFallback, true)
  assert.equal(byId.get(q2.id).snippet, '{{q2 | "未填写"}}')
  assert.equal(byId.get(q3.id).needsFallback, true)
  assert.equal(byId.get(q3.id).snippet, '{{q3 | "未填写"}}')
  assert.equal(byId.has(q4.id), false, '不得列出题目自身')

  // 结束语 thank_you 可引用所有题目，其中分支题带兜底、合流页题 q4 在必经链上无需兜底
  const forThankYou = pipingCandidates(diamond, { kind: 'thank_you' })
  const tyMap = new Map(forThankYou.map((item) => [item.id, item]))
  assert.equal(tyMap.get(q1.id).needsFallback, false)
  assert.equal(tyMap.get(q2.id).needsFallback, true)
  assert.equal(tyMap.get(q4.id).needsFallback, false)
})

// pipingCandidates 为前置矩阵题暴露子行别名 q{n}_r{m} 且不直接暴露矩阵整题
test('pipingCandidates exposes matrix sub-row aliases and respects custom aliases', () => {
  const matrix = {
    id: '00000000-0000-4000-8000-000000000051',
    title: '课堂体验',
    required: true,
    type: 'matrix_single',
    rows: [
      { id: '00000000-0000-4000-8000-000000000501', label: '教学准备' },
      { id: '00000000-0000-4000-8000-000000000502', label: '作业反馈' },
    ],
    columns: [
      { id: '00000000-0000-4000-8000-000000000601', label: '一般', score: 3 },
      { id: '00000000-0000-4000-8000-000000000602', label: '满意', score: 5 },
    ],
  }
  const follow = textQuestion({ id: '00000000-0000-4000-8000-000000000052', title: '补充说明' })
  const doc = surveyDocument([matrix, follow], {
    logic: {
      dsl_version: 1,
      semantics_version: 1,
      variables: [],
      rules: [],
      aliases: { [matrix.rows[1].id]: 'homework_eval' },
    },
  })
  const candidates = pipingCandidates(doc, { kind: 'question', questionId: follow.id })
  assert.equal(
    candidates.some((item) => item.id === matrix.id),
    false,
    '不得直接暴露矩阵整题作为插值目标',
  )
  assert.deepEqual(
    candidates.map((item) => ({
      id: item.id,
      category: item.category,
      alias: item.alias,
      snippet: item.snippet,
    })),
    [
      {
        id: matrix.rows[0].id,
        category: 'row',
        alias: 'q1_r1',
        snippet: '{{q1_r1}}',
      },
      {
        id: matrix.rows[1].id,
        category: 'row',
        alias: 'homework_eval',
        snippet: '{{homework_eval}}',
      },
    ],
  )
})
