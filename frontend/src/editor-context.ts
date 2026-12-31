//! 编辑器跨层共享的编辑锁与草稿注入上下文。
import { inject, type InjectionKey, type Ref } from 'vue'
import type { SurveyDocument } from './types.ts'

export const editorDisabledKey: InjectionKey<Readonly<Ref<boolean>>> = Symbol('editor-disabled')
export const editorDraftKey: InjectionKey<Ref<SurveyDocument | null>> = Symbol('editor-draft')

/** 获取顶层编辑器注入的草稿取值器；缺少注入或草稿尚未就绪时立即抛错。 */
export function useEditorDraft(): () => SurveyDocument {
  const draft = inject(editorDraftKey)
  if (!draft) throw new Error('编辑器子组件缺少 editorDraftKey 注入')
  return () => {
    if (!draft.value) throw new Error('编辑器子组件在草稿未就绪时被调用')
    return draft.value
  }
}
