<!-- [入口在哪] 列表页「继续编辑」或新建成功后进入，顶部固定栏常驻返回列表与草稿实体操作。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 顶部固定栏左侧常驻「← 返回问卷列表」；草稿未发布时同栏保留「删除草稿」幽灵按钮（悬停变红 + 二次确认），其余实体操作收进「更多操作」菜单，任何一步都能退或删。 -->
<!-- [主提交通道在哪] 顶部固定栏最右侧「发布问卷 / 发布新版本」是全视图唯一主按钮，左侧紧邻次级「保存修改」。 -->
<!-- 草稿修订号独立保存，回收设置的响应不能掩盖其他窗口的编辑冲突。 -->
<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  provide,
  ref,
  shallowRef,
  watch,
} from 'vue'
import { onBeforeRouteLeave, RouterLink, useRoute, useRouter } from 'vue-router'
import { api, ApiError, downloadBlob, message } from '../api'
import { encode } from '../json'
import {
  categoryNames,
  dateTime,
  localInput,
  questionNames,
  shareLink,
  statusNames,
  toTimestamp,
} from '../format'
import {
  duplicateQuestion,
  moveQuestion,
  newQuestion,
  removeQuestion,
  syncFlowOrder,
} from '../documents'
import {
  deleteSurvey,
  surveyActionMessage,
  transitionSurvey,
  type SurveyLifecycleAction,
} from '../survey-actions'
import { fetchPublishedTitle } from '../published-title'
import { useNotice } from '../stores'
import type {
  CampusCategory,
  CollectionSettings,
  FillingMode,
  Preview,
  Question,
  SurveyDetail,
  SurveyDocument,
  Version,
} from '../types'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import QrShareModal from '../components/QrShareModal.vue'
import SurveyActionDialog from '../components/SurveyActionDialog.vue'
import SurveyActionMenu, { type SurveyMenuAction } from '../components/SurveyActionMenu.vue'
import ErrorNotice from '../components/ErrorNotice.vue'
import LoadingState from '../components/LoadingState.vue'
import QuestionEditor from '../components/QuestionEditor.vue'
import LogicEditor from '../components/LogicEditor.vue'
import DraftPreview from '../components/DraftPreview.vue'
import SurveyTemplatePicker from '../components/SurveyTemplatePicker.vue'
import SurveyTime from '../components/SurveyTime.vue'
import { createSurveyTemplate, surveyTemplates } from '../survey-templates'
import type { SurveyTemplateId } from '../survey-templates'
import { editorDisabledKey, editorDraftKey } from '../editor-context'
import { documentDiagnostic, pipingCandidates } from '../editor-logic'
import type { PipingCandidate } from '../editor-logic'
import {
  Button as TButton,
  Input as TInput,
  RadioButton as TRadioButton,
  RadioGroup as TRadioGroup,
  Select as TSelect,
  Switch as TSwitch,
  Textarea as TTextarea,
} from 'tdesign-vue-next'
import '../editor.css'
import { LogicError } from '../logic'
const route = useRoute()
const router = useRouter()
const notice = useNotice()
const id = String(route.params.id)
const survey = shallowRef<SurveyDetail | null>(null)
const draft = ref<SurveyDocument | null>(null)
const revision = ref(0)
const loading = ref(true)
/** 最近一次服务端确认的草稿序列化结果；只在防抖比对与保存/加载同步点使用。 */
const savedDraft = ref('')
/** 深层变更标记：每次编辑只置一次位，不按键做整份文档序列化。 */
const dirty = ref(false)
let compareTimer: ReturnType<typeof setTimeout> | undefined
/** 防抖比对同时负责“改了又改回去”的还原检测。 */
function scheduleCompare() {
  clearTimeout(compareTimer)
  compareTimer = setTimeout(() => {
    dirty.value = !!draft.value && encode(draft.value) !== savedDraft.value
  }, 250)
}
/** 服务端确认后同步基线，避免加载或保存响应把页面标记成脏。 */
function markSaved() {
  clearTimeout(compareTimer)
  compareTimer = undefined
  dirty.value = false
}
watch(
  draft,
  () => {
    if (loading.value || !draft.value) return
    dirty.value = true
    scheduleCompare()
  },
  { deep: true, flush: 'sync' },
)
const busy = ref(false)
const error = ref('')
const fieldError = ref<{ id: string; message: string } | null>(null)
const conflict = ref(false)
const mode = ref<FillingMode | null>(null)
const isPublic = ref(false)
const category = ref<CampusCategory | null>(null)
const openAt = ref('')
const deadline = ref('')
const maxResponses = ref('')
const accessCodeInput = ref('')
const clearAccessCode = ref(false)
const qrModal = ref(false)
const qrTitle = ref('')
let qrRequest = 0
const editorForm = ref<HTMLFormElement>()
const action = ref<SurveyLifecycleAction | null>(null)
const textPending = ref(false)
watch(accessCodeInput, (value) => {
  if (value.trim()) clearAccessCode.value = false
})
function requestClearAccessCode() {
  clearAccessCode.value = true
  accessCodeInput.value = ''
}
function parseMaxResponses(raw: string): number | null | 'invalid' {
  const trimmed = raw.trim()
  if (!trimmed) return null
  if (!/^\d+$/.test(trimmed)) return 'invalid'
  const parsed = Number(trimmed)
  if (!Number.isSafeInteger(parsed) || parsed < 1 || parsed > 1_000_000) return 'invalid'
  return parsed
}
/** 仅收集相对已加载基线变化的字段；未改字段省略，显式清空发送 null。 */
function collectionPatch(current: SurveyDetail, parsedMax: number | null): CollectionSettings {
  const patch: CollectionSettings = {}
  if (!current.current_version_id && mode.value !== null && mode.value !== current.mode)
    patch.mode = mode.value
  if (isPublic.value !== current.is_public) patch.is_public = isPublic.value
  if (category.value !== current.category) patch.category = category.value
  if (openAt.value !== localInput(current.open_at)) patch.open_at = toTimestamp(openAt.value)
  if (deadline.value !== localInput(current.deadline)) patch.deadline = toTimestamp(deadline.value)
  const savedMax = current.max_responses != null ? String(current.max_responses) : ''
  if (maxResponses.value.trim() !== savedMax) patch.max_responses = parsedMax
  const nextCode = accessCodeInput.value.trim()
  if (nextCode) patch.access_code = nextCode
  else if (clearAccessCode.value && current.has_access_code) patch.access_code = null
  return patch
}
const plazaCategoryError = computed(() =>
  isPublic.value && !category.value ? '公开收录到校园问卷广场前请选择校园分类。' : '',
)
const openAtError = computed(() => {
  if (!openAt.value || !deadline.value) return ''
  const openTs = toTimestamp(openAt.value)
  const deadlineTs = toTimestamp(deadline.value)
  if (!openTs || !deadlineTs) return ''
  return new Date(openTs).getTime() >= new Date(deadlineTs).getTime()
    ? '定时开放时间必须早于截止时间。'
    : ''
})
const parsedMaxResponses = computed(() => parseMaxResponses(maxResponses.value))
const maxResponsesError = computed(() =>
  parsedMaxResponses.value === 'invalid' ? '有效回收份数上限需为 1 至 1,000,000 之间的整数。' : '',
)
const accessCodeError = computed(() => {
  const trimmed = accessCodeInput.value.trim()
  if (!trimmed) return ''
  return /^[A-Za-z0-9]{4,16}$/.test(trimmed) ? '' : '访问口令需为 4 至 16 位英文字母或数字。'
})
const quotaRatio = computed(() => {
  if (!survey.value?.max_responses) return 0
  return Math.min(100, Math.round((survey.value.complete_count / survey.value.max_responses) * 100))
})
type WorkspaceId = 'questions' | 'logic' | 'preview' | 'settings'
const workspaceTabs: { id: WorkspaceId; label: string; icon: string }[] = [
  { id: 'questions', label: '题目设计', icon: 'document' },
  { id: 'logic', label: '规则与跳题', icon: 'grid' },
  { id: 'preview', label: '试填预览', icon: 'play' },
  { id: 'settings', label: '回收设置', icon: 'settings' },
]
const workspace = ref<WorkspaceId>('questions')
const logicEditor = ref<InstanceType<typeof LogicEditor>>()
const editorKey = ref(0)
const templateDialog = ref(false)
const selectedTemplate = ref<SurveyTemplateId | null>('course_eval')
const settingsDirty = computed(() => {
  if (!survey.value) return false
  const savedMax = survey.value.max_responses != null ? String(survey.value.max_responses) : ''
  return (
    (!survey.value.current_version_id && mode.value !== survey.value.mode) ||
    isPublic.value !== survey.value.is_public ||
    category.value !== survey.value.category ||
    openAt.value !== localInput(survey.value.open_at) ||
    deadline.value !== localInput(survey.value.deadline) ||
    maxResponses.value.trim() !== savedMax ||
    accessCodeInput.value.trim().length > 0 ||
    (clearAccessCode.value && survey.value.has_access_code)
  )
})
const changed = computed(
  () =>
    textPending.value ||
    dirty.value ||
    (survey.value?.status !== 'archived' && settingsDirty.value),
)
const locked = computed(() => busy.value || survey.value?.status === 'archived')
provide(editorDisabledKey, locked)
provide(editorDraftKey, draft)

function isWorkspaceId(value: unknown): value is WorkspaceId {
  return workspaceTabs.some((tab) => tab.id === value)
}
function selectWorkspace(value: unknown) {
  if (isWorkspaceId(value)) workspace.value = value
}
const modeOptions: { value: FillingMode; label: string }[] = [
  { value: 'anonymous', label: '公开匿名' },
  { value: 'login_once', label: '每个账号限填一次' },
]
function isFillingMode(value: unknown): value is FillingMode {
  return value === 'anonymous' || value === 'login_once'
}
function selectMode(value: unknown) {
  if (isFillingMode(value)) mode.value = value
}
function isCampusCategory(value: unknown): value is CampusCategory {
  return typeof value === 'string' && Object.hasOwn(categoryNames, value)
}
const campusCategoryOptions = computed(() => [
  { value: '', label: isPublic.value ? '请选择校园分类' : '未设置' },
  ...Object.keys(categoryNames).flatMap((key) =>
    isCampusCategory(key) ? [{ value: key, label: categoryNames[key] }] : [],
  ),
])
function selectCategory(value: unknown) {
  if (value === '') category.value = null
  else if (isCampusCategory(value)) category.value = value
}
function setPublic(value: unknown) {
  if (typeof value === 'boolean') isPublic.value = value
}
function togglePublic() {
  if (!locked.value) isPublic.value = !isPublic.value
}
function togglePublicFromKey(event: KeyboardEvent) {
  if (event.key !== 'Enter' && event.key !== ' ') return
  event.preventDefault()
  togglePublic()
}
/** TSelect/日期弹层的回车用于选择或展开，不能触发单输入表单的隐式保存。 */
function keepPickerEnterInForm(event: KeyboardEvent) {
  if (event.key !== 'Enter' || event.isComposing || event.defaultPrevented) return
  const target = event.target
  if (target instanceof HTMLInputElement && target.closest('.t-select-input')) {
    event.preventDefault()
  }
}
function submitOnEnter() {
  void save()
}
function submitOnQuotaEnter(event: KeyboardEvent) {
  if (!event.isComposing) submitOnEnter()
}

const thankYouInput = ref<HTMLInputElement>()
const thankYouPipingPicker = ref<HTMLElement>()
const thankYouMenuOpen = ref(false)

/** 实时文档级动态插值诊断；题目设计区展示落在题干、说明或结束语上的 Piping 错误。 */
const docDiagnostic = computed(() => (draft.value ? documentDiagnostic(draft.value) : null))
const questionWorkspaceDiagnostic = computed(() =>
  docDiagnostic.value?.workspace === 'questions' ? docDiagnostic.value : null,
)
const thankYouPipingOptions = computed<PipingCandidate[]>(() =>
  draft.value ? pipingCandidates(draft.value, { kind: 'thank_you' }) : [],
)
const thankYouError = computed(() =>
  questionWorkspaceDiagnostic.value?.target === 'survey-thank-you'
    ? questionWorkspaceDiagnostic.value.message
    : '',
)

function questionPipingOptions(questionId: string): PipingCandidate[] {
  return draft.value ? pipingCandidates(draft.value, { kind: 'question', questionId }) : []
}

function questionError(questionId: string): string | undefined {
  if (fieldError.value?.id === questionId) return fieldError.value.message
  if (questionWorkspaceDiagnostic.value?.target === `question-${questionId}`)
    return questionWorkspaceDiagnostic.value.message
  return undefined
}

async function locateDiagnosticTarget(target: string) {
  await nextTick()
  const el = document.getElementById(target)
  el?.scrollIntoView({ behavior: 'smooth', block: 'center' })
  if (!(el instanceof HTMLElement)) return
  const focusable = el.matches('input, textarea, select, button, [tabindex]')
    ? el
    : el.querySelector<HTMLElement>('input, textarea, select, button, [tabindex]')
  focusable?.focus()
}

async function insertThankYouPiping(candidate: PipingCandidate) {
  if (!draft.value) return
  const input = thankYouInput.value
  const current = draft.value.thank_you
  const start = input?.selectionStart ?? current.length
  const end = input?.selectionEnd ?? start
  draft.value.thank_you = `${current.slice(0, start)}${candidate.snippet}${current.slice(end)}`
  thankYouMenuOpen.value = false
  await nextTick()
  if (thankYouInput.value) {
    const caret = start + candidate.snippet.length
    thankYouInput.value.focus()
    thankYouInput.value.setSelectionRange(caret, caret)
  }
}

function closeThankYouMenuOutside(event: PointerEvent) {
  if (!thankYouMenuOpen.value) return
  if (
    thankYouPipingPicker.value &&
    event.target instanceof Node &&
    !thankYouPipingPicker.value.contains(event.target)
  ) {
    thankYouMenuOpen.value = false
  }
}

function closeThankYouMenuOnEscape(event: KeyboardEvent) {
  if (event.key === 'Escape' && thankYouMenuOpen.value) thankYouMenuOpen.value = false
}
async function handleError(reason: unknown) {
  error.value = message(reason)
  if (reason instanceof ApiError) {
    conflict.value = reason.code === 'revision_conflict'
    if (reason.question_id) {
      fieldError.value = { id: reason.question_id, message: reason.message }
      workspace.value = 'questions'
      await nextTick()
      document.getElementById(`question-${reason.question_id}`)?.focus()
    }
  }
  if (reason instanceof LogicError) {
    const diag = docDiagnostic.value
    error.value = diag ? `${diag.message}（${diag.path}）` : `${reason.message}（${reason.path}）`
    if (diag?.workspace === 'questions') {
      workspace.value = 'questions'
      await locateDiagnosticTarget(diag.target)
    } else {
      workspace.value = 'logic'
      await nextTick()
      await logicEditor.value?.locate()
    }
  }
}
/** 集中回写服务端返回的问卷详情；回收设置响应不重置本地草稿。 */
function applySurveyDetail(result: SurveyDetail, resetDraft = true) {
  survey.value = result
  if (resetDraft) revision.value = result.revision
  // 回收设置响应带回的修订号与本地不同，说明其他窗口已保存过草稿：不推进本地修订，交给冲突状态处理。
  else if (result.revision !== revision.value) conflict.value = true
  mode.value = result.mode
  isPublic.value = result.is_public
  category.value = result.category
  openAt.value = localInput(result.open_at)
  deadline.value = localInput(result.deadline)
  maxResponses.value = result.max_responses != null ? String(result.max_responses) : ''
  accessCodeInput.value = ''
  clearAccessCode.value = false
  if (resetDraft) {
    draft.value = result.draft
    savedDraft.value = encode(result.draft)
    markSaved()
  }
}
async function load() {
  loading.value = true
  error.value = ''
  conflict.value = false
  fieldError.value = null
  try {
    applySurveyDetail(await api<SurveyDetail>(`/api/surveys/${id}`))
    editorKey.value++
    textPending.value = false
  } catch (reason) {
    await handleError(reason)
  } finally {
    loading.value = false
  }
}
async function reload() {
  if (!changed.value || window.confirm('重新加载将放弃当前未保存的修改，是否继续？')) await load()
}
/** 文本草稿未应用时由三步弹窗决定：应用并保存、忽略草稿保存、取消保存。 */
const textDraftDialog = ref(false)
async function save() {
  if (!draft.value || !survey.value || locked.value || !editorForm.value) return
  if (textPending.value) {
    textDraftDialog.value = true
    return
  }
  await commit()
}
/** 用户选择后再动草稿：取消不会丢弃任何已写内容。 */
function chooseTextDraft(choice: 'apply' | 'discard' | 'cancel') {
  textDraftDialog.value = false
  if (choice === 'cancel') return
  if (choice === 'apply' && !logicEditor.value?.applyText()) {
    workspace.value = 'logic'
    error.value = '文本规则存在错误，请修正后再保存。'
    return
  }
  if (choice === 'discard') logicEditor.value?.discardText()
  textPending.value = false
  void commit()
}
async function commit() {
  const form = editorForm.value
  const current = survey.value
  if (!form || !current) return
  if (!form.checkValidity()) {
    const invalid = Array.from(form.elements).find(
      (element): element is HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement =>
        (element instanceof HTMLInputElement ||
          element instanceof HTMLSelectElement ||
          element instanceof HTMLTextAreaElement) &&
        !element.validity.valid,
    )
    workspace.value = invalid?.closest('#question-design')
      ? 'questions'
      : invalid?.closest('#logic-editor')
        ? 'logic'
        : 'settings'
    await nextTick()
    form.reportValidity()
    return
  }
  // 回收设置的入参在草稿保存前固定，避免步骤间互相覆盖。
  let collection: CollectionSettings | null = null
  if (settingsDirty.value) {
    const parsedMax = parsedMaxResponses.value
    const settingsError =
      plazaCategoryError.value ||
      openAtError.value ||
      maxResponsesError.value ||
      accessCodeError.value
    if (settingsError || parsedMax === 'invalid') {
      workspace.value = 'settings'
      error.value = settingsError
      return
    }
    const patch = collectionPatch(current, parsedMax)
    if (Object.keys(patch).length) collection = patch
  }
  busy.value = true
  error.value = ''
  conflict.value = false
  fieldError.value = null
  let draftRevision = revision.value
  try {
    // 草稿 PUT 必须先用旧修订号检测其他窗口的编辑冲突；回收设置的响应不参与这一步。
    if (dirty.value) {
      // 请求体在发出前定格：它同时是服务端已接受的基线，避免把等待期间的新输入误标为已保存。
      const payload = encode(draft.value)
      const result = await api<SurveyDetail>(`/api/surveys/${id}/draft`, 'PUT', {
        revision: revision.value,
        document: draft.value,
      })
      // 只确认草稿与修订号；回收设置仍以用户当前输入为准，等 PATCH 成功再同步。
      survey.value = result
      revision.value = result.revision
      draftRevision = result.revision
      savedDraft.value = payload
      markSaved()
      // 保存期间继续输入的内容仍未落库，恢复脏标记并安排一次比对。
      if (encode(draft.value) !== payload) {
        dirty.value = true
        scheduleCompare()
      }
    }
    if (collection) {
      try {
        applySurveyDetail(
          await api<SurveyDetail>(`/api/surveys/${id}/collection`, 'PATCH', collection),
          false,
        )
      } catch (reason) {
        // 草稿已经落库：明确报告两步结果，保留回收设置输入供再次保存。
        conflict.value = reason instanceof ApiError && reason.code === 'revision_conflict'
        error.value = `草稿已保存（修订 ${draftRevision}），但回收设置保存失败：${message(reason)}`
        return
      }
    }
    notice.show(collection ? '草稿与回收设置已保存。' : '草稿已保存。')
  } catch (reason) {
    await handleError(reason)
  } finally {
    busy.value = false
  }
}
async function preparePublish() {
  busy.value = true
  error.value = ''
  fieldError.value = null
  try {
    const preview = await api<Preview>(`/api/surveys/${id}/preview`)
    if (preview.revision !== revision.value)
      throw new ApiError(
        409,
        'revision_conflict',
        '草稿已被其他窗口修改，请保留当前内容并重新加载。',
      )
    if (!preview.publishable)
      throw new ApiError(
        422,
        'validation_failed',
        preview.validation_error?.message ?? '问卷尚未满足发布条件。',
        preview.validation_error?.question_id,
      )
    action.value = 'publish'
  } catch (reason) {
    await handleError(reason)
  } finally {
    busy.value = false
  }
}
async function performAction() {
  if (!action.value || busy.value) return
  const requested = action.value
  busy.value = true
  error.value = ''
  try {
    if (requested === 'delete') {
      await deleteSurvey(id)
      draft.value = null
      survey.value = null
      action.value = null
      // 草稿已不存在，清掉未保存标记，避免离开时再提示未保存的修改。
      textPending.value = false
      markSaved()
      notice.show(surveyActionMessage('delete'))
      await router.push('/surveys')
    } else if (requested === 'publish') {
      const result = await api<{ survey: SurveyDetail; version: Version }>(
        `/api/surveys/${id}/publish`,
        'POST',
        { revision: revision.value },
      )
      applySurveyDetail(result.survey)
      action.value = null
      notice.show(
        `版本 V${result.version.number} 已发布${result.survey.status === 'closed' ? '，问卷仍保持关闭。' : '，现在可以分享问卷。'}`,
      )
    } else {
      applySurveyDetail(await transitionSurvey(id, requested))
      action.value = null
      notice.show(surveyActionMessage(requested))
    }
  } catch (reason) {
    await handleError(reason)
    action.value = null
  } finally {
    busy.value = false
  }
}
async function duplicate() {
  busy.value = true
  error.value = ''
  try {
    const result = await api<SurveyDetail>(`/api/surveys/${id}/copy`, 'POST')
    await router.push(`/surveys/${result.id}/edit`)
    notice.show('已复制为新的问卷草稿。')
  } catch (reason) {
    await handleError(reason)
  } finally {
    busy.value = false
  }
}
async function add(type: Question['type']) {
  if (!draft.value || draft.value.questions.length >= 100) return
  const question = newQuestion(type)
  workspace.value = 'questions'
  draft.value.questions.push(question)
  syncFlowOrder(draft.value)
  await nextTick()
  document.getElementById(`question-${question.id}`)?.focus()
}
function remove(questionId: string) {
  if (locked.value || !draft.value) return
  const question = draft.value.questions.find((item) => item.id === questionId)
  const referenced = !!draft.value.logic?.rules.some((rule) => rule.question_id === questionId)
  if (
    (question?.title.trim() || referenced) &&
    !window.confirm(
      '确定删除这道题目吗？该题自身的规则会一并删除；其他规则中对它的引用需要手动修正。',
    )
  )
    return
  removeQuestion(draft.value, questionId)
}
async function locateQuestion(questionId: string) {
  workspace.value = 'questions'
  await nextTick()
  document.getElementById(`question-${questionId}`)?.focus()
}
async function editRule(questionId: string) {
  if (locked.value) return
  if (textPending.value) {
    notice.show('请先应用或放弃文本规则草稿。')
    return
  }
  workspace.value = 'logic'
  await nextTick()
  await logicEditor.value?.addRule(questionId)
}
function applyTemplate() {
  if (locked.value || !selectedTemplate.value || textPending.value) return
  const meta = surveyTemplates.find((item) => item.id === selectedTemplate.value)
  const replacement = createSurveyTemplate(selectedTemplate.value)
  if (draft.value?.title) replacement.title = draft.value.title
  draft.value = replacement
  if (meta && category.value === null) category.value = meta.category
  editorKey.value++
  fieldError.value = null
  error.value = ''
  templateDialog.value = false
  workspace.value = 'questions'
  notice.show('模板已应用，可以修改题目并试填规则。保存后生效。')
}
function move(index: number, direction: number) {
  if (!draft.value) return
  moveQuestion(draft.value, index, direction)
}
function selectInputText(event: FocusEvent) {
  if (event.target instanceof HTMLInputElement) event.target.select()
}
function exportDraft() {
  downloadBlob(
    new Blob([encode(draft.value)], { type: 'application/json;charset=utf-8' }),
    `draft-${id}.json`,
  )
}
function runEntityMenuAction(item: SurveyMenuAction) {
  if (item === 'export') exportDraft()
  else if (item === 'qr') void openQr()
  else if (item === 'copy-link') void copyLink()
  else if (item === 'reports') void router.push(`/surveys/${id}/reports`)
  else if (item === 'duplicate') void duplicate()
  else action.value = item
}
async function copyLink() {
  try {
    await navigator.clipboard.writeText(shareLink(id))
    notice.show('填写链接已复制。')
  } catch {
    notice.show('请选中链接后手动复制。')
  }
}
async function openQr() {
  const request = ++qrRequest
  error.value = ''
  try {
    const title = await fetchPublishedTitle(id)
    if (request !== qrRequest) return
    qrTitle.value = title
    qrModal.value = true
  } catch (reason) {
    if (request !== qrRequest) return
    error.value = message(reason)
  }
}
function closeQr() {
  qrModal.value = false
  qrTitle.value = ''
}
function leave(event: BeforeUnloadEvent) {
  if (changed.value) {
    event.preventDefault()
    event.returnValue = ''
  }
}
onBeforeRouteLeave(() => !changed.value || window.confirm('还有未保存的修改，确定离开此页面吗？'))
onMounted(() => {
  load()
  window.addEventListener('beforeunload', leave)
  document.addEventListener('pointerdown', closeThankYouMenuOutside)
  document.addEventListener('keydown', closeThankYouMenuOnEscape)
})
onBeforeUnmount(() => {
  qrRequest += 1
  clearTimeout(compareTimer)
  window.removeEventListener('beforeunload', leave)
  document.removeEventListener('pointerdown', closeThankYouMenuOutside)
  document.removeEventListener('keydown', closeThankYouMenuOnEscape)
})
</script>
<template>
  <LoadingState v-if="loading" />
  <div v-else class="survey-editor">
    <div class="page-heading editor-heading">
      <div>
        <RouterLink class="text-button" to="/surveys">← 返回问卷列表</RouterLink>
        <p class="eyebrow">问卷编辑</p>
        <h1>{{ draft?.title || '无标题问卷' }}</h1>
        <p v-if="survey" class="heading-note">
          {{ statusNames[survey.status] }} · 修订 {{ revision }} ·
          {{ changed ? '有未保存的修改' : '已保存' }}
        </p>
      </div>
      <div v-if="survey" class="actions editor-entity-actions">
        <div class="editor-secondary-actions">
          <TButton
            v-if="!survey.current_version_id"
            theme="danger"
            variant="text"
            type="button"
            :disabled="busy"
            @click="action = 'delete'"
          >
            删除草稿
          </TButton>
          <SurveyActionMenu
            :survey="survey"
            mode="editor"
            :busy="busy"
            :locked="changed"
            @select="runEntityMenuAction"
          />
        </div>
        <div class="editor-primary-actions">
          <TButton
            theme="default"
            variant="outline"
            type="submit"
            form="editor-form"
            :disabled="locked || !changed"
          >
            {{ busy ? '正在处理…' : '保存修改' }}
          </TButton>
          <TButton
            theme="primary"
            type="button"
            :disabled="locked || changed"
            @click="preparePublish"
          >
            {{ survey.current_version_id ? '发布新版本' : '发布问卷' }}
          </TButton>
        </div>
      </div>
    </div>
    <ErrorNotice :message="error" :retry="!survey" @retry="load" />
    <div v-if="conflict" class="notice">
      <div class="grow">当前编辑内容已保留。可以先下载草稿，再读取服务器上的最新内容。</div>
      <div class="actions">
        <TButton theme="default" variant="outline" type="button" @click="exportDraft">
          下载当前草稿
        </TButton>
        <TButton theme="default" variant="outline" type="button" @click="reload">重新加载</TButton>
      </div>
    </div>
    <div v-if="survey?.taken_down" class="notice">问卷已被管理员下架，暂不接受新提交。</div>
    <div v-if="survey?.status === 'archived'" class="notice">
      这份问卷已归档，可以查看答卷或复制为新问卷。
    </div>
    <nav v-if="survey && draft" class="workspace-nav" aria-label="问卷编辑工作区">
      <TRadioGroup
        :value="workspace"
        class="workspace-tabs"
        theme="button"
        variant="outline"
        role="radiogroup"
        aria-label="编辑步骤"
        @change="selectWorkspace"
      >
        <TRadioButton v-for="tab in workspaceTabs" :key="tab.id" :value="tab.id">
          <Icon :name="tab.icon" />
          <span>{{ tab.label }}</span>
          <span v-if="tab.id === 'questions'" class="workspace-count">
            {{ draft.questions.length }}
          </span>
          <span v-else-if="tab.id === 'logic' && draft.logic" class="workspace-indicator"></span>
        </TRadioButton>
      </TRadioGroup>
      <TButton
        theme="default"
        variant="text"
        type="button"
        :disabled="locked || textPending"
        @click="templateDialog = true"
      >
        <template #icon><Icon name="spark" /></template>
        从模板开始
      </TButton>
    </nav>
    <div v-if="textPending" class="notice">
      <div class="grow">有尚未应用的文本规则；保存时会询问应用或忽略这段草稿。</div>
      <TButton theme="default" variant="outline" type="button" @click="workspace = 'logic'">
        回到文本规则
      </TButton>
    </div>
    <div
      v-if="survey && draft"
      class="editor-layout"
      :class="{ 'is-wide': workspace !== 'questions', 'is-settings': workspace === 'settings' }"
    >
      <form
        v-show="workspace === 'questions' || workspace === 'logic'"
        id="editor-form"
        ref="editorForm"
        class="editor-main"
        novalidate
        @submit.prevent="save"
        @keydown="keepPickerEnterInForm"
      >
        <fieldset :disabled="locked">
          <div v-show="workspace === 'questions'" id="question-design" tabindex="-1">
            <div v-if="questionWorkspaceDiagnostic" class="editor-piping-banner" role="alert">
              <div class="grow">
                <strong>{{ questionWorkspaceDiagnostic.message }}</strong>
                <span class="hint">{{ questionWorkspaceDiagnostic.path }}</span>
              </div>
              <TButton
                theme="default"
                variant="outline"
                type="button"
                :disabled="locked"
                @click="locateDiagnosticTarget(questionWorkspaceDiagnostic.target)"
              >
                定位问题
              </TButton>
            </div>
            <section class="panel form-stack">
              <div class="actions between">
                <h2>问卷信息</h2>
                <span class="hint">先把想了解的事说清楚</span>
              </div>
              <label class="field">
                问卷标题
                <TInput
                  id="survey-title"
                  v-model="draft.title"
                  input-class="document-title-input"
                  placeholder="为问卷起一个清晰的标题"
                  :disabled="locked"
                />
              </label>
              <label class="field">
                调查说明
                <TTextarea
                  id="survey-description"
                  v-model="draft.description"
                  class="survey-textarea"
                  placeholder="介绍背景、填写方式或预计用时"
                  :disabled="locked"
                />
              </label>
              <label class="field">
                数据收集目的
                <span class="hint">发布前必填，填写者将在作答前看到这段说明。</span>
                <TTextarea
                  id="survey-purpose"
                  v-model="draft.purpose"
                  class="survey-textarea"
                  placeholder="为什么收集这些信息？将如何使用？"
                  :disabled="locked"
                />
              </label>
              <div class="field">
                <div class="field-head">
                  <label for="survey-thank-you">提交结束语</label>
                  <div ref="thankYouPipingPicker" class="piping-picker">
                    <button
                      type="button"
                      class="piping-trigger"
                      :disabled="locked"
                      :aria-expanded="thankYouMenuOpen"
                      aria-haspopup="menu"
                      @click="thankYouMenuOpen = !thankYouMenuOpen"
                    >
                      ＋ 插入引用
                      <code>&#123;&#123;…&#125;&#125;</code>
                    </button>
                    <div v-if="thankYouMenuOpen" class="piping-menu" role="menu">
                      <template v-if="thankYouPipingOptions.length">
                        <button
                          v-for="item in thankYouPipingOptions"
                          :key="`${item.category}-${item.id}`"
                          type="button"
                          class="piping-menu-item"
                          role="menuitem"
                          @click="insertThankYouPiping(item)"
                        >
                          <span class="piping-menu-top">
                            <code>{{ item.snippet }}</code>
                            <span v-if="item.needsFallback" class="piping-fallback-tag">
                              跨分支 · 自动兜底
                            </span>
                          </span>
                          <span class="piping-menu-label">{{ item.label }}</span>
                        </button>
                      </template>
                      <p v-else class="piping-menu-empty">暂无可引用的题目或计算变量。</p>
                    </div>
                  </div>
                </div>
                <input
                  id="survey-thank-you"
                  ref="thankYouInput"
                  v-model="draft.thank_you"
                  placeholder="感谢你的认真回答，可用 {{q1}} 引用答卷内容。"
                />
                <p v-if="thankYouError" class="field-error" role="alert">{{ thankYouError }}</p>
              </div>
            </section>
            <QuestionEditor
              v-for="(question, index) in draft.questions"
              :key="question.id"
              :model-value="question"
              :index="index"
              :total="draft.questions.length"
              :disabled="locked"
              :has-rule="!!draft.logic?.rules.some((rule) => rule.question_id === question.id)"
              :piping-options="questionPipingOptions"
              :error="questionError(question.id)"
              @update:model-value="draft.questions[index] = $event"
              @move="move(index, $event)"
              @duplicate="duplicateQuestion(question, draft)"
              @remove="remove(question.id)"
              @rule="editRule(question.id)"
            />
            <div v-if="!draft.questions.length" class="empty-state mt">
              <Icon name="document" />
              <h3>添加你的第一个问题</h3>
              <p>单选、多选、文本、数字、评分与矩阵量表，选择适合的提问方式。</p>
              <TButton
                theme="default"
                variant="outline"
                type="button"
                :disabled="locked"
                @click="templateDialog = true"
              >
                使用含规则的问卷模板
              </TButton>
            </div>
            <button
              type="button"
              class="add-question"
              :disabled="locked || draft.questions.length >= 100"
              @click="add('single_choice')"
            >
              ＋ 添加题目
            </button>
          </div>
          <div v-show="workspace === 'logic'">
            <LogicEditor
              :key="editorKey"
              ref="logicEditor"
              v-model="draft.logic"
              :questions="draft.questions"
              :disabled="locked"
              @pending="textPending = $event"
            />
          </div>
        </fieldset>
      </form>
      <DraftPreview v-if="workspace === 'preview'" :document="draft" :text-pending="textPending" />
      <aside v-show="workspace === 'questions' || workspace === 'settings'" class="editor-aside">
        <section v-show="workspace === 'questions'" class="panel">
          <div class="panel-header">
            <h2>添加题目</h2>
            <span class="hint">{{ draft.questions.length }} / 100</span>
          </div>
          <div class="question-palette">
            <button
              v-for="(label, type) in questionNames"
              :key="type"
              class="palette-button"
              :disabled="locked || draft.questions.length >= 100"
              @click="add(type)"
            >
              <Icon
                :name="
                  type === 'rating'
                    ? 'spark'
                    : type === 'number'
                      ? 'chart'
                      : type === 'multiple_choice' || type === 'matrix_single'
                        ? 'grid'
                        : 'document'
                "
              />
              {{ label }}
            </button>
          </div>
          <div v-if="draft.questions.length" class="question-outline">
            <h3>题目大纲</h3>
            <nav aria-label="定位题目">
              <button
                v-for="(question, index) in draft.questions"
                :key="question.id"
                type="button"
                @click="locateQuestion(question.id)"
              >
                <span>{{ String(index + 1).padStart(2, '0') }}</span>
                <span class="truncate">{{ question.title || '未命名题目' }}</span>
                <span
                  v-if="draft.logic?.rules.some((rule) => rule.question_id === question.id)"
                  class="outline-rule"
                  title="已配置规则"
                >
                  ·
                </span>
              </button>
            </nav>
          </div>
        </section>
        <section v-show="workspace === 'settings'" class="panel collection-panel">
          <div class="panel-header"><h2>回收设置</h2></div>
          <div class="form-stack">
            <label class="field">
              填写模式
              <TSelect
                :value="mode ?? undefined"
                :options="modeOptions"
                placeholder="未设置（请选择填写模式）"
                :disabled="locked || !!survey.current_version_id"
                @change="selectMode"
              />
            </label>
            <p class="hint">
              {{
                mode === null
                  ? '请选择填写模式（发布前必填）。'
                  : mode === 'anonymous'
                    ? '不关联账号，不承诺按自然人限次。'
                    : '需登录，每个账号跨版本仅限一次；不属于完全匿名。'
              }}首次发布后不能更改。
            </p>
            <div class="collection-divider form-stack">
              <div class="actions between">
                <div class="check-label">
                  <TSwitch
                    :value="isPublic"
                    :disabled="locked"
                    role="switch"
                    :aria-checked="isPublic"
                    aria-label="公开收录至校园问卷广场"
                    :tabindex="locked ? undefined : 0"
                    @change="setPublic"
                    @keydown="togglePublicFromKey"
                  />
                  <span @click="togglePublic">公开收录至校园问卷广场</span>
                </div>
                <span v-if="isPublic" class="card-plaza-tag">广场公开</span>
              </div>
              <label class="field">
                校园分类{{ isPublic ? '（公开收录必选）' : '（可选）' }}
                <TSelect
                  :value="category ?? ''"
                  :options="campusCategoryOptions"
                  :disabled="locked"
                  @change="selectCategory"
                />
              </label>
              <p v-if="plazaCategoryError" class="danger-text hint" role="alert">
                {{ plazaCategoryError }}
              </p>
              <p v-else class="hint">
                开启后，问卷在「回收中」且未过期、未满额时将在校园问卷广场公开展出已发布版本标题与说明，不暴露草稿或发布者身份。
              </p>
            </div>

            <SurveyTime v-model="openAt" label="定时开放时间（北京时间）" :disabled="locked" />
            <p v-if="openAtError" class="danger-text hint">{{ openAtError }}</p>
            <p v-else class="hint">
              留空表示发布后立即开放；到达开放时间前，受访端仅展示倒计时与收集说明，不暴露题面。
            </p>
            <SurveyTime v-model="deadline" label="截止时间（北京时间）" :disabled="locked" />
            <p class="hint">留空表示不设截止时间。延长截止时间后，已关闭问卷需手动恢复回收。</p>

            <div class="collection-divider">
              <label class="field">
                有效回收份数上限
                <input
                  v-model="maxResponses"
                  inputmode="numeric"
                  placeholder="留空表示不限份数"
                  :disabled="locked"
                  @keydown.enter="submitOnQuotaEnter"
                />
              </label>
              <p v-if="maxResponsesError" class="danger-text hint">{{ maxResponsesError }}</p>
              <div v-if="survey.max_responses != null" class="quota-progress-box">
                <div class="actions between">
                  <span class="mono">
                    已收有效答卷 {{ survey.complete_count }} / {{ survey.max_responses }} 份
                  </span>
                  <span
                    class="mono"
                    :class="survey.complete_count >= survey.max_responses ? 'danger-text' : 'hint'"
                  >
                    {{ quotaRatio }}%
                  </span>
                </div>
                <div class="quota-bar" aria-hidden="true">
                  <div
                    class="quota-bar-fill"
                    :class="{ 'is-full': survey.complete_count >= survey.max_responses }"
                    :style="{ width: `${quotaRatio}%` }"
                  />
                </div>
              </div>
              <p v-else-if="survey.current_version_id" class="hint mono">
                当前已收有效答卷 {{ survey.complete_count }} 份（未设上限）。
              </p>
              <p class="hint">
                仅统计正常完成答卷，甄别淘汰不占名额，满额自动关闭；如需继续回收，调高或清空上限后点击「恢复回收」。
              </p>
            </div>

            <div class="collection-divider form-stack">
              <div class="actions between access-code-header">
                <div class="access-code-status">
                  <Icon name="lock" />
                  <span>访问口令门禁</span>
                  <span
                    class="access-status-pill"
                    :class="{
                      'is-active': survey.has_access_code && !clearAccessCode,
                      'is-clearing': clearAccessCode,
                    }"
                  >
                    {{
                      clearAccessCode
                        ? '待清除（保存后生效）'
                        : survey.has_access_code
                          ? '当前状态：已启用口令保护'
                          : '当前状态：未启用'
                    }}
                  </span>
                </div>
                <TButton
                  v-if="survey.has_access_code && !clearAccessCode"
                  theme="danger"
                  variant="text"
                  type="button"
                  :disabled="locked"
                  @click="requestClearAccessCode"
                >
                  清除口令
                </TButton>
                <TButton
                  v-else-if="clearAccessCode"
                  theme="default"
                  variant="text"
                  type="button"
                  :disabled="locked"
                  @click="clearAccessCode = false"
                >
                  撤销清除
                </TButton>
              </div>
              <label class="field">
                {{ survey.has_access_code ? '修改访问口令' : '设置访问口令' }}
                <TInput
                  v-model="accessCodeInput"
                  input-class="mono"
                  :maxlength="16"
                  autocomplete="off"
                  :placeholder="
                    survey.has_access_code
                      ? '输入新的 4–16 位字母或数字（留空保持原口令）'
                      : '输入 4–16 位英文字母或数字（留空不启用）'
                  "
                  :disabled="locked"
                  @enter="submitOnEnter"
                />
              </label>
              <p v-if="accessCodeError" class="danger-text hint">{{ accessCodeError }}</p>
              <p v-else class="hint">
                服务端仅保存口令摘要，不回显明文；启用后填写者须输入正确口令方可读取题面与提交。
              </p>
            </div>

            <p v-if="changed" class="accent hint">保存修改后即可发布。</p>
          </div>
          <p class="hint">
            状态管理、导出与删除草稿常驻在本页顶部固定栏，无需回到本步骤；这里只调整回收参数。
          </p>
          <div
            v-if="survey.current_version_id && survey.status !== 'unpublished'"
            class="share-box"
          >
            <label class="field">
              填写链接
              <input :value="shareLink(id)" readonly @focus="selectInputText" />
            </label>
            <div class="actions">
              <TButton theme="default" variant="text" type="button" @click="openQr">
                <template #icon><Icon name="qr" /></template>
                二维码与海报
              </TButton>
              <TButton theme="default" variant="text" type="button" @click="copyLink">
                复制链接
              </TButton>
              <a class="text-button" :href="shareLink(id)" target="_blank" rel="noopener">
                打开填写页
                <Icon name="up-right" />
              </a>
            </div>
          </div>
          <p class="hint mt">最近保存：{{ dateTime(survey.updated_at) }}</p>
        </section>
      </aside>
    </div>
  </div>
  <Modal v-if="textDraftDialog" title="文本规则尚未应用" @close="chooseTextDraft('cancel')">
    <p class="subtle mb">
      文本 DSL 中还有未写回可视化规则的修改。请选择这次保存要采用哪一种草稿；取消不会丢弃任何内容。
    </p>
    <ul class="hint mb">
      <li>应用并保存：先把文本规则写回可视化规则，再保存草稿。</li>
      <li>忽略草稿保存：放弃这段文本修改，按当前可视化规则保存。</li>
      <li>取消保存：回到编辑器，可继续修改文本或先试填确认。</li>
    </ul>
    <div class="actions between">
      <div class="actions">
        <TButton theme="default" variant="outline" type="button" @click="chooseTextDraft('cancel')">
          取消保存
        </TButton>
        <TButton theme="danger" variant="text" type="button" @click="chooseTextDraft('discard')">
          忽略草稿保存
        </TButton>
      </div>
      <TButton theme="primary" type="button" @click="chooseTextDraft('apply')">应用并保存</TButton>
    </div>
  </Modal>
  <Modal v-if="templateDialog" title="选择一个问卷起点" wide @close="templateDialog = false">
    <p class="subtle mb">模板包含可直接试填的题目和规则，应用后可以自由修改。</p>
    <SurveyTemplatePicker v-model="selectedTemplate" :allow-blank="false" :disabled="locked" />
    <p class="hint mt">
      {{
        draft?.questions.length
          ? '应用将替换当前题目、规则与问卷说明，保留问卷标题。保存后生效。'
          : '应用后可在“规则与跳题”查看配置，在“试填预览”体验效果。'
      }}
    </p>
    <div class="actions between mt">
      <TButton theme="default" variant="outline" type="button" @click="templateDialog = false">
        取消
      </TButton>
      <TButton
        :theme="draft?.questions.length ? 'danger' : 'primary'"
        :variant="draft?.questions.length ? 'text' : 'base'"
        type="button"
        :disabled="locked || !selectedTemplate || textPending"
        @click="applyTemplate"
      >
        {{ draft?.questions.length ? '替换并应用模板' : '应用模板' }}
      </TButton>
    </div>
  </Modal>
  <SurveyActionDialog
    v-if="action"
    :action="action"
    :busy="busy"
    @confirm="performAction"
    @close="action = null"
  >
    <p v-if="action === 'publish'" class="notice">
      将发布修订 {{ revision }}，共 {{ draft?.questions.length }} 道题。
    </p>
  </SurveyActionDialog>
  <QrShareModal
    v-if="qrModal && survey"
    :survey-id="id"
    :title="qrTitle"
    :open-at="survey.open_at"
    :deadline="survey.deadline"
    :has-access-code="survey.has_access_code"
    :max-responses="survey.max_responses"
    :complete-count="survey.complete_count"
    @close="closeQr"
  />
</template>
<style scoped>
.editor-heading {
  align-items: flex-end;
  flex-wrap: wrap;
  gap: 10px 16px;
}
.editor-heading > div:first-child {
  flex: 1 1 280px;
  min-width: 0;
}
.editor-heading h1 {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.editor-entity-actions {
  justify-content: flex-end;
}
.editor-secondary-actions,
.editor-primary-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}
.workspace-tabs {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  width: auto;
  max-width: 100%;
}
.workspace-tabs :deep(.t-radio-button__label) {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}
.survey-textarea :deep(.t-textarea__inner) {
  min-height: 92px;
  line-height: 1.75;
}
@media (max-width: 760px) {
  .editor-heading > div:first-child {
    width: 100%;
    flex: 0 0 auto;
  }
  .editor-heading h1 {
    white-space: normal;
    overflow-wrap: anywhere;
  }
  .editor-entity-actions {
    width: 100%;
  }
  .workspace-tabs {
    width: 100%;
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
</style>
