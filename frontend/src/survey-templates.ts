//! 5 套大学校园经典规则模板：每次创建生成全新 UUIDv7，规则、流程与插值直接可通过编译与发布校验。
import { MATRIX_SCALE_PRESETS, buildMatrixColumns, newQuestion } from './documents.ts'
import { newId } from './uuid.ts'
import type { CampusCategory, DocumentLogic, Question, SurveyDocument } from './types.ts'

export const surveyTemplates = [
  {
    id: 'course_eval',
    title: '课程教学质量评教',
    category: 'course_feedback' as CampusCategory,
    description: '4×5 李克特矩阵自动计算均分，低分动态展开改进建议并回显评教得分。',
    detail: '3 道题 · 矩阵算分 · 动态追问 · 插值',
    icon: 'chart',
    color: 'teal',
  },
  {
    id: 'event_signup',
    title: '讲座 / 社团活动限量报名',
    category: 'event_signup' as CampusCategory,
    description: '学号正则核验、跨校区班车动态必填与场次回执，适配定时开抢与限额。',
    detail: '5 道题 · 正则约束 · 动态必填 · 插值',
    icon: 'spark',
    color: 'accent',
  },
  {
    id: 'academic_research',
    title: '学术实证调研（含资格甄别）',
    category: 'academic_research' as CampusCategory,
    description: '4 页前向分流：非在读样本自动甄别退出，双路径经 coalesce 汇合至量表页。',
    detail: '6 道题 · 4 页流程 · 资格甄别 · 汇合',
    icon: 'grid',
    color: 'blue',
  },
  {
    id: 'psych_assessment',
    title: '学习投入与压力状态自测',
    category: 'self_assessment' as CampusCategory,
    description: '6×4 频率量表实时算分与三档建议，高压分流追问并在结束语生成个人反馈。',
    detail: '3 道题 · 频率矩阵 · 分档建议 · 分流',
    icon: 'document',
    color: 'violet',
  },
  {
    id: 'campus_logistics',
    title: '校园后勤与生活服务满意度',
    category: 'campus_life' as CampusCategory,
    description: '多选常去服务点按需展开矩阵、评分与报修耗时，支持多渠道与年级交叉分析。',
    detail: '6 道题 · 多选显隐 · 矩阵 · 报修耗时',
    icon: 'forms',
    color: 'amber',
  },
] as const
export type SurveyTemplateId = (typeof surveyTemplates)[number]['id']

function question<T extends Question['type']>(type: T, title: string, required = true) {
  const created = newQuestion(type)
  created.title = title
  created.required = required
  return created
}
function singleChoice(title: string, labels: readonly string[], required = true) {
  const result = question('single_choice', title, required)
  result.options = labels.map((label) => ({ id: newId(), label }))
  return result
}
function multipleChoice(
  title: string,
  labels: readonly string[],
  minChoices: number,
  maxChoices: number,
  required = true,
) {
  const result = question('multiple_choice', title, required)
  result.options = labels.map((label) => ({ id: newId(), label }))
  result.min_choices = minChoices
  result.max_choices = maxChoices
  return result
}
function matrixQuestion(
  title: string,
  rowLabels: readonly string[],
  presetIndex: number,
  required = true,
) {
  const result = question('matrix_single', title, required)
  result.rows = rowLabels.map((label) => ({ id: newId(), label }))
  result.columns = buildMatrixColumns(MATRIX_SCALE_PRESETS[presetIndex]!)
  return result
}

export function createSurveyTemplate(template: SurveyTemplateId | null): SurveyDocument {
  const document: SurveyDocument = {
    title: '',
    description: '',
    purpose: '',
    thank_you: '感谢你的认真回答。',
    questions: [],
  }
  if (!template) return document
  const meta = surveyTemplates.find((item) => item.id === template)
  if (!meta) throw new Error('未知问卷模板')
  document.title = meta.title
  const logic: DocumentLogic = {
    dsl_version: 1,
    semantics_version: 1,
    variables: [],
    rules: [],
  }
  document.logic = logic

  if (template === 'course_eval') {
    const evalMatrix = matrixQuestion(
      '请从以下四个维度评价本学期课程的教学质量',
      ['教学准备充分度', '讲授条理清晰度', '作业与考核反馈', '课堂互动与答疑'],
      0,
    )
    evalMatrix.description = '1 分表示非常不满意，5 分表示非常满意；各维度将计入综合评教均分。'
    const advice = question('textarea', '你在本课程中感觉最需要改进的地方是什么？', false)
    advice.description =
      '系统测算你的综合评教均分为 {{avg_score | "待计算"}} 分，欢迎针对薄弱环节提出具体建议。'
    const overall = question('rating', '总体而言，你对本门课程的综合推荐度是？')
    overall.min = 1
    overall.max = 5
    overall.min_label = '很不推荐'
    overall.max_label = '强烈推荐'

    const avgScoreId = newId()
    document.description =
      '本评教采用匿名方式收集课堂教学反馈，结果仅用于课程内容优化与教学方法改进。'
    document.purpose = '评估本学期课程在教学准备、讲授、作业反馈与互动四维度的质量并收集改进建议。'
    document.thank_you =
      '感谢完成课程评教！你给出的教学综合均分为 {{avg_score}} 分（满分 5 分），总体推荐度为 {{q3}} 分。'
    document.questions = [evalMatrix, advice, overall]

    logic.aliases = { [avgScoreId]: 'avg_score' }
    logic.variables.push({
      id: avgScoreId,
      value_type: 'number',
      expression: {
        op: 'round',
        digits: 2,
        value: {
          op: 'arithmetic',
          operator: 'divide',
          left: { op: 'matrix_score', question_id: evalMatrix.id },
          right: { op: 'number', value: '4' },
        },
      },
    })
    const lowAvg = {
      op: 'compare',
      comparison: 'le',
      left: { op: 'variable', variable_id: avgScoreId },
      right: { op: 'number', value: '3' },
    }
    logic.rules.push({
      question_id: advice.id,
      visible_if: lowAvg,
      required_if: lowAvg,
    })
  } else if (template === 'event_signup') {
    const identity = singleChoice('你的校园身份是？', [
      '本科生',
      '硕士研究生',
      '博士研究生',
      '教职工',
    ])
    const studentId = question('text', '请输入你的学号 / 工号')
    studentId.max_length = 32
    studentId.description = '请输入 8–12 位纯数字学号或工号，仅用于入场核验。'
    const sessionChoice = singleChoice('请选择拟参加的活动场次', [
      '周三晚场 · 学术报告厅（19:00）',
      '周六下午场 · 大学生活动中心（14:30）',
    ])
    const campus = singleChoice('你当前所在的校区是？', [
      '主校区（步行前往）',
      '东校区（需跨校区班车）',
      '南校区（需跨校区班车）',
    ])
    const pickup = question('text', '请填写跨校区班车乘车点', false)
    pickup.max_length = 100
    pickup.description = '请填写就近班车站点（如东区南门/南区图书馆北门），发车前 15 分钟签到。'

    document.description =
      '欢迎报名本次校园讲座 / 社团专场活动！提示：建议在「回收设置」中配合定时开放与有效回收份数上限使用，实现准点限量抢座。'
    document.purpose = '核验报名者校园身份、锁定参与场次并统筹跨校区班车接驳安排。'
    document.thank_you = '报名成功！已为学号 {{q2}}（{{q1}}）预留「{{q3}}」名额，出发校区：{{q4}}。'
    document.questions = [identity, studentId, sessionChoice, campus, pickup]

    const needShuttle = {
      op: 'any',
      expressions: [
        { op: 'selected', question_id: campus.id, option_id: campus.options[1]!.id },
        { op: 'selected', question_id: campus.id, option_id: campus.options[2]!.id },
      ],
    }
    logic.rules.push(
      {
        question_id: studentId.id,
        validate: {
          op: 'matches',
          text: { op: 'answer', question_id: studentId.id },
          pattern: '^[0-9]{8,12}$',
        },
      },
      {
        question_id: pickup.id,
        visible_if: needShuttle,
        required_if: needShuttle,
      },
    )
  } else if (template === 'academic_research') {
    const consent = singleChoice('知情同意与在读身份甄别', [
      '我是在读大学生，且自愿参与本研究',
      '非在读大学生或暂不参与',
    ])
    consent.description =
      '本研究数据仅用于高校学术统计分析，严格遵守匿名与伦理规范，不收集可识别个人身份的信息。'
    const depth = singleChoice('你每周使用校园数字化学习平台的频率属于？', [
      '高频深度使用（每周 5 天及以上）',
      '低频或偶尔使用（每周少于 5 天）',
    ])
    const heavyRating = question('rating', '作为高频使用者，你对平台高阶协作功能的体验评分是？')
    heavyRating.min = 1
    heavyRating.max = 5
    heavyRating.min_label = '体验很差'
    heavyRating.max_label = '体验极佳'
    const lightRating = question('rating', '作为低频使用者，你对平台基础功能的易用性评分是？')
    lightRating.min = 1
    lightRating.max = 5
    lightRating.min_label = '上手困难'
    lightRating.max_label = '十分顺手'
    const scale = matrixQuestion(
      '请根据实际体验，评价你对以下学术平台陈述的认同程度',
      ['检索课程与文献资料效率高', '作业与学习进度同步及时', '移动端查阅与复习体验流畅'],
      1,
    )
    const grade = singleChoice('你目前所处的就读阶段是？', [
      '本科低年级（大一 / 大二）',
      '本科高年级（大三 / 大四）',
      '研究生及以上',
    ])

    const mergedRatingId = newId()
    document.description =
      '本实证调研旨在探究高校数字化学习平台的使用深度与学习效能关系，预计用时约 3 分钟。'
    document.purpose =
      '收集在读大学生样本的平台体验分流评分、量表指标及人口学分组数据用于学术研究。'
    document.thank_you =
      '感谢参与本次学术调研！你的分流路径体验评分为 {{branch_rating}} 分（{{q6}}样本已记录）。'
    document.questions = [consent, depth, heavyRating, lightRating, scale, grade]

    logic.aliases = { [mergedRatingId]: 'branch_rating' }
    logic.variables.push({
      id: mergedRatingId,
      value_type: 'number',
      expression: {
        op: 'coalesce',
        value: { op: 'answer', question_id: heavyRating.id },
        fallback: {
          op: 'coalesce',
          value: { op: 'answer', question_id: lightRating.id },
          fallback: { op: 'number', value: '0' },
        },
      },
    })
    logic.rules.push({
      question_id: depth.id,
      visible_if: { op: 'selected', question_id: consent.id, option_id: consent.options[0]!.id },
      required_if: { op: 'selected', question_id: consent.id, option_id: consent.options[0]!.id },
    })

    const p1Screen = newId()
    const b1Route = newId()
    const endReject = newId()
    const p2Heavy = newId()
    const p3Light = newId()
    const p4Merge = newId()
    const endComplete = newId()
    logic.flow = {
      entry: p1Screen,
      nodes: [
        { type: 'page', id: p1Screen, question_ids: [consent.id, depth.id], next: b1Route },
        {
          type: 'branch',
          id: b1Route,
          branches: [
            {
              when: { op: 'selected', question_id: consent.id, option_id: consent.options[1]!.id },
              target: endReject,
            },
            {
              when: { op: 'selected', question_id: depth.id, option_id: depth.options[0]!.id },
              target: p2Heavy,
            },
          ],
          otherwise: p3Light,
        },
        {
          type: 'end',
          id: endReject,
          outcome: 'screen_out',
          message: '感谢关注，本研究仅面向在读大学生样本。',
        },
        { type: 'page', id: p2Heavy, question_ids: [heavyRating.id], next: p4Merge },
        { type: 'page', id: p3Light, question_ids: [lightRating.id], next: p4Merge },
        { type: 'page', id: p4Merge, question_ids: [scale.id, grade.id], next: endComplete },
        {
          type: 'end',
          id: endComplete,
          outcome: 'complete',
          message:
            '感谢参与本次学术实证调研！你的体验路径评分为 {{branch_rating}} 分，已安全归入「{{q6}}」匿名样本库。',
        },
      ],
    }
  } else if (template === 'psych_assessment') {
    const freqMatrix = matrixQuestion(
      '近两周内，你在学业与日常节奏中出现以下状态的频率是？',
      [
        '面对课业与考试时感到紧张或难以放松',
        '熬夜赶进度后次日精力难以恢复',
        '学习时容易分心，难以持续专注',
        '因担心绩点或未来规划而反复焦虑',
        '遇到学业困难时不愿向老师或同学求助',
        '睡眠质量下降或入睡耗时明显变长',
      ],
      2,
    )
    freqMatrix.description =
      '0 分表示从不，3 分表示总是；提交后将自动汇总总分（0–18 分）并给出分档建议。'
    const supportNeeds = multipleChoice(
      '你目前最希望学校或院系提供哪类学业与心理支持？（可多选）',
      [
        '一对一学业规划辅导',
        '时间管理与减压工作坊',
        '校心理咨询中心预约指引',
        '导师 / 辅导员谈心交流',
      ],
      1,
      4,
      false,
    )
    supportNeeds.description =
      '当前自评总分为 {{total}} 分（{{level}}），欢迎勾选你认为最有帮助的支持方式。'
    const reflection = question('textarea', '如果还有想倾诉的学业困扰或建议，欢迎在此补充', false)

    const totalId = newId()
    const levelId = newId()
    const adviceId = newId()
    document.description =
      '本轻量自测帮助你快速觉察近两周的学习投入与压力状态，结果仅供自我参考，不替代专业医疗诊断。'
    document.purpose = '帮助学生自评近期学业压力状态，并了解高压群体的校园心理与学业支持需求。'
    document.thank_you =
      '自测已完成！你的近两周学习压力总分为 {{total}} / 18 分（{{level}}）。建议：{{advice}}'
    document.questions = [freqMatrix, supportNeeds, reflection]

    logic.aliases = { [totalId]: 'total', [levelId]: 'level', [adviceId]: 'advice' }
    logic.variables.push(
      {
        id: totalId,
        value_type: 'number',
        expression: { op: 'matrix_score', question_id: freqMatrix.id },
      },
      {
        id: levelId,
        value_type: 'text',
        expression: {
          op: 'if',
          condition: {
            op: 'compare',
            comparison: 'ge',
            left: { op: 'variable', variable_id: totalId },
            right: { op: 'number', value: '13' },
          },
          then_branch: { op: 'text', value: '较高压力状态' },
          else_branch: {
            op: 'if',
            condition: {
              op: 'compare',
              comparison: 'ge',
              left: { op: 'variable', variable_id: totalId },
              right: { op: 'number', value: '7' },
            },
            then_branch: { op: 'text', value: '中度波动状态' },
            else_branch: { op: 'text', value: '平稳投入状态' },
          },
        },
      },
      {
        id: adviceId,
        value_type: 'text',
        expression: {
          op: 'if',
          condition: {
            op: 'compare',
            comparison: 'ge',
            left: { op: 'variable', variable_id: totalId },
            right: { op: 'number', value: '13' },
          },
          then_branch: {
            op: 'text',
            value:
              '建议优先调整作息并向信任的师友倾诉，可预约校心理健康教育与咨询中心或联系辅导员获得一对一支持。',
          },
          else_branch: {
            op: 'if',
            condition: {
              op: 'compare',
              comparison: 'ge',
              left: { op: 'variable', variable_id: totalId },
              right: { op: 'number', value: '7' },
            },
            then_branch: {
              op: 'text',
              value:
                '建议将大项任务拆解为每日可执行的小目标，保持规律运动与适度放松，避免考前集中熬夜。',
            },
            else_branch: {
              op: 'text',
              value: '当前学习投入与情绪节奏较为稳健，请继续保持良好的作息规律与自我调节习惯。',
            },
          },
        },
      },
    )

    const p1Scale = newId()
    const b1Stress = newId()
    const p2HighStress = newId()
    const endComplete = newId()
    logic.flow = {
      entry: p1Scale,
      nodes: [
        { type: 'page', id: p1Scale, question_ids: [freqMatrix.id], next: b1Stress },
        {
          type: 'branch',
          id: b1Stress,
          branches: [
            {
              when: {
                op: 'compare',
                comparison: 'ge',
                left: { op: 'variable', variable_id: totalId },
                right: { op: 'number', value: '13' },
              },
              target: p2HighStress,
            },
          ],
          otherwise: endComplete,
        },
        {
          type: 'page',
          id: p2HighStress,
          question_ids: [supportNeeds.id, reflection.id],
          next: endComplete,
        },
        {
          type: 'end',
          id: endComplete,
          outcome: 'complete',
          message:
            '自测已完成！你的近两周学习压力总分为 {{total}} / 18 分（{{level}}）。建议：{{advice}}',
        },
      ],
    }
  } else if (template === 'campus_logistics') {
    const grade = singleChoice('你目前的就读年级是？', [
      '本科低年级（大一 / 大二）',
      '本科高年级（大三 / 大四）',
      '硕士研究生',
      '博士研究生',
    ])
    const spots = multipleChoice(
      '本学期你最常使用的校园后勤与生活服务点有哪些？（可多选）',
      ['学生食堂', '宿舍物业与报修', '图书馆与自习空间', '校医院与健康服务'],
      1,
      4,
    )
    const facilityMatrix = matrixQuestion(
      '请评价食堂 / 图书馆等公共生活服务设施的满意度',
      ['环境卫生与秩序维护', '开放时段与排队效率', '工作人员服务态度'],
      0,
      false,
    )
    const repairHours = question('number', '最近一次宿舍物业报修的响应耗时约为多少小时？', false)
    repairHours.integer = false
    repairHours.min = 0
    repairHours.max = 720
    repairHours.description = '若本学期未提交过报修可留空，支持小数（如 1.5 小时）。'
    const clinicRating = question('rating', '请为校医院就医流程与健康服务体验打分', false)
    clinicRating.min = 1
    clinicRating.max = 5
    clinicRating.min_label = '很不满意'
    clinicRating.max_label = '非常满意'
    const openFeedback = question('textarea', '针对「{{q2}}」的具体改进建议或问题反馈', false)
    openFeedback.description = '欢迎注明具体楼栋、食堂窗口或时段，方便后勤部门定向核查整改。'

    document.description =
      '本问卷由校园后勤保障与学生会联合发起，支持多渠道二维码投放，帮助精准定位各服务点短板。'
    document.purpose =
      '调研不同年级师生对食堂、宿舍物业、图书馆及校医院服务的满意度与报修响应效率。'
    document.thank_you = '感谢参与校园后勤满意度调研！我们已收到你对「{{q2}}」的宝贵反馈。'
    document.questions = [grade, spots, facilityMatrix, repairHours, clinicRating, openFeedback]

    const usedPublicFacilities = {
      op: 'contains_any',
      question_id: spots.id,
      option_ids: [spots.options[0]!.id, spots.options[2]!.id],
    }
    const usedDorm = {
      op: 'contains_any',
      question_id: spots.id,
      option_ids: [spots.options[1]!.id],
    }
    const usedClinic = {
      op: 'contains_any',
      question_id: spots.id,
      option_ids: [spots.options[3]!.id],
    }
    logic.rules.push(
      {
        question_id: facilityMatrix.id,
        visible_if: usedPublicFacilities,
        required_if: usedPublicFacilities,
      },
      {
        question_id: repairHours.id,
        visible_if: usedDorm,
      },
      {
        question_id: clinicRating.id,
        visible_if: usedClinic,
        required_if: usedClinic,
      },
    )
  } else {
    const exhaustive: never = template
    return exhaustive
  }
  return document
}
