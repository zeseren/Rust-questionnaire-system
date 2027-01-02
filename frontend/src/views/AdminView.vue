<!-- [入口在哪] 平台管理页的用户/问卷/审计表格；每行操作列就近提供启停、下架、查看题面。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 治理确认弹窗左侧「取消」可随时退出；长题面弹窗底部固定「关闭」。 -->
<!-- [主提交通道在哪] 确认弹窗右侧唯一主按钮：破坏性操作使用低权重 danger 描边按钮，正向恢复才用 primary。 -->
<!-- 管理员只访问治理接口；不通过此页面读取他人的答卷。 -->
<script setup lang="ts">
import { computed, ref, shallowRef, watch } from 'vue'
import {
  Button as TButton,
  Empty as TEmpty,
  Input as TInput,
  Select as TSelect,
  Table as TTable,
  Tag as TTag,
} from 'tdesign-vue-next'
import { api, message, query } from '../api'
import { categoryNames, dateTime, statusNames } from '../format'
import { useResource } from '../resource'
import { useAuth, useNotice } from '../stores'
import type {
  AdminSurvey,
  AdminUser,
  Audit,
  CampusCategory,
  Status,
  SurveyDocument,
} from '../types'
import ErrorNotice from '../components/ErrorNotice.vue'
import LoadingState from '../components/LoadingState.vue'
import Pagination from '../components/Pagination.vue'
import Modal from '../components/Modal.vue'
const auth = useAuth()
const notice = useNotice()
const tab = ref<'users' | 'surveys' | 'audits'>('users')
const labels = { users: '用户管理', surveys: '问卷治理', audits: '操作审计' }
const statuses: Status[] = ['unpublished', 'collecting', 'closed', 'archived']
const actionNames: Record<string, string> = {
  disable_user: '禁用账号',
  enable_user: '启用账号',
  take_down: '下架问卷',
  restore_survey: '恢复问卷',
}
const statusOptions = [
  { label: '全部状态', value: '' },
  ...statuses.map((status) => ({ label: statusNames[status], value: status })),
]
const takenDownOptions = [
  { label: '全部', value: '' },
  { label: '已下架', value: 'true' },
  { label: '未下架', value: 'false' },
]
const actionOptions = [
  { label: '全部操作', value: '' },
  ...Object.entries(actionNames).map(([value, label]) => ({ label, value })),
]
type CategoryTagTheme = 'default' | 'primary' | 'warning' | 'danger' | 'success'
const categoryThemes: Record<CampusCategory, CategoryTagTheme> = {
  course_feedback: 'success',
  event_signup: 'primary',
  academic_research: 'default',
  campus_life: 'warning',
  self_assessment: 'danger',
}
const userColumns = [
  { colKey: 'username', title: '用户 / 账号 ID', width: 320 },
  { colKey: 'role', title: '角色', width: 110 },
  { colKey: 'status', title: '状态', width: 100 },
  { colKey: 'created_at', title: '创建时间', width: 200 },
  { colKey: 'actions', title: '操作', width: 100 },
]
const surveyColumns = [
  { colKey: 'title', title: '问卷', width: 220 },
  { colKey: 'owner', title: '发布者账号 ID', width: 320 },
  { colKey: 'plaza', title: '广场公开 / 分类', width: 200 },
  { colKey: 'status', title: '回收状态', width: 100 },
  { colKey: 'taken_down', title: '治理状态', width: 100 },
  { colKey: 'actions', title: '操作', width: 160 },
]
const auditColumns = [
  { colKey: 'created_at', title: '操作时间', width: 200 },
  { colKey: 'action', title: '操作', width: 120 },
  { colKey: 'reason', title: '原因', width: 300 },
  { colKey: 'target', title: '操作者 / 目标', width: 320 },
]
const page = ref(1)
// 筛选输入与已应用的取值分离，只有点击「应用筛选」才重新请求。
const surveyTitle = ref('')
const surveyStatus = ref<Status | ''>('')
const surveyTakenDown = ref<'' | 'true' | 'false'>('')
const auditAction = ref('')
const auditActor = ref('')
const auditTarget = ref('')
/** 账号 ID 与目标 ID 会直接拼进查询串，格式错误只会在后端换来一次必然 400。 */
const UUID_TEXT = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
const filterError = ref('')
const PAGE_SIZE = 20
function invalidUuid(value: string) {
  const trimmed = value.trim()
  return trimmed !== '' && !UUID_TEXT.test(trimmed)
}
function isStatusFilter(value: unknown): value is Status | '' {
  return typeof value === 'string' && (value === '' || statuses.some((status) => status === value))
}
function setSurveyStatus(value: unknown) {
  if (isStatusFilter(value)) surveyStatus.value = value
}
function isTakenDownFilter(value: unknown): value is '' | 'true' | 'false' {
  return typeof value === 'string' && (value === '' || value === 'true' || value === 'false')
}
function setSurveyTakenDown(value: unknown) {
  if (isTakenDownFilter(value)) surveyTakenDown.value = value
}
function setAuditAction(value: unknown) {
  if (typeof value === 'string') auditAction.value = value
}
const applied = ref({
  title: '',
  status: '' as Status | '',
  taken_down: '' as '' | 'true' | 'false',
  action: '',
  actor_id: '',
  target_id: '',
})
function applyFilters() {
  if (tab.value === 'audits' && (invalidUuid(auditActor.value) || invalidUuid(auditTarget.value))) {
    filterError.value = '账号 ID 与目标 ID 需要是 36 位连字符 UUID；留空表示不筛选。'
    return
  }
  filterError.value = ''
  page.value = 1
  // 只更新当前页签的筛选条件：隐藏页签里的输入（可能是非法文本）不能写进请求参数。
  const auditing = tab.value === 'audits'
  const appliedBefore = applied.value
  applied.value = {
    title: auditing ? appliedBefore.title : surveyTitle.value.trim(),
    status: auditing ? appliedBefore.status : surveyStatus.value,
    taken_down: auditing ? appliedBefore.taken_down : surveyTakenDown.value,
    action: auditing ? auditAction.value : appliedBefore.action,
    actor_id: auditing ? auditActor.value.trim() : appliedBefore.actor_id,
    target_id: auditing ? auditTarget.value.trim() : appliedBefore.target_id,
  }
}
function resetFilters() {
  surveyTitle.value = ''
  surveyStatus.value = ''
  surveyTakenDown.value = ''
  auditAction.value = ''
  auditActor.value = ''
  auditTarget.value = ''
  applyFilters()
}
type AdminListResult =
  | { kind: 'users'; total: number; items: AdminUser[] }
  | { kind: 'surveys'; total: number; items: AdminSurvey[] }
  | { kind: 'audits'; total: number; items: Audit[] }
const list = useResource<AdminListResult>(async () => {
  const suffix = query({
    page: page.value,
    page_size: PAGE_SIZE,
    ...(tab.value === 'surveys'
      ? {
          title: applied.value.title,
          status: applied.value.status,
          taken_down: applied.value.taken_down,
        }
      : tab.value === 'audits'
        ? {
            action: applied.value.action,
            actor_id: applied.value.actor_id,
            target_id: applied.value.target_id,
          }
        : {}),
  })
  if (tab.value === 'users') {
    const result = await api<{ total: number; items: AdminUser[] }>(`/api/admin/users${suffix}`)
    return { kind: 'users' as const, total: result.total, items: result.items }
  }
  if (tab.value === 'surveys') {
    const result = await api<{ total: number; items: AdminSurvey[] }>(`/api/admin/surveys${suffix}`)
    return { kind: 'surveys' as const, total: result.total, items: result.items }
  }
  const result = await api<{ total: number; items: Audit[] }>(`/api/admin/audits${suffix}`)
  return { kind: 'audits' as const, total: result.total, items: result.items }
}, [tab, page, applied])
const users = computed(() => {
  const data = list.data.value
  return data?.kind === 'users' ? data.items : undefined
})
const surveys = computed(() => {
  const data = list.data.value
  return data?.kind === 'surveys' ? data.items : undefined
})
const audits = computed(() => {
  const data = list.data.value
  return data?.kind === 'audits' ? data.items : undefined
})
const selected = shallowRef<
  { kind: 'users'; item: AdminUser } | { kind: 'surveys'; item: AdminSurvey } | null
>(null)
const reason = ref('')
const busy = ref(false)
const error = ref('')
const operation = computed(() =>
  selected.value?.kind === 'users'
    ? selected.value.item.disabled
      ? '启用账号'
      : '禁用账号'
    : selected.value?.item.taken_down
      ? '恢复问卷'
      : '下架问卷',
)
const destructive = computed(() => {
  const target = selected.value
  if (!target) return false
  return target.kind === 'users' ? !target.item.disabled : !target.item.taken_down
})
const detail = shallowRef<{
  survey: AdminSurvey
  published_document: SurveyDocument | null
} | null>(null)
const inspecting = ref(false)
const inspectingId = ref('')
const inspectError = ref('')
watch(tab, () => {
  page.value = 1
  error.value = ''
  filterError.value = ''
})
function choose(value: NonNullable<typeof selected.value>) {
  selected.value = value
  reason.value = ''
  error.value = ''
}
async function govern() {
  if (!selected.value || !reason.value.trim() || busy.value) return
  if (selected.value.kind === 'users' && selected.value.item.id === auth.user?.id) return
  busy.value = true
  error.value = ''
  try {
    const target = selected.value
    const body =
      target.kind === 'users'
        ? { disabled: !target.item.disabled, reason: reason.value.trim() }
        : { taken_down: !target.item.taken_down, reason: reason.value.trim() }
    await api(`/api/admin/${target.kind}/${target.item.id}`, 'PATCH', body)
    notice.show(`${operation.value}成功，操作已记录。`)
    selected.value = null
    await list.refresh()
    const total = list.data.value?.total
    if (total !== undefined)
      page.value = Math.min(page.value, Math.max(1, Math.ceil(total / PAGE_SIZE)))
  } catch (failure) {
    error.value = message(failure)
  } finally {
    busy.value = false
  }
}
async function inspect(id: string) {
  inspecting.value = true
  inspectingId.value = id
  detail.value = null
  inspectError.value = ''
  try {
    detail.value = await api(`/api/admin/surveys/${id}`)
  } catch (failure) {
    inspectError.value = message(failure)
  } finally {
    inspecting.value = false
  }
}
</script>
<template>
  <div class="page-heading">
    <div>
      <p class="eyebrow">PLATFORM GOVERNANCE &amp; AUDIT</p>
      <h1>平台管理</h1>
      <p class="heading-note">每一次治理操作，都有据可查。</p>
    </div>
    <TButton
      type="button"
      theme="default"
      variant="outline"
      :disabled="list.loading.value"
      @click="list.refresh"
    >
      刷新
    </TButton>
  </div>
  <div class="toolbar">
    <div class="tabs" role="group" aria-label="管理内容">
      <button
        v-for="(label, key) in labels"
        :key="key"
        type="button"
        class="tab"
        :aria-pressed="tab === key"
        @click="tab = key"
      >
        {{ label }}
      </button>
    </div>
  </div>
  <form v-if="tab !== 'users'" class="panel admin-filter" @submit.prevent="applyFilters">
    <template v-if="tab === 'surveys'">
      <label class="field">
        标题关键词
        <TInput v-model="surveyTitle" type="search" placeholder="按标题筛选" autocomplete="off" />
      </label>
      <label class="field">
        回收状态
        <TSelect
          :model-value="surveyStatus"
          :options="statusOptions"
          @update:model-value="setSurveyStatus"
        />
      </label>
      <label class="field">
        下架状态
        <TSelect
          :model-value="surveyTakenDown"
          :options="takenDownOptions"
          @update:model-value="setSurveyTakenDown"
        />
      </label>
    </template>
    <template v-else>
      <label class="field">
        操作类型
        <TSelect
          :model-value="auditAction"
          :options="actionOptions"
          @update:model-value="setAuditAction"
        />
      </label>
      <label class="field">
        操作者账号 ID
        <TInput
          v-model="auditActor"
          placeholder="36 位连字符 UUID，留空表示全部"
          autocomplete="off"
          :aria-invalid="invalidUuid(auditActor)"
        />
      </label>
      <label class="field">
        目标 ID
        <TInput
          v-model="auditTarget"
          placeholder="36 位连字符 UUID，留空表示全部"
          autocomplete="off"
          :aria-invalid="invalidUuid(auditTarget)"
        />
      </label>
    </template>
    <p v-if="filterError" class="accent hint" style="flex-basis: 100%">{{ filterError }}</p>
    <TButton type="button" theme="default" variant="text" @click="resetFilters">重置筛选</TButton>
    <TButton type="submit" theme="primary">应用筛选</TButton>
  </form>
  <ErrorNotice :message="list.error.value" retry @retry="list.refresh" />
  <LoadingState v-if="list.loading.value" />
  <template v-if="list.data.value">
    <div v-if="list.data.value.items.length" class="table-container">
      <TTable
        v-if="tab === 'users'"
        row-key="id"
        class="admin-table-users"
        :data="users ?? []"
        :columns="userColumns"
        :disable-data-page="true"
      >
        <template #username="{ row }: { row: AdminUser }">
          <div>{{ row.username }}</div>
          <code class="hint">{{ row.id }}</code>
        </template>
        <template #role="{ row }: { row: AdminUser }">
          {{ row.role === 'admin' ? '管理员' : '普通用户' }}
        </template>
        <template #status="{ row }: { row: AdminUser }">
          {{ row.disabled ? '已禁用' : '正常' }}
        </template>
        <template #created_at="{ row }: { row: AdminUser }">
          {{ dateTime(row.created_at) }}
        </template>
        <template #actions="{ row }: { row: AdminUser }">
          <TButton
            type="button"
            size="small"
            :theme="row.disabled ? 'default' : 'danger'"
            variant="text"
            :disabled="row.id === auth.user?.id"
            @click="choose({ kind: 'users', item: row })"
          >
            {{ row.disabled ? '启用' : '禁用' }}
          </TButton>
        </template>
      </TTable>
      <TTable
        v-else-if="tab === 'surveys'"
        row-key="id"
        class="admin-table-surveys"
        :data="surveys ?? []"
        :columns="surveyColumns"
        :disable-data-page="true"
      >
        <template #title="{ row }: { row: AdminSurvey }">
          {{ row.title || '无标题问卷' }}
        </template>
        <template #owner="{ row }: { row: AdminSurvey }">
          <code>{{ row.owner_id }}</code>
        </template>
        <template #plaza="{ row }: { row: AdminSurvey }">
          <div class="admin-plaza-tags">
            <TTag :theme="row.is_public ? 'success' : 'default'" variant="light" size="small">
              {{ row.is_public ? '广场公开' : '仅链接访问' }}
            </TTag>
            <TTag
              v-if="row.category"
              :theme="categoryThemes[row.category]"
              variant="light"
              size="small"
            >
              {{ categoryNames[row.category] }}
            </TTag>
          </div>
        </template>
        <template #status="{ row }: { row: AdminSurvey }">
          {{ statusNames[row.status] }}
        </template>
        <template #taken_down="{ row }: { row: AdminSurvey }">
          {{ row.taken_down ? '已下架' : '正常' }}
        </template>
        <template #actions="{ row }: { row: AdminSurvey }">
          <div class="actions">
            <TButton
              type="button"
              size="small"
              theme="default"
              variant="text"
              :disabled="inspecting"
              @click="inspect(row.id)"
            >
              查看题面
            </TButton>
            <span class="grow" aria-hidden="true"></span>
            <TButton
              type="button"
              size="small"
              :theme="row.taken_down ? 'default' : 'danger'"
              variant="text"
              @click="choose({ kind: 'surveys', item: row })"
            >
              {{ row.taken_down ? '恢复' : '下架' }}
            </TButton>
          </div>
        </template>
      </TTable>
      <TTable
        v-else
        row-key="id"
        class="admin-table-audits"
        :data="audits ?? []"
        :columns="auditColumns"
        :disable-data-page="true"
      >
        <template #created_at="{ row }: { row: Audit }">
          {{ dateTime(row.created_at) }}
        </template>
        <template #action="{ row }: { row: Audit }">
          {{ actionNames[row.action] || row.action }}
        </template>
        <template #reason="{ row }: { row: Audit }">
          <span class="plain-text">{{ row.reason }}</span>
        </template>
        <template #target="{ row }: { row: Audit }">
          <code>
            {{ row.actor_id }}
            <br />
            {{ row.target_id }}
          </code>
        </template>
      </TTable>
    </div>
    <TEmpty v-else class="empty-state" type="empty">
      <template #title>暂无记录</template>
      <template #description>当前列表没有可展示的内容。</template>
      <template #action>
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :disabled="list.loading.value"
          @click="list.refresh"
        >
          重新加载
        </TButton>
      </template>
    </TEmpty>
    <Pagination
      :page="page"
      :total="list.data.value.total"
      :page-size="PAGE_SIZE"
      @change="page = $event"
    />
  </template>
  <Modal v-if="selected" :title="operation" :dismissible="!busy" @close="selected = null">
    <form class="form-stack" @submit.prevent="govern">
      <p class="subtle">
        {{ selected.kind === 'users' ? selected.item.username : selected.item.title }}
        <br />
        {{
          selected.kind === 'surveys' && selected.item.taken_down
            ? '恢复只解除下架，不会自动恢复已关闭或已归档问卷的回收。'
            : selected.kind === 'users' && !selected.item.disabled
              ? '禁用后现有会话失效，该用户发布的问卷暂停接收新提交。'
              : '请填写具体原因，操作将记录在审计中。'
        }}
      </p>
      <ErrorNotice :message="error" />
      <label class="field">
        操作原因
        <textarea
          v-model="reason"
          required
          autofocus
          :disabled="busy"
          placeholder="说明本次操作的原因"
        />
      </label>
      <div class="actions between">
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :disabled="busy"
          @click="selected = null"
        >
          取消
        </TButton>
        <TButton
          type="submit"
          :theme="destructive ? 'danger' : 'primary'"
          :variant="destructive ? 'outline' : 'base'"
          :disabled="busy || !reason.trim()"
        >
          {{ busy ? '正在处理…' : `确认${operation}` }}
        </TButton>
      </div>
    </form>
  </Modal>
  <Modal v-if="inspectingId" title="问卷治理详情" wide @close="inspectingId = ''">
    <LoadingState v-if="inspecting" />
    <ErrorNotice :message="inspectError" />
    <template v-if="detail">
      <h2>{{ detail.survey.title || '无标题问卷' }}</h2>
      <p class="hint mt">
        发布者账号 ID：
        <code>{{ detail.survey.owner_id }}</code>
      </p>
      <div class="actions admin-plaza-tags mt">
        <span class="hint">
          {{ statusNames[detail.survey.status] }} ·
          {{ detail.survey.taken_down ? '已下架' : '未下架' }}
        </span>
        <TTag :theme="detail.survey.is_public ? 'success' : 'default'" variant="light" size="small">
          {{ detail.survey.is_public ? '广场公开' : '仅链接访问' }}
        </TTag>
        <TTag
          v-if="detail.survey.category"
          :theme="categoryThemes[detail.survey.category]"
          variant="light"
          size="small"
        >
          {{ categoryNames[detail.survey.category] }}
        </TTag>
      </div>
      <template v-if="detail.published_document">
        <p class="plain-text subtle mt">{{ detail.published_document.description }}</p>
        <p class="plain-text hint mt">收集目的：{{ detail.published_document.purpose }}</p>
        <div
          v-for="(question, index) in detail.published_document.questions"
          :key="question.id"
          class="text-answer"
        >
          <h3>{{ index + 1 }}. {{ question.title }}</h3>
          <p v-if="'options' in question" class="plain-text">
            {{ question.options.map((option) => option.label).join('\n') }}
          </p>
          <p v-else-if="question.type === 'matrix_single'" class="plain-text">
            子问题：{{ question.rows.map((row) => row.label).join('、') }} {{ '\n' }}量表等级：{{
              question.columns.map((column) => `${column.label}(${column.score}分)`).join(' / ')
            }}
          </p>
        </div>
      </template>
      <p v-else class="hint mt">尚无发布版本，暂无公开题面。</p>
    </template>
    <template #footer>
      <div class="actions between">
        <span class="hint">只读查看，不会改变问卷状态。</span>
        <TButton type="button" theme="default" variant="outline" @click="inspectingId = ''">
          关闭
        </TButton>
      </div>
    </template>
  </Modal>
</template>
<style scoped>
.admin-table-users {
  min-width: 830px;
}
.admin-table-surveys {
  min-width: 1100px;
}
.admin-table-audits {
  min-width: 940px;
}
</style>
