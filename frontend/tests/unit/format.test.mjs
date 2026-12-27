//! 展示格式化：时间统一按 Asia/Shanghai，答案按题型映射原始值。
import assert from 'node:assert/strict'
import test from 'node:test'
import {
  answerText,
  categoryNames,
  dateTime,
  exact,
  formatCountdown,
  localInput,
  questionNames,
  sanitizeChannel,
  shareLink,
  toTimestamp,
} from '../../src/format.ts'
import {
  multipleChoiceQuestion,
  numberQuestion,
  singleChoiceQuestion,
  textQuestion,
} from '../helpers/documents.mjs'
import { installBrowserEnv } from '../helpers/browser.mjs'

// dateTime 对空值与非法日期返回未设置，有效时间按上海时区展示
test('dateTime returns unset for empty or invalid dates and shows valid times in Shanghai time', () => {
  for (const value of [null, undefined, '', 'not-a-date'])
    assert.equal(dateTime(value), '未设置', String(value))
  const formatted = dateTime('2024-01-02T03:04:00Z')
  assert.match(formatted, /2024/)
  assert.match(formatted, /11:04/)
})

// exact 保留零值并只对空值降级
test('exact keeps zero and degrades only for empty values', () => {
  assert.equal(exact(0), '0')
  assert.equal(exact(null), '暂无数据')
  assert.equal(exact(undefined), '暂无数据')
})

// answerText 映射选项标签并回退未知身份
test('answerText maps option labels and falls back for unknown identities', () => {
  const single = singleChoiceQuestion()
  const multiple = multipleChoiceQuestion()
  assert.equal(answerText(single, null), '未作答')
  assert.equal(answerText(single, undefined), '未作答')
  assert.equal(answerText(single, single.options[1].id), '乙')
  assert.equal(answerText(single, 'unknown-id'), 'unknown-id')
  assert.equal(
    answerText(
      multiple,
      multiple.options.map((option) => option.id),
    ),
    '丙、丁',
  )
  assert.equal(answerText(multiple, [multiple.options[0].id, 'unknown-id']), '丙、unknown-id')
  assert.equal(answerText(textQuestion(), '原文'), '原文')
  assert.equal(answerText(numberQuestion(), 0), '0')
  assert.equal(answerText(numberQuestion(), 12.5), '12.5')

  const matrix = {
    id: '00000000-0000-4000-8000-000000000007',
    title: '课程评价',
    required: true,
    type: 'matrix_single',
    rows: [
      { id: 'r1', label: '教学准备' },
      { id: 'r2', label: '课堂互动' },
    ],
    columns: [
      { id: 'c1', label: '不满意', score: 1 },
      { id: 'c5', label: '非常满意', score: 5 },
    ],
  }
  assert.equal(answerText(matrix, {}), '未作答')
  assert.equal(answerText(matrix, { r2: 'c1', r1: 'c5' }), '教学准备：非常满意；课堂互动：不满意')
  assert.equal(
    answerText(matrix, { r1: 'unknown-col', extra: 'c1' }),
    '教学准备：unknown-col；extra：不满意',
  )
})

// questionNames 与 categoryNames 覆盖矩阵题与五大校园分类中文名称
test('questionNames and categoryNames expose matrix label and five campus categories', () => {
  assert.equal(questionNames.matrix_single, '矩阵量表')
  assert.deepEqual(categoryNames, {
    course_feedback: '课程反馈',
    event_signup: '活动报名',
    academic_research: '学术调研',
    campus_life: '校园生活',
    self_assessment: '轻量测评',
  })
})

// localInput 与 toTimestamp 在 +08:00 上往返
test('localInput and toTimestamp round-trip at +08:00', () => {
  assert.equal(localInput(null), '')
  assert.equal(localInput(''), '')
  assert.equal(localInput('2024-01-02T03:04:00Z'), '2024-01-02T11:04')
  assert.equal(localInput('2024-01-01T20:00:00Z'), '2024-01-02T04:00')
  assert.equal(toTimestamp(''), null)
  assert.equal(toTimestamp('2024-01-02T11:04'), '2024-01-02T11:04:00+08:00')
  const timestamp = toTimestamp(localInput('2024-01-02T03:04:00Z'))
  assert.ok(timestamp)
  assert.equal(new Date(timestamp).toISOString(), '2024-01-02T03:04:00.000Z')
})

// shareLink 以当前站点来源拼接并转义身份，附带合法渠道参数
test('shareLink joins the current site origin and escapes the identity', (t) => {
  const env = installBrowserEnv(t)
  // 环境桩统一管理全局 `location`，这里固定一个带端口的来源验证拼接。
  env.location.origin = 'https://survey.example:8443'
  assert.equal(shareLink('abc'), 'https://survey.example:8443/s/abc')
  assert.equal(shareLink('a/b c'), 'https://survey.example:8443/s/a%2Fb%20c')
  assert.equal(
    shareLink('abc', '  302教室投屏  '),
    `https://survey.example:8443/s/abc?ch=${encodeURIComponent('302教室投屏')}`,
  )
  assert.equal(shareLink('abc', '   '), 'https://survey.example:8443/s/abc')
  assert.equal(shareLink('abc', 'bad\nchannel'), 'https://survey.example:8443/s/abc')
  assert.equal(shareLink('abc', '__direct__'), 'https://survey.example:8443/s/abc')
  assert.equal(shareLink('abc', 'bad\uD800'), 'https://survey.example:8443/s/abc')
})

// sanitizeChannel 清洗合法 1..=32 标量渠道并拦截空串、控制字符与超长输入
test('sanitizeChannel trims valid channels and rejects empty, control, or overlong values', () => {
  for (const invalid of [null, undefined, '', '   ', 123, {}, [], [null]]) {
    assert.equal(sanitizeChannel(invalid), null)
  }
  assert.equal(sanitizeChannel('  一食堂海报 '), '一食堂海报')
  assert.equal(sanitizeChannel(['302教室投屏', '备用渠道']), '302教室投屏')
  assert.equal(sanitizeChannel([null, '一食堂海报']), '一食堂海报')
  assert.equal(sanitizeChannel('a'.repeat(32)), 'a'.repeat(32))
  assert.equal(sanitizeChannel('a'.repeat(33)), null)
  // 按 Unicode 标量值计数，32 个代理对字符依然合法
  assert.equal(sanitizeChannel('🎓'.repeat(32)), '🎓'.repeat(32))
  assert.equal(sanitizeChannel('🎓'.repeat(33)), null)
  assert.equal(sanitizeChannel('line1\nline2'), null)
  assert.equal(sanitizeChannel('null\u0000byte'), null)
  assert.equal(sanitizeChannel('tab\there'), null)
})

// sanitizeChannel 拒绝保留直达标记与孤立代理项
test('sanitizeChannel rejects the reserved direct marker and lone surrogates', () => {
  assert.equal(sanitizeChannel('__direct__'), null)
  assert.equal(sanitizeChannel('  __direct__  '), null)
  assert.equal(sanitizeChannel('__direct__x'), '__direct__x')
  for (const invalid of ['\uD800', '\uDC00', 'bad\uD800', 'bad\uDC00', '\uD83C']) {
    assert.equal(sanitizeChannel(invalid), null, JSON.stringify(invalid))
  }
  assert.equal(sanitizeChannel(['\uD800', 'valid']), null)
  assert.equal(sanitizeChannel('🎓'.repeat(32)), '🎓'.repeat(32))
})

// formatCountdown 格式化毫秒倒计时并正确处理零值、负值、向上取整与跨天展示
test('formatCountdown formats millisecond durations including clamping and multi-day spans', () => {
  assert.equal(formatCountdown(0), '00:00:00')
  assert.equal(formatCountdown(-5000), '00:00:00')
  assert.equal(formatCountdown(Number.NaN), '00:00:00')
  assert.equal(formatCountdown(1), '00:00:01')
  assert.equal(formatCountdown(278_000), '00:04:38')
  assert.equal(formatCountdown(3_661_000), '01:01:01')
  assert.equal(formatCountdown(86_400_000), '1天 00:00:00')
  assert.equal(formatCountdown(90_061_000), '1天 01:01:01')
})
