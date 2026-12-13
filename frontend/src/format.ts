//! 时间以 Asia/Shanghai 展示，空统计值不显示为零。
import type { AnswerValue, Question, Status } from './types'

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
/** 清洗渠道参数：去首尾空白，校验 1..=32 个 Unicode 标量值且不含控制字符，非法返回 null。 */
export function sanitizeChannel(raw: unknown): string | null {
  const candidate = Array.isArray(raw) ? raw.find((item) => typeof item === 'string') : raw
  if (typeof candidate !== 'string') return null
  const trimmed = candidate.trim()
  if (!trimmed) return null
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
