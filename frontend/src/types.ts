//! DTO 与后端字段一一对应，数字统一使用原生 number（有限双精度浮点数）。
import type { LogicErrorCode } from './logic'

export type Status = 'unpublished' | 'collecting' | 'closed' | 'archived'
export type FillingMode = 'anonymous' | 'login_once'
/** 校园问卷广场分类（与后端 `CampusCategory` 枚举一一对应）。 */
export type CampusCategory =
  'course_feedback' | 'event_signup' | 'academic_research' | 'campus_life' | 'self_assessment'
/** 校园问卷广场排序方式。 */
export type PlazaSort = 'latest' | 'closing_soon' | 'quota_tight'
export interface Choice {
  id: string
  label: string
}
/** 矩阵题子问题行。 */
export interface MatrixRow {
  id: string
  label: string
}
/** 矩阵题量表等级列（含李克特整数分值）。 */
export interface MatrixColumn {
  id: string
  label: string
  score: number
}
interface QuestionBase {
  id: string
  title: string
  /** 题目补充说明（为空时省略，最多 1000 个 Unicode 字符）。 */
  description?: string
  required: boolean
}
export type Question = QuestionBase &
  (
    | { type: 'single_choice'; options: Choice[] }
    | { type: 'multiple_choice'; options: Choice[]; min_choices: number; max_choices: number }
    | { type: 'text' | 'textarea'; max_length: number }
    | { type: 'number'; integer: boolean; min: number | null; max: number | null }
    | { type: 'rating'; min: number; max: number; min_label: string; max_label: string }
    | { type: 'matrix_single'; rows: MatrixRow[]; columns: MatrixColumn[] }
  )
export interface SurveyDocument {
  logic?: DocumentLogic | null
  title: string
  description: string
  purpose: string
  thank_you: string
  questions: Question[]
}
export interface User {
  id: string
  username: string
  role: 'user' | 'admin'
}
export interface Page<T> {
  items: T[]
  total: number
  page: number
  page_size: number
}
export interface SurveySummary {
  id: string
  title: string
  status: Status
  mode: FillingMode | null
  is_public: boolean
  category: CampusCategory | null
  open_at: string | null
  deadline: string | null
  max_responses: number | null
  complete_count: number
  has_access_code: boolean
  taken_down: boolean
  revision: number
  current_version_id: string | null
  created_at: string
  updated_at: string
}
export interface SurveyDetail extends Omit<SurveySummary, 'title'> {
  draft: SurveyDocument
}
/** 回收设置增量更新载荷；字段省略保留原值，null 清空对应配置。 */
export interface CollectionSettings {
  mode?: FillingMode
  is_public?: boolean
  category?: CampusCategory | null
  open_at?: string | null
  deadline?: string | null
  max_responses?: number | null
  access_code?: string | null
}
/** 校园问卷广场单条公开卡片投影（仅暴露已发布版本元信息，不含草稿或发布者身份）。 */
export interface PlazaItem {
  id: string
  title: string
  description_excerpt: string
  question_count: number
  category: CampusCategory
  mode: FillingMode
  open_at: string | null
  deadline: string | null
  max_responses: number | null
  complete_count: number
  remaining_responses: number | null
  requires_access_code: boolean
  published_at: string
}
/** 校园问卷广场分页响应（携带服务端校准时间 `server_now`）。 */
export interface PlazaPage extends Page<PlazaItem> {
  server_now: string
}
export interface SurveyCounts {
  unpublished: number
  collecting: number
  closed: number
  archived: number
}
export interface Version {
  id: string
  number: number
  published_at: string
  is_current: boolean
}
export interface FieldError {
  question_id: string | null
  message: string
}
export interface Preview {
  survey_id: string
  revision: number
  document: SurveyDocument
  mode: FillingMode | null
  publishable: boolean
  validation_error: FieldError | null
}
export interface PublicSurvey {
  survey_id: string
  version_id: string
  version_number: number
  mode: FillingMode
  open_at: string | null
  deadline: string | null
  max_responses: number | null
  remaining_responses: number | null
  document: SurveyDocument
  privacy: PrivacyNotice
}
/** 免登录的问卷元信息；不包含题面与任何答卷数据。 */
export interface PublicSurveyMeta {
  survey_id: string
  title: string
  description: string
  purpose: string
  mode: FillingMode
  open_at: string | null
  server_now: string
  deadline: string | null
  max_responses: number | null
  remaining_responses: number | null
  requires_access_code: boolean
  privacy: PrivacyNotice
}
export interface PrivacyNotice {
  mode_notice: string
  data_visibility: string
  sensitive_data_notice: string
  public_link_notice: string
}
export type AnswerValue = string | string[] | number | Record<string, string> | null
export interface Answer {
  question_id: string
  value: AnswerValue
}
export interface Submission {
  version_id: string
  idempotency_key: string
  answers: Answer[]
  channel?: string | null
  /** 填答耗时（毫秒，0..=604_800_000），可选。 */
  duration_ms?: number | null
}
export type SubmitRequest = Submission
export interface Receipt {
  status: 'submitted'
  receipt_id: string
  /** 完整答卷或筛选结束；两者都返回回执，但不一定生成可统计答卷。 */
  outcome: FlowOutcome
  /** 最终展示的结束语（节点自定义文案 > 问卷级 thank_you > 系统默认文案）。 */
  message: string
}
export interface ReportSelection {
  version_id: string
  version_number: number
  timezone: string
  from: string | null
  to: string | null
}
/** 报表筛选参数：版本、时间区间、可选渠道、答卷结果与最短耗时阈值。 */
export interface ReportFilter {
  version_id?: string
  from?: string | null
  to?: string | null
  channel?: string | null
  outcome?: FlowOutcome | null
  /** 最短填答耗时过滤阈值（秒，0..=86_400）。 */
  min_duration_seconds?: number | null
}
export interface ResponseSummary {
  receipt_id: string
  submitted_at: string
  outcome: FlowOutcome
  channel: string | null
  /** 填答耗时（毫秒）；未上报时为 null。 */
  duration_ms: number | null
}
export interface ResponseDetail extends Omit<ReportSelection, 'from' | 'to'>, ResponseSummary {
  document: SurveyDocument
  answers: Record<string, AnswerValue>
  question_states: Record<string, AnswerState>
}
export interface OptionFrequency {
  option_id: string
  label: string
  count: number
  proportion: number | null
}
export interface MatrixColumnSummary {
  option_id: string
  label: string
  score: number
}
export interface MatrixRowStatistics {
  row_id: string
  label: string
  answered_count: number
  unanswered_count: number
  options: OptionFrequency[]
  mean: number | null
}
export type QuestionStatistics = {
  question_id: string
  title: string
  answered_count: number
  applicable_count: number
  unanswered_count: number
  skipped_count: number
} & (
  | {
      type: 'single_choice' | 'multiple_choice'
      options: OptionFrequency[]
      proportion_note?: string
    }
  | { type: 'text' | 'textarea' }
  | { type: 'number'; mean: number | null; min: number | null; max: number | null }
  | {
      type: 'rating'
      min: number
      max: number
      mean: number | null
      distribution: { value: number; count: number }[]
    }
  | {
      type: 'matrix_single'
      columns: MatrixColumnSummary[]
      rows: MatrixRowStatistics[]
      overall_mean: number | null
    }
)
export interface TextResponse {
  receipt_id: string
  submitted_at: string
  value: string
}
export interface DailyCount {
  date: string
  count: number
  complete_count: number
  screen_out_count: number
}
export interface ChannelCount {
  channel: string | null
  total_count: number
  complete_count: number
  screen_out_count: number
}
export interface DurationSummary {
  count: number
  mean_ms: number | null
  median_ms: number | null
  min_ms: number | null
  max_ms: number | null
}
export interface Statistics extends ReportSelection {
  total_count: number
  complete_count: number
  screen_out_count: number
  completion_rate: number | null
  screen_out_rate: number | null
  /** 因未达到最短耗时阈值被排除的正式提交份数。 */
  excluded_fast_count: number
  /** 过滤后有效完成样本的填答耗时摘要。 */
  duration_summary: DurationSummary
  trend: DailyCount[]
  channels: ChannelCount[]
  questions: QuestionStatistics[]
}
export interface CrossTabQuery extends ReportFilter {
  row_question_id: string
  col_question_id: string
  row_sub_id?: string | null
  col_sub_id?: string | null
}
export interface CrossTabSampleSummary {
  complete_count: number
  excluded_skipped_count: number
  both_applicable_count: number
  unanswered_either_count: number
  joint_answered_count: number
}
export interface CrossTabQuestionMeta {
  question_id: string
  title: string
  type: Question['type']
  multiple: boolean
}
export interface CrossTabColumn {
  key: string
  label: string
}
export interface CrossTabCell {
  col_key: string
  count: number
  row_proportion: number | null
  col_proportion: number | null
  total_proportion: number | null
  expected_count: number | null
}
export interface CrossTabNumericSummary {
  count: number
  mean: number | null
  std_dev: number | null
  median: number | null
  min: number | null
  max: number | null
}
export interface CrossTabRow {
  key: string
  label: string
  row_answered_count: number
  cells: CrossTabCell[]
  numeric_summary: CrossTabNumericSummary | null
}
export interface CrossTabColumnTotal {
  col_key: string
  count: number
  proportion: number | null
}
export interface CrossTabChiSquare {
  value: number
  degrees_of_freedom: number
  p_value: number
  cramers_v: number | null
  min_expected: number
  low_expected_ratio: number
  warning: string | null
}
export interface CrossTabResponse extends ReportSelection {
  sample_summary: CrossTabSampleSummary
  row_question: CrossTabQuestionMeta
  col_question: CrossTabQuestionMeta
  columns: CrossTabColumn[]
  rows: CrossTabRow[]
  column_totals: CrossTabColumnTotal[]
  chi_square: CrossTabChiSquare | null
  chi_square_note: string | null
}
export interface AdminUser extends User {
  disabled: boolean
  created_at: string
}
export interface AdminSurvey {
  id: string
  owner_id: string
  title: string
  status: Status
  is_public: boolean
  category: CampusCategory | null
  taken_down: boolean
  deadline: string | null
  current_version_id: string | null
}
export interface Audit {
  id: string
  actor_id: string
  action: string
  target_id: string
  reason: string
  created_at: string
}

// —— 规则与流程 ——
// 与后端 `questionnaire-logic` 的 DTO 逐字段对应；引擎（wasm 包装）只在边界上编
// 解码这些结构，界面与测试直接消费它们，因此集中放在 DTO 模块。

/** 编译期确定的类型；缺失值沿用原表达式的静态类型。 */
export type LogicValueType = 'boolean' | 'number' | 'text' | 'choice' | 'choices'

/** 矩阵子行是否已作答表达式节点。 */
export interface RowAnsweredExpression {
  op: 'row_answered'
  question_id: string
  row_id: string
}
/** 矩阵子行当前选中列身份表达式节点。 */
export interface RowAnswerExpression {
  op: 'row_answer'
  question_id: string
  row_id: string
}
/** 矩阵子行是否选中指定量表列表达式节点。 */
export interface RowSelectedExpression {
  op: 'row_selected'
  question_id: string
  row_id: string
  option_id: string
}
/** 矩阵子行选中列分值表达式节点。 */
export interface RowScoreExpression {
  op: 'row_score'
  question_id: string
  row_id: string
}
/** 矩阵题全部已答子行总分表达式节点。 */
export interface MatrixScoreExpression {
  op: 'matrix_score'
  question_id: string
}
/** 矩阵题专属 DSL 表达式节点联合类型。 */
export type MatrixExpressionNode =
  | RowAnsweredExpression
  | RowAnswerExpression
  | RowSelectedExpression
  | RowScoreExpression
  | MatrixScoreExpression

/** 计算变量；`expression` 原文保留给引擎与格式化器，界面只按节点读写。 */
export interface ComputedVariable {
  id: string
  value_type: LogicValueType
  expression: unknown
}
/** 一道题最多一组规则；未配置的字段以键缺失表达。 */
export interface QuestionRule {
  question_id: string
  visible_if?: unknown
  required_if?: unknown
  validate?: unknown
}
export interface DocumentLogic {
  flow?: FlowDefinition | null
  dsl_version: number
  semantics_version: number
  variables: ComputedVariable[]
  rules: QuestionRule[]
  /** 文本 DSL 的展示别名：键为题目、选项、变量或流程节点 ID，值为合法标识符。 */
  aliases?: Record<string, string>
}

export type FlowOutcome = 'complete' | 'screen_out'
export interface FlowBranch {
  when: unknown
  target: string
}
export type FlowNode =
  | { type: 'page'; id: string; question_ids: string[]; next: string }
  | { type: 'branch'; id: string; branches: FlowBranch[]; otherwise: string }
  | { type: 'end'; id: string; outcome: FlowOutcome; message?: string }
export interface FlowDefinition {
  entry: string
  nodes: FlowNode[]
}

/** 某题在最终有效路径上的适用性；跳过与可选未答不可混用。 */
export type AnswerState = 'answered' | 'unanswered' | 'skipped'
export type FlowEvent =
  { type: 'change'; question_id: string; value: unknown } | { type: 'next' } | { type: 'previous' }
/** 会话只读快照；改动返回值不会影响会话状态。 */
export interface FlowSnapshot {
  current_node: string
  /** 命中条件的下标，默认出口取条件总数。 */
  branch_exits: Record<string, number>
  /** 题面展开错误，仅含稳定诊断与字段位置。 */
  piping_error: { code: LogicErrorCode; message: string; question_id: string; path: string } | null
  outcome: FlowOutcome | null
  /** 抵达结束节点时的自定义结束语；未配置或尚未抵达结束节点时为 null。 */
  end_message: string | null
  history: string[]
  path: string[]
  visible: string[]
  required: string[]
  answers: Record<string, AnswerValue>
  errors: Record<string, LogicErrorCode>
  /** 每题可直接展示的修正说明；`errors` 仍保留稳定错误码供程序分支。 */
  error_messages: Record<string, string>
  route_error: LogicErrorCode | null
  cleared: string[]
  /** 含动态插值模板的可见题目渲染后标题；无模板问卷为空对象。 */
  rendered_titles: Record<string, string>
  /** 含动态插值模板的可见题目渲染后说明；无模板问卷为空对象。 */
  rendered_descriptions: Record<string, string>
  /** 抵达终点时经动态插值后的最终结束语（含回退到问卷级 thank_you 的结果）。 */
  rendered_end_message: string | null
}
