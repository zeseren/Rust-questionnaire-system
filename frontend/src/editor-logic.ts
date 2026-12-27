//! 编辑期诊断与动态插值辅助：接入 `compileDocument` 统一检查结构、规则与 Piping，
//! 并为题目、结束节点和问卷结束语计算严格前置且识别跨分支兜底的插值候选。
import { compileDocument, pipingCanBeEmpty } from './wasm/index.ts'
import { LogicError } from './logic.ts'
import { questionLabel } from './flow-tools.ts'
import type {
  ComputedVariable,
  DocumentLogic,
  FlowDefinition,
  Question,
  SurveyDocument,
} from './types.ts'

export interface LogicDiagnostic {
  message: string
  target: string
  path: string
  /** 若错误落在流程节点上，携带该节点 ID 供 DAG 流程图标红。 */
  nodeId?: string
  /** 错误所在编辑工作区，便于跨工作区一键定位。 */
  workspace?: 'questions' | 'logic'
}

export interface PipingCandidate {
  readonly id: string
  readonly category: 'question' | 'row' | 'variable'
  readonly alias: string
  readonly label: string
  /** 处于非必经分支（未支配目标位置）时为 true，自动插入带兜底模板。 */
  readonly needsFallback: boolean
  /** 建议插入的完整插值片段，如 `{{q1}}`、`{{q1_r1}}` 或 `{{q2 | "未填写"}}`。 */
  readonly snippet: string
}

export type PipingContext =
  | { readonly kind: 'question'; readonly questionId: string }
  | { readonly kind: 'end'; readonly nodeId: string }
  | { readonly kind: 'thank_you' }

/** 用于 `EditorView` 向深层编辑器子组件共享完整草稿只读引用的注入键（零 Vue 依赖）。 */
export const editorDraftKey = Symbol('editor-draft')

/** 收集结构前置检查命中的所有异常流程节点 ID，以及首个结构诊断。 */
function inspectFlowStructure(
  flow: FlowDefinition,
  questions: readonly Question[],
): { first: LogicDiagnostic | null; errorNodeIds: Set<string> } {
  const errorNodeIds = new Set<string>()
  let first: LogicDiagnostic | null = null
  const incoming = new Set<string>()
  const membership: string[] = []

  const record = (nodeId: string | undefined, diagnostic: LogicDiagnostic) => {
    if (nodeId) errorNodeIds.add(nodeId)
    if (!first) first = diagnostic
  }

  for (const [index, node] of flow.nodes.entries()) {
    const path = `$.logic.flow.nodes[${index}]`
    const fail = (message: string): LogicDiagnostic => ({
      message,
      target: `logic-node-${node.id}`,
      path,
      nodeId: node.id,
      workspace: 'logic',
    })
    if (index === 0 && (node.type !== 'page' || node.id !== flow.entry)) {
      record(node.id, fail('入口必须是第一个页面。'))
    }
    if (node.type === 'page') {
      if (!node.question_ids.length) {
        record(node.id, fail('页面至少需要一道题，请分配题目或删除空页。'))
      }
      membership.push(...node.question_ids)
      if (node.question_ids.some((id) => !questions.some((q) => q.id === id))) {
        record(node.id, fail('页面包含已删除题目，请移除失效归属。'))
      }
    }
    const targets =
      node.type === 'page'
        ? [node.next]
        : node.type === 'branch'
          ? [...node.branches.map((b) => b.target), node.otherwise]
          : []
    if (targets.some((id) => !flow.nodes.slice(index + 1).some((n) => n.id === id))) {
      record(node.id, fail('出口必须指向后续存在的节点，请修正跳转。'))
    }
    targets.forEach((id) => incoming.add(id))
    if (index > 0 && !incoming.has(node.id)) {
      record(node.id, fail('没有前置节点指向这里，请配置进入路径或删除节点。'))
    }
  }

  if (
    !first &&
    (membership.length !== questions.length || membership.some((id, i) => id !== questions[i]?.id))
  ) {
    first = {
      message: '每题须归属一个页面，页面顺序必须与题目顺序一致。请调整题目归属或题目顺序。',
      target: 'logic-membership',
      path: '$.logic.flow',
      workspace: 'logic',
    }
  }

  return { first, errorNodeIds }
}

/** 识别动态插值编译错误路径，并生成精准的中文诊断文案。 */
function formatPipingMessage(reason: LogicError): string | null {
  let location: string | null = null
  if (/^\$\.questions\[\d+\]\.title$/.test(reason.path)) location = '题目标题'
  else if (/^\$\.questions\[\d+\]\.description$/.test(reason.path)) location = '题目补充说明'
  else if (/^\$\.logic\.flow\.nodes\[\d+\]\.message$/.test(reason.path)) location = '结束节点文案'
  else if (reason.path === '$.thank_you') location = '提交结束语'
  if (!location || reason.code === 'limit_exceeded' || reason.message.includes('U+0000'))
    return null

  switch (reason.code) {
    case 'invalid_syntax':
      return `${location}中的动态插值语法无效，请检查 {{ 别名 }} 或 {{ 别名 | "默认文案" }} 格式。`
    case 'invalid_reference':
      return `${location}引用了未知或不可插值的别名（仅支持前置题目、矩阵子行与计算变量别名）。`
    case 'forward_reference':
      return `${location}不能引用当前题目或后续题目，仅允许引用严格在前的题目或变量。`
    case 'unavailable_dependency':
      return `${location}引用的前置答案可能被分支绕过，请补充兜底文案（例如 {{ alias | "未填写" }}）。`
    default:
      return `${location}的动态插值无效：${reason.message}`
  }
}

/** 将 `compileDocument` 抛出的 `LogicError` 映射为精确的可聚焦诊断目标。 */
function mapCompileError(
  reason: LogicError,
  questions: readonly Question[],
  logic: DocumentLogic | null | undefined,
): LogicDiagnostic {
  const flow = logic?.flow ?? null
  const pipingMessage = formatPipingMessage(reason)
  const message = pipingMessage ?? reason.message

  if (reason.path === '$.thank_you') {
    return {
      message,
      target: 'survey-thank-you',
      path: reason.path,
      workspace: 'questions',
    }
  }

  if (['$.title', '$.description', '$.purpose'].includes(reason.path)) {
    return {
      message,
      target: `survey-${reason.path.slice(2)}`,
      path: reason.path,
      workspace: 'questions',
    }
  }
  if (reason.path === '$.questions' && !reason.question_id) {
    return { message, target: 'question-design', path: reason.path, workspace: 'questions' }
  }

  const questionPiping = /^\$\.questions\[(\d+)\]\.(title|description)$/.exec(reason.path)
  if (questionPiping) {
    const questionId = reason.question_id ?? questions[Number(questionPiping[1])]?.id
    return {
      message,
      target: questionId ? `question-${questionId}` : 'question-design',
      path: reason.path,
      workspace: 'questions',
    }
  }

  const variable = /variables\[(\d+)\]/.exec(reason.path)
  if (variable) {
    return {
      message,
      target: `logic-variable-${logic?.variables[Number(variable[1])]?.id}`,
      path: reason.path,
      workspace: 'logic',
    }
  }

  const rule = /rules\[(\d+)\]/.exec(reason.path)
  if (rule) {
    return {
      message,
      target: `logic-rule-${Number(rule[1])}`,
      path: reason.path,
      workspace: 'logic',
    }
  }

  const node = /nodes\[(\d+)\]/.exec(reason.path)
  if (node) {
    const nodeId = flow?.nodes[Number(node[1])]?.id
    return {
      message,
      target: `logic-node-${nodeId}`,
      path: reason.path,
      nodeId,
      workspace: 'logic',
    }
  }

  if (reason.question_id) {
    return {
      message,
      target: `question-${reason.question_id}`,
      path: reason.path,
      workspace: 'questions',
    }
  }

  return {
    message,
    target: 'logic-editor',
    path: reason.path,
    workspace: 'logic',
  }
}

/**
 * 完整文档编纂诊断：同时检查流程结构、规则编译与全部动态插值模板（含无 `logic` 问卷与 `thank_you`）。
 */
export function documentDiagnostic(document: SurveyDocument): LogicDiagnostic | null {
  const flow = document.logic?.flow
  if (flow) {
    const structural = inspectFlowStructure(flow, document.questions)
    if (structural.first) return structural.first
  }
  try {
    compileDocument(document)
    return null
  } catch (reason) {
    if (!(reason instanceof LogicError)) throw reason
    return mapCompileError(reason, document.questions, document.logic)
  }
}

/**
 * 规则与流程诊断入口（兼容旧签名，同时校验题干/说明/结束节点文案及可选 `thank_you` 的动态插值）。
 */
export function logicDiagnostic(
  logic: DocumentLogic,
  questions: Question[],
  thankYou = '',
): LogicDiagnostic | null {
  return documentDiagnostic({
    title: '',
    description: '',
    purpose: '',
    thank_you: thankYou,
    questions,
    logic,
  })
}

/**
 * 汇总当前流程中存在结构错误或编译错误的节点 ID 集合，供 `FlowDagGraph` 以朱红双线框高亮。
 */
export function flowErrorNodeIds(
  flow: FlowDefinition,
  questions: Question[],
  variables: ComputedVariable[],
  fullLogic?: DocumentLogic | null,
): Set<string> {
  const structural = inspectFlowStructure(flow, questions)
  const ids = new Set(structural.errorNodeIds)
  if (ids.size > 0) return ids

  const logic: DocumentLogic = fullLogic
    ? { ...fullLogic, flow }
    : {
        dsl_version: 1,
        semantics_version: 1,
        variables,
        rules: [],
        flow,
      }
  const diagnostic = logicDiagnostic(logic, questions)
  if (diagnostic?.nodeId) ids.add(diagnostic.nodeId)
  return ids
}

/** 计算与 `logic-core` 相同的默认/自定义别名（避让已占用的自定义别名）。 */
function uniqueAlias(base: string, reserved: ReadonlySet<string>): string {
  if (!reserved.has(base)) return base
  let suffix = 2
  while (reserved.has(`${base}_${suffix}`)) suffix += 1
  return `${base}_${suffix}`
}

/** 计算与后端 `resolve_document_aliases` 一致的题目、矩阵子行与计算变量别名表。 */
export function resolvePipingAliases(
  questions: readonly Question[],
  logic?: DocumentLogic | null,
): {
  questionAliases: Map<string, string>
  rowAliases: Map<string, string>
  variableAliases: Map<string, string>
} {
  const customMap = logic?.aliases ?? {}
  const activeIds = new Set<string>()
  for (const question of questions) {
    activeIds.add(question.id)
    if ('options' in question) {
      for (const option of question.options) activeIds.add(option.id)
    } else if (question.type === 'matrix_single') {
      for (const row of question.rows) activeIds.add(row.id)
      for (const column of question.columns) activeIds.add(column.id)
    }
  }
  for (const variable of logic?.variables ?? []) activeIds.add(variable.id)
  for (const node of logic?.flow?.nodes ?? []) activeIds.add(node.id)

  const reserved = new Set<string>()
  for (const [id, alias] of Object.entries(customMap)) {
    if (activeIds.has(id) && alias) reserved.add(alias)
  }

  const questionAliases = new Map<string, string>()
  const rowAliases = new Map<string, string>()
  questions.forEach((question, index) => {
    const custom = customMap[question.id]
    const alias = custom || uniqueAlias(`q${index + 1}`, reserved)
    questionAliases.set(question.id, alias)
    if (question.type === 'matrix_single') {
      question.rows.forEach((row, rowIndex) => {
        const customRow = customMap[row.id]
        const rowAlias = customRow || uniqueAlias(`q${index + 1}_r${rowIndex + 1}`, reserved)
        rowAliases.set(row.id, rowAlias)
      })
    }
  })

  const variableAliases = new Map<string, string>()
  ;(logic?.variables ?? []).forEach((variable, index) => {
    const custom = customMap[variable.id]
    const alias = custom || uniqueAlias(`v${index + 1}`, reserved)
    variableAliases.set(variable.id, alias)
  })

  return { questionAliases, rowAliases, variableAliases }
}

/** 遍历表达式 JSON，提取直接引用的题目 ID 与变量 ID。 */
function collectExpressionRefs(
  node: unknown,
  questionIds: Set<string>,
  variableIds: Set<string>,
): void {
  if (!node || typeof node !== 'object') return
  if ('question_id' in node && typeof node.question_id === 'string')
    questionIds.add(node.question_id)
  if ('variable_id' in node && typeof node.variable_id === 'string')
    variableIds.add(node.variable_id)
  const children: readonly unknown[] = Object.values(node)
  for (const value of children) collectExpressionRefs(value, questionIds, variableIds)
}

/** 展开每个计算变量传递依赖的全部题目 ID（带环保护）。 */
function computeVariableQuestionDeps(
  variables: readonly ComputedVariable[],
): Map<string, Set<string>> {
  const directQuestions = new Map<string, Set<string>>()
  const directVars = new Map<string, Set<string>>()
  for (const variable of variables) {
    const qSet = new Set<string>()
    const vSet = new Set<string>()
    collectExpressionRefs(variable.expression, qSet, vSet)
    directQuestions.set(variable.id, qSet)
    directVars.set(variable.id, vSet)
  }

  const resolved = new Map<string, Set<string>>()
  const resolve = (varId: string, stack: Set<string>): Set<string> => {
    const cached = resolved.get(varId)
    if (cached) return cached
    if (stack.has(varId)) return new Set()
    stack.add(varId)
    const deps = new Set(directQuestions.get(varId) ?? [])
    for (const childVar of directVars.get(varId) ?? []) {
      for (const qId of resolve(childVar, stack)) deps.add(qId)
    }
    stack.delete(varId)
    resolved.set(varId, deps)
    return deps
  }

  for (const variable of variables) resolve(variable.id, new Set())
  return resolved
}

/**
 * 按前向拓扑顺序求每个流程节点的支配集合（与 `logic-core/src/flow.rs::dominators` 语义一致）。
 * 仅依据有效前向边计算；草稿存在临时不可达节点时安全退化为仅自支配。
 */
export function computeFlowDominators(flow: FlowDefinition): Set<number>[] {
  const indexById = new Map<string, number>()
  flow.nodes.forEach((node, index) => indexById.set(node.id, index))
  const predecessors: number[][] = flow.nodes.map(() => [])

  flow.nodes.forEach((node, index) => {
    const targets =
      node.type === 'page'
        ? [node.next]
        : node.type === 'branch'
          ? [...node.branches.map((branch) => branch.target), node.otherwise]
          : []
    for (const target of targets) {
      const targetIdx = indexById.get(target)
      if (targetIdx !== undefined && targetIdx > index) {
        predecessors[targetIdx]!.push(index)
      }
    }
  })

  const dominators: Set<number>[] = []
  for (let index = 0; index < flow.nodes.length; index++) {
    const parents = predecessors[index]!
    const common = new Set<number>()
    if (index > 0 && parents.length > 0) {
      for (const nodeIdx of dominators[parents[0]!]!) common.add(nodeIdx)
      for (let p = 1; p < parents.length; p++) {
        const parentDom = dominators[parents[p]!]!
        for (const candidate of [...common]) {
          if (!parentDom.has(candidate)) common.delete(candidate)
        }
      }
    }
    common.add(index)
    dominators.push(common)
  }
  return dominators
}

/**
 * 计算某编辑位置（题干/说明、结束节点文案、问卷结束语）允许插入的动态插值候选项。
 *
 * - 对题目位置：仅返回全局序号严格在前的题目，以及全部传递依赖均严格在前的计算变量；
 * - 若问卷配置了页面流程且候选来源所在页不支配当前位置，则 `needsFallback = true` 并生成
 *   `{{alias | "未填写"}}`，避免在分支合流处触发 `UnavailableDependency` 编译错误。
 */
export function pipingCandidates(
  document: Pick<SurveyDocument, 'questions' | 'logic'>,
  context: PipingContext,
): PipingCandidate[] {
  const { questions, logic } = document
  const { questionAliases, rowAliases, variableAliases } = resolvePipingAliases(questions, logic)
  const questionPositions = new Map<string, number>()
  questions.forEach((question, index) => questionPositions.set(question.id, index))

  const maxPosition =
    context.kind === 'question' ? (questionPositions.get(context.questionId) ?? -1) : null
  if (context.kind === 'question' && maxPosition !== null && maxPosition < 0) return []

  const flow = logic?.flow ?? null
  let allowedDominators: Set<number> | null = null
  const pageIndexByQuestion = new Map<string, number>()

  if (flow) {
    const dominators = computeFlowDominators(flow)
    flow.nodes.forEach((node, index) => {
      if (node.type === 'page') {
        for (const qId of node.question_ids) pageIndexByQuestion.set(qId, index)
      }
    })
    if (context.kind === 'question') {
      const pageIdx = pageIndexByQuestion.get(context.questionId)
      if (pageIdx !== undefined) allowedDominators = dominators[pageIdx] ?? null
    } else if (context.kind === 'end') {
      const nodeIdx = flow.nodes.findIndex((node) => node.id === context.nodeId)
      if (nodeIdx >= 0) allowedDominators = dominators[nodeIdx] ?? null
    } else {
      // 节点文案可能渲染为空时也必须保证问卷结束语的引用可用。
      let common: Set<number> | null = null
      flow.nodes.forEach((node, index) => {
        if (
          node.type === 'end' &&
          node.outcome === 'complete' &&
          (!node.message || pipingCanBeEmpty(node.message))
        ) {
          const dom = dominators[index]!
          if (common === null) {
            common = new Set(dom)
          } else {
            for (const candidate of [...common]) {
              if (!dom.has(candidate)) common.delete(candidate)
            }
          }
        }
      })
      allowedDominators = common
    }
  }

  const isQuestionAvailable = (questionId: string): boolean => {
    if (!allowedDominators) return true
    const pageIdx = pageIndexByQuestion.get(questionId)
    if (pageIdx === undefined) return false
    return allowedDominators.has(pageIdx)
  }

  const candidates: PipingCandidate[] = []

  // 1. 前置题目候选（矩阵量表题按子行暴露 `q{n}_r{m}`，引擎禁止直接插值矩阵整题）
  questions.forEach((question, index) => {
    if (maxPosition !== null && index >= maxPosition) return
    const needsFallback = !isQuestionAvailable(question.id)
    if (question.type === 'matrix_single') {
      question.rows.forEach((row, rowIndex) => {
        const alias = rowAliases.get(row.id)
        if (!alias) return
        const rowTitle = row.label.trim() || `子项 ${rowIndex + 1}`
        candidates.push({
          id: row.id,
          category: 'row',
          alias,
          label: `第 ${index + 1} 题 · ${questionLabel(question)} / ${rowTitle}`,
          needsFallback,
          snippet: needsFallback ? `{{${alias} | "未填写"}}` : `{{${alias}}}`,
        })
      })
      return
    }
    const alias = questionAliases.get(question.id)
    if (!alias) return
    candidates.push({
      id: question.id,
      category: 'question',
      alias,
      label: `第 ${index + 1} 题 · ${questionLabel(question)}`,
      needsFallback,
      snippet: needsFallback ? `{{${alias} | "未填写"}}` : `{{${alias}}}`,
    })
  })

  // 2. 计算变量候选（全部传递题目依赖均须严格在前）
  const variables = logic?.variables ?? []
  if (variables.length) {
    const varDeps = computeVariableQuestionDeps(variables)
    variables.forEach((variable, index) => {
      const deps = varDeps.get(variable.id) ?? new Set<string>()
      if (maxPosition !== null) {
        for (const depId of deps) {
          const pos = questionPositions.get(depId)
          if (pos === undefined || pos >= maxPosition) return
        }
      }
      const alias = variableAliases.get(variable.id)
      if (!alias) return
      let needsFallback = false
      for (const depId of deps) {
        if (!isQuestionAvailable(depId)) {
          needsFallback = true
          break
        }
      }
      candidates.push({
        id: variable.id,
        category: 'variable',
        alias,
        label: `计算变量 ${index + 1} (${alias})`,
        needsFallback,
        snippet: needsFallback ? `{{${alias} | "未填写"}}` : `{{${alias}}}`,
      })
    })
  }

  return candidates
}
