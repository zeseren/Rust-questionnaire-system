//! 流程契约：共享拓扑错误与交互事件序列必须与引擎逐字段一致。
import assert from 'node:assert/strict'
import test from 'node:test'
import { decode } from '../../src/json.ts'
import { LogicError } from '../../src/logic.ts'
import { FlowSession, compileDocument } from '../../src/wasm/index.ts'
import { applyEdits, loadFixture, readFlowDocument } from '../helpers/fixtures.mjs'

/** @typedef {import('../../src/logic.ts').LogicErrorCode} LogicErrorCode */
/** @typedef {import('../../src/types.ts').FlowEvent} FlowEvent */
/** @typedef {import('../../src/types.ts').FlowSnapshot} FlowSnapshot */

/** @type {readonly (keyof FlowSnapshot)[]} */
const SNAPSHOT_FIELDS = [
  'current_node',
  'branch_exits',
  'piping_error',
  'outcome',
  'end_message',
  'history',
  'path',
  'visible',
  'required',
  'answers',
  'errors',
  'error_messages',
  'route_error',
  'cleared',
  'rendered_titles',
  'rendered_descriptions',
  'rendered_end_message',
]

const fixtures = loadFixture('flows')

// 共享流程编译样例保持拓扑错误码一致
test('shared flow compilation fixtures keep topology error codes consistent', () => {
  for (const item of fixtures.compilation) {
    const document = applyEdits(readFlowDocument(item.document), item.edits)
    /** @type {LogicErrorCode | null} */
    let code = null
    try {
      compileDocument(document)
    } catch (error) {
      assert.ok(error instanceof LogicError, item.name)
      code = error.code
    }
    assert.equal(code, item.error, item.name)
  }
})

// 共享事件序列保持路径清理、回退与三态一致
test('shared event sequences keep path cleanup, rollback and tri-state consistent', () => {
  for (const item of fixtures.sessions) {
    const session = new FlowSession(readFlowDocument(item.document))
    item.steps.forEach((step, index) => {
      const label = `${item.name}，第 ${index} 步`
      const before = session.snapshot()
      if (step.event_json) {
        /** @type {LogicErrorCode | null} */
        let code = null
        try {
          const event = /** @type {FlowEvent} */ (decode(step.event_json))
          session.dispatch(event)
        } catch (error) {
          assert.ok(error instanceof LogicError, label)
          code = error.code
        }
        assert.equal(code, step.error, label)
        if (code) assert.deepEqual(session.snapshot(), before, `${label}：失败事件不得改变状态`)
      }
      const actual = session.snapshot()
      const expected = step.expected
      for (const key of Object.keys(expected)) {
        if (!SNAPSHOT_FIELDS.some((field) => field === key)) {
          assert.fail(`${label}：未知快照字段 ${key}`)
        }
      }
      for (const key of SNAPSHOT_FIELDS) {
        if (!Object.hasOwn(expected, key)) continue
        assert.deepEqual(actual[key], expected[key], `${label}：${key}`)
      }
    })
  }
})
