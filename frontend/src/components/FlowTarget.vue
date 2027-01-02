<!-- 跳转只选择后续节点；失效引用保持可见，等待作者明确修正。 -->
<script setup lang="ts">
import { computed, inject, ref } from 'vue'
import { Select as TSelect } from 'tdesign-vue-next'
import type { FlowNode } from '../types'
import { editorDisabledKey } from '../editor-context'
import { nodeTypeNames } from '../flow-tools'
const props = withDefaults(defineProps<{ nodes: FlowNode[]; index: number; label?: string }>(), {
  label: '后续节点',
})
const target = defineModel<string>({ required: true })
const locked = inject(editorDisabledKey, ref(false))
const following = computed(() => props.nodes.slice(props.index + 1))
const invalid = computed(() => !following.value.some((node) => node.id === target.value))
const options = computed(() => [
  ...(invalid.value ? [{ value: target.value, label: '请选择后续节点（当前出口无效）' }] : []),
  ...following.value.map((node, offset) => ({
    value: node.id,
    label: `${props.index + offset + 2}. ${nodeTypeNames[node.type]}`,
  })),
])
function updateTarget(value: unknown) {
  if (typeof value === 'string') target.value = value
}
</script>
<template>
  <TSelect
    :model-value="target"
    :options="options"
    :disabled="locked"
    :placeholder="invalid ? '请选择后续节点（当前出口无效）' : '请选择后续节点'"
    :aria-label="label"
    @update:model-value="updateTarget"
  />
</template>
