<!-- [入口在哪] 表单、统计、导出与列表请求失败时展示错误原因。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 普通错误无需操作即可继续其余内容；可重试错误右侧提供「重试」，不自动重复提交。 -->
<!-- [主提交通道在哪] 重试按钮仅重新发起当前读取，不改写表单内容或业务状态。 -->
<!-- 错误原因可被阅读器感知，是否重试由调用页面决定。 -->
<script setup lang="ts">
import { Alert as TAlert, Button as TButton } from 'tdesign-vue-next'
withDefaults(defineProps<{ message: string; retry?: boolean }>(), { retry: false })
defineEmits<{ retry: [] }>()
</script>
<template>
  <TAlert v-if="message" class="error-notice" theme="error" :message="message" role="alert">
    <template #operation>
      <TButton v-if="retry" theme="default" variant="text" type="button" @click="$emit('retry')">
        重试
      </TButton>
    </template>
  </TAlert>
</template>
<style scoped>
.error-notice {
  margin-bottom: 16px;
  overflow-wrap: anywhere;
}
</style>
