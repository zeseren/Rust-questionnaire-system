<!-- [入口在哪] 列表、统计、导出与详情请求进行中的占位区。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 加载态不拦截导航，可离开当前页面或切换视图取消后续读取。 -->
<!-- [主提交通道在哪] 加载期间不提供提交，完成后由所在视图展示真实数据或错误与重试。 -->
<!-- 请求期间明确展示加载状态，不以空结果替代。 -->
<script setup lang="ts">
import { Loading as TLoading } from 'tdesign-vue-next'
</script>
<template>
  <div class="loading-state" role="status">
    <TLoading text="正在加载…" />
  </div>
</template>
<style scoped>
.loading-state {
  padding: 48px 20px;
  display: flex;
  justify-content: center;
  align-items: center;
  color: var(--text-secondary);
  font-size: 14px;
}
</style>
