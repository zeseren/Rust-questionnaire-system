//! 文本工作台的展示辅助：绑定名称、行列到 UTF-16 偏移换算，以及流程节点语句的双向定位。
//! 绑定扫描与语法诊断都由 wasm 引擎的 `inspect_logic_text` 一次完成，前端不再镜像文法。
import type { Question } from './types.ts'
import type { LogicTextBinding } from './wasm/index.ts'

/** 绑定加当前问卷里的可读名称，供引用速查列表展示。 */
export interface TextBinding extends LogicTextBinding {
  label: string
}

/** 文本 DSL 中某条流程节点声明（`page` / `branch` / `end`）的起止位置区间。 */
export interface DslNodeSpan {
  readonly nodeId: string
  readonly alias: string
  readonly startOffset: number
  readonly endOffset: number
  readonly startLine: number
  readonly endLine: number
}

/** 绑定身份在当前问卷中的名称；已删除或未命名的身份给出明确占位。 */
export function textBindingLabel(
  binding: LogicTextBinding,
  questions: readonly Question[],
): string {
  if (binding.category === 'variable') return '计算变量'
  if (binding.category === 'node') return '流程节点'
  if (binding.category === 'question')
    return questions.find((question) => question.id === binding.id)?.title || '未命名或已删除题目'
  if (binding.category === 'row') {
    for (const question of questions) {
      if (question.type !== 'matrix_single') continue
      const row = question.rows.find((item) => item.id === binding.id)
      if (row) return row.label || '未命名矩阵子行'
    }
    return '未命名或已删除矩阵子行'
  }
  for (const question of questions) {
    if ('options' in question) {
      const option = question.options.find((item) => item.id === binding.id)
      if (option) return option.label || '未命名选项'
    } else if (question.type === 'matrix_single') {
      const column = question.columns.find((item) => item.id === binding.id)
      if (column) return column.label || '未命名矩阵列'
    }
  }
  return '未命名或已删除选项'
}

/** 把 1 起始的行列号换算为 JS 字符串（UTF-16）偏移，供代码编辑器定位。 */
export function textErrorOffset(source: string, line: number, column: number): number {
  const lines = source.split('\n')
  const row = line - 1
  const start = lines.slice(0, row).reduce((length, text) => length + text.length + 1, 0)
  const lineText = lines[row] ?? ''
  return start + [...lineText].slice(0, column - 1).join('').length
}

function isIdentStart(code: number): boolean {
  return (code >= 65 && code <= 90) || (code >= 97 && code <= 122) || code === 95
}

function isIdentPart(code: number): boolean {
  return isIdentStart(code) || (code >= 48 && code <= 57)
}

interface RawToken {
  readonly kind: 'word' | 'symbol'
  readonly text: string
  readonly start: number
  readonly end: number
  readonly line: number
}

/** 轻量词法扫描：跳过 `//` 注释与 `"..."` 字符串字面量，仅产出标识符与标点用于节点定位。 */
function tokenizeForLocator(source: string): RawToken[] {
  const tokens: RawToken[] = []
  let i = 0
  let line = 1
  const len = source.length

  while (i < len) {
    const ch = source.charCodeAt(i)
    if (ch === 10) {
      line += 1
      i += 1
      continue
    }
    if (ch === 13 || ch === 32 || ch === 9) {
      i += 1
      continue
    }
    // 行注释
    if (ch === 47 && source.charCodeAt(i + 1) === 47) {
      i += 2
      while (i < len && source.charCodeAt(i) !== 10) i += 1
      continue
    }
    // 字符串字面量（支持转义引号）
    if (ch === 34) {
      i += 1
      while (i < len) {
        const cur = source.charCodeAt(i)
        if (cur === 92) {
          i += 2
          continue
        }
        if (cur === 10) line += 1
        if (cur === 34) {
          i += 1
          break
        }
        i += 1
      }
      continue
    }
    if (isIdentStart(ch)) {
      const start = i
      i += 1
      while (i < len && isIdentPart(source.charCodeAt(i))) i += 1
      tokens.push({ kind: 'word', text: source.slice(start, i), start, end: i, line })
      continue
    }
    const text = source[i]!
    tokens.push({ kind: 'symbol', text, start: i, end: i + 1, line })
    i += 1
  }
  return tokens
}

/**
 * 扫描文本 DSL 中全部流程节点定义语句（`page` / `branch` / `end`）的字符与行号区间，
 * 供实时 DAG 拓扑图与 CodeMirror 光标双向联动。注释与字符串内的同名文本不参与匹配。
 */
export function findDslNodeSpans(
  source: string,
  bindings: readonly LogicTextBinding[],
): DslNodeSpan[] {
  const nodeAliasToId = new Map<string, string>()
  for (const binding of bindings) {
    if (binding.category === 'node') nodeAliasToId.set(binding.alias, binding.id)
  }
  if (!nodeAliasToId.size) return []

  const tokens = tokenizeForLocator(source)
  const spans: DslNodeSpan[] = []
  let i = 0
  let ifDepth = 0

  while (i < tokens.length) {
    const token = tokens[i]!
    if (token.kind === 'word' && token.text === 'if') {
      ifDepth += 1
      i += 1
      continue
    }
    if (token.kind === 'word' && token.text === 'end' && ifDepth > 0) {
      ifDepth -= 1
      i += 1
      continue
    }

    if (
      token.kind === 'word' &&
      (token.text === 'page' || token.text === 'branch' || token.text === 'end')
    ) {
      const nameToken = tokens[i + 1]
      const nodeId =
        nameToken && nameToken.kind === 'word' ? nodeAliasToId.get(nameToken.text) : undefined
      if (nodeId && nameToken) {
        const startOffset = token.start
        const startLine = token.line
        let endOffset = nameToken.end
        let endLine = nameToken.line

        if (token.text === 'branch') {
          let braceDepth = 0
          let sawBrace = false
          let j = i + 2
          while (j < tokens.length) {
            const cur = tokens[j]!
            endOffset = cur.end
            endLine = cur.line
            if (cur.kind === 'symbol' && cur.text === '{') {
              braceDepth += 1
              sawBrace = true
            } else if (cur.kind === 'symbol' && cur.text === '}') {
              braceDepth -= 1
              if (sawBrace && braceDepth <= 0) {
                j += 1
                break
              }
            }
            j += 1
          }
          i = j
        } else {
          let j = i + 2
          while (j < tokens.length) {
            const cur = tokens[j]!
            endOffset = cur.end
            endLine = cur.line
            if (cur.kind === 'symbol' && cur.text === ';') {
              j += 1
              break
            }
            j += 1
          }
          i = j
        }

        spans.push({
          nodeId,
          alias: nameToken.text,
          startOffset,
          endOffset,
          startLine,
          endLine,
        })
        continue
      }
    }
    i += 1
  }

  return spans
}

/** 根据光标所在 1 起始行号匹配当前所处的流程节点 ID；不在流程节点语句内时返回 `null`。 */
export function activeDslNodeId(spans: readonly DslNodeSpan[], cursorLine: number): string | null {
  for (const span of spans) {
    if (cursorLine >= span.startLine && cursorLine <= span.endLine) return span.nodeId
  }
  return null
}

/**
 * 查找节点在文本 DSL 中的定位偏移：优先定位到 `page` / `branch` / `end` 语句起点，
 * 若节点尚未写出语句则回退到 `bind node <alias>` 声明起点。
 */
export function dslNodeOffset(
  spans: readonly DslNodeSpan[],
  source: string,
  bindings: readonly LogicTextBinding[],
  nodeId: string,
): number | null {
  const statement = spans.find((span) => span.nodeId === nodeId)
  if (statement) return statement.startOffset

  const alias = bindings.find(
    (binding) => binding.category === 'node' && binding.id === nodeId,
  )?.alias
  if (!alias) return null

  const tokens = tokenizeForLocator(source)
  for (let i = 0; i + 2 < tokens.length; i++) {
    if (
      tokens[i]!.kind === 'word' &&
      tokens[i]!.text === 'bind' &&
      tokens[i + 1]!.kind === 'word' &&
      tokens[i + 1]!.text === 'node' &&
      tokens[i + 2]!.kind === 'word' &&
      tokens[i + 2]!.text === alias
    ) {
      return tokens[i]!.start
    }
  }
  return null
}
