<!-- [入口在哪] 规则与跳题工作区的「页面流程」分类内，从 DAG 拓扑图或紧凑列表直接定位并进入节点编辑。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 顶部右侧常驻低饱和「移除页面流程」幽灵按钮可整体退回单页；每个节点右侧的「删除节点」悬停变红并二次确认，随时可撤销单点改动。 -->
<!-- [主提交通道在哪] 流程编辑不设主按钮，修改即时写回；顶部唯一主按钮仍是编辑器固定栏的「发布问卷」。 -->
<!-- 页面顺序和出口由作者显式配置，结构变化后保留失效引用供定位修复。 -->
<script setup lang="ts">
import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { Button as TButton, Select as TSelect, Textarea as TTextarea } from 'tdesign-vue-next'
import { editorDisabledKey, useEditorDraft } from '../editor-context'
import { flowErrorNodeIds, pipingCandidates } from '../editor-logic'
import type { PipingCandidate } from '../editor-logic'
import {
  assignablePageIds,
  assignQuestion,
  insertFlowNode,
  insertionExit,
  nodeTypeNames,
  nodeTypeShortNames,
  questionLabel,
} from '../flow-tools'
import { newId } from '../uuid'
import { editWithPiping } from '../documents'
import type {
  ComputedVariable,
  FlowBranch,
  FlowDefinition,
  FlowNode,
  FlowOutcome,
  Question,
  SurveyDocument,
} from '../types'
import ConditionBuilder from './ConditionBuilder.vue'
import FlowDagGraph from './FlowDagGraph.vue'
import FlowTarget from './FlowTarget.vue'
import FlowOverview from './FlowOverview.vue'
import SearchSelect from './SearchSelect.vue'
import Icon from './Icon.vue'
const flow = defineModel<FlowDefinition | null | undefined>({ required: true })
const props = defineProps<{ questions: Question[]; variables: ComputedVariable[] }>()
const getDraft = useEditorDraft()
const locked = inject(editorDisabledKey, ref(false))
const overviewMode = ref<'dag' | 'list'>('dag')
const openEndPipingNodeId = ref<string | null>(null)
const endMessageFields = new Map<string, HTMLElement>()
const rootRef = ref<HTMLElement>()
type EndNode = Extract<FlowNode, { type: 'end' }>
const outcomeOptions: { value: FlowOutcome; label: string }[] = [
  { value: 'complete', label: '完成填写，允许确认提交' },
  { value: 'screen_out', label: '筛选结束（落库为甄别记录，计入总收卷）' },
]

const errorNodeIds = computed(() =>
  flow.value
    ? flowErrorNodeIds(flow.value, props.questions, props.variables, getDraft().logic)
    : new Set<string>(),
)

const flowAliases = computed(() => getDraft().logic!.aliases)

const pipingSource = computed<Pick<SurveyDocument, 'questions' | 'logic'>>(() => ({
  questions: props.questions,
  logic: { ...getDraft().logic!, flow: flow.value, variables: props.variables },
}))

function endPipingOptions(nodeId: string): PipingCandidate[] {
  return pipingCandidates(pipingSource.value, { kind: 'end', nodeId })
}

function setEndMessageRef(nodeId: string, el: unknown) {
  if (el instanceof HTMLElement) endMessageFields.set(nodeId, el)
  else endMessageFields.delete(nodeId)
}
function endMessageTextarea(nodeId: string) {
  return endMessageFields.get(nodeId)?.querySelector('textarea') ?? null
}

function handleDocumentPointerDown(event: PointerEvent) {
  if (!openEndPipingNodeId.value) return
  if (rootRef.value && event.target instanceof Node && !rootRef.value.contains(event.target)) {
    openEndPipingNodeId.value = null
  }
}

function handleDocumentKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && openEndPipingNodeId.value) openEndPipingNodeId.value = null
}

onMounted(() => {
  document.addEventListener('pointerdown', handleDocumentPointerDown)
  document.addEventListener('keydown', handleDocumentKeydown)
})

onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', handleDocumentPointerDown)
  document.removeEventListener('keydown', handleDocumentKeydown)
})

function start(perQuestion = false) {
  if (!props.questions.length) return
  const end = newId()
  const groups = perQuestion
    ? props.questions.map((question) => [question.id])
    : [props.questions.map((question) => question.id)]
  const pages = groups.map((question_ids) => ({
    type: 'page' as const,
    id: newId(),
    question_ids,
    next: end,
  }))
  pages.forEach((page, index) => {
    page.next = pages[index + 1]?.id ?? end
  })
  const firstPage = pages[0]
  if (!firstPage) return
  flow.value = {
    entry: firstPage.id,
    nodes: [...pages, { type: 'end', id: end, outcome: 'complete' }],
  }
}
async function locate(id: string) {
  await nextTick()
  const target = document.getElementById(`logic-node-${id}`)
  target?.scrollIntoView({ behavior: 'smooth', block: 'center' })
  target?.focus({ preventScroll: true })
}
function addNode(index: number, type: FlowNode['type']) {
  if (!flow.value) return
  const id = insertFlowNode(flow.value, index, type)
  if (id) void locate(id)
}
function move(index: number, direction: number) {
  if (!flow.value) return
  const to = index + direction
  if (to < 0 || to >= flow.value.nodes.length) return
  const [moved] = flow.value.nodes.splice(index, 1)
  if (!moved) return
  flow.value.nodes.splice(to, 0, moved)
}
function raiseBranch(branches: FlowBranch[], index: number) {
  const [moved] = branches.splice(index, 1)
  if (!moved) return
  branches.splice(index - 1, 0, moved)
}
function assignOptions(questionId: string) {
  const nodes = flow.value?.nodes ?? []
  const legal = flow.value
    ? assignablePageIds(flow.value, props.questions, questionId)
    : new Set<string>()
  return [
    { value: '', label: '未分配', disabled: true },
    ...nodes.flatMap((node, index) =>
      node.type === 'page'
        ? [{ value: node.id, label: `${index + 1}. 页面`, disabled: !legal.has(node.id) }]
        : [],
    ),
  ]
}
function assign(questionId: string, pageId: string) {
  if (flow.value) assignQuestion(flow.value, props.questions, questionId, pageId)
}
function questionTitle(id: string) {
  const question = props.questions.find((item) => item.id === id)
  return question ? questionLabel(question) : '题目已删除'
}
// 分支对象会因提高优先级而换位，用对象身份分配稳定 key，避免 Vue 把编辑状态套到另一条分支上。
const branchKeys = new WeakMap<FlowBranch, number>()
let branchKeySeq = 0
function branchKey(branch: FlowBranch) {
  let key = branchKeys.get(branch)
  if (key === undefined) {
    key = branchKeySeq += 1
    branchKeys.set(branch, key)
  }
  return key
}
function pageOf(id: string) {
  return (
    flow.value?.nodes.find((node) => node.type === 'page' && node.question_ids.includes(id))?.id ??
    ''
  )
}
const preceding = computed(() => {
  const seen = new Set<string>()
  return (flow.value?.nodes ?? []).map((node) => {
    const available = props.questions.filter((question) => seen.has(question.id))
    if (node.type === 'page') for (const id of node.question_ids) seen.add(id)
    return available
  })
})
function precedingQuestions(index: number) {
  return preceding.value[index] ?? []
}
function removeNode(index: number) {
  if (!flow.value) return
  if (!window.confirm('确定删除该流程节点吗？')) return
  editWithPiping(getDraft(), () => flow.value?.nodes.splice(index, 1))
}
function removeFlow() {
  if (
    window.confirm('移除分页与分支后，所有可见题目将在同一页填写。题目规则和变量会保留，是否继续？')
  ) {
    const document = getDraft()
    editWithPiping(document, () => {
      document.logic!.flow = null
    })
  }
}
function updateEndMessage(node: EndNode, value: string) {
  if (value === '') delete node.message
  else node.message = value
}
function updateOutcome(node: EndNode, value: unknown) {
  if (value === 'complete' || value === 'screen_out') node.outcome = value
}
async function insertEndPiping(node: EndNode, candidate: PipingCandidate) {
  const textarea = endMessageTextarea(node.id)
  const current = node.message ?? ''
  const startPos = textarea?.selectionStart ?? current.length
  const endPos = textarea?.selectionEnd ?? startPos
  updateEndMessage(
    node,
    `${current.slice(0, startPos)}${candidate.snippet}${current.slice(endPos)}`,
  )
  openEndPipingNodeId.value = null
  await nextTick()
  const nextInput = endMessageTextarea(node.id)
  if (nextInput) {
    const caret = startPos + candidate.snippet.length
    nextInput.focus()
    nextInput.setSelectionRange(caret, caret)
  }
}
</script>
<template>
  <div ref="rootRef" class="form-stack">
    <div class="actions between">
      <div>
        <h3>页面流程</h3>
        <p class="hint">组织填写步骤，让不同的回答走向合适的问题。</p>
      </div>
      <TButton
        v-if="flow"
        type="button"
        theme="danger"
        variant="text"
        :disabled="locked"
        @click="removeFlow"
      >
        移除页面流程
      </TButton>
    </div>
    <div v-if="!flow" class="logic-empty">
      <span class="template-icon teal"><Icon name="grid" /></span>
      <h3>把问卷分成轻松的几个步骤</h3>
      <p class="hint">目前全部可见题目在同一页。可以先分页，再添加条件分支。</p>
      <div class="actions">
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :disabled="locked || !questions.length"
          @click="start(true)"
        >
          每题一页
        </TButton>
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :disabled="locked || !questions.length"
          @click="start()"
        >
          从一个页面开始
        </TButton>
      </div>
    </div>
    <template v-else>
      <div class="flow-overview-bar">
        <p class="hint">
          点击图中或列表节点平滑定位对应配置；出口只能前往后续节点，多路出口可汇合至同一页。
        </p>
        <div class="view-control" role="group" aria-label="流程概览视图">
          <TButton
            type="button"
            theme="default"
            variant="text"
            size="small"
            :disabled="locked"
            :aria-pressed="overviewMode === 'dag'"
            @click="overviewMode = 'dag'"
          >
            DAG 拓扑图
          </TButton>
          <TButton
            type="button"
            theme="default"
            variant="text"
            size="small"
            :disabled="locked"
            :aria-pressed="overviewMode === 'list'"
            @click="overviewMode = 'list'"
          >
            紧凑列表
          </TButton>
        </div>
      </div>
      <FlowDagGraph
        v-if="overviewMode === 'dag'"
        :flow="flow"
        :questions="questions"
        :error-node-ids="errorNodeIds"
        :aliases="flowAliases"
        direction="LR"
        title="DAG 跳题拓扑图"
        @select="locate"
      />
      <FlowOverview v-else :flow="flow" :questions="questions" @select="locate" />
      <label class="field">
        入口页面
        <SearchSelect
          v-model="flow.entry"
          label="入口页面"
          :options="
            flow.nodes.flatMap((node, index) =>
              node.type === 'page' ? [{ value: node.id, label: `${index + 1}. 页面` }] : [],
            )
          "
        />
      </label>
      <section id="logic-membership" tabindex="-1" class="logic-block form-stack">
        <div>
          <h3>题目归属</h3>
          <p class="hint">每道题属于一个页面，页面中的题目次序与题目设计保持一致。</p>
        </div>
        <label v-for="(question, index) in questions" :key="question.id" class="membership-row">
          <span>
            <span class="accent">{{ String(index + 1).padStart(2, '0') }}</span>
            {{ questionLabel(question) }}
          </span>
          <SearchSelect
            :model-value="pageOf(question.id)"
            :label="`第 ${index + 1} 题归属页面`"
            :options="assignOptions(question.id)"
            @update:model-value="assign(question.id, $event)"
          />
        </label>
      </section>
      <section
        v-for="(node, index) in flow.nodes"
        :id="`logic-node-${node.id}`"
        :key="node.id"
        tabindex="-1"
        class="logic-block form-stack flow-node-detail"
        :class="`node-${node.type}`"
      >
        <div class="actions between">
          <h3>
            <span class="node-index">{{ index + 1 }}</span>
            {{ nodeTypeNames[node.type] }}
          </h3>
          <div class="actions">
            <TButton
              type="button"
              theme="default"
              variant="text"
              shape="square"
              :disabled="locked || index === 0"
              :aria-label="`上移节点 ${index + 1}`"
              @click="move(index, -1)"
            >
              <Icon name="up" />
            </TButton>
            <TButton
              type="button"
              theme="default"
              variant="text"
              shape="square"
              :disabled="locked || index === flow.nodes.length - 1"
              :aria-label="`下移节点 ${index + 1}`"
              @click="move(index, 1)"
            >
              <Icon name="down" />
            </TButton>
            <TButton
              type="button"
              theme="danger"
              variant="text"
              shape="square"
              style="margin-left: 8px"
              :disabled="locked"
              :aria-label="`删除节点 ${index + 1}`"
              @click="removeNode(index)"
            >
              <Icon name="trash" />
            </TButton>
          </div>
        </div>
        <template v-if="node.type === 'page'">
          <div class="page-question-chips">
            <span
              v-for="questionId in node.question_ids"
              :key="questionId"
              class="page-question-chip"
            >
              {{ questionTitle(questionId) }}
            </span>
            <span v-if="!node.question_ids.length" class="hint">
              空页面，请在题目归属中分配题目。
            </span>
          </div>
          <TButton
            v-for="id in node.question_ids.filter(
              (id) => !questions.some((question) => question.id === id),
            )"
            :key="id"
            type="button"
            theme="danger"
            variant="text"
            :disabled="locked"
            @click="node.question_ids = node.question_ids.filter((questionId) => questionId !== id)"
          >
            移除失效题目引用
          </TButton>
          <label class="field">
            填写后前往
            <FlowTarget v-model="node.next" :nodes="flow.nodes" :index="index" label="填写后前往" />
          </label>
        </template>
        <template v-else-if="node.type === 'branch'">
          <p class="hint">从上到下检查条件，第一个成立的出口生效。</p>
          <section
            v-for="(branch, branchIndex) in node.branches"
            :key="branchKey(branch)"
            class="branch-condition form-stack"
          >
            <div class="actions between">
              <strong>条件 {{ branchIndex + 1 }}</strong>
              <div class="actions">
                <TButton
                  type="button"
                  theme="default"
                  variant="text"
                  :disabled="locked || branchIndex === 0"
                  @click="raiseBranch(node.branches, branchIndex)"
                >
                  提高优先级
                </TButton>
                <TButton
                  type="button"
                  theme="danger"
                  variant="text"
                  :disabled="locked || node.branches.length <= 1"
                  @click="node.branches.splice(branchIndex, 1)"
                >
                  删除条件
                </TButton>
              </div>
            </div>
            <ConditionBuilder
              v-model="branch.when"
              :questions="precedingQuestions(index)"
              :variables="variables"
            />
            <label class="field">
              成立时前往
              <FlowTarget
                v-model="branch.target"
                :nodes="flow.nodes"
                :index="index"
                label="成立时前往"
              />
            </label>
          </section>
          <TButton
            type="button"
            theme="default"
            variant="text"
            :disabled="locked || node.branches.length >= 16"
            @click="
              node.branches.push({ when: { op: 'boolean', value: true }, target: node.otherwise })
            "
          >
            <Icon name="plus" />
            添加分支条件
          </TButton>
          <label class="field">
            以上条件均不成立时
            <FlowTarget
              v-model="node.otherwise"
              :nodes="flow.nodes"
              :index="index"
              label="以上条件均不成立时"
            />
          </label>
        </template>
        <template v-else>
          <label class="field">
            结束方式
            <TSelect
              :model-value="node.outcome"
              :options="outcomeOptions"
              :disabled="locked"
              :aria-label="`结束节点 ${index + 1} 的结束方式`"
              @update:model-value="updateOutcome(node, $event)"
            />
          </label>
          <p v-if="node.outcome === 'screen_out'" class="hint">
            筛选结束同样返回回执并计入总收卷，但不计入各题统计与分母。
          </p>
          <div class="field">
            <div class="field-head">
              <label :for="`end-message-${node.id}`">自定义结束语（可选）</label>
              <div class="piping-picker">
                <button
                  type="button"
                  class="piping-trigger"
                  :aria-expanded="openEndPipingNodeId === node.id"
                  aria-haspopup="menu"
                  @click="openEndPipingNodeId = openEndPipingNodeId === node.id ? null : node.id"
                >
                  ＋ 插入引用
                  <code>&#123;&#123;…&#125;&#125;</code>
                </button>
                <div v-if="openEndPipingNodeId === node.id" class="piping-menu" role="menu">
                  <template v-if="endPipingOptions(node.id).length">
                    <button
                      v-for="item in endPipingOptions(node.id)"
                      :key="`${item.category}-${item.id}`"
                      type="button"
                      class="piping-menu-item"
                      role="menuitem"
                      @click="insertEndPiping(node, item)"
                    >
                      <span class="piping-menu-top">
                        <code>{{ item.snippet }}</code>
                        <span v-if="item.needsFallback" class="piping-fallback-tag">
                          跨分支 · 自动兜底
                        </span>
                      </span>
                      <span class="piping-menu-label">{{ item.label }}</span>
                    </button>
                  </template>
                  <p v-else class="piping-menu-empty">暂无可引用的题目或计算变量。</p>
                </div>
              </div>
            </div>
            <div :ref="(el) => setEndMessageRef(node.id, el)">
              <TTextarea
                :id="`end-message-${node.id}`"
                :model-value="node.message ?? ''"
                :disabled="locked"
                :maxlength="1000"
                :autosize="{ minRows: 2, maxRows: 6 }"
                :placeholder="
                  node.outcome === 'screen_out'
                    ? '抱歉，本次调研仅面向大二选课同学，感谢参与。'
                    : '留空则使用问卷默认结束语，例如：感谢完成问卷，请凭回执编号领取纪念品。'
                "
                :aria-label="`结束节点 ${index + 1} 的自定义结束语`"
                @update:model-value="updateEndMessage(node, $event)"
              />
            </div>
          </div>
          <p class="hint">
            留空时自动回退到{{
              node.outcome === 'screen_out' ? '系统默认甄别说明' : '问卷提交结束语'
            }}（最多 1000 字），支持使用
            <code>&#123;&#123;alias&#125;&#125;</code>
            引用答卷内容。
          </p>
        </template>
        <div v-if="node.type !== 'end'" class="node-insert actions">
          <span class="hint">
            {{ insertionExit(node) ? '在后面插入' : '先为此节点设置出口，才能在后面插入' }}
          </span>
          <TButton
            v-for="(label, type) in nodeTypeShortNames"
            :key="type"
            type="button"
            theme="default"
            variant="text"
            :disabled="locked || flow.nodes.length >= 256 || !insertionExit(node)"
            @click="addNode(index, type)"
          >
            <Icon name="plus" />
            {{ label }}
          </TButton>
        </div>
      </section>
      <TButton
        v-if="!flow.nodes.length"
        type="button"
        theme="default"
        variant="outline"
        :disabled="locked"
        @click="start()"
      >
        重新建立流程
      </TButton>
    </template>
  </div>
</template>
