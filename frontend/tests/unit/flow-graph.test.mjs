//! 分层 DAG 布局引擎单元测试：锁定菱形合流、多路甄别、跨层长边绕障与状态着色不变量。
import assert from 'node:assert/strict'
import test from 'node:test'
import { applyFlowGraphStatus, buildFlowGraph, buildFlowGraphLayout } from '../../src/flow-graph.ts'
import { FlowInputs } from '../../src/flow-inputs.ts'
import { readFlowDocument } from '../helpers/fixtures.mjs'

/**
 * @typedef {import('../../src/flow-graph.ts').FlowGraphLayout} FlowGraphLayout
 * @typedef {import('../../src/flow-graph.ts').FlowGraphPoint} FlowGraphPoint
 * @typedef {import('../../src/types.ts').FlowDefinition} FlowDefinition
 * @typedef {import('../../src/types.ts').FlowSnapshot} FlowSnapshot
 * @typedef {import('../../src/types.ts').Question} Question
 * @typedef {import('../../src/types.ts').SurveyDocument} SurveyDocument
 */

/**
 * 校验真实节点包围盒两两严格分离，且坐标全为有限数。
 * @param {FlowGraphLayout} layout
 */
function assertNoNodeOverlap(layout) {
  assert.ok(Number.isFinite(layout.width) && layout.width > 0)
  assert.ok(Number.isFinite(layout.height) && layout.height > 0)
  for (let i = 0; i < layout.nodes.length; i++) {
    const a = layout.nodes[i]
    for (const value of [a.x, a.y, a.width, a.height]) {
      assert.ok(Number.isFinite(value), `节点 ${a.id} 坐标必须为有限数`)
    }
    for (let j = i + 1; j < layout.nodes.length; j++) {
      const b = layout.nodes[j]
      const separated =
        a.x + a.width <= b.x ||
        b.x + b.width <= a.x ||
        a.y + a.height <= b.y ||
        b.y + b.height <= a.y
      assert.ok(separated, `节点 ${a.id} 与 ${b.id} 包围盒不得重叠`)
    }
  }
}

/**
 * 采样 SVG 路径中每段三次贝塞尔曲线的内部点，端点落在节点边界上故跳过。
 * @param {string} d
 * @returns {FlowGraphPoint[]}
 */
function samplePathPoints(d) {
  const numbers = (d.match(/-?\d+(?:\.\d+)?/g) ?? []).map(Number)
  assert.ok(numbers.length >= 8, '边路径至少包含一段三次贝塞尔曲线')
  /** @type {FlowGraphPoint[]} */
  const samples = []
  let startX = numbers[0] ?? 0
  let startY = numbers[1] ?? 0
  for (let i = 2; i + 5 < numbers.length; i += 6) {
    const c1x = numbers[i] ?? 0
    const c1y = numbers[i + 1] ?? 0
    const c2x = numbers[i + 2] ?? 0
    const c2y = numbers[i + 3] ?? 0
    const endX = numbers[i + 4] ?? 0
    const endY = numbers[i + 5] ?? 0
    for (let step = 1; step < 48; step++) {
      const t = step / 48
      const mt = 1 - t
      samples.push({
        x: mt ** 3 * startX + 3 * mt ** 2 * t * c1x + 3 * mt * t ** 2 * c2x + t ** 3 * endX,
        y: mt ** 3 * startY + 3 * mt ** 2 * t * c1y + 3 * mt * t ** 2 * c2y + t ** 3 * endY,
      })
    }
    startX = endX
    startY = endY
  }
  return samples
}

/**
 * 校验虚拟航点与贝塞尔曲线采样点均不穿透真实节点内部。
 * @param {FlowGraphLayout} layout
 */
function assertWaypointsAvoidNodes(layout) {
  for (const edge of layout.edges) {
    assert.ok(edge.d.startsWith('M '), '边路径必须以 M 开头')
    assert.ok(edge.d.includes(' C '), '边路径必须包含三次贝塞尔指令 C')
    assert.ok(Number.isFinite(edge.lx) && Number.isFinite(edge.ly), '标签锚点必须为有限数')
    const points = [...edge.points.slice(1, -1), ...samplePathPoints(edge.d)]
    for (const point of points) {
      for (const node of layout.nodes) {
        const inside =
          point.x > node.x &&
          point.x < node.x + node.width &&
          point.y > node.y &&
          point.y < node.y + node.height
        assert.ok(
          !inside,
          `长边 ${edge.id} 的路径点 (${point.x}, ${point.y}) 不得穿透节点 ${node.id}`,
        )
      }
    }
  }
}

/**
 * 构造最小完整快照夹具，供不依赖 WASM 的状态着色用例使用。
 * @param {Partial<FlowSnapshot>} [overrides]
 * @returns {FlowSnapshot}
 */
function snapshotFixture(overrides = {}) {
  return {
    current_node: '',
    outcome: null,
    end_message: null,
    history: [],
    path: [],
    visible: [],
    required: [],
    answers: {},
    errors: {},
    error_messages: {},
    route_error: null,
    cleared: [],
    rendered_titles: {},
    rendered_descriptions: {},
    rendered_end_message: null,
    branch_exits: {},
    ...overrides,
  }
}

/**
 * 按起点与出口下标查找分支边。
 * @param {FlowGraphLayout} layout
 * @param {string} from
 * @param {number} exitIndex
 */
function edgeByExit(layout, from, exitIndex) {
  return layout.edges.find((edge) => edge.from === from && edge.exitIndex === exitIndex)
}

/**
 * 抽取布局几何，用于断言动态状态叠加不改变坐标与边路径。
 * @param {FlowGraphLayout} layout
 */
function geometryOf(layout) {
  return {
    width: layout.width,
    height: layout.height,
    layers: layout.layers,
    direction: layout.direction,
    nodes: layout.nodes.map((node) => ({
      id: node.id,
      layer: node.layer,
      order: node.order,
      x: node.x,
      y: node.y,
      width: node.width,
      height: node.height,
    })),
    edges: layout.edges.map((edge) => ({
      id: edge.id,
      from: edge.from,
      to: edge.to,
      d: edge.d,
      lx: edge.lx,
      ly: edge.ly,
      points: edge.points,
      dummyCount: edge.dummyCount,
    })),
  }
}

// 菱形合流拓扑保持最长路径分层、确定性坐标且节点不重叠
test('diamond merge layout preserves longest-path layering and deterministic non-overlapping geometry', () => {
  /** @type {SurveyDocument} */
  const document = readFlowDocument('diamond')
  const layoutLR = buildFlowGraph(document.logic.flow, document.questions, { direction: 'LR' })
  const repeatLR = buildFlowGraph(document.logic.flow, document.questions, { direction: 'LR' })
  assert.deepEqual(layoutLR, repeatLR, '相同输入必须生成完全一致的确定性布局')
  assertNoNodeOverlap(layoutLR)
  assertWaypointsAvoidNodes(layoutLR)

  const byId = new Map(layoutLR.nodes.map((node) => [node.id, node]))
  const [entry, branch, leftPage, rightPage, mergePage, endNode] = document.logic.flow.nodes
  assert.equal(byId.get(entry.id).layer, 0)
  assert.equal(byId.get(entry.id).isEntry, true)
  assert.equal(byId.get(branch.id).layer, 1)
  assert.equal(byId.get(leftPage.id).layer, 2)
  assert.equal(byId.get(rightPage.id).layer, 2)
  assert.equal(byId.get(mergePage.id).layer, 3)
  assert.equal(byId.get(endNode.id).layer, 4)

  // LR 模式下每条前向边的终点 x 严格大于起点 x。
  for (const edge of layoutLR.edges) {
    assert.equal(edge.isBackward, false)
    assert.ok(byId.get(edge.to).x > byId.get(edge.from).x)
  }

  // 分支边保留 when / else 语义与标签。
  const branchEdges = layoutLR.edges.filter((edge) => edge.from === branch.id)
  assert.deepEqual(
    branchEdges.map((edge) => ({ kind: edge.kind, label: edge.label })),
    [
      { kind: 'when', label: '条件 1' },
      { kind: 'else', label: '否则' },
    ],
  )

  // TB 模式下层级沿 y 轴严格递增。
  const layoutTB = buildFlowGraph(document.logic.flow, document.questions, { direction: 'TB' })
  assertNoNodeOverlap(layoutTB)
  const byIdTB = new Map(layoutTB.nodes.map((node) => [node.id, node]))
  assert.ok(byIdTB.get(branch.id).y > byIdTB.get(entry.id).y)
  assert.ok(byIdTB.get(mergePage.id).y > byIdTB.get(leftPage.id).y)
})

// 多路甄别与跨多层长边插入虚拟航点绕障，不穿透中间层节点
test('multi-way screening and long multi-layer edges insert dummy waypoints avoiding intermediate nodes', () => {
  /** @type {Question[]} */
  const questions = [
    {
      id: '00000000-0000-4000-8000-000000000001',
      title: '身份甄别',
      required: true,
      type: 'single_choice',
      options: [
        { id: '00000000-0000-4000-8000-000000000101', label: '本科生' },
        { id: '00000000-0000-4000-8000-000000000102', label: '研究生' },
        { id: '00000000-0000-4000-8000-000000000103', label: '校外访客' },
      ],
    },
    {
      id: '00000000-0000-4000-8000-000000000002',
      title: '课程满意度',
      required: true,
      type: 'text',
      max_length: 200,
    },
    {
      id: '00000000-0000-4000-8000-000000000003',
      title: '改进建议',
      required: false,
      type: 'text',
      max_length: 200,
    },
  ]
  /** @type {FlowDefinition} */
  const flow = {
    entry: 'n1',
    nodes: [
      { type: 'page', id: 'n1', question_ids: [questions[0].id], next: 'b1' },
      {
        type: 'branch',
        id: 'b1',
        branches: [
          { when: { op: 'boolean', value: true }, target: 'n2' },
          { when: { op: 'boolean', value: true }, target: 'end_screen' },
        ],
        otherwise: 'end_complete',
      },
      { type: 'page', id: 'n2', question_ids: [questions[1].id], next: 'n3' },
      { type: 'page', id: 'n3', question_ids: [questions[2].id], next: 'end_complete' },
      { type: 'end', id: 'end_screen', outcome: 'screen_out', message: '仅限在校生参与' },
      { type: 'end', id: 'end_complete', outcome: 'complete' },
    ],
  }

  const layoutLR = buildFlowGraph(flow, questions, { direction: 'LR' })
  assertNoNodeOverlap(layoutLR)
  assertWaypointsAvoidNodes(layoutLR)

  const byId = new Map(layoutLR.nodes.map((node) => [node.id, node]))
  // b1(layer 1) -> n2(2) -> n3(3) -> end_complete(4)：跨 2 个中间层，每个中间层在层间空隙分别设置进出航点。
  assert.equal(byId.get('b1').layer, 1)
  assert.equal(byId.get('n2').layer, 2)
  assert.equal(byId.get('n3').layer, 3)
  assert.equal(byId.get('end_complete').layer, 4)
  assert.equal(byId.get('end_screen').outcome, 'screen_out')
  assert.equal(byId.get('end_complete').outcome, 'complete')

  const longEdge = layoutLR.edges.find((edge) => edge.from === 'b1' && edge.to === 'end_complete')
  assert.ok(longEdge, '必须存在从分支直达完成终点的长边')
  assert.equal(longEdge.kind, 'else')
  assert.equal(longEdge.dummyCount, 4, '跨越 2 个中间层必须各设置进出两个航点')
  assert.equal(longEdge.points.length, 6)

  // 同时验证 TB 方向的长边绕障与虚拟航点数量。
  const layoutTB = buildFlowGraph(flow, questions, { direction: 'TB' })
  assertNoNodeOverlap(layoutTB)
  assertWaypointsAvoidNodes(layoutTB)
  const longEdgeTB = layoutTB.edges.find((edge) => edge.from === 'b1' && edge.to === 'end_complete')
  assert.ok(longEdgeTB, 'TB 模式下也必须存在从分支直达完成终点的长边')
  assert.equal(longEdgeTB.dummyCount, 4)
  assert.equal(longEdgeTB.points.length, 6)
})

// 中间层存在多个真实节点时，旧单点航点会让长边贝塞尔曲线穿过节点，LR/TB 均不得穿模
test('long multi-layer edge curves avoid nodes squeezed into intermediate layers in LR and TB', () => {
  /** @type {FlowDefinition} */
  const flow = {
    entry: 'p0',
    nodes: [
      { type: 'page', id: 'p0', question_ids: [], next: 'b1' },
      {
        type: 'branch',
        id: 'b1',
        branches: [
          { when: { op: 'boolean', value: true }, target: 'nA' },
          { when: { op: 'boolean', value: true }, target: 'nB' },
        ],
        otherwise: 'end',
      },
      { type: 'page', id: 'nA', question_ids: [], next: 'nA2' },
      { type: 'page', id: 'nB', question_ids: [], next: 'nB2' },
      { type: 'page', id: 'nA2', question_ids: [], next: 'end' },
      { type: 'page', id: 'nB2', question_ids: [], next: 'end' },
      { type: 'end', id: 'end', outcome: 'complete' },
    ],
  }

  const layoutLR = buildFlowGraph(flow, [], { direction: 'LR' })
  assertNoNodeOverlap(layoutLR)
  assertWaypointsAvoidNodes(layoutLR)
  const longEdgeLR = layoutLR.edges.find((edge) => edge.from === 'b1' && edge.to === 'end')
  assert.ok(longEdgeLR, 'LR 模式下必须存在跨中间层的长边')
  assert.equal(longEdgeLR.dummyCount, 4)

  const layoutTB = buildFlowGraph(flow, [], { direction: 'TB' })
  assertNoNodeOverlap(layoutTB)
  assertWaypointsAvoidNodes(layoutTB)
  const longEdgeTB = layoutTB.edges.find((edge) => edge.from === 'b1' && edge.to === 'end')
  assert.ok(longEdgeTB, 'TB 模式下必须存在跨中间层的长边')
  assert.equal(longEdgeTB.dummyCount, 4)
})

// 结合 FlowSnapshot 与 errorNodeIds 推导六态着色（已走 / 当前 / 预测 / 跳过 / 未决 / 错误）
test('snapshot and errorNodeIds derive visited, current, predicted, skipped, default, and error states', () => {
  /** @type {SurveyDocument} */
  const document = readFlowDocument('diamond')
  const [entry, branch, leftPage, rightPage, mergePage, endNode] = document.logic.flow.nodes
  const [q1, q2, , q4] = document.questions

  // 1. 静态错误节点优先标红，非错误节点为 default。
  const staticErr = buildFlowGraph(document.logic.flow, document.questions, {
    errorNodeIds: new Set([branch.id]),
    activeNodeId: leftPage.id,
  })
  const staticMap = new Map(staticErr.nodes.map((node) => [node.id, node]))
  assert.equal(staticMap.get(branch.id).status, 'error')
  assert.equal(staticMap.get(entry.id).status, 'default')
  assert.equal(staticMap.get(leftPage.id).active, true)
  for (const edge of staticErr.edges.filter((item) => item.from === branch.id)) {
    assert.equal(edge.status, 'error')
  }

  // 2. 初始未答状态：入口为 current，分支在未决前沿为 predicted，下游双分支保持 default 而非 skipped。
  const form = new FlowInputs(document)
  const initialLayout = buildFlowGraph(document.logic.flow, document.questions, {
    snapshot: form.snapshot(),
  })
  const initialStatus = new Map(initialLayout.nodes.map((node) => [node.id, node.status]))
  assert.equal(initialStatus.get(entry.id), 'current')
  assert.equal(initialStatus.get(branch.id), 'predicted')
  assert.equal(initialStatus.get(leftPage.id), 'default')
  assert.equal(initialStatus.get(rightPage.id), 'default')

  // 3. 在入口页作答选中左分支：当前页仍为 current，左路径为 predicted，右分支标为 skipped。
  form.change(q1.id, q1.options[0].id)
  assert.equal(form.snapshot().branch_exits[branch.id], 0, '快照必须记录实际命中的分支出口下标')
  const answeredLayout = buildFlowGraph(document.logic.flow, document.questions, {
    snapshot: form.snapshot(),
  })
  const answeredStatus = new Map(answeredLayout.nodes.map((node) => [node.id, node.status]))
  assert.equal(answeredStatus.get(entry.id), 'current')
  assert.equal(answeredStatus.get(branch.id), 'predicted')
  assert.equal(answeredStatus.get(leftPage.id), 'predicted')
  assert.equal(answeredStatus.get(mergePage.id), 'predicted')
  assert.equal(answeredStatus.get(endNode.id), 'predicted')
  assert.equal(answeredStatus.get(rightPage.id), 'skipped')

  // 4. 点击下一步进入左分支页：入口与分支变为 visited，左页为 current，合流与终点为 predicted，右页与右出边为 skipped。
  form.next()
  const steppedLayout = buildFlowGraph(document.logic.flow, document.questions, {
    snapshot: form.snapshot(),
  })
  const steppedNodes = new Map(steppedLayout.nodes.map((node) => [node.id, node.status]))
  assert.equal(steppedNodes.get(entry.id), 'visited')
  assert.equal(steppedNodes.get(branch.id), 'visited')
  assert.equal(steppedNodes.get(leftPage.id), 'current')
  assert.equal(steppedNodes.get(mergePage.id), 'predicted')
  assert.equal(steppedNodes.get(endNode.id), 'predicted')
  assert.equal(steppedNodes.get(rightPage.id), 'skipped')

  const edgeByPair = new Map(steppedLayout.edges.map((edge) => [`${edge.from}->${edge.to}`, edge]))
  assert.equal(edgeByPair.get(`${entry.id}->${branch.id}`).status, 'visited')
  assert.equal(edgeByPair.get(`${branch.id}->${leftPage.id}`).status, 'visited')
  assert.equal(edgeByPair.get(`${leftPage.id}->${mergePage.id}`).status, 'predicted')
  assert.equal(edgeByPair.get(`${branch.id}->${rightPage.id}`).status, 'skipped')
  assert.equal(edgeByPair.get(`${rightPage.id}->${mergePage.id}`).status, 'skipped')

  // 5. 推进到终点页后，历史路径全为 visited，终点为 current。
  form.change(q2.id, '42')
  form.next()
  form.change(q4.id, '合流回答')
  form.next()
  const endLayout = buildFlowGraph(document.logic.flow, document.questions, {
    snapshot: form.snapshot(),
  })
  const endNodes = new Map(endLayout.nodes.map((node) => [node.id, node.status]))
  assert.equal(endNodes.get(leftPage.id), 'visited')
  assert.equal(endNodes.get(mergePage.id), 'visited')
  assert.equal(endNodes.get(endNode.id), 'current')
  assert.equal(endNodes.get(rightPage.id), 'skipped')
})

// 同目标多出口只按 branch_exits 的实际出口索引着色，避免同起终点边串色
test('branch exits distinguish multiple edges targeting the same node', () => {
  /** @type {FlowDefinition} */
  const flow = {
    entry: 'p0',
    nodes: [
      { type: 'page', id: 'p0', question_ids: [], next: 'b1' },
      {
        type: 'branch',
        id: 'b1',
        branches: [
          { when: { op: 'boolean', value: true }, target: 'p1' },
          { when: { op: 'boolean', value: true }, target: 'p1' },
        ],
        otherwise: 'p2',
      },
      { type: 'page', id: 'p1', question_ids: [], next: 'end' },
      { type: 'page', id: 'p2', question_ids: [], next: 'end' },
      { type: 'end', id: 'end', outcome: 'complete' },
    ],
  }

  const selectedSecond = buildFlowGraph(flow, [], {
    snapshot: snapshotFixture({
      current_node: 'p0',
      history: ['p0'],
      path: ['p0', 'p1', 'end'],
      branch_exits: { b1: 1 },
    }),
  })
  const nodes = new Map(selectedSecond.nodes.map((node) => [node.id, node]))
  assert.equal(nodes.get('p0')?.status, 'current')
  assert.equal(nodes.get('b1')?.status, 'predicted')
  assert.equal(nodes.get('p1')?.status, 'predicted')
  assert.equal(nodes.get('p2')?.status, 'skipped')
  assert.equal(nodes.get('end')?.status, 'predicted')
  assert.equal(edgeByExit(selectedSecond, 'b1', 0)?.status, 'skipped')
  assert.equal(edgeByExit(selectedSecond, 'b1', 1)?.status, 'predicted')
  assert.equal(edgeByExit(selectedSecond, 'b1', 2)?.status, 'skipped')

  const selectedOtherwise = buildFlowGraph(flow, [], {
    snapshot: snapshotFixture({
      current_node: 'p2',
      history: ['p0', 'p2'],
      path: ['p0', 'p2', 'end'],
      branch_exits: { b1: 2 },
    }),
  })
  const otherwiseNodes = new Map(selectedOtherwise.nodes.map((node) => [node.id, node]))
  assert.equal(otherwiseNodes.get('p0')?.status, 'visited')
  assert.equal(otherwiseNodes.get('b1')?.status, 'visited')
  assert.equal(otherwiseNodes.get('p2')?.status, 'current')
  assert.equal(otherwiseNodes.get('p1')?.status, 'skipped')
  assert.equal(otherwiseNodes.get('end')?.status, 'predicted')
  assert.equal(edgeByExit(selectedOtherwise, 'b1', 0)?.status, 'skipped')
  assert.equal(edgeByExit(selectedOtherwise, 'b1', 1)?.status, 'skipped')
  assert.equal(edgeByExit(selectedOtherwise, 'b1', 2)?.status, 'visited')
})

// 分支链与合流路径按当前页区分已走/预测，合流后沿预测路径继续着色
test('branch chains and merge paths color exits by current page and predicted route', () => {
  /** @type {FlowDefinition} */
  const flow = {
    entry: 'p0',
    nodes: [
      { type: 'page', id: 'p0', question_ids: [], next: 'b1' },
      {
        type: 'branch',
        id: 'b1',
        branches: [
          { when: { op: 'boolean', value: true }, target: 'pA' },
          { when: { op: 'boolean', value: true }, target: 'b2' },
        ],
        otherwise: 'pB',
      },
      {
        type: 'branch',
        id: 'b2',
        branches: [{ when: { op: 'boolean', value: true }, target: 'merge' }],
        otherwise: 'pB',
      },
      { type: 'page', id: 'pA', question_ids: [], next: 'merge' },
      { type: 'page', id: 'pB', question_ids: [], next: 'merge' },
      { type: 'page', id: 'merge', question_ids: [], next: 'end' },
      { type: 'end', id: 'end', outcome: 'complete' },
    ],
  }

  const predicted = buildFlowGraph(flow, [], {
    snapshot: snapshotFixture({
      current_node: 'p0',
      history: ['p0'],
      path: ['p0', 'merge', 'end'],
      branch_exits: { b1: 1, b2: 0 },
    }),
  })
  const predictedNodes = new Map(predicted.nodes.map((node) => [node.id, node]))
  assert.equal(predictedNodes.get('p0')?.status, 'current')
  assert.equal(predictedNodes.get('b1')?.status, 'predicted')
  assert.equal(predictedNodes.get('b2')?.status, 'predicted')
  assert.equal(predictedNodes.get('merge')?.status, 'predicted')
  assert.equal(predictedNodes.get('end')?.status, 'predicted')
  assert.equal(predictedNodes.get('pA')?.status, 'skipped')
  assert.equal(predictedNodes.get('pB')?.status, 'skipped')
  assert.equal(edgeByExit(predicted, 'b1', 0)?.status, 'skipped')
  assert.equal(edgeByExit(predicted, 'b1', 1)?.status, 'predicted')
  assert.equal(edgeByExit(predicted, 'b1', 2)?.status, 'skipped')
  assert.equal(edgeByExit(predicted, 'b2', 0)?.status, 'predicted')
  assert.equal(edgeByExit(predicted, 'b2', 1)?.status, 'skipped')
  const mergeOut = predicted.edges.find((edge) => edge.from === 'merge' && edge.to === 'end')
  assert.equal(mergeOut?.status, 'predicted')

  const stepped = buildFlowGraph(flow, [], {
    snapshot: snapshotFixture({
      current_node: 'merge',
      history: ['p0', 'merge'],
      path: ['p0', 'merge', 'end'],
      branch_exits: { b1: 1, b2: 0 },
    }),
  })
  const steppedNodes = new Map(stepped.nodes.map((node) => [node.id, node]))
  assert.equal(steppedNodes.get('p0')?.status, 'visited')
  assert.equal(steppedNodes.get('b1')?.status, 'visited')
  assert.equal(steppedNodes.get('b2')?.status, 'visited')
  assert.equal(steppedNodes.get('merge')?.status, 'current')
  assert.equal(steppedNodes.get('end')?.status, 'predicted')
  assert.equal(steppedNodes.get('pA')?.status, 'skipped')
  assert.equal(steppedNodes.get('pB')?.status, 'skipped')
  assert.equal(edgeByExit(stepped, 'b1', 0)?.status, 'skipped')
  assert.equal(edgeByExit(stepped, 'b1', 1)?.status, 'visited')
  assert.equal(edgeByExit(stepped, 'b1', 2)?.status, 'skipped')
  assert.equal(edgeByExit(stepped, 'b2', 0)?.status, 'visited')
  assert.equal(edgeByExit(stepped, 'b2', 1)?.status, 'skipped')
  const steppedMergeOut = stepped.edges.find((edge) => edge.from === 'merge' && edge.to === 'end')
  assert.equal(steppedMergeOut?.status, 'predicted')
})

// 静态布局与动态状态分离：改答或聚焦只叠加状态，不改变坐标与边路径
test('static layout geometry remains stable when snapshot and focus state change', () => {
  /** @type {SurveyDocument} */
  const document = readFlowDocument('diamond')
  const [entry, branch, leftPage, , mergePage, endNode] = document.logic.flow.nodes
  const staticLayout = buildFlowGraphLayout(document.logic.flow, document.questions, {
    direction: 'LR',
  })
  const applied = applyFlowGraphStatus(staticLayout, {
    snapshot: snapshotFixture({
      current_node: leftPage.id,
      history: [entry.id, leftPage.id],
      path: [entry.id, leftPage.id, mergePage.id, endNode.id],
      branch_exits: { [branch.id]: 0 },
    }),
    activeNodeId: leftPage.id,
  })
  assert.deepEqual(geometryOf(applied), geometryOf(staticLayout))
  assert.ok(
    staticLayout.nodes.every((node) => node.status === 'default' && !node.active),
    '静态布局不得被动态状态修改',
  )
  const appliedNodes = new Map(applied.nodes.map((node) => [node.id, node]))
  assert.equal(appliedNodes.get(leftPage.id)?.status, 'current')
  assert.equal(appliedNodes.get(leftPage.id)?.active, true)
})

// 草稿存在临时非法回跳边时布局不崩溃并标记错误边
test('draft with temporary backward edge lays out safely and marks the edge as error', () => {
  /** @type {FlowDefinition} */
  const flow = {
    entry: 'p1',
    nodes: [
      { type: 'page', id: 'p1', question_ids: [], next: 'p2' },
      { type: 'page', id: 'p2', question_ids: [], next: 'p1' },
    ],
  }
  const layout = buildFlowGraph(flow, [])
  assertNoNodeOverlap(layout)
  const backward = layout.edges.find((edge) => edge.from === 'p2' && edge.to === 'p1')
  assert.ok(backward)
  assert.equal(backward.isBackward, true)
  assert.equal(backward.status, 'error')
  assert.ok(backward.d.includes('C '))
})

// 两轮重心排序能重排同层节点顺序以消除边交叉
test('barycenter ordering reorders nodes within a layer to eliminate crossings', () => {
  // 拓扑声明顺序：b1 -> [pA, pB]；pA -> e2，pB -> e1（若不重排，e1/e2 与 pA/pB 之间交叉）
  /** @type {FlowDefinition} */
  const flow = {
    entry: 'p0',
    nodes: [
      { type: 'page', id: 'p0', question_ids: [], next: 'b1' },
      {
        type: 'branch',
        id: 'b1',
        branches: [{ when: { op: 'boolean', value: true }, target: 'pA' }],
        otherwise: 'pB',
      },
      { type: 'page', id: 'pA', question_ids: [], next: 'e2' },
      { type: 'page', id: 'pB', question_ids: [], next: 'e1' },
      { type: 'end', id: 'e1', outcome: 'complete' },
      { type: 'end', id: 'e2', outcome: 'screen_out' },
    ],
  }
  const layout = buildFlowGraph(flow, [], { direction: 'LR' })
  assertNoNodeOverlap(layout)
  const byId = new Map(layout.nodes.map((node) => [node.id, node]))
  // 重心排序后，同层 (pA, pB) 与 (e2, e1) 应当保持同侧垂直顺序，不再交叉。
  const pOrder = Math.sign(byId.get('pA').y - byId.get('pB').y)
  const eOrder = Math.sign(byId.get('e2').y - byId.get('e1').y)
  assert.equal(pOrder, eOrder, 'pA->e2 与 pB->e1 应在同侧对齐以消除交叉')
})
