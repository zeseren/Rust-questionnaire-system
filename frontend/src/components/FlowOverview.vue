<!-- 流程缩略图展示真实出口，点击节点回到对应配置，不把排列顺序误当执行路径。 -->
<script setup lang="ts">
import type { FlowDefinition, Question } from '../types'
import { nodeTypeNames, nodeTypeShortNames, questionLabel } from '../flow-tools'
const props = defineProps<{ flow: FlowDefinition; questions: Question[] }>()
defineEmits<{ select: [id: string] }>()
function target(id: string) {
  const index = props.flow.nodes.findIndex((node) => node.id === id)
  if (index < 0) return '未设置出口'
  const node = props.flow.nodes[index]!
  return `${index + 1}. ${nodeTypeShortNames[node.type]}`
}
</script>
<template>
  <nav class="flow-overview" aria-label="流程概览">
    <button
      v-for="(node, index) in flow.nodes"
      :key="node.id"
      type="button"
      class="flow-mini-node"
      :class="node.type"
      @click="$emit('select', node.id)"
    >
      <span class="actions between">
        <strong>
          {{ index + 1 }} ·
          {{ nodeTypeNames[node.type] }}
        </strong>
        <span v-if="flow.entry === node.id" class="flow-entry">入口</span>
      </span>
      <template v-if="node.type === 'page'">
        <span class="flow-mini-description">
          {{
            node.question_ids
              .map((id) => questionLabel(questions.find((question) => question.id === id)))
              .join(' / ') || '尚未分配题目'
          }}
        </span>
        <span class="flow-edge">下一步 → {{ target(node.next) }}</span>
      </template>
      <template v-else-if="node.type === 'branch'">
        <span v-for="(branch, i) in node.branches" :key="i" class="flow-edge">
          条件 {{ i + 1 }} → {{ target(branch.target) }}
        </span>
        <span class="flow-edge">否则 → {{ target(node.otherwise) }}</span>
      </template>
      <template v-else>
        <span class="flow-mini-description">
          {{ node.outcome === 'complete' ? '完成填写' : '筛选结束' }}
        </span>
        <span v-if="node.message" class="flow-edge flow-mini-message" :title="node.message">
          “{{ node.message }}”
        </span>
      </template>
    </button>
  </nav>
</template>
