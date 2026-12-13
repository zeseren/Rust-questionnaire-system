//! 所有写请求携带 CSRF 标记；网络失败不被误报为操作成功。
//! 30 秒截止覆盖到响应正文消费结束，而不是只覆盖到收到响应头。
import { decode, encode } from './json.ts'

export class ApiError extends Error {
  readonly status: number
  readonly code: string
  readonly question_id: string | null

  constructor(status: number, code: string, message: string, questionId: string | null = null) {
    super(message)
    this.status = status
    this.code = code
    this.question_id = questionId
  }
}
export function message(error: unknown, fallback = '操作未完成，请稍后重试。'): string {
  return error instanceof Error ? error.message : fallback
}

/** 服务端错误响应体；字段均可选，缺失时由调用方回退到通用文案。 */
interface ApiErrorEnvelope {
  error?: { code?: string; message?: string; question_id?: string | null }
}
export function query(values: Record<string, string | number | null | undefined>): string {
  const search = new URLSearchParams()
  Object.entries(values).forEach(([key, value]) => {
    if (value !== '' && value != null) search.set(key, String(value))
  })
  return search.size ? `?${search}` : ''
}
/** 窄发送选项：只允许声明公开填写冻结账号与访问口令，不开放任意请求头覆盖认证标记。 */
export interface SendOptions {
  /** 浏览器冻结的原提交账号；服务端只在真实 Cookie 认证后核对，匿名不传。 */
  expectedAccount?: string
  /** 公开问卷访问口令；仅在内存会话中提供，非空时随 X-Survey-Access-Code 发送。 */
  accessCode?: string
}
// 截止时间由调用方在读完正文后清除；失败路径立即清除，不遗留定时器。
// 否则响应头到达后正文可以无限期停留，界面既不超时也拿不到结果。
async function send(
  path: string,
  method = 'GET',
  body?: unknown,
  options: SendOptions = {},
): Promise<{ response: Response; timer: number }> {
  const controller = new AbortController()
  const timer = window.setTimeout(() => controller.abort(), 30_000)
  try {
    const headers: Record<string, string> = { Accept: 'application/json' }
    if (method !== 'GET') headers['X-CSRF-Protection'] = '1'
    if (body !== undefined) headers['Content-Type'] = 'application/json'
    if (options.expectedAccount) headers['X-Expected-Account'] = options.expectedAccount
    const accessCode = options.accessCode?.trim()
    if (accessCode) headers['X-Survey-Access-Code'] = accessCode
    const response = await fetch(path, {
      method,
      headers,
      body: body === undefined ? undefined : encode(body),
      credentials: 'same-origin',
      cache: 'no-store',
      signal: controller.signal,
    })
    if (!response.ok) {
      let detail: ApiErrorEnvelope['error']
      try {
        detail = decode<ApiErrorEnvelope>(await response.text()).error
      } catch {}
      if (detail?.code === 'unauthorized' && path !== '/api/auth/me')
        window.dispatchEvent(new Event('session-expired'))
      throw new ApiError(
        response.status,
        detail?.code ?? 'request_failed',
        detail?.message ?? '服务暂时无法完成请求，请稍后重试。',
        detail?.question_id ?? null,
      )
    }
    return { response, timer }
  } catch (error) {
    window.clearTimeout(timer)
    if (error instanceof ApiError) throw error
    throw new ApiError(
      0,
      'network_error',
      method === 'GET'
        ? '无法连接服务，请检查网络或稍后重试。'
        : '尚未确认操作结果，请保留当前内容后重试。',
    )
  }
}
export async function api<T>(
  path: string,
  method = 'GET',
  body?: unknown,
  options?: SendOptions,
): Promise<T> {
  const { response, timer } = await send(path, method, body, options)
  try {
    // 204 仅用于无响应体的写接口；调用方按 `void` 消费，`T` 不会被读取。
    if (response.status === 204) return undefined as T
    try {
      return decode<T>(await response.text())
    } catch {
      throw new ApiError(
        0,
        'invalid_response',
        '服务响应不完整，尚未确认操作结果，请保留内容后重试。',
      )
    }
  } finally {
    window.clearTimeout(timer)
  }
}
/** 触发浏览器下载；对象 URL 延迟回收，避免部分浏览器在点击后仍在读取。 */
export function downloadBlob(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob)
  const anchor = document.createElement('a')
  anchor.href = url
  anchor.download = filename
  anchor.click()
  window.setTimeout(() => URL.revokeObjectURL(url), 1000)
}
export async function download(path: string, filename: string): Promise<void> {
  const { response, timer } = await send(path)
  let blob: Blob
  try {
    blob = await response.blob()
  } catch {
    throw new ApiError(0, 'network_error', '下载未完成，请检查网络后重试。')
  } finally {
    window.clearTimeout(timer)
  }
  downloadBlob(blob, filename)
}
