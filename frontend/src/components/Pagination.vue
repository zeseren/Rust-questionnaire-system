<!-- [入口在哪] 列表、统计、治理、报表与逐题回答卡片底部的分页条。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 用上一页、页码或焦点在分页条时的 ←/→/Home/End 随时退回其他页；请求中禁用避免重复请求。 -->
<!-- [主提交通道在哪] 分页本身不提交数据，只发出 change 事件交由父视图请求服务端对应页。 -->
<!-- 翻页范围取自服务器总数，空列表仍保留第一页语义。 -->
<script setup lang="ts">
import { computed, watch } from 'vue'
import { Pagination as TPagination } from 'tdesign-vue-next'
const props = withDefaults(
  defineProps<{ page: number; total: number; pageSize?: number; disabled?: boolean }>(),
  { pageSize: 20 },
)
const emit = defineEmits<{ change: [page: number] }>()
const pages = computed(() => Math.max(1, Math.ceil(props.total / props.pageSize)))
const current = computed(() => Math.min(Math.max(1, props.page), pages.value))
// 父页码超出范围时 current 被夹取后无法再触发翻页，这里主动收敛到最后一页。
watch(
  [() => props.page, pages],
  ([requested, max]) => {
    if (Number.isFinite(props.total) && props.total >= 0 && requested > max) emit('change', max)
  },
  { immediate: true },
)
function go(target: number) {
  if (props.disabled || target < 1 || target > pages.value || target === current.value) return
  emit('change', target)
}
function change(context: { current: number }) {
  go(context.current)
}
function keydown(event: KeyboardEvent) {
  if (event.target !== event.currentTarget) return
  if (event.key === 'ArrowLeft') go(current.value - 1)
  else if (event.key === 'ArrowRight') go(current.value + 1)
  else if (event.key === 'Home') go(1)
  else if (event.key === 'End') go(pages.value)
  else return
  event.preventDefault()
}
</script>
<template>
  <nav class="pagination" aria-label="分页" :tabindex="disabled ? -1 : 0" @keydown="keydown">
    <span>共 {{ total }} 项</span>
    <TPagination
      class="pagination-controls"
      theme="default"
      size="small"
      :total="total"
      :current="current"
      :page-size="pageSize"
      :disabled="disabled"
      :total-content="false"
      :show-page-size="false"
      :max-page-btn="5"
      :folded-max-page-btn="3"
      @change="change"
    />
    <span class="sr-only" aria-live="polite">第 {{ current }} 页，共 {{ pages }} 页</span>
  </nav>
</template>
<style scoped>
.pagination {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px 12px;
  margin-top: 24px;
  color: var(--text-secondary);
  font-family: var(--font-mono);
  font-size: 12px;
}
.pagination:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 4px;
  border-radius: var(--radius-sm);
}
.pagination .pagination-controls {
  width: auto;
  font-family: var(--font-mono);
}
@media (max-width: 480px) {
  .pagination {
    margin-top: 18px;
  }
}
</style>
