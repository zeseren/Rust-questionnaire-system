//! 未决提交与草稿的冻结作用域：匿名固定 anonymous，登录限次绑定题面载入时的账号。
//! 作用域只存在于存储键中；载荷本身只保存 Submission，不重复记录账号；访问口令仅驻留内存不落盘。
import { isSubmission } from './answers.ts'
import type { FillingMode, Submission } from './types.ts'

const STORAGE_PREFIX = 'wenxu:fill-draft:'
export const ANONYMOUS_SCOPE = 'anonymous'

/** 内存中的冻结提交：`scope` 来自读取时的存储键，而不是载荷内容；访问口令仅驻留内存。 */
export interface FrozenPending {
  scope: string
  payload: Submission
  accessCode?: string
}

/**
 * 清洗 URL 查询参数中的渠道标签：去除首尾空白与控制字符，并按 Unicode 标量值截断至 32 字符。
 * 清洗结果为空时返回 null，确保发送到服务端的 channel 严格满足 1..=32 非控制字符约束。
 */
export function sanitizeChannel(raw: unknown): string | null {
  const source = Array.isArray(raw) ? raw.find((item) => typeof item === 'string') : raw
  if (typeof source !== 'string') return null
  const trimmed = source.trim()
  if (!trimmed) return null
  const cleaned = Array.from(trimmed)
    .filter((ch) => {
      const code = ch.codePointAt(0) ?? 0
      return !(code <= 0x1f || (code >= 0x7f && code <= 0x9f))
    })
    .slice(0, 32)
    .join('')
    .trim()
  return cleaned.length > 0 ? cleaned : null
}

/** 匿名固定 anonymous；登录限次缺账号时返回 null，绝不降级到匿名作用域。 */
export function scopeFor(mode: FillingMode | undefined, accountId: string | null): string | null {
  return mode === 'login_once' ? accountId : ANONYMOUS_SCOPE
}

/** 匿名草稿沿用按版本隔离的键；登录限次再追加账号，避免 B 读到 A 的原文。 */
export function draftKeyFor(surveyId: string, versionId: string, scope: string): string {
  return scope === ANONYMOUS_SCOPE
    ? `${STORAGE_PREFIX}${surveyId}:${versionId}`
    : `${STORAGE_PREFIX}${surveyId}:${versionId}:${scope}`
}

export function pendingKeyFor(surveyId: string, scope: string): string {
  return `${STORAGE_PREFIX}${surveyId}:pending:${scope}`
}

/**
 * 从不可信本地存储恢复未决提交：只接受完整 Submission（含合法可选 channel），
 * 并用调用方指定的存储键作用域包装成内存冻结对象。
 */
export function freezePending(value: unknown, scope: string): FrozenPending | null {
  if (!isSubmission(value)) return null
  if ('channel' in value && value.channel !== undefined && value.channel !== null) {
    if (typeof value.channel !== 'string' || sanitizeChannel(value.channel) !== value.channel)
      return null
  }
  return { scope, payload: value }
}
