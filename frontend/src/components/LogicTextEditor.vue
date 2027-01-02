<!-- [入口在哪] 规则与跳题工作区顶部切换到「文本 DSL」即进入，左侧编辑、右侧引用速查、下方可展开实时流程拓扑。 -->
<!-- [用户在第 1 步后悔了怎么删/退] 底部固定栏最左侧常驻低饱和「恢复当前规则文本」幽灵按钮（悬停变红并二次确认），随时丢弃未应用的文本。 -->
<!-- [主提交通道在哪] 底部固定栏右侧「应用文本规则」是面板内次级提交（TDesign outline 按钮），全局唯一主按钮仍是编辑器固定栏的「发布问卷」。 -->
<!-- 错误或尚未应用的文本不覆盖草稿；工作区切换保留缓冲区并阻止误保存。 -->
<script setup lang="ts">
import { computed, defineAsyncComponent, onBeforeUnmount, ref, shallowRef, watch } from 'vue'
import { Button as TButton, Input as TInput } from 'tdesign-vue-next'
import type { DocumentLogic, FlowDefinition, Question } from '../types'
import { downloadBlob, message } from '../api'
import { encode } from '../json'
import { LogicError, LogicTextError } from '../logic'
import { formatLogicText, inspectLogicText } from '../wasm/index'
import type { LogicTextInspection } from '../wasm/index'
import {
  activeDslNodeId,
  dslNodeOffset,
  findDslNodeSpans,
  textBindingLabel,
  textErrorOffset,
} from '../logic-text-tools'
import FlowDagGraph from './FlowDagGraph.vue'
import Icon from './Icon.vue'
const DslCodeEditor = defineAsyncComponent(() => import('./DslCodeEditor.vue'))
const logic = defineModel<DocumentLogic>({ required: true })
const props = defineProps<{ questions: Question[]; disabled?: boolean }>()
const emit = defineEmits<{ pending: [value: boolean] }>()
const source = ref<{ focus: (offset: number) => void; insert: (text: string) => void }>()
const fileInput = ref<HTMLInputElement>()
const text = ref(''),
  baseline = ref('')
const inspection = shallowRef<LogicTextInspection | null>(null)
const checked = ref(false)
const importError = ref('')
const query = ref('')
const cursor = ref({ line: 1, column: 1 })
const showTopology = ref(true)
/** 最近一次通过解析的流程快照与别名，键入中途出错时仍保留拓扑供定位与标红。 */
const previewFlow = shallowRef<FlowDefinition | null>(logic.value.flow ?? null)
const previewAliases = shallowRef<Record<string, string>>(logic.value.aliases ?? {})
let timer: ReturnType<typeof setTimeout> | undefined
const questionSignature = computed(() =>
  encode(
    props.questions.map((question) => ({
      id: question.id,
      type: question.type,
      title: question.title,
      description: question.description,
      options: 'options' in question ? question.options.map((option) => option.id) : undefined,
    })),
  ),
)
const pending = computed(() => text.value !== baseline.value)
const bindings = computed(() =>
  (inspection.value?.bindings ?? []).map((binding) => ({
    ...binding,
    label: textBindingLabel(binding, props.questions),
  })),
)
const visibleBindings = computed(() =>
  bindings.value
    .filter((binding) =>
      `${binding.alias} ${binding.label}`.toLowerCase().includes(query.value.toLowerCase()),
    )
    .slice(0, 60),
)
/** 诊断统一换算成 UTF-16 偏移，DslCodeEditor 只消费偏移。 */
const validation = computed(() => {
  const error = inspection.value?.error
  if (!error) return null
  return {
    message: message(error, '文本无法应用'),
    offset:
      error instanceof LogicTextError ? textErrorOffset(text.value, error.line, error.column) : 0,
    path: error.path,
  }
})
const nodeSpans = shallowRef<ReturnType<typeof findDslNodeSpans>>([])
const activeNodeId = computed(() => activeDslNodeId(nodeSpans.value, cursor.value.line))
const dslErrorNodeIds = computed(() => {
  const path = inspection.value?.error?.path
  const flow = previewFlow.value
  if (!path || !flow) return []
  const match = /nodes\[(\d+)\]/.exec(path)
  const nodeId = match ? flow.nodes[Number(match[1])]?.id : undefined
  return nodeId ? [nodeId] : []
})
watch(pending, (value) => emit('pending', value), { immediate: true, flush: 'sync' })

/** 巡检只解析一次：绑定与诊断同时取回，错误保留在结果里而不是抛出。 */
function inspect() {
  if (timer) {
    clearTimeout(timer)
    timer = undefined
  }
  checked.value = true
  try {
    const result = inspectLogicText(text.value, props.questions)
    inspection.value = result
    nodeSpans.value = findDslNodeSpans(text.value, result.bindings)
    if (result.logic) {
      previewFlow.value = result.logic.flow ?? null
      previewAliases.value = result.logic.aliases ?? {}
    }
  } catch (reason) {
    nodeSpans.value = []
    if (reason instanceof LogicError) {
      inspection.value = { logic: null, bindings: [], error: reason, line: null, column: null }
    } else {
      inspection.value = null
      checked.value = false
      importError.value = message(reason, '文本无法应用')
    }
  }
}

/** 编辑会同步使巡检失效，点击应用时只补做尚未执行的巡检。 */
function check(): DocumentLogic | null {
  if (!checked.value) inspect()
  if (inspection.value?.error) source.value?.focus(validation.value?.offset ?? 0)
  return inspection.value?.logic ?? null
}
function scheduleCheck() {
  checked.value = false
  clearTimeout(timer)
  timer = setTimeout(inspect, 300)
}
watch([text, questionSignature], scheduleCheck, { flush: 'sync' })
function synchronize() {
  baseline.value = text.value
}
function generate() {
  try {
    text.value = formatLogicText(logic.value, props.questions)
    previewFlow.value = logic.value.flow ?? null
    previewAliases.value = logic.value.aliases ?? {}
    synchronize()
    importError.value = ''
    inspect()
  } catch (reason) {
    importError.value = message(reason, '请先修复可视化配置，再生成文本。')
    text.value = ''
    baseline.value = ''
    inspection.value = null
    checked.value = false
  }
}
function restore() {
  if (pending.value && !window.confirm('恢复会放弃尚未应用的文本，重新生成当前规则。是否继续？'))
    return
  generate()
}
/** 丢弃未应用的文本草稿，重新按当前规则生成；由父级在“忽略草稿并保存”时调用。 */
function discard() {
  generate()
}
/** 只应用尚未同步的文本；生成失败后文本为空且已同步，不会把旧文本或空文本写回规则。 */
function apply() {
  if (props.disabled || !pending.value) return false
  const result = check()
  if (!result) return false
  logic.value = result
  previewFlow.value = result.flow ?? null
  previewAliases.value = result.aliases ?? {}
  synchronize()
  importError.value = ''
  return true
}
function format() {
  const parsed = check()
  if (!parsed) return
  if (!window.confirm('整理文本会统一排版并移除注释，已有别名保持不变，规则含义不变。是否继续？'))
    return
  text.value = formatLogicText(parsed, props.questions)
  check()
}
function download() {
  downloadBlob(new Blob([text.value], { type: 'text/plain;charset=utf-8' }), 'survey-logic.dsl')
}
async function importText(event: Event) {
  const input = event.currentTarget
  if (!(input instanceof HTMLInputElement)) return
  const file = input.files?.[0]
  input.value = ''
  if (!file || props.disabled) return
  if (file.size > 1048576) {
    importError.value = '规则文本不能超过 1 MiB。'
    return
  }
  if (pending.value && !window.confirm('导入会替换尚未应用的文本，是否继续？')) return
  try {
    text.value = await file.text()
    importError.value = ''
    check()
  } catch {
    importError.value = '无法读取文件，请重新选择。'
  }
}
function updateQuery(value: unknown) {
  if (typeof value === 'string') query.value = value
  else if (typeof value === 'number') query.value = String(value)
  else if (value == null) query.value = ''
}
function updateCursor(line: number, column: number) {
  cursor.value = { line, column }
}
function focusDslNode(nodeId: string) {
  if (!checked.value) inspect()
  const offset = dslNodeOffset(
    nodeSpans.value,
    text.value,
    inspection.value?.bindings ?? [],
    nodeId,
  )
  if (offset !== null) source.value?.focus(offset)
}
defineExpose({ apply, discard })
generate()
onBeforeUnmount(() => {
  clearTimeout(timer)
  emit('pending', false)
})
</script>
<template>
  <div class="dsl-workbench panel">
    <div class="dsl-toolbar">
      <div class="actions">
        <Icon name="document" />
        <strong>规则文本</strong>
        <span class="hint">DSL 1</span>
      </div>
      <div class="actions">
        <TButton
          v-if="previewFlow"
          type="button"
          theme="default"
          variant="text"
          size="small"
          :aria-expanded="showTopology"
          @click="showTopology = !showTopology"
        >
          <Icon name="grid" />
          {{ showTopology ? '收起实时流程拓扑' : '展开实时流程拓扑' }}
        </TButton>
        <TButton
          type="button"
          theme="default"
          variant="text"
          size="small"
          :disabled="disabled"
          @click="fileInput?.click()"
        >
          导入文本
        </TButton>
        <TButton type="button" theme="default" variant="text" size="small" @click="download">
          下载文本
        </TButton>
        <TButton
          type="button"
          theme="default"
          variant="text"
          size="small"
          :disabled="disabled || !checked || !!validation"
          @click="format"
        >
          整理文本
        </TButton>
        <input
          ref="fileInput"
          type="file"
          class="sr-only"
          tabindex="-1"
          accept=".dsl,.txt,text/plain"
          aria-label="导入当前问卷的规则文本"
          :disabled="disabled"
          @change="importText"
        />
      </div>
    </div>
    <p v-if="importError" class="notice" role="alert">{{ importError }}</p>
    <div class="dsl-layout">
      <div class="dsl-source-pane">
        <DslCodeEditor
          ref="source"
          v-model="text"
          :disabled="disabled"
          :bindings="bindings"
          :diagnostic="validation"
          @apply="apply"
          @cursor="updateCursor"
        />
        <div class="dsl-statusbar">
          <span :class="{ 'has-issue': checked && validation, 'is-pending': !checked }">
            {{ checked ? (validation ? '发现 1 处问题' : '语法与规则检查通过') : '正在检查…' }}
          </span>
          <span>第 {{ cursor.line }} 行，第 {{ cursor.column }} 列</span>
        </div>
      </div>
      <aside class="dsl-reference">
        <h3>引用速查</h3>
        <p class="hint">点击插入到光标位置。</p>
        <TInput
          class="dsl-reference-search"
          :model-value="query"
          type="search"
          aria-label="搜索 DSL 引用"
          placeholder="搜索题目或别名"
          clearable
          @update:model-value="updateQuery"
        />
        <div class="dsl-reference-list">
          <button
            v-for="(binding, index) in visibleBindings"
            :key="`${binding.category}-${binding.alias}-${index}`"
            type="button"
            :disabled="disabled"
            :title="binding.label"
            @click="
              source?.insert(
                binding.category === 'question' ? `answer(${binding.alias})` : binding.alias,
              )
            "
          >
            <code>{{ binding.alias }}</code>
            <span>{{ binding.label }}</span>
          </button>
          <p v-if="!visibleBindings.length" class="hint">暂无匹配引用。</p>
          <p v-if="visibleBindings.length === 60" class="hint">显示前 60 项，可搜索缩小范围。</p>
        </div>
        <details class="dsl-help">
          <summary>常用语法</summary>
          <p>
            <code>visible q2 = answered(q1);</code>
            回答第 1 题后显示第 2 题。
          </p>
          <p>
            <code>required q2 = selected(q1, q1_o1);</code>
            选择指定选项后必填。
          </p>
          <p>
            <code>validate q1 = answer(q1) &gt;= 0;</code>
            校验数字答案。
          </p>
          <p class="hint">
            示例别名需替换为当前绑定。新变量和节点可先在可视化配置中建立；手写时需要 bind 绑定身份。
          </p>
        </details>
      </aside>
    </div>
    <div v-if="previewFlow && showTopology" class="dsl-topology-drawer">
      <FlowDagGraph
        :flow="previewFlow"
        :questions="questions"
        :active-node-id="activeNodeId"
        :error-node-ids="dslErrorNodeIds"
        :aliases="previewAliases"
        direction="LR"
        title="实时流程拓扑（点击节点跳转对应语句）"
        @select="focusDslNode"
      />
    </div>
    <div v-if="validation" class="dsl-diagnostic" role="status">
      <div class="grow">
        <strong>{{ validation.message }}</strong>
        <p class="hint">{{ validation.path }}</p>
      </div>
      <TButton
        type="button"
        theme="default"
        variant="outline"
        size="small"
        @click="source?.focus(validation.offset)"
      >
        定位问题
      </TButton>
    </div>
    <div class="dsl-actions">
      <div>
        <div class="actions">
          <TButton
            type="button"
            theme="danger"
            variant="text"
            :disabled="disabled"
            @click="restore"
          >
            恢复当前规则文本
          </TButton>
          <p :class="pending ? 'accent' : 'hint'" role="status">
            {{
              pending
                ? '文本尚未应用；切换工作区会保留草稿，保存时可选择应用或忽略。'
                : '文本已与当前规则同步。'
            }}
          </p>
        </div>
        <p id="dsl-editor-help" class="hint">
          Ctrl / ⌘ + Enter 应用 · Ctrl + Space 补全 · Ctrl / ⌘ + F 查找 · Tab 移至下一控件
        </p>
      </div>
      <div class="actions">
        <TButton
          type="button"
          theme="default"
          variant="outline"
          :disabled="disabled || !pending"
          @click="apply"
        >
          应用文本规则
        </TButton>
      </div>
    </div>
  </div>
</template>
<style scoped>
.dsl-reference-search {
  width: 100%;
  margin: 12px 0;
}
.dsl-toolbar :deep(.t-button:not(.t-button--theme-danger)),
.dsl-actions :deep(.t-button:not(.t-button--theme-danger)) {
  color: #a8a298;
}
.dsl-toolbar :deep(.t-button:not(.t-button--theme-danger):hover:not(:disabled)),
.dsl-actions :deep(.t-button:not(.t-button--theme-danger):hover:not(:disabled)) {
  color: #ede9df;
  background-color: rgba(255, 255, 255, 0.08);
}
.dsl-toolbar :deep(.t-button[aria-expanded='true']) {
  color: #ede9df;
  background-color: rgba(255, 255, 255, 0.08);
}
.dsl-actions :deep(.t-button--variant-outline:not(.t-button--theme-danger)) {
  color: #ede9df;
  border-color: rgba(255, 255, 255, 0.28);
  background-color: transparent;
}
</style>
