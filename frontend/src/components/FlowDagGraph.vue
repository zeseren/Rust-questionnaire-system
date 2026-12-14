<!-- [入口在哪] 在流程编辑器、DSL 文本工作台与试填预览侧栏中直接挂载，可视化展示当前问卷的 DAG 跳题拓扑。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 本画布为纯只读可视化定位组件，不修改草稿；点击或键盘聚焦任意节点仅平滑跳转，随时可切回列表或收起折叠窗。 -->
<!-- [主提交通道在哪] 本组件不设主按钮，工具栏仅提供「适应画布 / 100%」缩放切换。 -->
<script setup lang="ts">
import { computed, ref, useId } from 'vue'
import { applyFlowGraphStatus, buildFlowGraphLayout } from '../flow-graph'
import type {
  FlowGraphDirection,
  FlowGraphEdge,
  FlowGraphNode,
  FlowGraphStatus,
} from '../flow-graph'
import type { FlowDefinition, FlowSnapshot, Question } from '../types'

const props = withDefaults(
  defineProps<{
    flow: FlowDefinition
    questions: Question[]
    errorNodeIds?: ReadonlySet<string> | readonly string[]
    snapshot?: FlowSnapshot | null
    activeNodeId?: string | null
    aliases?: Readonly<Record<string, string>>
    direction?: FlowGraphDirection
    compact?: boolean
    title?: string
  }>(),
  {
    direction: 'LR',
    compact: false,
    title: '跳题拓扑图',
  },
)

const emit = defineEmits<{ select: [id: string] }>()

const zoomMode = ref<'fit' | 'actual'>('fit')
const svgScopeId = useId()

// 静态布局只依赖流程结构；改答或聚焦只叠加状态，避免每次触发全量重排。
const staticLayout = computed(() =>
  buildFlowGraphLayout(props.flow, props.questions, {
    aliases: props.aliases,
    direction: props.direction,
  }),
)

const graph = computed(() =>
  applyFlowGraphStatus(staticLayout.value, {
    errorNodeIds: props.errorNodeIds,
    snapshot: props.snapshot,
    activeNodeId: props.activeNodeId,
  }),
)

const hasErrors = computed(() => graph.value.nodes.some((node) => node.status === 'error'))
const hasSnapshot = computed(() => Boolean(props.snapshot))

function markerId(status: FlowGraphStatus): string {
  return `dag-arrow-${svgScopeId}-${status}`
}

function edgeMarker(edge: FlowGraphEdge): string {
  return `url(#${markerId(edge.status)})`
}

/** 截断节点卡片内的展示文本，保证 SVG 内不溢出边界。 */
function clipText(text: string, maxChars: number): string {
  const chars = [...text]
  if (chars.length <= maxChars) return text
  return `${chars.slice(0, Math.max(1, maxChars - 1)).join('')}…`
}

function visibleBadges(node: FlowGraphNode): string[] {
  if (node.questionBadges.length <= 3) return [...node.questionBadges]
  return [...node.questionBadges.slice(0, 2), `+${node.questionBadges.length - 2}`]
}

function badgeWidth(badge: string): number {
  return Math.max(26, badge.length * 7.2 + 12)
}

function badgeOffsets(badges: readonly string[]): number[] {
  const offsets: number[] = []
  let x = 12
  for (const badge of badges) {
    offsets.push(x)
    x += badgeWidth(badge) + 5
  }
  return offsets
}

function edgeLabelWidth(label: string): number {
  return Math.max(36, [...label].length * 11 + 14)
}

function statusLabel(status: FlowGraphStatus): string {
  switch (status) {
    case 'visited':
      return '已走过'
    case 'current':
      return '当前节点'
    case 'predicted':
      return '预测路径'
    case 'skipped':
      return '已跳过'
    case 'error':
      return '存在错误'
    default:
      return '默认'
  }
}

function nodeAriaLabel(node: FlowGraphNode): string {
  const parts = [node.title]
  if (node.isEntry) parts.push('入口')
  if (node.alias) parts.push(`别名 ${node.alias}`)
  if (node.subtitle) parts.push(node.subtitle)
  if (node.status !== 'default') parts.push(statusLabel(node.status))
  return `${parts.join('，')}，按回车或点击定位`
}
</script>
<template>
  <section class="flow-dag-shell" :class="{ 'is-compact': compact }" :aria-label="title">
    <header class="flow-dag-toolbar">
      <div class="flow-dag-heading">
        <span class="flow-dag-title">{{ title }}</span>
        <span class="flow-dag-meta mono">
          {{ graph.nodes.length }} 节点 · {{ graph.edges.length }} 连线
        </span>
      </div>
      <div class="flow-dag-controls">
        <div v-if="hasSnapshot || hasErrors" class="flow-dag-legend" aria-label="图例">
          <template v-if="hasSnapshot">
            <span class="dag-legend-item is-visited">
              <i></i>
              已走
            </span>
            <span class="dag-legend-item is-current">
              <i></i>
              当前
            </span>
            <span class="dag-legend-item is-predicted">
              <i></i>
              预测
            </span>
            <span class="dag-legend-item is-skipped">
              <i></i>
              跳过
            </span>
          </template>
          <span v-if="hasErrors" class="dag-legend-item is-error">
            <i></i>
            错误
          </span>
        </div>
        <div class="view-control flow-dag-zoom" role="group" aria-label="流程图缩放比例">
          <button
            type="button"
            class="button"
            :aria-pressed="zoomMode === 'fit'"
            @click="zoomMode = 'fit'"
          >
            适应画布
          </button>
          <button
            type="button"
            class="button"
            :aria-pressed="zoomMode === 'actual'"
            @click="zoomMode = 'actual'"
          >
            100%
          </button>
        </div>
      </div>
    </header>
    <div class="flow-dag-stage" :class="{ 'is-actual': zoomMode === 'actual' }">
      <svg
        v-if="graph.nodes.length"
        class="flow-dag-svg"
        :class="{ 'is-fit': zoomMode === 'fit' }"
        :viewBox="`0 0 ${graph.width} ${graph.height}`"
        :style="
          zoomMode === 'actual'
            ? { width: `${graph.width}px`, height: `${graph.height}px` }
            : undefined
        "
        role="img"
        :aria-label="`${title}，共 ${graph.nodes.length} 个流程节点`"
      >
        <defs>
          <marker
            v-for="status in [
              'default',
              'visited',
              'current',
              'predicted',
              'skipped',
              'error',
            ] as const"
            :id="markerId(status)"
            :key="status"
            viewBox="0 0 10 10"
            refX="8.5"
            refY="5"
            markerWidth="6.5"
            markerHeight="6.5"
            orient="auto-start-reverse"
          >
            <path d="M 1 1.5 L 8.5 5 L 1 8.5 z" :class="['dag-marker-path', `is-${status}`]" />
          </marker>
        </defs>

        <!-- 先绘制边与边标签，保证节点卡片处于前景层 -->
        <g class="dag-edges">
          <g
            v-for="edge in graph.edges"
            :key="edge.id"
            class="dag-edge"
            :class="[
              `kind-${edge.kind}`,
              `status-${edge.status}`,
              { 'is-backward': edge.isBackward },
            ]"
          >
            <path :d="edge.d" fill="none" :marker-end="edgeMarker(edge)" />
            <g v-if="edge.label" :transform="`translate(${edge.lx}, ${edge.ly})`">
              <rect
                class="dag-edge-pill"
                :x="-edgeLabelWidth(edge.label) / 2"
                y="-10"
                :width="edgeLabelWidth(edge.label)"
                height="20"
                rx="10"
              />
              <text class="dag-edge-label" x="0" y="3.5" text-anchor="middle">
                {{ edge.label }}
              </text>
            </g>
          </g>
        </g>

        <!-- 再按拓扑序绘制节点，保证 Tab 键盘漫游顺序自然 -->
        <g class="dag-nodes">
          <g
            v-for="node in graph.nodes"
            :key="node.id"
            class="dag-node"
            :class="[
              `type-${node.type}`,
              node.outcome ? `outcome-${node.outcome}` : '',
              `status-${node.status}`,
              { 'is-active': node.active, 'is-entry': node.isEntry },
            ]"
            :transform="`translate(${node.x}, ${node.y})`"
            tabindex="0"
            role="button"
            :aria-label="nodeAriaLabel(node)"
            :aria-pressed="node.active"
            @click="emit('select', node.id)"
            @keydown.enter.prevent="emit('select', node.id)"
            @keydown.space.prevent="emit('select', node.id)"
          >
            <!-- 光标/外部联动激活光环 -->
            <rect
              v-if="node.active"
              class="dag-node-halo"
              x="-4"
              y="-4"
              :width="node.width + 8"
              :height="node.height + 8"
              rx="10"
            />

            <!-- 主卡片轮廓：branch 使用切角多边形呈现菱角辨识，page/end 使用纸本圆角卡 -->
            <polygon
              v-if="node.type === 'branch'"
              class="dag-node-card"
              :points="`8,0 ${node.width - 8},0 ${node.width},8 ${node.width},${node.height - 8} ${node.width - 8},${node.height} 8,${node.height} 0,${node.height - 8} 0,8`"
            />
            <rect
              v-else
              class="dag-node-card"
              x="0"
              y="0"
              :width="node.width"
              :height="node.height"
              rx="8"
            />

            <!-- 条件分支靛青左饰条 -->
            <rect
              v-if="node.type === 'branch'"
              class="dag-branch-bar"
              x="2"
              y="8"
              width="4"
              :height="node.height - 16"
              rx="2"
            />

            <!-- 错误节点朱红双线内框 + 右上警示点 -->
            <template v-if="node.status === 'error'">
              <rect
                class="dag-error-inner-frame"
                x="4"
                y="4"
                :width="node.width - 8"
                :height="node.height - 8"
                rx="5"
              />
              <circle class="dag-error-dot" :cx="node.width - 10" cy="10" r="6" />
              <text class="dag-error-mark" :x="node.width - 10" y="13.5" text-anchor="middle">
                !
              </text>
            </template>

            <!-- 节点标题行 -->
            <text class="dag-node-title" :x="node.type === 'branch' ? 14 : 12" y="22">
              {{ clipText(node.title, 15) }}
            </text>

            <!-- 入口 / 当前 / 已走 / 终点状态徽章 -->
            <g v-if="node.status === 'current'" :transform="`translate(${node.width - 46}, 9)`">
              <rect
                class="dag-status-pill is-current"
                x="0"
                y="0"
                width="36"
                height="17"
                rx="8.5"
              />
              <text class="dag-status-pill-text is-current" x="18" y="11.5" text-anchor="middle">
                当前
              </text>
            </g>
            <g
              v-else-if="node.status === 'visited'"
              :transform="`translate(${node.width - 46}, 9)`"
            >
              <rect
                class="dag-status-pill is-visited"
                x="0"
                y="0"
                width="36"
                height="17"
                rx="8.5"
              />
              <text class="dag-status-pill-text is-visited" x="18" y="11.5" text-anchor="middle">
                已走
              </text>
            </g>
            <g
              v-else-if="node.isEntry && node.status !== 'error'"
              :transform="`translate(${node.width - 46}, 9)`"
            >
              <rect class="dag-status-pill is-entry" x="0" y="0" width="36" height="17" rx="4" />
              <text class="dag-status-pill-text is-entry" x="18" y="11.5" text-anchor="middle">
                入口
              </text>
            </g>
            <g
              v-else-if="node.type === 'end' && node.status !== 'error'"
              :transform="`translate(${node.width - 46}, 9)`"
            >
              <rect
                class="dag-status-pill"
                :class="node.outcome === 'screen_out' ? 'is-screen-out' : 'is-complete'"
                x="0"
                y="0"
                width="36"
                height="17"
                rx="4"
              />
              <text
                class="dag-status-pill-text"
                :class="node.outcome === 'screen_out' ? 'is-screen-out' : 'is-complete'"
                x="18"
                y="11.5"
                text-anchor="middle"
              >
                {{ node.outcome === 'screen_out' ? '甄别' : '完成' }}
              </text>
            </g>

            <!-- 页面题号胶囊行 -->
            <template v-if="node.type === 'page'">
              <g v-if="node.questionBadges.length" transform="translate(0, 31)">
                <g
                  v-for="(badge, bIndex) in visibleBadges(node)"
                  :key="`${node.id}-b-${bIndex}`"
                  :transform="`translate(${badgeOffsets(visibleBadges(node))[bIndex]}, 0)`"
                >
                  <rect
                    class="dag-q-pill"
                    x="0"
                    y="0"
                    :width="badgeWidth(badge)"
                    height="17"
                    rx="4"
                  />
                  <text
                    class="dag-q-pill-text"
                    :x="badgeWidth(badge) / 2"
                    y="11.5"
                    text-anchor="middle"
                  >
                    {{ badge }}
                  </text>
                </g>
              </g>
              <text class="dag-node-sub" x="12" :y="node.height - 11">
                {{ clipText(node.subtitle, 16) }}
              </text>
            </template>

            <!-- 分支 / 结束节点副标题与可选别名 -->
            <template v-else>
              <text class="dag-node-sub" :x="node.type === 'branch' ? 14 : 12" y="45">
                {{ clipText(node.subtitle, 16) }}
              </text>
              <text
                v-if="node.alias"
                class="dag-node-alias"
                :x="node.type === 'branch' ? 14 : 12"
                :y="node.height - 10"
              >
                {{ node.alias }}
              </text>
            </template>
          </g>
        </g>
      </svg>
      <p v-else class="hint flow-dag-empty">暂无流程节点可渲染。</p>
    </div>
  </section>
</template>
