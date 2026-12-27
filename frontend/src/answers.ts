//! 答案输入类型与不可信提交载荷的形状校验；题型规则由 wasm 引擎执行。
import type { Answer, AnswerValue, Submission } from './types.ts'
import { isBlank } from './value-contract.ts'
export type MatrixAnswer = Record<string, string>
export type InputValue = string | string[] | number | MatrixAnswer | null
export type Inputs = Record<string, InputValue>

/** 判定是否为合法的矩阵题对象答案（普通对象，每个键值均为字符串）。 */
export function isMatrixAnswer(value: unknown): value is MatrixAnswer {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return false
  const proto = Object.getPrototypeOf(value)
  if (proto !== Object.prototype && proto !== null) return false
  return Object.values(value).every((item: unknown) => typeof item === 'string')
}

/** 浅拷贝可变的数组或矩阵对象答案，避免会话快照与表单状态共享引用。 */
export function cloneAnswerValue<T>(value: T): T {
  if (Array.isArray(value)) return [...(value as readonly unknown[])] as T
  if (isMatrixAnswer(value)) {
    const matrix: MatrixAnswer = value
    return { ...matrix } as T
  }
  return value
}

export function isAnswered(value: InputValue | undefined) {
  if (value == null) return false
  if (Array.isArray(value)) return value.length > 0
  if (isMatrixAnswer(value)) return Object.values(value).some((item) => !isBlank(item))
  return typeof value === 'string' ? !isBlank(value) : true
}
function isAnswerValue(value: unknown): value is AnswerValue {
  if (value === null || typeof value === 'string' || typeof value === 'number') return true
  if (Array.isArray(value)) return value.every((item: unknown) => typeof item === 'string')
  return isMatrixAnswer(value)
}
function isAnswer(value: unknown): value is Answer {
  if (typeof value !== 'object' || value === null) return false
  if (!('question_id' in value) || typeof value.question_id !== 'string') return false
  return 'value' in value && isAnswerValue(value.value)
}
/** 校验从本地存储等不可信来源读回的提交载荷；字段缺失或类型不符一律不认。 */
export function isSubmission(value: unknown): value is Submission {
  if (typeof value !== 'object' || value === null) return false
  if (!('version_id' in value) || typeof value.version_id !== 'string') return false
  if (!('idempotency_key' in value) || typeof value.idempotency_key !== 'string') return false
  return 'answers' in value && Array.isArray(value.answers) && value.answers.every(isAnswer)
}
