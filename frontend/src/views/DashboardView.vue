<!-- [入口在哪] 首页宣纸横幅的「新建问卷 / 模板库」，以及工作台、我的问卷、已归档页共用的状态筛选、搜索、表格/卡片与行内「编辑 / 统计 / 更多」操作。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 创建弹窗可随时取消；删除草稿、关闭回收、恢复回收与归档都绑定在问卷实体行内更多菜单，并以分隔线隔开后由 SurveyActionDialog 二次确认。 -->
<!-- [主提交通道在哪] 首页横幅与列表页头右侧的「新建问卷」是唯一主按钮；模板库与空态入口为次级按钮，创建弹窗内右侧单独承载「创建草稿」。 -->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import {
  Button as TButton,
  Empty as TEmpty,
  Input as TInput,
  RadioButton as TRadioButton,
  RadioGroup as TRadioGroup,
  Statistic as TStatistic,
  Table as TTable,
  Tag as TTag,
  type PrimaryTableCol,
} from 'tdesign-vue-next'
import { api, message, query } from '../api'
import { useResource } from '../resource'
import { categoryNames, dateTime, shareLink, statusNames } from '../format'
import { useNotice } from '../stores'
import type { Page, Status, SurveyCounts, SurveyDetail, SurveySummary } from '../types'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import QrShareModal from '../components/QrShareModal.vue'
import SurveyActionDialog from '../components/SurveyActionDialog.vue'
import ErrorNotice from '../components/ErrorNotice.vue'
import LoadingState from '../components/LoadingState.vue'
import Pagination from '../components/Pagination.vue'
import SurveyRowActions from '../components/SurveyRowActions.vue'
import SurveyTemplatePicker from '../components/SurveyTemplatePicker.vue'
import { createSurveyTemplate, surveyTemplates } from '../survey-templates'
import type { SurveyTemplateId } from '../survey-templates'
import {
  deleteSurvey,
  surveyActionMessage,
  transitionSurvey,
  type CardAction,
} from '../survey-actions'
import { fetchPublishedTitle } from '../published-title'

type ViewMode = 'grid' | 'list'
type CreateSource = 'blank' | 'template'
type TagTheme = 'default' | 'primary' | 'success' | 'warning' | 'danger'
type MetricTone = 'total' | 'jade' | 'amber' | 'indigo'
interface DashboardMetric {
  key: string
  label: string
  value: number
  ready: boolean
  icon: string
  tone: MetricTone
}

const route = useRoute()
const router = useRouter()
const notice = useNotice()
const archived = computed(() => route.name === 'archive')
const isHome = computed(() => route.name === 'home')
const todayLabel = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'full' }).format(new Date())
const PAGE_SIZE = 12
const page = ref(1)
const filter = ref<Status | ''>(archived.value ? 'archived' : '')
const keyword = ref('')
const filtered = computed(
  () => Boolean(keyword.value) || (!archived.value && Boolean(filter.value)),
)
const title = ref('')
const view = ref<ViewMode>('list')
const narrowQuery = window.matchMedia('(max-width: 1080px)')
const narrow = ref(narrowQuery.matches)
function onNarrowChange(event: MediaQueryListEvent) {
  narrow.value = event.matches
}
narrowQuery.addEventListener('change', onNarrowChange)
const useTable = computed(() => view.value === 'list' && !narrow.value)
const creating = ref(false)
const createSource = ref<CreateSource>('blank')
const newTitle = ref('')
const titleInput = ref<{ focus: () => void } | null>(null)
const templatePicker = ref<HTMLElement | null>(null)
const selectedTemplate = ref<SurveyTemplateId | null>(null)
watch(selectedTemplate, (current, previous) => {
  const previousTitle = surveyTemplates.find((template) => template.id === previous)?.title ?? ''
  if (!newTitle.value || newTitle.value === previousTitle)
    newTitle.value = surveyTemplates.find((template) => template.id === current)?.title ?? ''
})
const busy = ref(false)
const actionError = ref('')
const statuses: readonly Status[] = ['unpublished', 'collecting', 'closed', 'archived']
const statusThemes: Record<Status, TagTheme> = {
  unpublished: 'warning',
  collecting: 'success',
  closed: 'default',
  archived: 'default',
}
const columns = [
  { colKey: 'survey', title: '问卷' },
  { colKey: 'status', title: '状态', width: 100 },
  { colKey: 'progress', title: '答卷进度', width: 150 },
  { colKey: 'time', title: '时间', width: 230 },
  { colKey: 'actions', title: '操作', width: 168, align: 'right' },
] satisfies PrimaryTableCol[]
const list = useResource(
  () =>
    api<Page<SurveySummary>>(
      `/api/surveys${query({ title: keyword.value, status: filter.value, page: page.value, page_size: PAGE_SIZE })}`,
    ),
  [page, filter, keyword],
)
const counts = useResource(() => api<SurveyCounts>('/api/surveys/counts'), [])
const total = computed(() =>
  counts.data.value
    ? Object.values(counts.data.value).reduce((sum, value) => sum + value, 0)
    : null,
)
const listTitle = computed(() =>
  archived.value ? '归档问卷' : isHome.value ? '最近问卷' : '我的问卷',
)
const metrics = computed<DashboardMetric[]>(() => {
  const data = counts.data.value
  return [
    {
      key: 'total',
      label: '全部问卷',
      value: total.value ?? 0,
      ready: total.value !== null,
      icon: 'forms',
      tone: 'total',
    },
    {
      key: 'collecting',
      label: statusNames.collecting,
      value: data?.collecting ?? 0,
      ready: data !== null,
      icon: 'collect',
      tone: 'jade',
    },
    {
      key: 'unpublished',
      label: statusNames.unpublished,
      value: data?.unpublished ?? 0,
      ready: data !== null,
      icon: 'document',
      tone: 'amber',
    },
    {
      key: 'archived',
      label: statusNames.archived,
      value: data?.archived ?? 0,
      ready: data !== null,
      icon: 'archive',
      tone: 'indigo',
    },
  ]
})
watch([filter, keyword], () => {
  page.value = 1
})
function isStatus(value: string): value is Status {
  return statuses.some((status) => status === value)
}
function changeFilter(value: string | number | boolean) {
  filter.value = typeof value === 'string' && isStatus(value) ? value : ''
}
function changeView(value: string | number | boolean) {
  if (value === 'list' || value === 'grid') view.value = value
}
function search() {
  keyword.value = title.value.trim()
  page.value = 1
}
function clearSearch() {
  title.value = ''
  keyword.value = ''
  page.value = 1
}
async function refresh() {
  await Promise.all([list.refresh(), counts.refresh()])
}
function openCreate(source: CreateSource = 'blank') {
  actionError.value = ''
  createSource.value = source
  const template = source === 'template' ? surveyTemplates[0] : undefined
  newTitle.value = template?.title ?? ''
  selectedTemplate.value = template?.id ?? null
  creating.value = true
  nextTick(() => {
    if (!template) {
      titleInput.value?.focus()
      return
    }
    templatePicker.value
      ?.querySelector<HTMLButtonElement>('.template-card[aria-pressed="true"]')
      ?.focus()
  })
}
function closeCreate() {
  if (busy.value) return
  creating.value = false
  actionError.value = ''
}
async function create() {
  if (busy.value) return
  const trimmedTitle = newTitle.value.trim()
  if (!trimmedTitle) {
    actionError.value = '请填写问卷标题。'
    titleInput.value?.focus()
    return
  }
  busy.value = true
  actionError.value = ''
  try {
    const survey = await api<SurveyDetail>('/api/surveys', 'POST', {
      document: { ...createSurveyTemplate(selectedTemplate.value), title: trimmedTitle },
    })
    creating.value = false
    notice.show('问卷草稿已创建。')
    await router.push(`/surveys/${survey.id}/edit`)
  } catch (error) {
    actionError.value = message(error)
  } finally {
    busy.value = false
  }
}
async function duplicate(id: string) {
  if (busy.value) return
  busy.value = true
  actionError.value = ''
  try {
    const copied = await api<SurveyDetail>(`/api/surveys/${id}/copy`, 'POST')
    notice.show('已复制为新的草稿。')
    await router.push(`/surveys/${copied.id}/edit`)
  } catch (error) {
    actionError.value = message(error)
  } finally {
    busy.value = false
  }
}
const pendingAction = ref<{ survey: SurveySummary; action: CardAction } | null>(null)
function confirmAction(survey: SurveySummary, act: CardAction) {
  if (busy.value) return
  actionError.value = ''
  pendingAction.value = { survey, action: act }
}
function closeAction() {
  pendingAction.value = null
  actionError.value = ''
}
async function performAction() {
  if (!pendingAction.value || busy.value) return
  const { survey, action: act } = pendingAction.value
  busy.value = true
  actionError.value = ''
  try {
    if (act === 'delete') await deleteSurvey(survey.id)
    else await transitionSurvey(survey.id, act)
    notice.show(surveyActionMessage(act))
    pendingAction.value = null
    await refresh()
    const latest = list.data.value?.total
    if (latest !== undefined)
      page.value = Math.min(page.value, Math.max(1, Math.ceil(latest / PAGE_SIZE)))
  } catch (error) {
    actionError.value = message(error)
  } finally {
    busy.value = false
  }
}
const qrTarget = ref<SurveySummary | null>(null)
const qrTitle = ref('')
let qrRequest = 0
async function openQr(survey: SurveySummary) {
  const request = ++qrRequest
  actionError.value = ''
  try {
    const publishedTitle = await fetchPublishedTitle(survey.id)
    if (request !== qrRequest) return
    qrTitle.value = publishedTitle
    qrTarget.value = survey
  } catch (reason) {
    if (request !== qrRequest) return
    actionError.value = message(reason)
  }
}
function closeQr() {
  qrTarget.value = null
  qrTitle.value = ''
}
onBeforeUnmount(() => {
  qrRequest += 1
  narrowQuery.removeEventListener('change', onNarrowChange)
})
function tableDateTime(value: string | null | undefined) {
  return dateTime(value).replace(/年|月/g, '/').replace('日', '')
}
function scheduleNote(survey: SurveySummary, compact = false) {
  const stamp = compact ? tableDateTime : dateTime
  const gap = compact ? '' : ' '
  if (survey.open_at && survey.deadline)
    return `${stamp(survey.open_at)}${gap}开放 · ${stamp(survey.deadline)}${gap}截止`
  if (survey.open_at) return `定时开放于 ${stamp(survey.open_at)}`
  if (survey.deadline) return `截止于 ${stamp(survey.deadline)}`
  return survey.mode ? '未设置截止时间' : '完成编辑后，发布你的第一个版本。'
}
function modeLabel(mode: SurveySummary['mode']): string {
  return mode === 'anonymous' ? '匿名填写' : mode === 'login_once' ? '登录限次' : '填写模式待设置'
}
function surveyMeta(survey: SurveySummary): string {
  const category = survey.category ? categoryNames[survey.category] : ''
  const extras = [
    category,
    modeLabel(survey.mode),
    survey.is_public ? '广场公开' : '',
    survey.has_access_code ? '口令保护' : '',
  ]
  return [...extras.filter(Boolean), `修订 ${survey.revision}`].join(' · ')
}
function progressLabel(survey: SurveySummary): string {
  if (survey.max_responses !== null)
    return `有效 ${survey.complete_count} / ${survey.max_responses} 份`
  return survey.current_version_id ? `有效 ${survey.complete_count} 份` : '草稿未发布'
}
function progressFull(survey: SurveySummary): boolean {
  return survey.max_responses !== null && survey.complete_count >= survey.max_responses
}
function progressPercent(survey: SurveySummary): string {
  const limit = survey.max_responses
  if (limit === null || limit <= 0) return '0%'
  return `${Math.round(Math.min(1, Math.max(0, survey.complete_count / limit)) * 100)}%`
}
async function copySurveyLink(survey: SurveySummary) {
  try {
    await navigator.clipboard.writeText(shareLink(survey.id))
    notice.show('填写链接已复制。')
  } catch {
    notice.show(`复制失败，请手动复制：${shareLink(survey.id)}`)
  }
}
</script>
<template>
  <div class="dashboard" :class="{ 'is-home': isHome }">
    <section v-if="isHome" class="hero" aria-labelledby="dashboard-title">
      <div class="hero-inner wrap">
        <div class="hero-content">
          <p class="hero-date mono">{{ todayLabel }}</p>
          <h1 id="dashboard-title" class="hero-title">问卷工作台</h1>
          <div class="actions hero-actions">
            <TButton type="button" theme="primary" @click="openCreate()">
              <template #icon><Icon name="plus" /></template>
              新建问卷
            </TButton>
            <TButton
              type="button"
              theme="default"
              variant="text"
              class="hero-template"
              @click="openCreate('template')"
            >
              模板库
              <template #suffix><Icon name="arrow" /></template>
            </TButton>
          </div>
        </div>
      </div>
    </section>
    <div class="wrap">
      <div v-if="!isHome" class="page-heading">
        <div>
          <p class="eyebrow">
            {{ archived ? 'ARCHIVE · 历史案卷归档' : 'SURVEY ARCHIVE & TELEMETRY' }}
          </p>
          <h1>{{ route.meta.title }}</h1>
          <p class="heading-note">
            {{ archived ? '查看已归档问卷与历史答卷。' : '管理问卷、查看回答，了解最新进展。' }}
          </p>
        </div>
        <TButton type="button" theme="primary" @click="openCreate()">
          <template #icon><Icon name="plus" /></template>
          新建问卷
        </TButton>
      </div>
      <section v-if="isHome" class="overview" aria-label="问卷概览">
        <div v-for="metric in metrics" :key="metric.key" class="metric-cell">
          <TStatistic v-if="metric.ready" :value="metric.value" unit="份">
            <template #title>
              <span class="metric-label">
                <span class="metric-icon" :class="`tone-${metric.tone}`" aria-hidden="true">
                  <Icon :name="metric.icon" />
                </span>
                {{ metric.label }}
              </span>
            </template>
          </TStatistic>
          <div v-else class="metric-fallback">
            <span class="metric-label">
              <span class="metric-icon" :class="`tone-${metric.tone}`" aria-hidden="true">
                <Icon :name="metric.icon" />
              </span>
              {{ metric.label }}
            </span>
            <span class="metric-fallback-value mono" aria-label="暂无数据">—</span>
          </div>
        </div>
      </section>
      <ErrorNotice :message="counts.error.value" retry @retry="counts.refresh" />
      <section class="panel surveys-panel" aria-labelledby="survey-list-title">
        <div class="list-head">
          <div class="list-title">
            <h2 id="survey-list-title">{{ listTitle }}</h2>
            <span class="list-count mono">{{ list.data.value?.total ?? '—' }}</span>
          </div>
          <TButton
            type="button"
            theme="default"
            variant="text"
            class="refresh-button"
            :loading="list.loading.value"
            :disabled="list.loading.value"
            @click="refresh"
          >
            <template #icon><Icon name="refresh" /></template>
            刷新
          </TButton>
        </div>
        <div class="list-toolbar">
          <div class="filter-scroll">
            <TRadioGroup
              class="filter-group"
              :model-value="filter"
              theme="button"
              variant="outline"
              size="small"
              aria-label="按状态筛选"
              @change="changeFilter"
            >
              <TRadioButton v-if="!archived" value="">
                全部
                <span v-if="total !== null" class="filter-count mono">{{ total }}</span>
              </TRadioButton>
              <template v-for="status in statuses" :key="status">
                <TRadioButton v-if="!archived || status === 'archived'" :value="status">
                  {{ statusNames[status] }}
                  <span v-if="counts.data.value" class="filter-count mono">
                    {{ counts.data.value[status] }}
                  </span>
                </TRadioButton>
              </template>
            </TRadioGroup>
          </div>
          <div class="list-tools">
            <form class="search-form" role="search" @submit.prevent="search">
              <label class="search-label">
                <span class="sr-only">搜索问卷标题</span>
                <TInput
                  v-model="title"
                  type="search"
                  placeholder="搜索问卷…"
                  clearable
                  @enter="search"
                  @clear="clearSearch"
                >
                  <template #prefix-icon><Icon name="search" /></template>
                </TInput>
              </label>
              <TButton
                type="submit"
                theme="default"
                variant="text"
                shape="square"
                aria-label="搜索"
              >
                <template #icon><Icon name="arrow" /></template>
              </TButton>
            </form>
            <TRadioGroup
              v-if="!narrow"
              :model-value="view"
              theme="button"
              variant="outline"
              size="small"
              aria-label="问卷显示方式"
              @change="changeView"
            >
              <TRadioButton value="list">
                <span class="view-option">
                  <Icon name="list" />
                  <span class="sr-only">列表视图</span>
                </span>
              </TRadioButton>
              <TRadioButton value="grid">
                <span class="view-option">
                  <Icon name="grid" />
                  <span class="sr-only">卡片视图</span>
                </span>
              </TRadioButton>
            </TRadioGroup>
          </div>
        </div>
        <ErrorNotice v-if="!creating" :message="actionError" />
        <ErrorNotice :message="list.error.value" retry @retry="list.refresh" />
        <LoadingState v-if="list.loading.value" />
        <template v-if="list.data.value">
          <template v-if="list.data.value.items.length">
            <TTable
              v-if="useTable"
              row-key="id"
              :data="list.data.value.items"
              :columns="columns"
              :disable-data-page="true"
              hover
            >
              <template #survey="{ row }: { row: SurveySummary }">
                <div class="survey-cell">
                  <span class="survey-icon" aria-hidden="true"><Icon name="document" /></span>
                  <div class="survey-main">
                    <RouterLink
                      class="survey-title"
                      :to="`/surveys/${row.id}/${row.status === 'archived' ? 'reports' : 'edit'}`"
                    >
                      {{ row.title || '无标题问卷' }}
                    </RouterLink>
                    <span class="survey-meta">{{ surveyMeta(row) }}</span>
                  </div>
                </div>
              </template>
              <template #status="{ row }: { row: SurveySummary }">
                <div class="status-tags">
                  <TTag :theme="statusThemes[row.status]" variant="light-outline" size="small">
                    {{ statusNames[row.status] }}
                  </TTag>
                  <TTag v-if="row.taken_down" theme="danger" variant="light-outline" size="small">
                    已下架
                  </TTag>
                </div>
              </template>
              <template #progress="{ row }: { row: SurveySummary }">
                <div class="progress-cell">
                  <span class="progress-label mono" :class="{ 'danger-text': progressFull(row) }">
                    {{ progressLabel(row) }}
                  </span>
                  <span v-if="row.max_responses !== null" class="progress-track" aria-hidden="true">
                    <span
                      class="progress-fill"
                      :class="{ 'is-full': progressFull(row) }"
                      :style="{ width: progressPercent(row) }"
                    ></span>
                  </span>
                  <span v-else-if="row.current_version_id" class="hint">未设限额</span>
                </div>
              </template>
              <template #time="{ row }: { row: SurveySummary }">
                <div class="time-cell">
                  <span class="time-updated mono">{{ tableDateTime(row.updated_at) }}</span>
                  <span class="hint">{{ scheduleNote(row, true) }}</span>
                </div>
              </template>
              <template #actions="{ row }: { row: SurveySummary }">
                <SurveyRowActions
                  :survey="row"
                  :busy="busy"
                  @qr="openQr"
                  @copy-link="copySurveyLink"
                  @duplicate="duplicate"
                  @action="confirmAction"
                />
              </template>
            </TTable>
            <div v-else class="survey-grid">
              <article v-for="survey in list.data.value.items" :key="survey.id" class="survey-card">
                <div class="card-head">
                  <span class="survey-icon" aria-hidden="true">
                    <Icon :name="survey.status === 'archived' ? 'archive' : 'document'" />
                  </span>
                  <div class="status-tags">
                    <TTag :theme="statusThemes[survey.status]" variant="light-outline" size="small">
                      {{ statusNames[survey.status] }}
                    </TTag>
                    <TTag
                      v-if="survey.taken_down"
                      theme="danger"
                      variant="light-outline"
                      size="small"
                    >
                      已下架
                    </TTag>
                  </div>
                </div>
                <h3 class="card-title">
                  <RouterLink
                    :to="`/surveys/${survey.id}/${survey.status === 'archived' ? 'reports' : 'edit'}`"
                  >
                    {{ survey.title || '无标题问卷' }}
                  </RouterLink>
                </h3>
                <p class="card-description">{{ scheduleNote(survey) }}</p>
                <p class="survey-meta">{{ surveyMeta(survey) }}</p>
                <div class="progress-cell">
                  <span
                    class="progress-label mono"
                    :class="{ 'danger-text': progressFull(survey) }"
                  >
                    {{ progressLabel(survey) }}
                  </span>
                  <span
                    v-if="survey.max_responses !== null"
                    class="progress-track"
                    aria-hidden="true"
                  >
                    <span
                      class="progress-fill"
                      :class="{ 'is-full': progressFull(survey) }"
                      :style="{ width: progressPercent(survey) }"
                    ></span>
                  </span>
                  <span v-else-if="survey.current_version_id" class="hint">未设限额</span>
                </div>
                <div class="card-footer">
                  <span class="card-updated mono">{{ dateTime(survey.updated_at) }}</span>
                  <SurveyRowActions
                    :survey="survey"
                    :busy="busy"
                    @qr="openQr"
                    @copy-link="copySurveyLink"
                    @duplicate="duplicate"
                    @action="confirmAction"
                  />
                </div>
              </article>
            </div>
          </template>
          <TEmpty v-else class="empty-state" type="empty">
            <template #image>
              <span class="empty-icon" aria-hidden="true"><Icon name="forms" /></span>
            </template>
            <template #title>
              {{
                filtered ? '没有匹配的问卷' : archived ? '暂无归档问卷' : '第一个好问题，从这里开始'
              }}
            </template>
            <template #description>
              {{
                filtered
                  ? '试试其他关键词或问卷状态。'
                  : archived
                    ? '归档后的问卷会出现在这里。'
                    : '创建问卷，收集你关心的答案。'
              }}
            </template>
            <template #action>
              <TButton
                v-if="!archived && !filtered"
                type="button"
                theme="default"
                variant="outline"
                @click="openCreate()"
              >
                <template #icon><Icon name="plus" /></template>
                新建问卷
              </TButton>
            </template>
          </TEmpty>
          <Pagination
            :page="page"
            :total="list.data.value.total"
            :page-size="PAGE_SIZE"
            :disabled="list.loading.value"
            @change="page = $event"
          />
        </template>
      </section>
    </div>
    <Modal
      v-if="creating"
      :title="createSource === 'template' ? '从模板创建' : '新建问卷'"
      wide
      :dismissible="!busy"
      @close="closeCreate"
    >
      <form class="form-stack" @submit.prevent="create">
        <ErrorNotice :message="actionError" />
        <p class="subtle">
          {{
            createSource === 'template'
              ? '已选中首个模板，可直接创建或改选其他模板。'
              : '从空白开始，或选择一个已配好规则的模板。'
          }}
        </p>
        <div ref="templatePicker">
          <SurveyTemplatePicker v-model="selectedTemplate" :disabled="busy" />
        </div>
        <label class="field">
          问卷标题
          <TInput
            ref="titleInput"
            v-model="newTitle"
            name="survey-title"
            autocomplete="off"
            placeholder="这一次，你想了解什么？"
            autofocus
            :disabled="busy"
            @enter="create"
          />
        </label>
        <p class="hint">
          {{
            selectedTemplate
              ? '创建后可以修改模板，在规则工作区调整条件与流程。'
              : '创建后可添加题目、配置规则并选择回收方式。'
          }}
        </p>
        <div class="actions between">
          <TButton
            type="button"
            theme="default"
            variant="outline"
            :disabled="busy"
            @click="closeCreate"
          >
            取消
          </TButton>
          <TButton type="submit" theme="primary" :loading="busy">
            {{ busy ? '正在创建…' : '创建草稿' }}
          </TButton>
        </div>
      </form>
    </Modal>
    <SurveyActionDialog
      v-if="pendingAction"
      :action="pendingAction.action"
      :busy="busy"
      :error="actionError"
      @confirm="performAction"
      @close="closeAction"
    >
      <p class="subtle mb">问卷：{{ pendingAction.survey.title || '无标题问卷' }}</p>
    </SurveyActionDialog>
    <QrShareModal
      v-if="qrTarget"
      :survey-id="qrTarget.id"
      :title="qrTitle"
      :open-at="qrTarget.open_at"
      :deadline="qrTarget.deadline"
      :has-access-code="qrTarget.has_access_code"
      :max-responses="qrTarget.max_responses"
      :complete-count="qrTarget.complete_count"
      @close="closeQr"
    />
  </div>
</template>
<style scoped>
.wrap {
  width: min(1184px, 90%);
  margin-inline: auto;
}
.dashboard:not(.is-home) .wrap {
  width: 100%;
}
.hero {
  position: relative;
  height: 235px;
  overflow: hidden;
  background: var(--bg-surface);
  isolation: isolate;
}
.hero::before {
  content: '';
  position: absolute;
  inset: 0 0 0 22%;
  background: url('../ink.jpg') center / cover no-repeat;
  mix-blend-mode: multiply;
  opacity: 0.88;
}
:root[data-theme='dark'] .hero::before {
  filter: invert(1) hue-rotate(180deg);
  mix-blend-mode: screen;
  opacity: 0.7;
}
.hero::after {
  content: '';
  position: absolute;
  inset: 0;
  z-index: 1;
  pointer-events: none;
  background: linear-gradient(
    90deg,
    var(--bg-surface) 0%,
    var(--bg-surface) 34%,
    color-mix(in srgb, var(--bg-surface) 78%, transparent) 52%,
    transparent 78%
  );
}
.hero-inner {
  position: relative;
  z-index: 2;
  display: flex;
  align-items: center;
  height: 100%;
}
.hero-content {
  max-width: min(560px, 100%);
}
.hero-date {
  margin: 0 0 10px;
  color: var(--text-secondary);
  font-size: 12px;
  letter-spacing: 0.08em;
}
.hero-title {
  color: var(--text-primary);
  font-family: var(--font-serif);
  font-weight: 700;
  font-size: clamp(34px, 4vw, 48px);
  line-height: 1.12;
  letter-spacing: 0.04em;
}
.hero-actions {
  align-items: center;
  gap: 14px;
  margin-top: 22px;
}
.hero-template {
  color: var(--accent);
}
.hero-template:hover {
  color: var(--accent-hover);
}
.overview {
  position: relative;
  z-index: 2;
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  margin-top: -24px;
  overflow: hidden;
  background: var(--bg-surface);
  border: 1px solid var(--border-hairline);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-card);
}
.metric-cell {
  min-width: 0;
  padding: 18px 22px;
}
.metric-cell + .metric-cell {
  border-left: 1px solid var(--border-hairline);
}
.metric-label {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
}
.metric-icon {
  display: inline-grid;
  place-items: center;
  flex: 0 0 auto;
  width: 26px;
  height: 26px;
  border-radius: var(--radius-xs);
}
.metric-icon .icon {
  width: 15px;
  height: 15px;
}
.tone-total {
  color: var(--text-primary);
  background: var(--bg-subtle);
}
.tone-jade {
  color: var(--jade);
  background: var(--jade-soft);
}
.tone-amber {
  color: var(--amber);
  background: var(--amber-soft);
}
.tone-indigo {
  color: var(--indigo);
  background: var(--indigo-soft);
}
.metric-fallback {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.metric-fallback-value {
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 28px;
  font-weight: 400;
  line-height: 1.15;
  font-variant-numeric: tabular-nums;
}
.surveys-panel {
  margin-top: 24px;
}
.list-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 14px;
}
.list-title {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
.list-count {
  display: inline-grid;
  place-items: center;
  min-width: 26px;
  height: 22px;
  padding: 0 7px;
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-xs);
  background: var(--bg-subtle);
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 600;
}
.refresh-button {
  color: var(--accent);
}
.list-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 14px;
  margin-bottom: 16px;
  padding-bottom: 14px;
  border-bottom: 1px solid var(--border-hairline);
}
.filter-scroll {
  min-width: 0;
  max-width: 100%;
  overflow-x: auto;
  padding-bottom: 2px;
}
.filter-group {
  flex-wrap: nowrap;
  width: max-content;
  max-width: none;
}
.filter-count {
  margin-left: 4px;
  color: var(--text-muted);
  font-size: 11px;
  font-weight: 500;
}
.list-tools {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  min-width: 0;
}
.search-form {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.search-label {
  width: 210px;
  max-width: 100%;
  min-width: 0;
}
.view-option {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
}
.view-option .icon {
  width: 16px;
  height: 16px;
}
.survey-cell {
  display: flex;
  align-items: flex-start;
  gap: 12px;
  min-width: 0;
}
.survey-icon {
  display: inline-grid;
  place-items: center;
  flex: 0 0 auto;
  width: 34px;
  height: 34px;
  border: 1px solid var(--border-hairline);
  border-radius: var(--radius-xs);
  background: var(--bg-subtle);
  color: var(--text-secondary);
}
.survey-icon .icon {
  width: 17px;
  height: 17px;
}
.survey-main {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}
.survey-title {
  color: var(--text-primary);
  font-family: var(--font-serif);
  font-size: 15px;
  font-weight: 700;
  line-height: 1.4;
  overflow-wrap: anywhere;
}
.survey-meta {
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.6;
  overflow-wrap: anywhere;
}
.status-tags {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  min-width: 0;
}
.progress-cell {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}
.progress-label {
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
  white-space: nowrap;
}
.progress-track {
  display: block;
  width: 100%;
  max-width: 150px;
  height: 4px;
  overflow: hidden;
  border-radius: 999px;
  background: var(--bg-subtle);
}
.progress-fill {
  display: block;
  height: 100%;
  border-radius: inherit;
  background: var(--jade);
}
.progress-fill.is-full {
  background: var(--rose);
}
.time-cell {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.time-updated {
  color: var(--text-secondary);
  font-size: 12px;
  white-space: nowrap;
}
.time-cell .hint {
  line-height: 1.5;
}
.survey-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 16px;
}
.survey-card {
  display: flex;
  flex-direction: column;
  min-width: 0;
  padding: 18px;
  border: 1px solid var(--border-hairline);
  border-radius: var(--radius-md);
  background: var(--bg-surface);
}
.survey-card:hover,
.survey-card:focus-within {
  border-color: var(--border-strong);
}
.card-head {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  margin-bottom: 12px;
  min-width: 0;
}
.card-head .status-tags {
  flex: 1;
}
.card-title {
  font-family: var(--font-serif);
  font-size: 17px;
  font-weight: 700;
  line-height: 1.4;
  overflow-wrap: anywhere;
}
.card-description {
  margin-top: 6px;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.6;
  overflow-wrap: anywhere;
}
.survey-card > .survey-meta {
  margin-top: 8px;
}
.survey-card > .progress-cell {
  margin-top: 12px;
  margin-bottom: 12px;
}
.card-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px 6px;
  margin-top: auto;
  padding-top: 12px;
  border-top: 1px solid var(--border-hairline);
}
.card-updated {
  color: var(--text-muted);
  font-size: 11px;
}
.empty-state {
  padding: 38px 16px;
  border: 1px dashed var(--border-strong);
  border-radius: var(--radius-md);
  background: var(--bg-surface);
}
.empty-icon {
  display: inline-grid;
  place-items: center;
  width: 48px;
  height: 48px;
  border: 1px solid var(--border-hairline);
  border-radius: 50%;
  background: var(--bg-subtle);
  color: var(--text-muted);
}
.empty-icon .icon {
  width: 24px;
  height: 24px;
}
@media (max-width: 1080px) {
  .survey-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
@media (max-width: 760px) {
  .hero-title {
    font-size: 32px;
  }
  .hero-actions {
    gap: 10px;
    margin-top: 18px;
  }
  .overview {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    margin-top: -18px;
  }
  .metric-cell {
    padding: 14px 15px;
  }
  .metric-cell:nth-child(3) {
    border-left: 0;
  }
  .metric-cell:nth-child(n + 3) {
    border-top: 1px solid var(--border-hairline);
  }
  .surveys-panel {
    padding: 16px;
  }
  .list-toolbar {
    align-items: stretch;
    flex-direction: column;
  }
  .list-tools {
    width: 100%;
  }
  .search-form {
    flex: 1;
  }
  .search-label {
    flex: 1;
    width: auto;
  }
}
@media (max-width: 700px) {
  .survey-grid {
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
  }
}
</style>
