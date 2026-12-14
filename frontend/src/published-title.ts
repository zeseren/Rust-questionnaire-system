//! 分享弹窗的标题必须来自已发布版本，不能回退到未保存草稿或其他本地标题。
import { api, ApiError } from './api.ts'

/** 读取已发布版本的标题；响应缺少标题字符串时按响应损坏处理。 */
export async function fetchPublishedTitle(surveyId: string): Promise<string> {
  const payload = await api<unknown>(`/api/surveys/${encodeURIComponent(surveyId)}/published-title`)
  const title =
    typeof payload === 'object' && payload !== null && 'title' in payload
      ? payload.title
      : undefined
  if (typeof title !== 'string') {
    throw new ApiError(0, 'invalid_response', '已发布问卷标题读取失败，请稍后重试。')
  }
  return title
}
