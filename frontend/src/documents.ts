//! 新题目与复制题目生成独立身份，调整顺序不改变已有身份。
import { copy } from './json.ts'
import { resolvePipingAliases } from './editor-logic.ts'
import { pipingRewriter } from './wasm/index.ts'
import { newId } from './uuid.ts'
import type { FlowNode, MatrixColumn, Question, SurveyDocument } from './types.ts'
type PageNode = Extract<FlowNode, { type: 'page' }>
// 与后端文本答案与矩阵容量一致；新题默认使用上限，发布者可以调低。
export const TEXT_ANSWER_LIMITS = { text: 200, textarea: 1000 } as const
export const MAX_MATRIX_ROWS = 20
export const MAX_MATRIX_COLUMNS = 10
export const MAX_MATRIX_SCORE = 10_000

export interface MatrixScalePreset {
  readonly id: string
  readonly label: string
  readonly columns: readonly { readonly label: string; readonly score: number }[]
}

/** 常用矩阵量表等级一键预设（李克特 5 级满意度/同意度、4 级频率与反向计分）。 */
export const MATRIX_SCALE_PRESETS: readonly MatrixScalePreset[] = [
  {
    id: 'satisfaction_5',
    label: '五级满意度 1~5',
    columns: [
      { label: '非常不满意', score: 1 },
      { label: '不太满意', score: 2 },
      { label: '一般', score: 3 },
      { label: '比较满意', score: 4 },
      { label: '非常满意', score: 5 },
    ],
  },
  {
    id: 'agreement_5',
    label: '五级同意度 1~5',
    columns: [
      { label: '非常不同意', score: 1 },
      { label: '不太同意', score: 2 },
      { label: '一般', score: 3 },
      { label: '比较同意', score: 4 },
      { label: '非常同意', score: 5 },
    ],
  },
  {
    id: 'frequency_4',
    label: '四级频率 0~3',
    columns: [
      { label: '从不', score: 0 },
      { label: '偶尔', score: 1 },
      { label: '经常', score: 2 },
      { label: '总是', score: 3 },
    ],
  },
  {
    id: 'reverse_5',
    label: '反向计分 5~1',
    columns: [
      { label: '非常同意', score: 5 },
      { label: '比较同意', score: 4 },
      { label: '一般', score: 3 },
      { label: '不太同意', score: 2 },
      { label: '非常不同意', score: 1 },
    ],
  },
]

/** 根据预设生成带全新 UUIDv7 身份的矩阵列数组。 */
export function buildMatrixColumns(preset: MatrixScalePreset): MatrixColumn[] {
  return preset.columns.map((column) => ({
    id: newId(),
    label: column.label,
    score: column.score,
  }))
}
/** 按题型取 Question 的具体分支。Question 是基础字段与联合的相交类型，
 * 直接 Extract 不会对联合分发，故先经 infer 分发再按 type 收窄。 */
type QuestionOf<T extends Question['type']> = Question extends infer Q
  ? Q extends { type: infer K }
    ? T extends K
      ? Q
      : never
    : never
  : never
export function newQuestion<T extends Question['type']>(type: T): QuestionOf<T> {
  const base = { id: newId(), title: '', required: true }
  const options = () => [
    { id: newId(), label: '选项 1' },
    { id: newId(), label: '选项 2' },
  ]
  let question: Question
  switch (type) {
    case 'single_choice':
      question = { ...base, type, options: options() }
      break
    case 'multiple_choice':
      question = { ...base, type, options: options(), min_choices: 1, max_choices: 2 }
      break
    case 'text':
    case 'textarea':
      question = {
        ...base,
        type,
        max_length: TEXT_ANSWER_LIMITS[type === 'text' ? 'text' : 'textarea'],
      }
      break
    case 'number':
      question = { ...base, type, integer: false, min: null, max: null }
      break
    case 'rating':
      question = { ...base, type, min: 1, max: 5, min_label: '很不满意', max_label: '非常满意' }
      break
    case 'matrix_single':
      question = {
        ...base,
        type,
        rows: [
          { id: newId(), label: '维度 1' },
          { id: newId(), label: '维度 2' },
          { id: newId(), label: '维度 3' },
        ],
        columns: buildMatrixColumns(MATRIX_SCALE_PRESETS[0]!),
      }
      break
    default:
      throw new Error('未知题型')
  }
  // 运行时分派已按 T 穷尽，但泛型无法自动映射到对应分支，故此处断言一次。
  return question as QuestionOf<T>
}
/** 编辑前后通过身份对应别名。删除的目标保留失效引用，防止新题接管它的答案。 */
export function editWithPiping(document: SurveyDocument, edit: () => void): void {
  const hasTemplates =
    document.thank_you.includes('{{') ||
    document.questions.some((q) => q.title.includes('{{') || q.description?.includes('{{')) ||
    document.logic?.flow?.nodes.some((node) => node.type === 'end' && node.message?.includes('{{'))
  if (!hasTemplates) return edit()
  const before = resolvePipingAliases(document.questions, document.logic)
  edit()
  const after = resolvePipingAliases(document.questions, document.logic)
  const changes = new Map<string, string>()
  for (const kind of ['questionAliases', 'rowAliases', 'variableAliases'] as const) {
    for (const [id, alias] of before[kind]) {
      const next = after[kind].get(id) ?? `_deleted_${id.replaceAll('-', '')}`
      if (next !== alias) changes.set(alias, next)
    }
  }
  if (!changes.size) return
  const rewriteTemplate = pipingRewriter(changes)
  for (const question of document.questions) {
    if (question.title.includes('{{')) question.title = rewriteTemplate(question.title)
    if (question.description?.includes('{{'))
      question.description = rewriteTemplate(question.description)
  }
  for (const node of document.logic?.flow?.nodes ?? []) {
    if (node.type === 'end' && node.message?.includes('{{'))
      node.message = rewriteTemplate(node.message)
  }
  if (document.thank_you.includes('{{')) document.thank_you = rewriteTemplate(document.thank_you)
}

/** 复制题目并插入来源题之后。 */
export function duplicateQuestion(question: Question, document: SurveyDocument) {
  const duplicated = copy(question)
  duplicated.id = newId()
  if ('options' in duplicated)
    duplicated.options.forEach((option) => {
      option.id = newId()
    })
  else if (duplicated.type === 'matrix_single') {
    duplicated.rows.forEach((row) => {
      row.id = newId()
    })
    duplicated.columns.forEach((column) => {
      column.id = newId()
    })
  }
  const index = document.questions.findIndex((item) => item.id === question.id)
  if (index < 0) throw new Error('找不到待复制的题目')
  editWithPiping(document, () => {
    document.questions.splice(index + 1, 0, duplicated)
    duplicateQuestionRule(document, question, duplicated)
  })
  return duplicated
}

/** 将流程页面中的题目归属同步为 `document.questions` 的全局顺序。
 * Rust 流程校验要求所有 `page.question_ids` 依次拼接后严格等于题目 ID 序列，
 * 因此这里先清理失效与重复归属，再把未归属题追加到末页，最后按各页原有槽位
 * 数量重新切分题目列表。这样上移、下移或删除都不会破坏页面覆盖关系。 */
export function syncFlowOrder(document: SurveyDocument): void {
  const flow = document.logic?.flow
  if (!flow) return
  const pages: PageNode[] = []
  for (const node of flow.nodes) if (node.type === 'page') pages.push(node)
  if (!pages.length) return
  const order = new Map(document.questions.map((question, index) => [question.id, index]))
  const assigned = new Set<string>()
  for (const page of pages)
    page.question_ids = page.question_ids.filter((id) => {
      if (!order.has(id) || assigned.has(id)) return false
      assigned.add(id)
      return true
    })
  const last = pages[pages.length - 1]
  if (!last) return
  for (const question of document.questions)
    if (!assigned.has(question.id)) last.question_ids.push(question.id)

  const counts = pages.map((page) => page.question_ids.length)
  const ids = document.questions.map((question) => question.id)
  // 题目数量足够时每页至少保留一题；删除末题后留下的空页会被 Rust 流程校验拒绝。
  if (ids.length >= pages.length)
    for (let index = 0; index < counts.length; index++) {
      if (counts[index] !== 0) continue
      const donor = counts.findIndex((count, position) => position !== index && count > 1)
      if (donor < 0) continue
      counts[donor] = (counts[donor] ?? 0) - 1
      counts[index] = 1
    }
  let cursor = 0
  pages.forEach((page, index) => {
    const count = counts[index] ?? 0
    page.question_ids = ids.slice(cursor, cursor + count)
    cursor += count
  })
  // 身份重复等非法输入可能让槽位少于题目数；余量补到末页以保证拼接恒等。
  if (cursor < ids.length) last.question_ids.push(...ids.slice(cursor))
}

/** 上移/下移题目并同步流程顺序；越界时保持原状。 */
export function moveQuestion(document: SurveyDocument, index: number, direction: number): void {
  const questions = document.questions
  const next = index + direction
  if (index < 0 || index >= questions.length || next < 0 || next >= questions.length) return
  editWithPiping(document, () => {
    const [question] = questions.splice(index, 1)
    if (question) questions.splice(next, 0, question)
  })
  syncFlowOrder(document)
}

/** 删除题目并清理直接归属：该题的规则组与流程页面中的题目归属。
 * 表达式中的间接引用交给编译诊断，不在此改写。 */
export function removeQuestion(document: SurveyDocument, questionId: string) {
  const index = document.questions.findIndex((question) => question.id === questionId)
  if (index < 0) return
  editWithPiping(document, () => document.questions.splice(index, 1))
  const logic = document.logic
  if (!logic) return
  logic.rules = logic.rules.filter((entry) => entry.question_id !== questionId)
  for (const node of logic.flow?.nodes ?? []) {
    if (node.type !== 'page') continue
    node.question_ids = node.question_ids.filter((id) => id !== questionId)
  }
  syncFlowOrder(document)
}

/** 单题复制保留外部依赖，并将直接引用自身的约束指向新题目。 */
function duplicateQuestionRule(document: SurveyDocument, source: Question, duplicated: Question) {
  for (const node of document.logic?.flow?.nodes ?? []) {
    if (node.type !== 'page') continue
    const position = node.question_ids.indexOf(source.id)
    if (position >= 0) node.question_ids.splice(position + 1, 0, duplicated.id)
  }
  const logic = document.logic
  const rule = logic?.rules.find((entry) => entry.question_id === source.id)
  if (rule && logic) {
    const copied = copy(rule)
    copied.question_id = duplicated.id
    // 单题复制只重写来源题与自身约束：外部依赖必须原样保留，因此这里用动态身份映射。
    const questions = new Map<string, string>()
    questions.set(source.id, duplicated.id)
    const options = new Map<string, string>()
    const rows = new Map<string, string>()
    if ('options' in source && 'options' in duplicated)
      source.options.forEach((option, index) => {
        const replacement = duplicated.options[index]
        if (replacement) options.set(option.id, replacement.id)
      })
    else if (source.type === 'matrix_single' && duplicated.type === 'matrix_single') {
      source.rows.forEach((row, index) => {
        const replacement = duplicated.rows[index]
        if (replacement) rows.set(row.id, replacement.id)
      })
      source.columns.forEach((column, index) => {
        const replacement = duplicated.columns[index]
        if (replacement) options.set(column.id, replacement.id)
      })
    }
    for (const expression of [copied.visible_if, copied.required_if, copied.validate])
      rewrite(expression, questions, options, rows, new Map())
    logic.rules.push(copied)
  }
  syncFlowOrder(document)
}

function isRecord(raw: unknown): raw is Record<string, unknown> {
  return typeof raw === 'object' && raw !== null && !Array.isArray(raw)
}

/** 按身份映射改写表达式里的引用；非对象节点原样返回。 */
function rewrite(
  raw: unknown,
  questions: Map<string, string>,
  options: Map<string, string>,
  rows: Map<string, string>,
  variables: Map<string, string>,
) {
  if (!isRecord(raw)) return
  const expression = raw
  for (const [key, ids] of [
    ['question_id', questions],
    ['option_id', options],
    ['row_id', rows],
    ['variable_id', variables],
  ] as const) {
    const value = expression[key]
    if (typeof value === 'string' && ids.has(value)) expression[key] = ids.get(value)
  }
  if (Array.isArray(expression.option_ids)) {
    const items: readonly unknown[] = expression.option_ids
    expression.option_ids = items.map((value) =>
      typeof value === 'string' ? (options.get(value) ?? value) : value,
    )
  }
  for (const [key, value] of Object.entries(expression)) {
    if (key === 'question_id' || key === 'option_id' || key === 'row_id' || key === 'variable_id')
      continue
    if (key === 'option_ids') continue
    if (Array.isArray(value)) {
      const items: readonly unknown[] = value
      for (const item of items) rewrite(item, questions, options, rows, variables)
    } else if (isRecord(value)) rewrite(value, questions, options, rows, variables)
  }
}
