<!-- [入口在哪] 侧边栏「问卷广场」、公共顶栏/登录页与回执页「浏览校园问卷广场」链接直达 /plaza。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 筛选栏左侧常驻「重置筛选」一键清空分类与关键词；已登录用户顶栏/侧栏随时退回个人工作台。 -->
<!-- [主提交通道在哪] 每张广场问卷卡片右下角唯一行动出口「立即参与 / 查看开放倒计时」，全局无冗余主按钮竞争。 -->
<!-- 校园问卷广场只读取免登录公开投影，绝不暴露草稿或发布者身份；倒计时基于服务端 server_now 校准。 -->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import { api, query } from '../api'
import { dateTime, formatCountdown } from '../format'
import { useResource } from '../resource'
import { useAuth } from '../stores'
import type { CampusCategory, PlazaItem, PlazaPage, PlazaSort } from '../types'
import ErrorNotice from '../components/ErrorNotice.vue'
import Icon from '../components/Icon.vue'
import LoadingState from '../components/LoadingState.vue'
import Pagination from '../components/Pagination.vue'

const PAGE_SIZE = 12
const auth = useAuth()

const categoryOptions: { value: '' | CampusCategory; label: string }[] = [
  { value: '', label: '全部问卷' },
  { value: 'course_feedback', label: '课程反馈' },
  { value: 'event_signup', label: '活动报名' },
  { value: 'academic_research', label: '学术调研' },
  { value: 'campus_life', label: '校园生活' },
  { value: 'self_assessment', label: '轻量测评' },
]

const categoryNames: Record<CampusCategory, string> = {
  course_feedback: '课程反馈',
  event_signup: '活动报名',
  academic_research: '学术调研',
  campus_life: '校园生活',
  self_assessment: '轻量测评',
}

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

function selectCategory(next: '' | CampusCategory) {
  if (category.value === next) return
  category.value = next
  page.value = 1
}

function selectSort(next: PlazaSort) {
  if (sort.value === next) return
  sort.value = next
  page.value = 1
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

function isDeadlineUrgent(item: PlazaItem): boolean {
  const remaining = deadlineRemainingMs(item)
  return remaining != null && remaining > 0 && remaining <= 24 * 3600_000
}

function quotaInfo(item: PlazaItem): {
  remaining: number
  max: number
  usedPercent: number
  tight: boolean
} | null {
  if (item.max_responses == null || item.max_responses <= 0) return null
  const remaining = Math.max(0, item.max_responses - item.complete_count)
  const usedPercent = Math.min(100, Math.max(0, (item.complete_count / item.max_responses) * 100))
  const tight = remaining <= 10 || remaining / item.max_responses <= 0.2
  return { remaining, max: item.max_responses, usedPercent, tight }
}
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
        <button type="button" class="button" :disabled="plaza.loading.value" @click="plaza.refresh">
          <Icon name="refresh" />
          刷新
        </button>
      </div>
    </div>

    <section class="panel plaza-filter-panel" aria-label="问卷筛选与排序">
      <div class="plaza-category-bar" role="group" aria-label="校园分类筛选">
        <button
          v-for="item in categoryOptions"
          :key="item.value || 'all'"
          type="button"
          class="tab plaza-category-tab"
          :class="item.value ? `is-${item.value}` : ''"
          :aria-pressed="category === item.value"
          @click="selectCategory(item.value)"
        >
          {{ item.label }}
        </button>
      </div>

      <form class="plaza-filter-row" @submit.prevent="submitSearch">
        <button
          type="button"
          class="text-button danger-text plaza-reset-btn"
          :disabled="!hasActiveFilters"
          @click="resetFilters"
        >
          重置筛选
        </button>

        <div class="search-field plaza-search-field">
          <Icon name="search" />
          <input
            v-model="keywordInput"
            type="search"
            placeholder="搜索已发布问卷标题关键词…"
            aria-label="搜索已发布问卷标题关键词"
            autocomplete="off"
          />
          <button type="submit" class="search-submit" aria-label="执行搜索" title="搜索">
            <Icon name="arrow" />
          </button>
        </div>

        <label class="plaza-sort-field">
          <span class="hint">排序</span>
          <select
            :value="sort"
            aria-label="问卷排序方式"
            @change="selectSort(($event.target as HTMLSelectElement).value as PlazaSort)"
          >
            <option v-for="option in sortOptions" :key="option.value" :value="option.value">
              {{ option.label }}
            </option>
          </select>
        </label>
      </form>
    </section>

    <ErrorNotice :message="plaza.error.value" retry @retry="plaza.refresh" />
    <LoadingState v-if="plaza.loading.value" />

    <template v-else-if="plaza.data.value">
      <div v-if="plaza.data.value.items.length" class="plaza-grid">
        <article v-for="item in plaza.data.value.items" :key="item.id" class="plaza-card">
          <div class="plaza-card-top">
            <span class="campus-badge" :class="`is-${item.category}`">
              {{ categoryNames[item.category] }}
            </span>
            <div class="plaza-card-pills">
              <span class="plaza-meta-pill mono">{{ item.question_count }} 题</span>
              <span class="plaza-meta-pill">
                {{ item.mode === 'anonymous' ? '匿名填写' : '登录限次' }}
              </span>
              <span v-if="item.requires_access_code" class="plaza-lock-tag">
                <Icon name="lock" />
                口令保护
              </span>
            </div>
          </div>

          <h2 class="plaza-card-title">{{ item.title || '无标题问卷' }}</h2>
          <p class="plaza-card-desc">
            {{ item.description_excerpt || '点击查看问卷说明、数据收集目的与填写须知。' }}
          </p>

          <div class="plaza-card-signals">
            <div v-if="isUpcoming(item)" class="plaza-timer-pill is-upcoming mono">
              <Icon name="clock" />
              <span>距开放 {{ formatCountdown(openRemainingMs(item)) }}</span>
            </div>
            <div
              v-else-if="deadlineRemainingMs(item) != null"
              class="plaza-timer-pill mono"
              :class="{ 'is-urgent': isDeadlineUrgent(item) }"
            >
              <Icon name="clock" />
              <span>
                {{
                  deadlineRemainingMs(item)! > 0
                    ? `距截止 ${formatCountdown(deadlineRemainingMs(item)!)}`
                    : '即将截止'
                }}
              </span>
            </div>
            <div v-else class="plaza-timer-pill is-steady mono">
              <Icon name="clock" />
              <span>采集中 · 暂未设截止时间</span>
            </div>

            <div
              v-if="quotaInfo(item)"
              class="plaza-quota-box"
              :class="{ 'is-tight': quotaInfo(item)!.tight }"
            >
              <div class="plaza-quota-head mono">
                <span>
                  剩余
                  <strong>{{ quotaInfo(item)!.remaining }}</strong>
                  / {{ quotaInfo(item)!.max }} 名额
                </span>
                <span>{{ quotaInfo(item)!.tight ? '名额紧俏' : '限量征集' }}</span>
              </div>
              <div class="plaza-quota-track" aria-hidden="true">
                <div
                  class="plaza-quota-fill"
                  :style="{ width: `${quotaInfo(item)!.usedPercent}%` }"
                ></div>
              </div>
            </div>
          </div>

          <div class="plaza-card-footer">
            <span class="plaza-card-date mono">发布于 {{ dateTime(item.published_at) }}</span>
            <RouterLink
              class="button plaza-card-cta"
              :class="isUpcoming(item) ? '' : 'button-primary'"
              :to="`/s/${item.id}`"
            >
              {{ isUpcoming(item) ? '查看开放倒计时' : '立即参与' }}
              <Icon name="arrow" />
            </RouterLink>
          </div>
        </article>
      </div>

      <section v-else class="empty-state">
        <Icon name="compass" />
        <h3>
          {{ hasActiveFilters ? '没有符合条件的公开问卷' : '广场暂时还没有公开征集中的问卷' }}
        </h3>
        <p>
          {{
            hasActiveFilters
              ? '可以尝试切换校园分类、调整排序或清空关键词后重新浏览。'
              : '发布者在回收设置中开启「公开收录至校园问卷广场」并发布问卷后，会实时展示在这里。'
          }}
        </p>
        <div class="actions receipt-actions mt">
          <button v-if="hasActiveFilters" type="button" class="button" @click="resetFilters">
            重置筛选
          </button>
          <RouterLink v-if="!auth.user" class="button button-primary" to="/login">
            登录并发布问卷
          </RouterLink>
        </div>
      </section>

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
