//! 未决提交与草稿的冻结作用域：匿名固定 anonymous，登录限次绑定题面载入时的账号。
//! 作用域只存在于存储键中；载荷本身只保存 Submission，不重复记录账号；访问口令仅驻留内存不落盘。
import { isSubmission } from './answers.ts'
import { sanitizeChannel } from './format.ts'
import type { FillingMode, Submission } from './types.ts'

const STORAGE_PREFIX = 'wenxu:fill-draft:'
export const ANONYMOUS_SCOPE = 'anonymous'
/** 后端允许的最大填答耗时：7 天（毫秒）。 */
export const MAX_DURATION_MS = 604_800_000

/** 将填答耗时裁剪为合法整数毫秒区间（0..=604_800_000）；非有限或负值归零。 */
export function clampDurationMs(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 0
  return Math.min(MAX_DURATION_MS, Math.round(value))
}

/** 校验不可信存储中的填答耗时字段：必须为 0..=604_800_000 之间的整数毫秒。 */
export function isValidDurationMs(value: unknown): value is number {
  return (
    typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= MAX_DURATION_MS
  )
}

/** 从本地草稿读回跨刷新累计耗时；缺失或损坏时安全归零，超上限时裁剪。 */
export function parseStoredDurationMs(value: unknown): number {
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) return 0
  return clampDurationMs(value)
}

/** 内存中的冻结提交：`scope` 来自读取时的存储键，而不是载荷内容；访问口令仅驻留内存。 */
export interface FrozenPending {
  scope: string
  payload: Submission
  accessCode?: string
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

/** 从本地存储键解析本问卷的未决提交作用域；不属于本问卷或后缀为空返回 null。 */
export function pendingScopeFromKey(surveyId: string, key: string): string | null {
  const prefix = pendingKeyFor(surveyId, '')
  if (!key.startsWith(prefix)) return null
  const scope = key.slice(prefix.length)
  return scope || null
}

/** 未决提交只允许匿名作用域或当前登录账号的匹配作用域恢复。 */
export function isRestorablePendingScope(scope: string, accountId: string | null): boolean {
  return scope === ANONYMOUS_SCOPE || (accountId !== null && scope === accountId)
}

/**
 * 从不可信本地存储恢复未决提交：只接受完整 Submission（含合法可选 channel 与 duration_ms），
 * 并用调用方指定的存储键作用域包装成内存冻结对象；重新构造载荷以剥离存储里的额外字段（如口令）。
 */
export function freezePending(value: unknown, scope: string): FrozenPending | null {
  if (!isSubmission(value)) return null
  let channel: string | null | undefined
  if (value.channel === undefined || value.channel === null) {
    channel = value.channel
  } else if (
    typeof value.channel === 'string' &&
    sanitizeChannel(value.channel) === value.channel
  ) {
    channel = value.channel
  } else {
    return null
  }
  let durationMs: number | null | undefined
  if (value.duration_ms === undefined || value.duration_ms === null) {
    durationMs = value.duration_ms
  } else if (isValidDurationMs(value.duration_ms)) {
    durationMs = value.duration_ms
  } else {
    return null
  }
  const payload: Submission = {
    version_id: value.version_id,
    idempotency_key: value.idempotency_key,
    answers: value.answers,
  }
  if (channel !== undefined) payload.channel = channel
  if (durationMs !== undefined) payload.duration_ms = durationMs
  return { scope, payload }
}
