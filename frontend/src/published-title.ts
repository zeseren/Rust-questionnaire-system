//! 分享弹窗的标题必须来自已发布版本，不能回退到未保存草稿或其他本地标题。
import { ApiError, api } from './api.ts'

/** 读取已发布版本的标题；响应缺少字符串标题时拒绝使用损坏数据。 */
export async function fetchPublishedTitle(surveyId: string): Promise<string> {
  const payload = await api<unknown>(`/api/surveys/${encodeURIComponent(surveyId)}/published-title`)
  if (
    typeof payload !== 'object' ||
    payload === null ||
    Array.isArray(payload) ||
    !('title' in payload) ||
    typeof payload.title !== 'string'
  ) {
    throw new ApiError(0, 'invalid_response', '服务响应不完整，无法读取已发布标题。')
  }
  return payload.title
}
