//! 5 套大学校园经典规则模板：编译预检、DSL 往返、真实会话演练与配置身份唯一性。
import assert from 'node:assert/strict'
import test from 'node:test'
import { createSurveyTemplate, surveyTemplates } from '../../src/survey-templates.ts'
import {
  FlowSession,
  compileDocument,
  formatLogicText,
  parseLogicText,
} from '../../src/wasm/index.ts'

// 不选模板时生成不含规则的空文档
test('generates an empty document without logic when no template is selected', () => {
  const document = createSurveyTemplate(null)
  assert.deepEqual(document.questions, [])
  assert.equal(document.logic, undefined)
})

// 全部 5 套校园模板均满足发布必填要素、通过完整编译且 DSL 文本往返无损
test('all five campus templates compile cleanly and round-trip through logic text', () => {
  assert.deepEqual(
    surveyTemplates.map((item) => item.id),
    ['course_eval', 'event_signup', 'academic_research', 'psych_assessment', 'campus_logistics'],
  )
  for (const meta of surveyTemplates) {
    const document = createSurveyTemplate(meta.id)
    assert.ok(document.title.trim(), `${meta.id} 必须自带标题`)
    assert.ok(document.purpose.trim(), `${meta.id} 必须自带数据收集目的`)
    assert.ok(document.questions.length >= 3, `${meta.id} 应包含完整题组`)
    for (const q of document.questions) {
      assert.ok(q.title.trim(), `${meta.id} 每道题须有标题`)
      if ('options' in q) {
        assert.ok(q.options.length >= 2)
        for (const opt of q.options) assert.ok(opt.label.trim())
      }
      if (q.type === 'matrix_single') {
        assert.ok(q.rows.length >= 1)
        assert.ok(q.columns.length >= 2)
        for (const row of q.rows) assert.ok(row.label.trim())
        for (const col of q.columns) assert.ok(col.label.trim())
      }
    }
    compileDocument(document)
    const text = formatLogicText(document.logic, document.questions)
    const reparsed = parseLogicText(text, document.questions)
    assert.equal(
      formatLogicText(reparsed, document.questions),
      text,
      `${meta.id} DSL 格式化往返必须确定一致`,
    )
  }
})

// 课程教学质量评教：4×5 李克特矩阵算均分，低分动态展开必填建议并回显均分
test('course_eval computes matrix average, probes on low average, and pipes scores into thank_you', () => {
  const document = createSurveyTemplate('course_eval')
  const [matrix, advice, overall] = document.questions
  assert.equal(matrix.type, 'matrix_single')
  assert.equal(matrix.rows.length, 4)
  assert.equal(matrix.columns.length, 5)
  assert.equal(advice.required, false)

  // 未答矩阵时追问隐藏
  const empty = new FlowSession(document).snapshot()
  assert.ok(!empty.visible.includes(advice.id))

  // 低均分场景：(2 + 2 + 3 + 3) / 4 = 2.5 <= 3 -> 展开且必填
  const lowSession = new FlowSession(document)
  lowSession.dispatch({
    type: 'change',
    question_id: matrix.id,
    value: {
      [matrix.rows[0].id]: matrix.columns[1].id,
      [matrix.rows[1].id]: matrix.columns[1].id,
      [matrix.rows[2].id]: matrix.columns[2].id,
      [matrix.rows[3].id]: matrix.columns[2].id,
    },
  })
  const lowSnap = lowSession.snapshot()
  assert.ok(lowSnap.visible.includes(advice.id))
  assert.ok(lowSnap.required.includes(advice.id))
  assert.equal(lowSnap.errors[advice.id], 'required_answer')
  assert.match(lowSnap.rendered_descriptions[advice.id], /2\.5 分/)

  // 高均分场景：(4 + 4 + 4 + 5) / 4 = 4.25 > 3 -> 隐藏追问并在结束语回显 4.25 分
  const highSession = new FlowSession(document)
  highSession.dispatch({
    type: 'change',
    question_id: matrix.id,
    value: {
      [matrix.rows[0].id]: matrix.columns[3].id,
      [matrix.rows[1].id]: matrix.columns[3].id,
      [matrix.rows[2].id]: matrix.columns[3].id,
      [matrix.rows[3].id]: matrix.columns[4].id,
    },
  })
  assert.ok(!highSession.snapshot().visible.includes(advice.id))
  highSession.dispatch({ type: 'change', question_id: overall.id, value: 5 })
  highSession.dispatch({ type: 'next' })
  const finished = highSession.snapshot()
  assert.equal(finished.outcome, 'complete')
  assert.match(finished.rendered_end_message, /4\.25 分/)
  assert.match(finished.rendered_end_message, /5 分/)
})

// 讲座 / 社团活动限量报名：校验 8-12 位学号正则、跨校区班车动态必填与场次回执 Piping
test('event_signup validates student id regex, requires shuttle pickup off-campus, and pipes receipt', () => {
  const document = createSurveyTemplate('event_signup')
  const [identity, studentId, sessionChoice, campus, pickup] = document.questions

  const session = new FlowSession(document)
  session.dispatch({ type: 'change', question_id: identity.id, value: identity.options[0].id })
  session.dispatch({ type: 'change', question_id: studentId.id, value: 'abc123' })
  assert.equal(session.snapshot().errors[studentId.id], 'constraint_failed')

  session.dispatch({ type: 'change', question_id: studentId.id, value: '2024010203' })
  assert.equal(session.snapshot().errors[studentId.id], undefined)

  // 选择东校区时展开并必填班车乘车点
  session.dispatch({ type: 'change', question_id: campus.id, value: campus.options[1].id })
  assert.ok(session.snapshot().visible.includes(pickup.id))
  assert.ok(session.snapshot().required.includes(pickup.id))
  assert.equal(session.snapshot().errors[pickup.id], 'required_answer')

  // 切回主校区后班车题自动隐藏且清空错误
  session.dispatch({ type: 'change', question_id: campus.id, value: campus.options[0].id })
  assert.ok(!session.snapshot().visible.includes(pickup.id))
  assert.equal(session.snapshot().errors[pickup.id], undefined)

  session.dispatch({
    type: 'change',
    question_id: sessionChoice.id,
    value: sessionChoice.options[0].id,
  })
  session.dispatch({ type: 'next' })
  const done = session.snapshot()
  assert.equal(done.outcome, 'complete')
  assert.match(done.rendered_end_message, /2024010203/)
  assert.match(done.rendered_end_message, /本科生/)
  assert.match(done.rendered_end_message, /学术报告厅/)
})

// 学术实证调研：4 页 DAG 资格甄别淘汰 + 双路径经 coalesce 汇合至量表与人口学页
test('academic_research screens out non-students and merges dual paths via coalesce', () => {
  const document = createSurveyTemplate('academic_research')
  const [consent, depth, heavyRating, lightRating, scale, grade] = document.questions

  // 路径 A：非在读大学生直接进入 screen_out 并展示自定义甄别文案
  const rejectSession = new FlowSession(document)
  rejectSession.dispatch({ type: 'change', question_id: consent.id, value: consent.options[1].id })
  assert.ok(!rejectSession.snapshot().visible.includes(depth.id), '不同意参与时无需填写使用频率')
  rejectSession.dispatch({ type: 'next' })
  assert.equal(rejectSession.snapshot().outcome, 'screen_out')
  assert.equal(
    rejectSession.snapshot().rendered_end_message,
    '感谢关注，本研究仅面向在读大学生样本。',
  )

  // 路径 B：低频在读用户 -> 低频页 -> 汇合量表页 -> 完成回执带入 coalesce 评分
  const pageOf = (question) =>
    document.logic.flow.nodes.find(
      (node) => node.type === 'page' && node.question_ids.includes(question.id),
    )
  const lightSession = new FlowSession(document)
  lightSession.dispatch({ type: 'change', question_id: consent.id, value: consent.options[0].id })
  lightSession.dispatch({ type: 'change', question_id: depth.id, value: depth.options[1].id })
  lightSession.dispatch({ type: 'next' })
  assert.equal(lightSession.snapshot().current_node, pageOf(lightRating).id)
  assert.ok(lightSession.snapshot().visible.includes(lightRating.id))
  assert.ok(!lightSession.snapshot().visible.includes(heavyRating.id))
  lightSession.dispatch({ type: 'change', question_id: lightRating.id, value: 3 })
  lightSession.dispatch({ type: 'next' })
  assert.equal(lightSession.snapshot().current_node, pageOf(scale).id)
  assert.ok(lightSession.snapshot().visible.includes(scale.id))
  assert.ok(lightSession.snapshot().visible.includes(grade.id))
  lightSession.dispatch({
    type: 'change',
    question_id: scale.id,
    value: Object.fromEntries(scale.rows.map((row) => [row.id, scale.columns[3].id])),
  })
  lightSession.dispatch({ type: 'change', question_id: grade.id, value: grade.options[2].id })
  lightSession.dispatch({ type: 'next' })
  const lightDone = lightSession.snapshot()
  assert.equal(lightDone.outcome, 'complete')
  assert.match(lightDone.rendered_end_message, /3 分/)
  assert.match(lightDone.rendered_end_message, /研究生及以上/)

  // 路径 C：高频在读用户走 heavyRating 页并同样安全汇合
  const heavySession = new FlowSession(document)
  heavySession.dispatch({ type: 'change', question_id: consent.id, value: consent.options[0].id })
  heavySession.dispatch({ type: 'change', question_id: depth.id, value: depth.options[0].id })
  heavySession.dispatch({ type: 'next' })
  assert.equal(heavySession.snapshot().current_node, pageOf(heavyRating).id)
  assert.ok(heavySession.snapshot().visible.includes(heavyRating.id))
  assert.ok(!heavySession.snapshot().visible.includes(lightRating.id))
  heavySession.dispatch({ type: 'change', question_id: heavyRating.id, value: 5 })
  heavySession.dispatch({ type: 'next' })
  heavySession.dispatch({
    type: 'change',
    question_id: scale.id,
    value: Object.fromEntries(scale.rows.map((row) => [row.id, scale.columns[4].id])),
  })
  heavySession.dispatch({ type: 'change', question_id: grade.id, value: grade.options[0].id })
  heavySession.dispatch({ type: 'next' })
  assert.match(heavySession.snapshot().rendered_end_message, /5 分/)
})

// 学习投入与压力状态自测：6×4 频率矩阵算分、三档建议与高压分支追问页
test('psych_assessment scores 6x4 frequency matrix into three tiers and routes high stress to follow-up', () => {
  const document = createSurveyTemplate('psych_assessment')
  const [matrix, supportNeeds] = document.questions
  assert.equal(matrix.type, 'matrix_single')
  assert.equal(matrix.rows.length, 6)
  assert.deepEqual(
    matrix.columns.map((c) => c.score),
    [0, 1, 2, 3],
  )

  const fillScores = (scoreIndexes) => {
    const session = new FlowSession(document)
    session.dispatch({
      type: 'change',
      question_id: matrix.id,
      value: Object.fromEntries(
        matrix.rows.map((row, idx) => [row.id, matrix.columns[scoreIndexes[idx]].id]),
      ),
    })
    session.dispatch({ type: 'next' })
    return session
  }

  // 低压总分 4 -> 直接完成，平稳投入状态
  const low = fillScores([0, 1, 1, 1, 0, 1]).snapshot()
  assert.equal(low.outcome, 'complete')
  assert.match(low.rendered_end_message, /4 \/ 18 分（平稳投入状态）/)

  // 中度总分 9 -> 直接完成，中度波动状态
  const mid = fillScores([2, 2, 1, 2, 1, 1]).snapshot()
  assert.equal(mid.outcome, 'complete')
  assert.match(mid.rendered_end_message, /9 \/ 18 分（中度波动状态）/)

  // 高压总分 15 -> 路由进入支持需求追问页，再进入完成回执
  const highSession = fillScores([3, 3, 2, 3, 2, 2])
  const highStep2 = highSession.snapshot()
  assert.equal(highStep2.outcome, null)
  assert.ok(highStep2.visible.includes(supportNeeds.id))
  assert.match(highStep2.rendered_descriptions[supportNeeds.id], /15 分（较高压力状态）/)
  highSession.dispatch({ type: 'next' })
  const highDone = highSession.snapshot()
  assert.equal(highDone.outcome, 'complete')
  assert.match(highDone.rendered_end_message, /15 \/ 18 分（较高压力状态）/)
  assert.match(highDone.rendered_end_message, /心理健康教育与咨询中心/)
})

// 校园后勤与生活服务满意度：contains_any 驱动矩阵、报修耗时与校医院评分按需显隐
test('campus_logistics toggles matrix, repair hours, and clinic rating via contains_any', () => {
  const document = createSurveyTemplate('campus_logistics')
  const [grade, spots, facilityMatrix, repairHours, clinicRating, openFeedback] = document.questions

  const session = new FlowSession(document)
  session.dispatch({ type: 'change', question_id: grade.id, value: grade.options[1].id })
  // 仅勾选「宿舍物业与报修」：展开报修耗时，隐藏食堂图书馆矩阵与校医院评分
  session.dispatch({ type: 'change', question_id: spots.id, value: [spots.options[1].id] })
  let snap = session.snapshot()
  assert.ok(!snap.visible.includes(facilityMatrix.id))
  assert.ok(snap.visible.includes(repairHours.id))
  assert.ok(!snap.visible.includes(clinicRating.id))
  assert.match(snap.rendered_titles[openFeedback.id], /宿舍物业与报修/)

  // 改选「学生食堂」+「校医院」：展开矩阵与校医院评分（均动态必填），隐藏报修耗时
  session.dispatch({
    type: 'change',
    question_id: spots.id,
    value: [spots.options[0].id, spots.options[3].id],
  })
  snap = session.snapshot()
  assert.ok(snap.visible.includes(facilityMatrix.id))
  assert.ok(snap.required.includes(facilityMatrix.id))
  assert.ok(!snap.visible.includes(repairHours.id))
  assert.ok(snap.visible.includes(clinicRating.id))
  assert.ok(snap.required.includes(clinicRating.id))

  session.dispatch({
    type: 'change',
    question_id: facilityMatrix.id,
    value: Object.fromEntries(
      facilityMatrix.rows.map((row) => [row.id, facilityMatrix.columns[4].id]),
    ),
  })
  session.dispatch({ type: 'change', question_id: clinicRating.id, value: 4 })
  session.dispatch({ type: 'next' })
  assert.equal(session.snapshot().outcome, 'complete')
  assert.match(session.snapshot().rendered_end_message, /学生食堂、校医院与健康服务/)
})

// 每次创建模板都使用全新配置身份（含矩阵子行与量表列）
test('each template creation uses a fresh config identity', () => {
  const identities = new Set()
  for (const template of surveyTemplates) {
    for (let generation = 0; generation < 2; generation++) {
      const document = createSurveyTemplate(template.id)
      const ids = [
        ...document.questions.flatMap((question) => [
          question.id,
          ...(question.options ?? []).map((option) => option.id),
          ...(question.type === 'matrix_single'
            ? [
                ...question.rows.map((row) => row.id),
                ...question.columns.map((column) => column.id),
              ]
            : []),
        ]),
        ...document.logic.variables.map((variable) => variable.id),
        ...(document.logic.flow?.nodes ?? []).map((node) => node.id),
      ]
      for (const id of ids) {
        assert.ok(!identities.has(id), '新建问卷不能复用其他问卷的配置身份')
        identities.add(id)
      }
    }
  }
})

// 未知模板立即拒绝
test('unknown template is rejected immediately', () => {
  assert.throws(() => createSurveyTemplate('unknown'))
})
