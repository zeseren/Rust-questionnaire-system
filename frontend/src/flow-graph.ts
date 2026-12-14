//! 零外部依赖分层 DAG 跳题流程图布局引擎（Sugiyama 精简分层 + 重心法降交叉）。
//!
//! 职责边界：
//! - 纯函数，不依赖 DOM、Vue 或第三方图布局库，可直接在 Node 单测与浏览器中运行；
//! - 按前向拓扑序做最长路径分层，对跨多层长边在层间空隙换道并设置进出航点（dummy waypoints）避免穿模；
//! - 执行 2 轮前向 + 后向重心法排序降交叉，生成确定性几何坐标与三次贝塞尔边路径；
//! - 结合编译错误节点集合与可选 `FlowSnapshot`（含 `branch_exits`），推导节点与边的六态语义着色。
import { nodeTypeNames, questionLabel } from './flow-tools.ts'
import type { FlowDefinition, FlowNode, FlowOutcome, FlowSnapshot, Question } from './types.ts'

/** 节点与边的语义着色状态。 */
export type FlowGraphStatus = 'default' | 'visited' | 'current' | 'predicted' | 'skipped' | 'error'

/** 边的语义类型：页面顺序出口、条件分支命中、条件分支兜底。 */
export type FlowEdgeKind = 'next' | 'when' | 'else'

/** 布局主方向：`LR` 适合宽工作区横向铺开，`TB` 适合预览侧栏纵向追踪。 */
export type FlowGraphDirection = 'LR' | 'TB'

export interface FlowGraphLayoutOptions {
  /** 可选节点别名表，用于辅助标识。 */
  aliases?: Readonly<Record<string, string>>
  /** 布局方向，默认 `'LR'`。 */
  direction?: FlowGraphDirection
}

export interface FlowGraphStateOptions {
  /** 编译错误或结构异常的节点 ID 集合（优先着色为 `error`）。 */
  errorNodeIds?: ReadonlySet<string> | readonly string[]
  /** 可选实时填写快照（用于着色已走 / 当前 / 预测 / 跳过状态）。 */
  snapshot?: FlowSnapshot | null
  /** 额外聚焦高亮的节点 ID（例如 DSL 光标所在节点）。 */
  activeNodeId?: string | null
}

export interface FlowGraphOptions extends FlowGraphLayoutOptions, FlowGraphStateOptions {}

export interface FlowGraphPoint {
  readonly x: number
  readonly y: number
}

export interface FlowGraphNode {
  readonly id: string
  /** 节点在 `flow.nodes` 中的 1 起始序号。 */
  readonly index: number
  readonly type: FlowNode['type']
  readonly outcome?: FlowOutcome
  readonly isEntry: boolean
  readonly title: string
  readonly subtitle: string
  readonly questionBadges: readonly string[]
  readonly alias?: string
  readonly layer: number
  readonly order: number
  readonly x: number
  readonly y: number
  readonly width: number
  readonly height: number
  readonly status: FlowGraphStatus
  readonly active: boolean
}

export interface FlowGraphEdge {
  readonly id: string
  readonly from: string
  readonly to: string
  readonly kind: FlowEdgeKind
  readonly label: string
  readonly branchIndex?: number
  /** 分支出口下标：条件从 0 起，`otherwise` 为分支数量；非分支边缺省。 */
  readonly exitIndex?: number
  readonly d: string
  readonly lx: number
  readonly ly: number
  readonly points: readonly FlowGraphPoint[]
  readonly dummyCount: number
  readonly isBackward: boolean
  readonly status: FlowGraphStatus
}

export interface FlowGraphLayout {
  readonly width: number
  readonly height: number
  readonly layers: number
  readonly direction: FlowGraphDirection
  readonly nodes: readonly FlowGraphNode[]
  readonly edges: readonly FlowGraphEdge[]
}

interface RawEdge {
  readonly id: string
  readonly from: string
  readonly to: string
  readonly kind: FlowEdgeKind
  readonly label: string
  readonly branchIndex?: number
  readonly exitIndex?: number
  readonly edgeOrder: number
  readonly isBackward: boolean
}

interface LayerItem {
  readonly key: string
  readonly isDummy: boolean
  readonly nodeId?: string
  readonly edgeId?: string
  readonly layer: number
  readonly canonicalRank: number
}

const NODE_WIDTH_LR = 208
const NODE_HEIGHT_LR = 82
const NODE_WIDTH_TB = 228
const NODE_HEIGHT_TB = 76
const DUMMY_CROSS_SIZE = 32
const LAYER_GAP_LR = 84
const LAYER_GAP_TB = 68
const CROSS_GAP_LR = 28
const CROSS_GAP_TB = 28
const PADDING_X = 36
const PADDING_Y = 32
const WAYPOINT_GAP_RATIO = 0.3

function roundCoord(value: number): number {
  return Math.round(value * 10) / 10
}

function toSet(input?: ReadonlySet<string> | readonly string[]): ReadonlySet<string> {
  if (!input) return new Set()
  return input instanceof Set ? input : new Set(input)
}

/** 构造节点标题与摘要文案。 */
function describeNode(
  node: FlowNode,
  index: number,
  questions: readonly Question[],
  questionIndexMap: ReadonlyMap<string, number>,
): { title: string; subtitle: string; questionBadges: string[]; outcome?: FlowOutcome } {
  if (node.type === 'page') {
    const badges: string[] = []
    const labels: string[] = []
    for (const qId of node.question_ids) {
      const pos = questionIndexMap.get(qId)
      if (pos !== undefined) {
        badges.push(`Q${pos + 1}`)
        labels.push(questionLabel(questions[pos]))
      } else {
        badges.push('失效')
        labels.push('题目已删除')
      }
    }
    return {
      title: `${index + 1}. ${nodeTypeNames.page}`,
      subtitle: labels.length ? labels.join(' / ') : '尚未分配题目',
      questionBadges: badges,
    }
  }
  if (node.type === 'branch') {
    return {
      title: `${index + 1}. ${nodeTypeNames.branch}`,
      subtitle: `${node.branches.length} 条条件 + 默认出口`,
      questionBadges: [],
    }
  }
  const outcomeTitle = node.outcome === 'complete' ? '完成提交' : '筛选结束'
  return {
    title: `${index + 1}. ${outcomeTitle}`,
    subtitle: node.message?.trim()
      ? `“${node.message.trim()}”`
      : node.outcome === 'complete'
        ? '允许确认并提交答卷'
        : '记为甄别记录并生成回执',
    questionBadges: [],
    outcome: node.outcome,
  }
}

/** 提取全部有效边（含草稿中临时出现的回跳/自环边，标记 `isBackward` 防止死循环）。 */
function extractEdges(flow: FlowDefinition, nodeIndex: ReadonlyMap<string, number>): RawEdge[] {
  const edges: RawEdge[] = []
  let seq = 0
  for (const node of flow.nodes) {
    const fromIdx = nodeIndex.get(node.id)
    if (fromIdx === undefined) continue
    if (node.type === 'page') {
      const toIdx = nodeIndex.get(node.next)
      if (toIdx !== undefined) {
        edges.push({
          id: `e-${seq++}-${node.id}-next`,
          from: node.id,
          to: node.next,
          kind: 'next',
          label: '',
          edgeOrder: 0,
          isBackward: toIdx <= fromIdx,
        })
      }
    } else if (node.type === 'branch') {
      node.branches.forEach((branch, branchIndex) => {
        const toIdx = nodeIndex.get(branch.target)
        if (toIdx !== undefined) {
          edges.push({
            id: `e-${seq++}-${node.id}-when-${branchIndex}`,
            from: node.id,
            to: branch.target,
            kind: 'when',
            label: `条件 ${branchIndex + 1}`,
            branchIndex,
            exitIndex: branchIndex,
            edgeOrder: branchIndex,
            isBackward: toIdx <= fromIdx,
          })
        }
      })
      const elseIdx = nodeIndex.get(node.otherwise)
      if (elseIdx !== undefined) {
        edges.push({
          id: `e-${seq++}-${node.id}-else`,
          from: node.id,
          to: node.otherwise,
          kind: 'else',
          label: '否则',
          exitIndex: node.branches.length,
          edgeOrder: node.branches.length,
          isBackward: elseIdx <= fromIdx,
        })
      }
    }
  }
  return edges
}

/**
 * 步骤 1：最长路径拓扑分层。
 * 入口节点位于 layer = 0，对前向拓扑序中的每条前向边执行 `layer[v] = max(layer[v], layer[u] + 1)`。
 */
function assignLayers(
  nodes: readonly FlowNode[],
  forwardEdges: readonly RawEdge[],
): Map<string, number> {
  const layerMap = new Map<string, number>()
  for (const node of nodes) layerMap.set(node.id, 0)
  const outgoing = new Map<string, RawEdge[]>()
  for (const edge of forwardEdges) {
    const list = outgoing.get(edge.from)
    if (list) list.push(edge)
    else outgoing.set(edge.from, [edge])
  }
  for (const node of nodes) {
    const uLayer = layerMap.get(node.id) ?? 0
    for (const edge of outgoing.get(node.id) ?? []) {
      const nextLayer = uLayer + 1
      if (nextLayer > (layerMap.get(edge.to) ?? 0)) {
        layerMap.set(edge.to, nextLayer)
      }
    }
  }
  return layerMap
}

/**
 * 步骤 2：插入虚拟航点并执行 2 轮前向 + 后向重心法排序以降低边交叉。
 */
function orderLayersWithDummies(
  nodes: readonly FlowNode[],
  nodeIndex: ReadonlyMap<string, number>,
  layerMap: ReadonlyMap<string, number>,
  forwardEdges: readonly RawEdge[],
): {
  layers: LayerItem[][]
  edgeChain: Map<string, string[]>
} {
  let maxLayer = 0
  for (const layer of layerMap.values()) {
    if (layer > maxLayer) maxLayer = layer
  }
  const layers: LayerItem[][] = Array.from({ length: maxLayer + 1 }, () => [])

  // 真实节点先按原拓扑顺序入层。
  for (const node of nodes) {
    const layer = layerMap.get(node.id) ?? 0
    const idx = nodeIndex.get(node.id) ?? 0
    layers[layer]!.push({
      key: node.id,
      isDummy: false,
      nodeId: node.id,
      layer,
      canonicalRank: idx * 1000,
    })
  }

  // 为跨多层前向边插入虚拟航点，并建立相邻层邻接表用于重心计算。
  const edgeChain = new Map<string, string[]>()
  const prevNeighbors = new Map<string, string[]>()
  const nextNeighbors = new Map<string, string[]>()
  const link = (fromKey: string, toKey: string) => {
    let next = nextNeighbors.get(fromKey)
    if (!next) {
      next = []
      nextNeighbors.set(fromKey, next)
    }
    next.push(toKey)
    let prev = prevNeighbors.get(toKey)
    if (!prev) {
      prev = []
      prevNeighbors.set(toKey, prev)
    }
    prev.push(fromKey)
  }

  for (const edge of forwardEdges) {
    const uLayer = layerMap.get(edge.from) ?? 0
    const vLayer = layerMap.get(edge.to) ?? 0
    const uRank = (nodeIndex.get(edge.from) ?? 0) * 1000 + edge.edgeOrder + 1
    const chain: string[] = [edge.from]
    if (vLayer - uLayer > 1) {
      for (let layer = uLayer + 1; layer < vLayer; layer++) {
        const dummyKey = `dummy:${edge.id}:${layer}`
        layers[layer]!.push({
          key: dummyKey,
          isDummy: true,
          edgeId: edge.id,
          layer,
          canonicalRank: uRank + layer * 0.01,
        })
        chain.push(dummyKey)
      }
    }
    chain.push(edge.to)
    edgeChain.set(edge.id, chain)
    for (let i = 0; i < chain.length - 1; i++) {
      link(chain[i]!, chain[i + 1]!)
    }
  }

  const positionOf = (layer: readonly LayerItem[]) => {
    const map = new Map<string, number>()
    layer.forEach((item, index) => map.set(item.key, index))
    return map
  }

  const sortByBarycenter = (
    current: LayerItem[],
    neighborPos: ReadonlyMap<string, number>,
    neighborLookup: ReadonlyMap<string, string[]>,
  ) => {
    const currentPos = positionOf(current)
    const scored = current.map((item) => {
      const neighbors = neighborLookup.get(item.key)
      let barycenter = currentPos.get(item.key) ?? 0
      if (neighbors && neighbors.length > 0) {
        let sum = 0
        let count = 0
        for (const neighbor of neighbors) {
          const pos = neighborPos.get(neighbor)
          if (pos !== undefined) {
            sum += pos
            count += 1
          }
        }
        if (count > 0) barycenter = sum / count
      }
      return { item, barycenter, prevOrder: currentPos.get(item.key) ?? 0 }
    })
    scored.sort((a, b) => {
      if (Math.abs(a.barycenter - b.barycenter) > 1e-6) return a.barycenter - b.barycenter
      if (a.prevOrder !== b.prevOrder) return a.prevOrder - b.prevOrder
      return a.item.canonicalRank - b.item.canonicalRank
    })
    return scored.map((entry) => entry.item)
  }

  // 2 轮前向 + 后向重心扫描。
  for (let pass = 0; pass < 2; pass++) {
    for (let layer = 1; layer <= maxLayer; layer++) {
      const prevPos = positionOf(layers[layer - 1]!)
      layers[layer] = sortByBarycenter(layers[layer]!, prevPos, prevNeighbors)
    }
    for (let layer = maxLayer - 1; layer >= 0; layer--) {
      const nextPos = positionOf(layers[layer + 1]!)
      layers[layer] = sortByBarycenter(layers[layer]!, nextPos, nextNeighbors)
    }
  }

  return { layers, edgeChain }
}

/** 评估三次贝塞尔曲线在参数 `t` 处的精确坐标。 */
function evalCubic(
  p0: FlowGraphPoint,
  c1: FlowGraphPoint,
  c2: FlowGraphPoint,
  p3: FlowGraphPoint,
  t: number,
): FlowGraphPoint {
  const mt = 1 - t
  const x = mt * mt * mt * p0.x + 3 * mt * mt * t * c1.x + 3 * mt * t * t * c2.x + t * t * t * p3.x
  const y = mt * mt * mt * p0.y + 3 * mt * mt * t * c1.y + 3 * mt * t * t * c2.y + t * t * t * p3.y
  return { x: roundCoord(x), y: roundCoord(y) }
}

/** 根据航点列生成 C1 连续的三次贝塞尔 SVG 路径与标签锚点。 */
function buildBezierPath(
  points: readonly FlowGraphPoint[],
  direction: FlowGraphDirection,
  isForkEdge: boolean,
): { d: string; lx: number; ly: number } {
  const first = points[0]!
  const segments: string[] = [`M ${roundCoord(first.x)} ${roundCoord(first.y)}`]
  let labelPoint: FlowGraphPoint = first

  for (let i = 0; i < points.length - 1; i++) {
    const a = points[i]!
    const b = points[i + 1]!
    const c1: FlowGraphPoint =
      direction === 'LR'
        ? { x: roundCoord((a.x + b.x) / 2), y: roundCoord(a.y) }
        : { x: roundCoord(a.x), y: roundCoord((a.y + b.y) / 2) }
    const c2: FlowGraphPoint =
      direction === 'LR'
        ? { x: roundCoord((a.x + b.x) / 2), y: roundCoord(b.y) }
        : { x: roundCoord(b.x), y: roundCoord((a.y + b.y) / 2) }
    segments.push(`C ${c1.x} ${c1.y}, ${c2.x} ${c2.y}, ${roundCoord(b.x)} ${roundCoord(b.y)}`)
    // 条件分支标签锚定在第一段靠近起点的位置，便于多分支区分；普通边取中段中点。
    const targetSegment = isForkEdge ? 0 : Math.floor((points.length - 2) / 2)
    if (i === targetSegment) {
      const t = isForkEdge && points.length === 2 ? 0.42 : 0.5
      labelPoint = evalCubic(a, c1, c2, b, t)
    }
  }

  return { d: segments.join(' '), lx: labelPoint.x, ly: labelPoint.y }
}

/**
 * 按 `branch_exits` 记录的实际出口展开投影路径，补入页面之间的条件分支节点。
 * 遇到尚未决的分支时保留该分支作为预测前沿并停止，不做路径推测。
 */
function expandSnapshotPath(
  layout: FlowGraphLayout,
  snapshotPath: readonly string[],
  branchExits: Readonly<Record<string, number>>,
): string[] {
  const firstId = snapshotPath[0]
  if (!firstId) return []
  const nodeById = new Map(layout.nodes.map((node) => [node.id, node]))
  const outgoing = new Map<string, FlowGraphEdge[]>()
  for (const edge of layout.edges) {
    if (edge.isBackward) continue
    const list = outgoing.get(edge.from)
    if (list) list.push(edge)
    else outgoing.set(edge.from, [edge])
  }

  const expanded: string[] = []
  const seen = new Set<string>()
  let currentId: string | undefined = firstId
  while (currentId && !seen.has(currentId)) {
    const node = nodeById.get(currentId)
    if (!node) break
    seen.add(currentId)
    expanded.push(currentId)
    if (node.type === 'end') break
    const edges: readonly FlowGraphEdge[] = outgoing.get(currentId) ?? []
    if (node.type === 'page') {
      currentId = edges.find((edge) => edge.kind === 'next')?.to
      continue
    }
    const exitIndex = branchExits[currentId]
    if (exitIndex === undefined) break
    currentId = edges.find((edge) => edge.exitIndex === exitIndex)?.to
  }
  return expanded
}

/**
 * 步骤 3：推导节点与边的语义状态。
 *
 * 优先级：`error` > `current` > `visited` > `predicted` > `skipped` > `default`。
 * 分支出口严格按快照 `branch_exits` 的下标着色，同目标多出口不会串色；
 * 当预测路径尚未抵达结束节点（例如分支条件未决），从预测前沿可达的下游保持 `default`。
 */
function deriveStatuses(
  layout: FlowGraphLayout,
  errorNodeIds: ReadonlySet<string>,
  snapshot?: FlowSnapshot | null,
): {
  nodeStatus: Map<string, FlowGraphStatus>
  edgeStatus: Map<string, FlowGraphStatus>
} {
  const nodeStatus = new Map<string, FlowGraphStatus>()
  const edgeStatus = new Map<string, FlowGraphStatus>()

  if (!snapshot) {
    for (const node of layout.nodes) {
      nodeStatus.set(node.id, errorNodeIds.has(node.id) ? 'error' : 'default')
    }
    for (const edge of layout.edges) {
      edgeStatus.set(edge.id, edge.isBackward || errorNodeIds.has(edge.from) ? 'error' : 'default')
    }
    return { nodeStatus, edgeStatus }
  }

  const nodeById = new Map(layout.nodes.map((node) => [node.id, node]))
  const branchExits = snapshot.branch_exits
  const path = expandSnapshotPath(layout, snapshot.path, branchExits)
  const currentId = snapshot.current_node
  const currentPos = path.indexOf(currentId)
  const historySet = new Set(snapshot.history)
  const pathIndex = new Map<string, number>()
  path.forEach((id, index) => {
    if (!pathIndex.has(id)) pathIndex.set(id, index)
  })

  // 若预测路径停在非结束节点（条件未决），计算从该前沿节点可达的未来候选节点集合。
  const futureReachable = new Set<string>()
  const frontierId = path[path.length - 1]
  const frontierNode = frontierId ? nodeById.get(frontierId) : undefined
  if (frontierId && frontierNode && frontierNode.type !== 'end') {
    const outgoing = new Map<string, string[]>()
    for (const edge of layout.edges) {
      if (edge.isBackward) continue
      const targets = outgoing.get(edge.from)
      if (targets) targets.push(edge.to)
      else outgoing.set(edge.from, [edge.to])
    }
    const queue = [...(outgoing.get(frontierId) ?? [])]
    while (queue.length > 0) {
      const next = queue.shift()!
      if (futureReachable.has(next)) continue
      futureReachable.add(next)
      for (const child of outgoing.get(next) ?? []) {
        if (!futureReachable.has(child)) queue.push(child)
      }
    }
  }

  for (const node of layout.nodes) {
    if (errorNodeIds.has(node.id)) {
      nodeStatus.set(node.id, 'error')
      continue
    }
    if (node.id === currentId) {
      nodeStatus.set(node.id, 'current')
      continue
    }
    const pos = pathIndex.get(node.id)
    if (pos !== undefined) {
      if (currentPos >= 0 && pos < currentPos) {
        nodeStatus.set(node.id, 'visited')
      } else if (currentPos < 0 && historySet.has(node.id)) {
        nodeStatus.set(node.id, 'visited')
      } else {
        nodeStatus.set(node.id, 'predicted')
      }
      continue
    }
    if (historySet.has(node.id)) {
      nodeStatus.set(node.id, 'visited')
    } else if (futureReachable.has(node.id)) {
      nodeStatus.set(node.id, 'default')
    } else {
      nodeStatus.set(node.id, 'skipped')
    }
  }

  const pathNext = new Map<string, string>()
  for (let i = 0; i < path.length - 1; i++) {
    pathNext.set(path[i]!, path[i + 1]!)
  }

  for (const edge of layout.edges) {
    if (edge.isBackward || errorNodeIds.has(edge.from)) {
      edgeStatus.set(edge.id, 'error')
      continue
    }
    if (edge.kind !== 'next' && edge.exitIndex !== undefined) {
      const selected = branchExits[edge.from]
      if (selected !== undefined) {
        if (edge.exitIndex !== selected) {
          edgeStatus.set(edge.id, 'skipped')
          continue
        }
        const fromPos = pathIndex.get(edge.from)
        if (fromPos !== undefined && currentPos >= 0 && fromPos < currentPos) {
          edgeStatus.set(edge.id, 'visited')
        } else {
          edgeStatus.set(edge.id, 'predicted')
        }
        continue
      }
    }
    if (edge.kind === 'next' && pathNext.get(edge.from) === edge.to) {
      const fromPos = pathIndex.get(edge.from)
      if (fromPos !== undefined && currentPos >= 0 && fromPos < currentPos) {
        edgeStatus.set(edge.id, 'visited')
      } else {
        edgeStatus.set(edge.id, 'predicted')
      }
      continue
    }
    const fromStatus = nodeStatus.get(edge.from) ?? 'default'
    const toStatus = nodeStatus.get(edge.to) ?? 'default'
    if (
      fromStatus === 'skipped' ||
      toStatus === 'skipped' ||
      fromStatus === 'visited' ||
      pathNext.has(edge.from)
    ) {
      edgeStatus.set(edge.id, 'skipped')
    } else {
      edgeStatus.set(edge.id, 'default')
    }
  }

  return { nodeStatus, edgeStatus }
}

/**
 * 构建静态分层 DAG 跳题流程图布局。
 *
 * 保证：
 * - 同输入每次输出完全确定；
 * - 所有真实节点包围盒互不重叠；
 * - 跨多层前向长边在层间空隙换道，中间层分别设置进出航点，贝塞尔曲线不穿透节点；
 * - 即使草稿流程暂时存在空节点或回跳，也不会死循环或产生 `NaN`。
 * - 返回值只含几何与默认状态，可复用于快照改答或聚焦高亮而不重新布局。
 */
export function buildFlowGraphLayout(
  flow: FlowDefinition,
  questions: readonly Question[],
  options: FlowGraphLayoutOptions = {},
): FlowGraphLayout {
  const direction: FlowGraphDirection = options.direction ?? 'LR'
  if (!flow.nodes.length) {
    return {
      width: 320,
      height: 160,
      layers: 0,
      direction,
      nodes: [],
      edges: [],
    }
  }

  const nodeIndex = new Map<string, number>()
  flow.nodes.forEach((node, index) => nodeIndex.set(node.id, index))
  const questionIndexMap = new Map<string, number>()
  questions.forEach((question, index) => questionIndexMap.set(question.id, index))

  const allEdges = extractEdges(flow, nodeIndex)
  const forwardEdges = allEdges.filter((edge) => !edge.isBackward)
  const layerMap = assignLayers(flow.nodes, forwardEdges)
  const { layers, edgeChain } = orderLayersWithDummies(
    flow.nodes,
    nodeIndex,
    layerMap,
    forwardEdges,
  )

  const nodeW = direction === 'LR' ? NODE_WIDTH_LR : NODE_WIDTH_TB
  const nodeH = direction === 'LR' ? NODE_HEIGHT_LR : NODE_HEIGHT_TB
  const layerGap = direction === 'LR' ? LAYER_GAP_LR : LAYER_GAP_TB
  const crossGap = direction === 'LR' ? CROSS_GAP_LR : CROSS_GAP_TB
  const nodePrimary = direction === 'LR' ? nodeW : nodeH
  const nodeCross = direction === 'LR' ? nodeH : nodeW

  // 计算每层在副轴上的总跨度，用于居中对齐各层节点与航点。
  const layerSpans = layers.map((layer) => {
    if (!layer.length) return 0
    let total = 0
    layer.forEach((item, index) => {
      if (index > 0) total += crossGap
      total += item.isDummy ? DUMMY_CROSS_SIZE : nodeCross
    })
    return total
  })
  const maxSpan = Math.max(...layerSpans, nodeCross)

  const nodeBox = new Map<
    string,
    { x: number; y: number; width: number; height: number; layer: number; order: number }
  >()
  const dummyLane = new Map<string, { layer: number; cross: number }>()

  layers.forEach((layer, layerIdx) => {
    const primaryStart =
      (direction === 'LR' ? PADDING_X : PADDING_Y) + layerIdx * (nodePrimary + layerGap)
    const span = layerSpans[layerIdx] ?? 0
    let cursor = (direction === 'LR' ? PADDING_Y : PADDING_X) + (maxSpan - span) / 2

    layer.forEach((item, order) => {
      const slotCross = item.isDummy ? DUMMY_CROSS_SIZE : nodeCross
      if (item.isDummy) {
        dummyLane.set(item.key, {
          layer: layerIdx,
          cross: roundCoord(cursor + slotCross / 2),
        })
      } else if (item.nodeId) {
        const box =
          direction === 'LR'
            ? {
                x: roundCoord(primaryStart),
                y: roundCoord(cursor),
                width: nodeW,
                height: nodeH,
                layer: layerIdx,
                order,
              }
            : {
                x: roundCoord(cursor),
                y: roundCoord(primaryStart),
                width: nodeW,
                height: nodeH,
                layer: layerIdx,
                order,
              }
        nodeBox.set(item.nodeId, box)
      }
      cursor += slotCross + crossGap
    })
  })

  const layoutNodes: FlowGraphNode[] = flow.nodes.map((node, index) => {
    const box = nodeBox.get(node.id)!
    const described = describeNode(node, index, questions, questionIndexMap)
    return {
      id: node.id,
      index: index + 1,
      type: node.type,
      outcome: described.outcome,
      isEntry: flow.entry === node.id,
      title: described.title,
      subtitle: described.subtitle,
      questionBadges: described.questionBadges,
      alias: options.aliases?.[node.id],
      layer: box.layer,
      order: box.order,
      x: box.x,
      y: box.y,
      width: box.width,
      height: box.height,
      status: 'default',
      active: false,
    }
  })

  // 按起点聚合出边，为多出口节点分配平滑分散的出端口，避免分叉线在出口叠成一根。
  const outgoingByNode = new Map<string, RawEdge[]>()
  for (const edge of allEdges) {
    const list = outgoingByNode.get(edge.from)
    if (list) list.push(edge)
    else outgoingByNode.set(edge.from, [edge])
  }

  const primaryTotal =
    (direction === 'LR' ? PADDING_X * 2 : PADDING_Y * 2) +
    layers.length * nodePrimary +
    Math.max(0, layers.length - 1) * layerGap
  const crossTotal = (direction === 'LR' ? PADDING_Y * 2 : PADDING_X * 2) + maxSpan
  const graphWidth = roundCoord(direction === 'LR' ? primaryTotal : crossTotal)
  const graphHeight = roundCoord(direction === 'LR' ? crossTotal : primaryTotal)

  const layoutEdges: FlowGraphEdge[] = allEdges.map((edge) => {
    const fromBox = nodeBox.get(edge.from)!
    const toBox = nodeBox.get(edge.to)!
    const siblings = outgoingByNode.get(edge.from) ?? [edge]
    const siblingIndex = Math.max(0, siblings.indexOf(edge))
    const portRatio =
      siblings.length <= 1 ? 0.5 : 0.28 + (0.44 * siblingIndex) / (siblings.length - 1)

    if (edge.isBackward) {
      // 草稿编辑中暂存的非法回跳/自环边：从节点外侧弧形绕回，保证不崩溃并直观标红。
      const start: FlowGraphPoint =
        direction === 'LR'
          ? { x: roundCoord(fromBox.x + fromBox.width / 2), y: roundCoord(fromBox.y) }
          : {
              x: roundCoord(fromBox.x + fromBox.width),
              y: roundCoord(fromBox.y + fromBox.height / 2),
            }
      const end: FlowGraphPoint =
        direction === 'LR'
          ? { x: roundCoord(toBox.x + toBox.width / 2), y: roundCoord(toBox.y) }
          : { x: roundCoord(toBox.x + toBox.width), y: roundCoord(toBox.y + toBox.height / 2) }
      const arch = 28
      const c1: FlowGraphPoint =
        direction === 'LR'
          ? { x: start.x, y: roundCoord(Math.min(start.y, end.y) - arch) }
          : { x: roundCoord(Math.max(start.x, end.x) + arch), y: start.y }
      const c2: FlowGraphPoint =
        direction === 'LR'
          ? { x: end.x, y: roundCoord(Math.min(start.y, end.y) - arch) }
          : { x: roundCoord(Math.max(start.x, end.x) + arch), y: end.y }
      const mid = evalCubic(start, c1, c2, end, 0.5)
      return {
        id: edge.id,
        from: edge.from,
        to: edge.to,
        kind: edge.kind,
        label: edge.label || '非法回跳',
        branchIndex: edge.branchIndex,
        exitIndex: edge.exitIndex,
        d: `M ${start.x} ${start.y} C ${c1.x} ${c1.y}, ${c2.x} ${c2.y}, ${end.x} ${end.y}`,
        lx: mid.x,
        ly: mid.y,
        points: [start, end],
        dummyCount: 0,
        isBackward: true,
        status: 'default',
      }
    }

    const start: FlowGraphPoint =
      direction === 'LR'
        ? {
            x: roundCoord(fromBox.x + fromBox.width),
            y: roundCoord(fromBox.y + fromBox.height * portRatio),
          }
        : {
            x: roundCoord(fromBox.x + fromBox.width * portRatio),
            y: roundCoord(fromBox.y + fromBox.height),
          }
    const end: FlowGraphPoint =
      direction === 'LR'
        ? {
            x: roundCoord(toBox.x),
            y: roundCoord(toBox.y + toBox.height / 2),
          }
        : {
            x: roundCoord(toBox.x + toBox.width / 2),
            y: roundCoord(toBox.y),
          }

    const chain = edgeChain.get(edge.id) ?? [edge.from, edge.to]
    const middlePoints: FlowGraphPoint[] = []
    for (let i = 1; i < chain.length - 1; i++) {
      const lane = dummyLane.get(chain[i]!)
      if (!lane) continue
      const primaryStart =
        (direction === 'LR' ? PADDING_X : PADDING_Y) + lane.layer * (nodePrimary + layerGap)
      const gapOffset = layerGap * WAYPOINT_GAP_RATIO
      const entryPrimary = roundCoord(primaryStart - gapOffset)
      const exitPrimary = roundCoord(primaryStart + nodePrimary + gapOffset)
      if (direction === 'LR') {
        middlePoints.push({ x: entryPrimary, y: lane.cross })
        middlePoints.push({ x: exitPrimary, y: lane.cross })
      } else {
        middlePoints.push({ x: lane.cross, y: entryPrimary })
        middlePoints.push({ x: lane.cross, y: exitPrimary })
      }
    }
    const points = [start, ...middlePoints, end]
    const { d, lx, ly } = buildBezierPath(points, direction, siblings.length > 1)
    return {
      id: edge.id,
      from: edge.from,
      to: edge.to,
      kind: edge.kind,
      label: edge.label,
      branchIndex: edge.branchIndex,
      exitIndex: edge.exitIndex,
      d,
      lx,
      ly,
      points,
      dummyCount: middlePoints.length,
      isBackward: false,
      status: 'default',
    }
  })

  return {
    width: graphWidth,
    height: graphHeight,
    layers: layers.length,
    direction,
    nodes: layoutNodes,
    edges: layoutEdges,
  }
}

/**
 * 在静态布局上叠加错误、快照与聚焦状态，不改变节点坐标、层序或边路径。
 */
export function applyFlowGraphStatus(
  layout: FlowGraphLayout,
  options: FlowGraphStateOptions = {},
): FlowGraphLayout {
  const errorNodeIds = toSet(options.errorNodeIds)
  const { nodeStatus, edgeStatus } = deriveStatuses(layout, errorNodeIds, options.snapshot)
  return {
    ...layout,
    nodes: layout.nodes.map((node) => ({
      ...node,
      status: nodeStatus.get(node.id) ?? 'default',
      active: options.activeNodeId === node.id,
    })),
    edges: layout.edges.map((edge) => ({
      ...edge,
      status: edgeStatus.get(edge.id) ?? 'default',
    })),
  }
}

/**
 * 构建分层 DAG 跳题流程图布局（静态几何 + 动态状态）。
 */
export function buildFlowGraph(
  flow: FlowDefinition,
  questions: readonly Question[],
  options: FlowGraphOptions = {},
): FlowGraphLayout {
  return applyFlowGraphStatus(buildFlowGraphLayout(flow, questions, options), options)
}
