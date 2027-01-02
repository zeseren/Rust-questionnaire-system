<!-- [入口在哪] 列表行与编辑器顶部栏的「更多操作」菜单，所有动作绑定当前问卷生命周期。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 删除草稿、归档等破坏性动作以分隔线隔开，确认由父级 SurveyActionDialog 承担。 -->
<!-- [主提交通道在哪] 此组件只负责挂载可聚焦菜单项并派发动作；发布与保存仍由调用页面提供。 -->
<script lang="ts">
import type { Status } from '../types'

export type SurveyMenuAction =
  | 'export'
  | 'qr'
  | 'copy-link'
  | 'reports'
  | 'duplicate'
  | 'close'
  | 'resume'
  | 'archive'
  | 'delete'

export interface SurveyMenuTarget {
  status: Status
  current_version_id: string | null
  taken_down: boolean
}
</script>
<script setup lang="ts">
import { computed, nextTick, ref, watchPostEffect } from 'vue'
import type { ComponentPublicInstance } from 'vue'
import { Button as TButton, Popup as TPopup } from 'tdesign-vue-next'
import { EllipsisIcon } from 'tdesign-icons-vue-next'

interface MenuItem {
  action: SurveyMenuAction
  label: string
  danger?: boolean
  divider?: boolean
}

const props = withDefaults(
  defineProps<{
    survey: SurveyMenuTarget
    mode: 'row' | 'editor'
    busy: boolean
    locked?: boolean
    title?: string
  }>(),
  { locked: false },
)
const emit = defineEmits<{ select: [action: SurveyMenuAction] }>()

const trigger = ref<ComponentPublicInstance | null>(null)
const menu = ref<HTMLElement | null>(null)
const open = ref(false)
const triggerLabel = computed(() =>
  props.mode === 'row' ? `更多操作：${props.title || '无标题问卷'}` : '更多操作',
)

const items = computed<MenuItem[]>(() => {
  const survey = props.survey
  const published = Boolean(survey.current_version_id)
  const live = published && survey.status !== 'archived'
  const shareable = published && (live || props.mode === 'editor')
  const entries: MenuItem[] = []
  if (shareable) {
    entries.push({ action: 'qr', label: '二维码' }, { action: 'copy-link', label: '复制链接' })
  }
  if (props.mode === 'editor') {
    entries.push({ action: 'export', label: '导出草稿' })
    if (published) entries.push({ action: 'reports', label: '答卷与统计' })
  }
  entries.push({ action: 'duplicate', label: '复制问卷' })
  if (survey.status === 'collecting') entries.push({ action: 'close', label: '关闭回收' })
  if (survey.status === 'closed' && !survey.taken_down) {
    entries.push({ action: 'resume', label: '恢复回收' })
  }
  const danger: MenuItem[] = []
  if (live) danger.push({ action: 'archive', label: '归档问卷', danger: true })
  if (props.mode === 'row' && !published && survey.status !== 'archived') {
    danger.push({ action: 'delete', label: '删除草稿', danger: true })
  }
  if (danger.length > 0) {
    const lastNormal = entries[entries.length - 1]
    if (lastNormal) lastNormal.divider = true
    entries.push(...danger)
  }
  return entries
})

function isDisabled(action: SurveyMenuAction) {
  const mutating =
    action === 'duplicate' ||
    action === 'close' ||
    action === 'resume' ||
    action === 'archive' ||
    action === 'delete'
  return mutating && (props.busy || props.locked)
}

function visibleChange(visible: boolean) {
  open.value = visible
}

watchPostEffect(() => {
  if (!open.value) return
  const el = menu.value
  if (!el) return
  void nextTick(() => {
    if (!open.value || !el.isConnected) return
    el.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus()
  })
})

function focusTrigger() {
  const el = trigger.value?.$el
  if (el instanceof HTMLElement) el.focus()
}

function closeAndFocus() {
  if (!open.value) return
  open.value = false
  focusTrigger()
}

function choose(action: SurveyMenuAction) {
  open.value = false
  focusTrigger()
  emit('select', action)
}
</script>
<template>
  <TPopup
    :visible="open"
    trigger="click"
    placement="bottom-right"
    :show-arrow="false"
    @visible-change="visibleChange"
  >
    <TButton
      ref="trigger"
      class="more-trigger"
      type="button"
      theme="default"
      variant="text"
      :shape="mode === 'row' ? 'square' : undefined"
      :aria-label="triggerLabel"
      :aria-expanded="open"
      :title="mode === 'row' ? '更多操作' : undefined"
      @keydown.esc="closeAndFocus"
    >
      <template v-if="mode === 'row'" #icon>
        <EllipsisIcon class="more-icon" />
      </template>
      <span v-if="mode === 'editor'">更多操作</span>
    </TButton>
    <template #content>
      <div
        v-if="open"
        ref="menu"
        class="more-menu"
        role="group"
        aria-label="更多操作"
        @keydown.esc="closeAndFocus"
      >
        <template v-for="item in items" :key="item.action">
          <TButton
            class="more-item"
            type="button"
            :theme="item.danger ? 'danger' : 'default'"
            variant="text"
            block
            :disabled="isDisabled(item.action)"
            @click="choose(item.action)"
          >
            {{ item.label }}
          </TButton>
          <hr v-if="item.divider" class="more-divider" />
        </template>
      </div>
    </template>
  </TPopup>
</template>
<style scoped>
.more-icon {
  width: 18px;
  height: 18px;
}
.more-menu {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 132px;
  visibility: visible;
}
.more-item {
  justify-content: flex-start;
  width: 100%;
  min-height: 32px;
  padding: 6px 10px;
  font-size: 13px;
  font-weight: 500;
}
.more-divider {
  margin: 4px 0;
  border: 0;
  border-top: 1px solid var(--border-hairline);
}
</style>
