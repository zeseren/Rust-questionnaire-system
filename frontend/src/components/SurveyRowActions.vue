<!-- [入口在哪] 工作台表格行与问卷卡片的「编辑 / 统计 / 更多」操作列，所有动作绑定当前问卷实体。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 删除草稿、归档等破坏性操作收进更多菜单并以分隔线隔开，确认由父级 SurveyActionDialog 承担。 -->
<!-- [主提交通道在哪] 此组件只承载行内次级操作；页面的唯一新建问卷主按钮位于首页横幅或列表页头。 -->
<script setup lang="ts">
import { RouterLink } from 'vue-router'
import type { SurveySummary } from '../types'
import type { CardAction } from '../survey-actions'
import SurveyActionMenu, { type SurveyMenuAction } from './SurveyActionMenu.vue'

const props = defineProps<{ survey: SurveySummary; busy: boolean }>()
const emit = defineEmits<{
  qr: [survey: SurveySummary]
  'copy-link': [survey: SurveySummary]
  duplicate: [id: string]
  action: [survey: SurveySummary, action: CardAction]
}>()

function run(action: SurveyMenuAction) {
  if (action === 'qr') emit('qr', props.survey)
  else if (action === 'copy-link') emit('copy-link', props.survey)
  else if (action === 'duplicate') emit('duplicate', props.survey.id)
  else if (
    action === 'close' ||
    action === 'resume' ||
    action === 'archive' ||
    action === 'delete'
  ) {
    emit('action', props.survey, action)
  }
}
</script>
<template>
  <div class="row-actions">
    <RouterLink
      v-if="survey.status !== 'archived'"
      class="row-link"
      :to="`/surveys/${survey.id}/edit`"
    >
      {{ survey.current_version_id ? '编辑' : '继续编辑' }}
    </RouterLink>
    <RouterLink
      v-if="survey.current_version_id"
      class="row-link"
      :to="`/surveys/${survey.id}/reports`"
    >
      统计
    </RouterLink>
    <SurveyActionMenu
      :survey="survey"
      mode="row"
      :busy="busy"
      :title="survey.title"
      @select="run"
    />
  </div>
</template>
<style scoped>
.row-actions {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: 2px 4px;
  min-width: 0;
}
.row-link {
  display: inline-flex;
  align-items: center;
  min-height: 28px;
  padding: 3px 6px;
  border-radius: var(--radius-xs);
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 500;
  white-space: nowrap;
}
.row-link:hover {
  color: var(--accent);
  background: var(--bg-subtle);
}
.row-actions :deep(.t-button) {
  color: var(--text-secondary);
}
.row-actions :deep(.t-button:hover) {
  color: var(--accent);
}
</style>
