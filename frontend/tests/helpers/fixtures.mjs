//! 测试夹具读取：所有回归共用同一份 JSON，缓存只保存只读原文。
import { readFileSync } from 'node:fs'
import { LogicError } from '../../src/logic.ts'

/** @typedef {import('../../src/logic.ts').LogicErrorCode} LogicErrorCode */
/** @typedef {import('../../src/types.ts').DocumentLogic} DocumentLogic */
/** @typedef {import('../../src/types.ts').FlowDefinition} FlowDefinition */
/** @typedef {import('../../src/types.ts').FlowSnapshot} FlowSnapshot */
/** @typedef {import('../../src/types.ts').Question} Question */
/** @typedef {import('../../src/types.ts').SurveyDocument} SurveyDocument */
/** @typedef {'diamond' | 'priority' | 'cascade' | 'lazy' | 'plain' | 'dynamic' | 'rollback' | 'multi_end' | 'piping'} FlowDocumentName */
/** @typedef {{ path: Array<string | number>; value: unknown }} FixtureEdit */
/** @typedef {{ name: string; document: FlowDocumentName; edits: FixtureEdit[]; error: LogicErrorCode | null }} FlowCompilationCase */
/** @typedef {{ event_json?: string; expected: Partial<FlowSnapshot>; error: LogicErrorCode | null }} FlowSessionStep */
/** @typedef {{ name: string; document: FlowDocumentName; steps: FlowSessionStep[] }} FlowSessionCase */

/**
 * @typedef {import('../../src/types.ts').SurveyDocument & {
 *   logic: import('../../src/types.ts').DocumentLogic & {
 *     flow: import('../../src/types.ts').FlowDefinition
 *   }
 * }} FlowRouteDocument
 */
/** @typedef {SurveyDocument & { logic: DocumentLogic }} LogicFixtureDocument */
/**
 * @typedef {{
 *   diamond: FlowRouteDocument
 *   priority: FlowRouteDocument
 *   cascade: FlowRouteDocument
 *   multi_end: FlowRouteDocument
 *   piping: FlowRouteDocument
 *   lazy: LogicFixtureDocument
 *   dynamic: LogicFixtureDocument
 *   rollback: LogicFixtureDocument
 *   plain: SurveyDocument
 * }} FlowDocumentMap
 */
/** @typedef {FlowDocumentMap[FlowDocumentName]} FlowFixtureDocument */
/** @typedef {{ description: string; fragments: Record<string, unknown>; documents: FlowDocumentMap; compilation: FlowCompilationCase[]; sessions: FlowSessionCase[] }} FlowFixtures */
/** @typedef {{ name: string; raw: string; configuration_valid: boolean; option_valid: boolean }} UuidCase */
/** @typedef {{ name: string; value: string; answered: boolean }} InputTextCase */
/** @typedef {{ document: FlowDocumentName; canonical_id: string; configuration_paths: string[]; uuid_cases: UuidCase[]; text_cases: InputTextCase[] }} InputContractsFixtures */
/** @typedef {{ name: string; replacements: Array<[string, string]>; edits?: FixtureEdit[]; error?: LogicErrorCode; line?: number; column?: number; append?: string }} TextCase */
/** @typedef {{ name: string; document?: FlowDocumentName; expected: string; logic_overrides?: Partial<DocumentLogic>; questions?: Question[]; logic?: DocumentLogic }} TextFormatCase */
/** @typedef {{ description: string; document: FlowDocumentName; source_lines: string[]; cases: TextCase[]; format_base_logic: DocumentLogic; format_cases: TextFormatCase[] }} TextsFixtures */
/** @typedef {{ flows: FlowFixtures; 'input-contracts': InputContractsFixtures; texts: TextsFixtures }} FixtureMap */
/** @typedef {keyof FixtureMap} FixtureName */

/**
 * 夹具在整个测试进程内只解析并展开一次；调用方不得就地修改返回值。
 * @type {Map<FixtureName, unknown>}
 */
const cache = new Map()

/**
 * @param {unknown} value
 * @returns {value is unknown[]}
 */
function isUnknownArray(value) {
  return Array.isArray(value)
}

/**
 * @param {unknown} value
 * @returns {value is Record<string, unknown>}
 */
function isRecord(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

/**
 * 展开命名片段：`questions`/`variables`/`rules` 数组中的字符串按名称取片段。
 * @param {Record<string, unknown>} fixture
 */
function expandFragments(fixture) {
  /** @type {Record<string, unknown>} */
  const fragments = isRecord(fixture.fragments) ? fixture.fragments : {}
  /** @type {(node: unknown) => void} */
  const visit = (node) => {
    if (isUnknownArray(node)) {
      for (const item of node) visit(item)
      return
    }
    if (!isRecord(node)) return
    for (const [key, child] of Object.entries(node)) {
      if (key === 'questions' || key === 'variables' || key === 'rules') {
        if (isUnknownArray(child)) {
          node[key] = child.map((item) => {
            if (typeof item !== 'string') return item
            if (!Object.hasOwn(fragments, item)) throw new Error(`未知夹具片段：${item}`)
            const fragment = fragments[item]
            if (fragment === undefined) throw new Error(`未知夹具片段：${item}`)
            return structuredClone(fragment)
          })
        }
      }
      visit(node[key])
    }
  }
  visit(fixture)
}

/**
 * @template {FixtureName} Name
 * @param {Name} name
 * @param {string} text
 * @returns {FixtureMap[Name]}
 */
function parseFixture(name, text) {
  /** @type {unknown} */
  const raw = JSON.parse(text)
  const record = isRecord(raw) ? raw : null
  if (!record) throw new Error(`夹具 ${name} 顶层必须为对象`)
  expandFragments(record)
  // 夹具位于仓库内，字段契约由同名测试共同维护；这里把可信 JSON 边界收窄为具体夹具形状。
  return /** @type {FixtureMap[Name]} */ (raw)
}

/**
 * 读取并展开 `fixtures/survey-logic/<name>.json`。
 * @template {FixtureName} Name
 * @param {Name} name
 * @returns {FixtureMap[Name]}
 */
export function loadFixture(name) {
  const cached = cache.get(name)
  if (cached !== undefined) return /** @type {FixtureMap[Name]} */ (cached)
  const url = new URL(`../../../fixtures/survey-logic/${name}.json`, import.meta.url)
  const fixture = parseFixture(name, readFileSync(url, 'utf8'))
  cache.set(name, fixture)
  return fixture
}

/**
 * 取 `flows.json#documents[name]` 的深拷贝，供需要改写的测试使用。
 * @template {FlowDocumentName} Name
 * @param {Name} name
 * @returns {FlowDocumentMap[Name]}
 */
export function readFlowDocument(name) {
  const documents = loadFixture('flows').documents
  const document = documents[name]
  if (!document) throw new Error(`未知流程夹具文档：${name}`)
  return structuredClone(document)
}

/**
 * @param {unknown} node
 * @param {string | number} key
 * @returns {unknown}
 */
function readChild(node, key) {
  if (isUnknownArray(node)) {
    if (typeof key !== 'number') throw new Error(`数组路径段必须是数字：${String(key)}`)
    return node[key]
  }
  if (isRecord(node)) return node[String(key)]
  throw new Error('编辑路径经过非对象节点')
}

/**
 * @param {unknown} node
 * @param {string | number} key
 * @param {unknown} value
 */
function setChild(node, key, value) {
  if (isUnknownArray(node)) {
    if (typeof key !== 'number') throw new Error(`数组路径段必须是数字：${String(key)}`)
    node[key] = value
    return
  }
  if (isRecord(node)) {
    node[String(key)] = value
    return
  }
  throw new Error('编辑路径经过非对象节点')
}

/**
 * 按 `{ path, value }` 列表就地应用编辑，路径段支持对象键与数组下标。
 * @template T
 * @param {T} document
 * @param {readonly FixtureEdit[]} edits
 * @returns {T}
 */
export function applyEdits(document, edits) {
  for (const edit of edits) {
    const last = edit.path.at(-1)
    if (last === undefined) throw new Error('编辑路径不能为空')
    /** @type {unknown} */
    let node = document
    for (const key of edit.path.slice(0, -1)) node = readChild(node, key)
    setChild(node, last, structuredClone(edit.value))
  }
  return document
}

/**
 * 执行只允许抛出领域错误的行为：返回 `LogicError`，成功返回 `null`。
 * 其他异常原样抛出，避免把运行时缺陷伪装成语义回归。
 * @param {() => unknown} run
 * @returns {LogicError | null}
 */
export function captureDomainError(run) {
  try {
    run()
    return null
  } catch (error) {
    if (!(error instanceof LogicError)) throw error
    return error
  }
}

/**
 * 抽取人工预期里稳定出现的错误字段；`message` 由文案测试单独覆盖。
 * @param {LogicError} error
 */
export function domainErrorFields(error) {
  return { code: error.code, question_id: error.question_id, path: error.path }
}
