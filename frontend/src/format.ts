//! 时间以 Asia/Shanghai 展示，空统计值不显示为零。
import type { AnswerValue, CampusCategory, Question, Status } from './types'

export const statusNames: Record<Status, string> = {
  unpublished: '草稿',
  collecting: '回收中',
  closed: '已关闭',
  archived: '已归档',
}
export const questionNames: Record<Question['type'], string> = {
  single_choice: '单选题',
  multiple_choice: '多选题',
  text: '单行文本',
  textarea: '多行文本',
  number: '数字题',
  rating: '评分题',
  matrix_single: '矩阵量表',
}
export const categoryNames: Record<CampusCategory, string> = {
  course_feedback: '课程反馈',
  event_signup: '活动报名',
  academic_research: '学术调研',
  campus_life: '校园生活',
  self_assessment: '轻量测评',
}
const shanghaiDateTime = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai',
  dateStyle: 'medium',
  timeStyle: 'short',
})
export function dateTime(value: string | null | undefined) {
  if (!value) return '未设置'
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? '未设置' : shanghaiDateTime.format(date)
}
export function exact(value: unknown): string {
  return value == null ? '暂无数据' : String(value)
}
export function answerText(question: Question, answer: AnswerValue | undefined) {
  if (answer == null) return '未作答'
  if (question.type === 'matrix_single') {
    if (typeof answer !== 'object' || Array.isArray(answer)) return exact(answer)
    const entries: string[] = []
    const seen = new Set<string>()
    for (const row of question.rows) {
      const colId = answer[row.id]
      if (!colId) continue
      seen.add(row.id)
      const colLabel = question.columns.find((col) => col.id === colId)?.label ?? colId
      entries.push(`${row.label || '未命名子行'}：${colLabel}`)
    }
    for (const [rowId, colId] of Object.entries(answer)) {
      if (seen.has(rowId) || !colId) continue
      const colLabel = question.columns.find((col) => col.id === colId)?.label ?? colId
      entries.push(`${rowId}：${colLabel}`)
    }
    return entries.length ? entries.join('；') : '未作答'
  }
  if ('options' in question) {
    const values = Array.isArray(answer) ? answer : [answer]
    return values
      .map(
        (value) => question.options.find((option) => option.id === value)?.label ?? String(value),
      )
      .join('、')
  }
  return exact(answer)
}
export function localInput(value: string | null): string {
  if (!value) return ''
  const shanghai = new Date(new Date(value).getTime() + 8 * 3600_000)
  return shanghai.toISOString().slice(0, 16)
}
export function toTimestamp(value: string): string | null {
  return value ? `${value}:00+08:00` : null
}
const DIRECT_CHANNEL = '__direct__'
/** TS 的 `Array.isArray` 会把 unknown 收窄为 `any[]`；经此守卫保留 `unknown[]`，避免隐式 any 扩散。 */
export function isUnknownArray(value: unknown): value is unknown[] {
  return Array.isArray(value)
}
function hasLoneSurrogate(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index)
    if (code >= 0xd800 && code <= 0xdbff) {
      const next = value.charCodeAt(index + 1)
      if (next >= 0xdc00 && next <= 0xdfff) {
        index += 1
        continue
      }
      return true
    }
    if (code >= 0xdc00 && code <= 0xdfff) return true
  }
  return false
}
/** 清洗渠道参数：去首尾空白，拒绝保留直达标记、孤立代理项与控制字符，校验 1..=32 个 Unicode 标量值。 */
export function sanitizeChannel(raw: unknown): string | null {
  const candidate = isUnknownArray(raw) ? raw.find((item) => typeof item === 'string') : raw
  if (typeof candidate !== 'string' || hasLoneSurrogate(candidate)) return null
  const trimmed = candidate.trim()
  if (!trimmed || trimmed === DIRECT_CHANNEL) return null
  if (/\p{Cc}/u.test(trimmed)) return null
  if ([...trimmed].length > 32) return null
  return trimmed
}
/** 将剩余毫秒数格式化为等宽倒计时文案（小于 24 小时为 HH:MM:SS，达到 1 天以上附带天数）。 */
export function formatCountdown(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '00:00:00'
  const totalSeconds = Math.ceil(ms / 1000)
  const days = Math.floor(totalSeconds / 86_400)
  const hours = Math.floor((totalSeconds % 86_400) / 3600)
  const minutes = Math.floor((totalSeconds % 3600) / 60)
  const seconds = totalSeconds % 60
  const pad = (value: number) => String(value).padStart(2, '0')
  const clock = `${pad(hours)}:${pad(minutes)}:${pad(seconds)}`
  return days > 0 ? `${days}天 ${clock}` : clock
}
export function shareLink(id: string, channel?: string | null) {
  const base = `${location.origin}/s/${encodeURIComponent(id)}`
  const clean = sanitizeChannel(channel)
  return clean ? `${base}?ch=${encodeURIComponent(clean)}` : base
}
