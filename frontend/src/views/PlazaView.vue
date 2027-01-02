<!-- [入口在哪] 侧边栏「问卷广场」、公共顶栏/登录页与回执页「浏览校园问卷广场」链接直达 /plaza。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 筛选栏左侧常驻「重置筛选」一键清空分类与关键词；已登录用户顶栏/侧栏随时退回个人工作台。 -->
<!-- [主提交通道在哪] 每张广场问卷卡片右下角唯一行动出口「立即参与 / 查看开放倒计时」，全局无冗余主按钮竞争。 -->
<!-- 校园问卷广场只读取免登录公开投影，绝不暴露草稿或发布者身份；倒计时基于服务端 server_now 校准。 -->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import {
  Button as TButton,
  Empty as TEmpty,
  Input as TInput,
  RadioButton as TRadioButton,
  RadioGroup as TRadioGroup,
  Select as TSelect,
  Tag as TTag,
} from 'tdesign-vue-next'
import {
  ArrowRightIcon,
  CompassIcon,
  LockOnIcon,
  RefreshIcon,
  SearchIcon,
  TimeIcon,
} from 'tdesign-icons-vue-next'
import { api, query } from '../api'
import { categoryNames, dateTime, formatCountdown } from '../format'
import { useResource } from '../resource'
import { useAuth } from '../stores'
import type { CampusCategory, PlazaItem, PlazaPage, PlazaSort } from '../types'
import ErrorNotice from '../components/ErrorNotice.vue'
import LoadingState from '../components/LoadingState.vue'
import Pagination from '../components/Pagination.vue'

const PAGE_SIZE = 12
const URGENT_WINDOW_MS = 24 * 3600_000
const auth = useAuth()
const route = useRoute()
const router = useRouter()

type TagTheme = 'default' | 'primary' | 'warning' | 'danger' | 'success'
interface TimerStatus {
  text: string
  theme: TagTheme
}
interface QuotaInfo {
  remaining: number
  max: number
  usedPercent: number
  tight: boolean
}
interface PlazaCard {
  item: PlazaItem
  upcoming: boolean
  timer: TimerStatus
  quota: QuotaInfo | null
}

const categoryThemes: Record<CampusCategory, TagTheme> = {
  course_feedback: 'success',
  event_signup: 'primary',
  academic_research: 'default',
  campus_life: 'warning',
  self_assessment: 'danger',
}

const categoryOptions: { value: '' | CampusCategory; label: string }[] = [
  { value: '', label: '全部问卷' },
  ...(Object.entries(categoryNames) as [CampusCategory, string][]).map(([value, label]) => ({
    value,
    label,
  })),
]

const sortOptions: { value: PlazaSort; label: string }[] = [
  { value: 'latest', label: '最新发布' },
  { value: 'closing_soon', label: '即将截止' },
  { value: 'quota_tight', label: '名额紧俏' },
]

const category = ref<'' | CampusCategory>('')
const sort = ref<PlazaSort>('latest')
const keywordInput = ref('')
const appliedKeyword = ref('')
const page = ref(1)

/** 服务端校准时间与本机时钟偏移（毫秒），防止终端时钟偏差导致倒计时错乱。 */
const clockOffsetMs = ref(0)
const nowMs = ref(Date.now())
let ticker: ReturnType<typeof setInterval> | undefined

const hasActiveFilters = computed(() =>
  Boolean(
    category.value || appliedKeyword.value || keywordInput.value.trim() || sort.value !== 'latest',
  ),
)

const plaza = useResource(
  () =>
    api<PlazaPage>(
      `/api/public/plaza${query({
        category: category.value || undefined,
        keyword: appliedKeyword.value || undefined,
        sort: sort.value,
        page: page.value,
        page_size: PAGE_SIZE,
      })}`,
    ),
  [category, appliedKeyword, sort, page],
)

const calibratedNowMs = computed(() => nowMs.value + clockOffsetMs.value)

function stopTicker() {
  if (ticker !== undefined) {
    clearInterval(ticker)
    ticker = undefined
  }
}

function syncTicker(items: PlazaItem[]) {
  stopTicker()
  const needsTick = items.some((item) => Boolean(item.open_at || item.deadline))
  if (!needsTick) return
  nowMs.value = Date.now()
  ticker = setInterval(() => {
    nowMs.value = Date.now()
  }, 1000)
}

watch(
  plaza.data,
  (result) => {
    if (!result) {
      stopTicker()
      return
    }
    const serverMs = Date.parse(result.server_now)
    clockOffsetMs.value = Number.isNaN(serverMs) ? 0 : serverMs - Date.now()
    syncTicker(result.items)
  },
  { immediate: true },
)

onMounted(() => {
  nowMs.value = Date.now()
})
onBeforeUnmount(stopTicker)

function isCategoryFilter(value: unknown): value is '' | CampusCategory {
  return typeof value === 'string' && categoryOptions.some((option) => option.value === value)
}

function isSortOption(value: unknown): value is PlazaSort {
  return typeof value === 'string' && sortOptions.some((option) => option.value === value)
}

function selectCategory(next: '' | CampusCategory) {
  if (category.value === next) return
  category.value = next
  page.value = 1
}

function onCategoryChange(value: unknown) {
  if (isCategoryFilter(value)) selectCategory(value)
}

function selectSort(next: PlazaSort) {
  if (sort.value === next) return
  sort.value = next
  page.value = 1
}

function onSortChange(value: unknown) {
  if (isSortOption(value)) selectSort(value)
}

function submitSearch() {
  const trimmed = keywordInput.value.trim()
  page.value = 1
  if (appliedKeyword.value !== trimmed) {
    appliedKeyword.value = trimmed
  } else {
    void plaza.refresh()
  }
}

function resetFilters() {
  category.value = ''
  sort.value = 'latest'
  keywordInput.value = ''
  appliedKeyword.value = ''
  page.value = 1
}

function surveyHref(id: string): string {
  return router.resolve({ name: 'fill', params: { id } }).href
}

function loginRoute() {
  return { name: 'login', query: { redirect: route.fullPath } }
}

const loginHref = computed(() => router.resolve(loginRoute()).href)

function isPlainClick(event: MouseEvent): boolean {
  return event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey
}

function openSurvey(event: MouseEvent, id: string) {
  if (!isPlainClick(event)) return
  event.preventDefault()
  void router.push({ name: 'fill', params: { id } })
}

function openLogin(event: MouseEvent) {
  if (!isPlainClick(event)) return
  event.preventDefault()
  void router.push(loginRoute())
}

function openRemainingMs(item: PlazaItem): number {
  if (!item.open_at) return 0
  const parsed = Date.parse(item.open_at)
  return Number.isNaN(parsed) ? 0 : Math.max(0, parsed - calibratedNowMs.value)
}

function isUpcoming(item: PlazaItem): boolean {
  return openRemainingMs(item) > 0
}

function deadlineRemainingMs(item: PlazaItem): number | null {
  if (!item.deadline) return null
  const parsed = Date.parse(item.deadline)
  return Number.isNaN(parsed) ? null : Math.max(0, parsed - calibratedNowMs.value)
}

function timerStatus(item: PlazaItem): TimerStatus {
  if (isUpcoming(item)) {
    return { text: `距开放 ${formatCountdown(openRemainingMs(item))}`, theme: 'warning' }
  }
  const remaining = deadlineRemainingMs(item)
  if (remaining === null) return { text: '采集中 · 暂未设截止时间', theme: 'success' }
  if (remaining <= 0) return { text: '即将截止', theme: 'default' }
  return {
    text: `距截止 ${formatCountdown(remaining)}`,
    theme: remaining <= URGENT_WINDOW_MS ? 'danger' : 'default',
  }
}

function quotaInfo(item: PlazaItem): QuotaInfo | null {
  const max = item.max_responses
  if (max === null) return null
  const remaining = item.remaining_responses ?? Math.max(0, max - item.complete_count)
  const usedPercent = Math.min(100, Math.max(0, (item.complete_count / max) * 100))
  const tight = remaining <= 10 || remaining / max <= 0.2
  return { remaining, max, usedPercent, tight }
}

const cards = computed<PlazaCard[]>(() =>
  (plaza.data.value?.items ?? []).map((item) => ({
    item,
    upcoming: isUpcoming(item),
    timer: timerStatus(item),
    quota: quotaInfo(item),
  })),
)

const emptyTitle = computed(() =>
  hasActiveFilters.value ? '没有符合条件的公开问卷' : '广场暂时还没有公开征集中的问卷',
)
const emptyDescription = computed(() =>
  hasActiveFilters.value
    ? '可以尝试切换校园分类、调整排序或清空关键词后重新浏览。'
    : '发布者在回收设置中开启「公开收录至校园问卷广场」并发布问卷后，会实时展示在这里。',
)
</script>
<template>
  <div class="plaza-page" :class="{ 'is-guest': !auth.user }">
    <div class="page-heading plaza-heading">
      <div>
        <p class="eyebrow">CAMPUS SURVEY PLAZA · 校园问卷广场</p>
        <h1>校园问卷广场</h1>
        <p class="heading-note">
          精选公开征集的课程评教、活动报名、学术调研、校园生活与轻量测评问卷，开放时间与剩余名额实时校准。
        </p>
      </div>
      <div class="actions">
        <span v-if="plaza.data.value" class="section-count mono">
          共 {{ plaza.data.value.total }} 份公开问卷
        </span>
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :loading="plaza.loading.value"
          :disabled="plaza.loading.value"
          @click="plaza.refresh"
        >
          <template #icon><RefreshIcon /></template>
          刷新
        </TButton>
      </div>
    </div>

    <section class="panel plaza-filter-panel" aria-label="问卷筛选与排序">
      <div class="plaza-category-bar" role="group" aria-label="校园分类筛选">
        <TRadioGroup
          :model-value="category"
          variant="outline"
          size="small"
          name="plaza-category"
          @change="onCategoryChange"
        >
          <TRadioButton
            v-for="option in categoryOptions"
            :key="option.value || 'all'"
            :value="option.value"
          >
            {{ option.label }}
          </TRadioButton>
        </TRadioGroup>
      </div>

      <form class="plaza-filter-row" @submit.prevent="submitSearch">
        <TButton
          class="plaza-reset-btn"
          type="button"
          theme="default"
          variant="text"
          :disabled="!hasActiveFilters"
          @click="resetFilters"
        >
          重置筛选
        </TButton>

        <label class="plaza-search-field">
          <span class="sr-only">搜索已发布问卷标题关键词</span>
          <TInput
            v-model="keywordInput"
            type="search"
            placeholder="搜索已发布问卷标题关键词…"
            autocomplete="off"
            clearable
          >
            <template #prefix-icon><SearchIcon /></template>
            <template #suffix>
              <TButton
                type="submit"
                theme="default"
                variant="text"
                size="small"
                shape="square"
                aria-label="执行搜索"
                title="搜索"
              >
                <template #icon><ArrowRightIcon /></template>
              </TButton>
            </template>
          </TInput>
        </label>

        <label class="plaza-sort-field">
          <span class="hint">排序</span>
          <TSelect
            class="plaza-sort-select"
            :model-value="sort"
            :options="sortOptions"
            @update:model-value="onSortChange"
          />
        </label>
      </form>
    </section>

    <ErrorNotice :message="plaza.error.value" retry @retry="plaza.refresh" />
    <LoadingState v-if="plaza.loading.value" />

    <template v-else-if="plaza.data.value">
      <div v-if="cards.length" class="plaza-grid">
        <article v-for="card in cards" :key="card.item.id" class="plaza-card">
          <div class="plaza-card-top">
            <TTag :theme="categoryThemes[card.item.category]" variant="light" size="small">
              {{ categoryNames[card.item.category] }}
            </TTag>
            <div class="plaza-card-pills">
              <TTag class="mono" theme="default" variant="light" size="small">
                {{ card.item.question_count }} 题
              </TTag>
              <TTag theme="default" variant="light" size="small">
                {{ card.item.mode === 'anonymous' ? '匿名填写' : '登录限次' }}
              </TTag>
              <TTag
                v-if="card.item.requires_access_code"
                theme="warning"
                variant="light"
                size="small"
              >
                <template #icon><LockOnIcon /></template>
                口令保护
              </TTag>
            </div>
          </div>

          <h2 class="plaza-card-title">{{ card.item.title || '无标题问卷' }}</h2>
          <p class="plaza-card-desc">
            {{ card.item.description_excerpt || '点击查看问卷说明、数据收集目的与填写须知。' }}
          </p>

          <div class="plaza-card-signals">
            <TTag class="plaza-timer-pill" :theme="card.timer.theme" variant="light" size="small">
              <template #icon><TimeIcon /></template>
              <span class="mono">{{ card.timer.text }}</span>
            </TTag>

            <div
              v-if="card.quota"
              class="plaza-quota-box"
              :class="{ 'is-tight': card.quota.tight }"
            >
              <div class="plaza-quota-head mono">
                <span>
                  剩余
                  <strong>{{ card.quota.remaining }}</strong>
                  / {{ card.quota.max }} 名额
                </span>
                <span>{{ card.quota.tight ? '名额紧俏' : '限量征集' }}</span>
              </div>
              <div class="plaza-quota-track" aria-hidden="true">
                <div
                  class="plaza-quota-fill"
                  :style="{ width: `${card.quota.usedPercent}%` }"
                ></div>
              </div>
            </div>
          </div>

          <div class="plaza-card-footer">
            <span class="plaza-card-date mono">发布于 {{ dateTime(card.item.published_at) }}</span>
            <TButton
              class="plaza-card-cta"
              tag="a"
              :href="surveyHref(card.item.id)"
              :theme="card.upcoming ? 'default' : 'primary'"
              :variant="card.upcoming ? 'outline' : 'base'"
              @click="openSurvey($event, card.item.id)"
            >
              {{ card.upcoming ? '查看开放倒计时' : '立即参与' }}
              <template #suffix><ArrowRightIcon /></template>
            </TButton>
          </div>
        </article>
      </div>

      <TEmpty v-else class="panel plaza-empty">
        <template #image><CompassIcon /></template>
        <template #title>
          <h3 class="plaza-empty-title">{{ emptyTitle }}</h3>
        </template>
        <template #description>
          <p class="plaza-empty-desc">{{ emptyDescription }}</p>
        </template>
        <template #action>
          <div v-if="hasActiveFilters || !auth.user" class="actions plaza-empty-actions">
            <TButton
              v-if="hasActiveFilters"
              type="button"
              theme="default"
              variant="outline"
              @click="resetFilters"
            >
              重置筛选
            </TButton>
            <TButton v-if="!auth.user" tag="a" :href="loginHref" theme="primary" @click="openLogin">
              登录并发布问卷
            </TButton>
          </div>
        </template>
      </TEmpty>

      <Pagination
        :page="page"
        :total="plaza.data.value.total"
        :page-size="PAGE_SIZE"
        :disabled="plaza.loading.value"
        @change="page = $event"
      />
    </template>
  </div>
</template>
<style scoped>
.plaza-sort-select {
  width: 132px;
}
.plaza-timer-pill {
  justify-self: start;
  max-width: 100%;
  height: auto;
  min-height: var(--td-comp-size-xs);
  line-height: 1.5;
  text-align: left;
  white-space: normal;
}
.plaza-empty {
  padding: 48px 24px;
}
.plaza-empty-title {
  font-family: var(--font-serif);
  font-size: 18px;
  font-weight: 700;
  color: var(--text-primary);
}
.plaza-empty-desc {
  max-width: 52ch;
  margin: 8px auto 0;
  font-size: 13px;
  line-height: 1.7;
  color: var(--text-secondary);
}
.plaza-empty-actions {
  justify-content: center;
}
@media (max-width: 680px) {
  .plaza-sort-select {
    flex: 1;
    width: auto;
    min-width: 0;
  }
  .plaza-empty {
    padding: 36px 16px;
  }
}
</style>
