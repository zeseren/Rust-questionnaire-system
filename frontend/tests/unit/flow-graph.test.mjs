//! 分层 DAG 布局引擎单元测试：锁定菱形合流、多路甄别、跨层长边绕障与状态着色不变量。
import assert from 'node:assert/strict'
import test from 'node:test'
import { buildFlowGraph } from '../../src/flow-graph.ts'
import { FlowInputs } from '../../src/flow-inputs.ts'
import { readFlowDocument } from '../helpers/fixtures.mjs'

/** 校验真实节点包围盒两两严格分离，且坐标全为有限数。 */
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

/** 校验航点坐标严格落在中间层真实节点包围盒之外（不穿模）。 */
function assertWaypointsAvoidNodes(layout) {
  for (const edge of layout.edges) {
    assert.ok(edge.d.startsWith('M '), '边路径必须以 M 开头')
    assert.ok(edge.d.includes(' C '), '边路径必须包含三次贝塞尔指令 C')
    assert.ok(Number.isFinite(edge.lx) && Number.isFinite(edge.ly), '标签锚点必须为有限数')
    // 跳过首尾端点，检查所有虚拟航点不落入任何真实节点内部。
    for (const point of edge.points.slice(1, -1)) {
      for (const node of layout.nodes) {
        const inside =
          point.x > node.x &&
          point.x < node.x + node.width &&
          point.y > node.y &&
          point.y < node.y + node.height
        assert.ok(
          !inside,
          `长边 ${edge.id} 的虚拟航点 (${point.x}, ${point.y}) 不得穿透节点 ${node.id}`,
        )
      }
    }
  }
}

// 菱形合流拓扑保持最长路径分层、确定性坐标且节点不重叠
test('diamond merge layout preserves longest-path layering and deterministic non-overlapping geometry', () => {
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

  const layout = buildFlowGraph(flow, questions, { direction: 'LR' })
  assertNoNodeOverlap(layout)
  assertWaypointsAvoidNodes(layout)

  const byId = new Map(layout.nodes.map((node) => [node.id, node]))
  // b1(layer 1) -> n2(2) -> n3(3) -> end_complete(4)，因此 b1 -> end_complete 跨 3 层需要 2 个虚拟航点。
  assert.equal(byId.get('b1').layer, 1)
  assert.equal(byId.get('n2').layer, 2)
  assert.equal(byId.get('n3').layer, 3)
  assert.equal(byId.get('end_complete').layer, 4)
  assert.equal(byId.get('end_screen').outcome, 'screen_out')
  assert.equal(byId.get('end_complete').outcome, 'complete')

  const longEdge = layout.edges.find((edge) => edge.from === 'b1' && edge.to === 'end_complete')
  assert.ok(longEdge, '必须存在从分支直达完成终点的长边')
  assert.equal(longEdge.kind, 'else')
  assert.equal(longEdge.dummyCount, 2, '跨越 2 个中间层必须插入 2 个虚拟航点')
  assert.equal(longEdge.points.length, 4)
})

// 结合 FlowSnapshot 与 errorNodeIds 推导六态着色（已走 / 当前 / 预测 / 跳过 / 未决 / 错误）
test('snapshot and errorNodeIds derive visited, current, predicted, skipped, default, and error states', () => {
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

// 草稿存在临时非法回跳边时布局不崩溃并标记错误边
test('draft with temporary backward edge lays out safely and marks the edge as error', () => {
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
