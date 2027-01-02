//! 答卷、统计和 CSV 导出。
//!
//! 常规读取使用 SeaORM；统计与导出直接读取持久化的 `outcome` 与 `question_states`，
//! 不再按规则重算整表。分页只读取所需列，导出按 `(submitted_at, id)` 键集分批读取并在有界批次内编码。

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    sync::Arc,
};

use axum::{
    Json,
    body::Body,
    extract::State,
    http::{HeaderValue, header},
    response::Response,
};
use chrono::{DateTime, FixedOffset, NaiveDate, SecondsFormat, Utc};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, FromQueryResult, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Select, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    AppState,
    auth::AuthUser,
    domain::{AnswerState, Choice, Document, MatrixColumn, MatrixRow, Question, QuestionKind},
    entities::{Outcome, response, version},
    error::{AppError, AppResult, ErrorResponse},
    http::{ApiPath, ApiQuery, Page, Pagination},
    repository,
    stats_math::{
        CrossTabChiSquare, CrossTabColumn, CrossTabColumnTotal, CrossTabPlan, CrossTabQuestionMeta,
        CrossTabRow, CrossTabSample, CrossTabSampleSummary,
    },
};

// 本系统记录当代提交时间；上海使用 UTC+08:00，不依赖服务器操作系统的本地时区。
const SHANGHAI_OFFSET: FixedOffset =
    FixedOffset::east_opt(8 * 60 * 60).expect("UTC+08:00 是合法时区偏移");
const TIMEZONE: &str = "Asia/Shanghai (+08:00)";
/// 导出每批读取的行数；批次之间用 `(submitted_at, id)` 键集推进。
const EXPORT_BATCH_ROWS: u64 = 500;
/// 最短填答耗时过滤阈值上限：最多 24 小时（86400 秒）。
pub(crate) const MAX_MIN_DURATION_SECONDS: u32 = 86_400;
/// 筛选无渠道直达样本（`channel IS NULL`）的查询保留字。
pub(crate) const DIRECT_CHANNEL_FILTER: &str = "__direct__";
/// CSV 固定前缀列；题目列按发布版本追加。
const CSV_HEADER: [&str; 7] = [
    "receipt_id",
    "outcome",
    "channel",
    "duration_ms",
    "version_id",
    "version_number",
    "submitted_at (Asia/Shanghai +08:00)",
];

/// 所有报表一次只读取一个发布版本；省略版本时选择当前发布版本。
#[derive(Debug, Deserialize, ToSchema, IntoParams)]
pub(crate) struct ReportFilter {
    pub(crate) version_id: Option<Uuid>,
    /// RFC3339 开始时间，包含该时刻；必须携带 Z 或时区偏移。
    #[schema(format = DateTime)]
    pub(crate) from: Option<String>,
    /// RFC3339 结束时间，不包含该时刻；必须晚于开始时间。
    #[schema(format = DateTime)]
    pub(crate) to: Option<String>,
    /// 按渠道筛选；传 `"__direct__"` 匹配无渠道直达样本（`channel IS NULL`）。
    pub(crate) channel: Option<String>,
    /// 按流程终点筛选（`complete` / `screen_out`）；仅用于答卷列表与导出，不影响统计概览。
    pub(crate) outcome: Option<Outcome>,
    /// 最短填答耗时过滤阈值（秒，0..=86_400）；大于 0 时排除未上报耗时或耗时不足的样本。
    #[serde(default, deserialize_with = "crate::http::optional_decimal")]
    pub(crate) min_duration_seconds: Option<u32>,
}

/// 答卷列表与文本答案分页共用版本、时间范围与分页参数。
#[derive(Debug, Deserialize, ToSchema)]
pub(crate) struct ResponseListQuery {
    #[serde(flatten)]
    pub(crate) filter: ReportFilter,
    #[serde(flatten)]
    pagination: Pagination,
}

/// 双题交叉分析查询参数：复用报表筛选条件并指定行题、列题及可选矩阵子行。
#[derive(Debug, Deserialize, ToSchema)]
pub(crate) struct CrossTabQuery {
    #[serde(flatten)]
    pub(crate) filter: ReportFilter,
    /// 分组行题 UUID（自变量）。
    pub(crate) row_question_id: Uuid,
    /// 统计列题 UUID（因变量）。
    pub(crate) col_question_id: Uuid,
    /// 分组行题为矩阵题时必须指定的子问题行 UUID。
    #[serde(default)]
    pub(crate) row_sub_id: Option<Uuid>,
    /// 统计列题为矩阵题时必须指定的子问题行 UUID。
    #[serde(default)]
    pub(crate) col_sub_id: Option<Uuid>,
}

/// 发布版本及本次报表实际使用的时间范围。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub(crate) struct ReportSelection {
    pub(crate) version_id: Uuid,
    pub(crate) version_number: i32,
    /// 所有返回时间与自然日趋势的展示时区。
    pub(crate) timezone: &'static str,
    pub(crate) from: Option<DateTime<FixedOffset>>,
    pub(crate) to: Option<DateTime<FixedOffset>>,
}

/// 列表不返回内部填写者账号、幂等作用域或哈希。
#[derive(Serialize, ToSchema)]
struct ResponseSummary {
    receipt_id: Uuid,
    submitted_at: DateTime<FixedOffset>,
    /// `complete` 为正常完成；`screen_out` 为筛选结束，同样计入总数但不计入各题分母。
    outcome: Outcome,
    channel: Option<String>,
    /// 填答耗时（毫秒）；未上报时为 null。
    duration_ms: Option<i64>,
}

#[derive(Serialize, ToSchema)]
struct ResponsePage {
    #[serde(flatten)]
    selection: ReportSelection,
    #[serde(flatten)]
    page: Page<ResponseSummary>,
}

/// 题面是提交所绑定的不可变发布版本，不是最新草稿或最新版本。
#[derive(Serialize, ToSchema)]
struct ResponseDetail {
    receipt_id: Uuid,
    version_id: Uuid,
    version_number: i32,
    submitted_at: DateTime<FixedOffset>,
    timezone: &'static str,
    #[schema(value_type = Document)]
    document: Arc<Document>,
    /// 题目 UUID 到规范化答案；未回答的可选题没有对应键。
    answers: BTreeMap<Uuid, Value>,
    /// 每题区分已答、适用未答和规则跳过；提交时持久化，读取时不重算。
    question_states: BTreeMap<Uuid, AnswerState>,
    /// 该答卷的流程终点。
    outcome: Outcome,
    /// 可选轻量分发渠道标签。
    channel: Option<String>,
    /// 填答耗时（毫秒）；未上报时为 null。
    duration_ms: Option<i64>,
}

/// 过滤后有效完成样本的填答耗时摘要（毫秒，仅统计非空 `duration_ms`）。
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub(crate) struct DurationSummary {
    pub(crate) count: u64,
    pub(crate) mean_ms: Option<f64>,
    pub(crate) median_ms: Option<f64>,
    pub(crate) min_ms: Option<i64>,
    pub(crate) max_ms: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct DailyCount {
    /// Asia/Shanghai 自然日；没有提交的日期省略，等价于该日数量为 0。
    pub(crate) date: NaiveDate,
    pub(crate) count: u64,
    pub(crate) complete_count: u64,
    pub(crate) screen_out_count: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub(crate) struct ChannelCount {
    /// 未携带渠道参数的直达样本为 `null`。
    pub(crate) channel: Option<String>,
    pub(crate) total_count: u64,
    pub(crate) complete_count: u64,
    pub(crate) screen_out_count: u64,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct OptionFrequency {
    pub(crate) option_id: Uuid,
    pub(crate) label: String,
    pub(crate) count: u64,
    /// 频次 / 本题 `answered_count`，取值 0..1；分母为 0 时为 null。
    pub(crate) proportion: Option<f64>,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct RatingFrequency {
    pub(crate) value: i32,
    pub(crate) count: u64,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct TextResponse {
    pub(crate) receipt_id: Uuid,
    pub(crate) submitted_at: DateTime<FixedOffset>,
    /// 原始文本，不自动判断情感或回答有效性。
    pub(crate) value: String,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct MatrixColumnSummary {
    pub(crate) option_id: Uuid,
    pub(crate) label: String,
    pub(crate) score: i32,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct MatrixRowStatistics {
    pub(crate) row_id: Uuid,
    pub(crate) label: String,
    pub(crate) answered_count: u64,
    pub(crate) unanswered_count: u64,
    pub(crate) options: Vec<OptionFrequency>,
    pub(crate) mean: Option<f64>,
}

/// 七种题型按实际类型返回对应统计，不使用无意义的通用空字段。
///
/// 文本答案正文不随统计返回，改用按题目分页的文本答案接口读取。
#[derive(Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum QuestionStatisticsData {
    SingleChoice {
        options: Vec<OptionFrequency>,
    },
    MultipleChoice {
        options: Vec<OptionFrequency>,
        /// 多选占比分母仍是回答本题的答卷数，合计可以超过 100%。
        proportion_note: &'static str,
    },
    Text {},
    Textarea {},
    Number {
        /// 排除缺失值，合法 0 参与；无有效回答时为 null。
        mean: Option<f64>,
        min: Option<f64>,
        max: Option<f64>,
    },
    Rating {
        min: i32,
        max: i32,
        /// 按分值升序排列；只返回实际出现过的分值，避免跨度过大的评分范围构造稀疏零桶。
        distribution: Vec<RatingFrequency>,
        /// 排除缺失值，合法 0 参与；无有效回答时为 null。
        mean: Option<f64>,
    },
    MatrixSingle {
        columns: Vec<MatrixColumnSummary>,
        rows: Vec<MatrixRowStatistics>,
        /// 整题各子行均值的总体算术平均；无有效回答时为 null。
        overall_mean: Option<f64>,
    },
}

#[derive(Serialize, ToSchema)]
pub(crate) struct QuestionStatistics {
    pub(crate) question_id: Uuid,
    pub(crate) title: String,
    /// 真正回答本题的完成答卷数，不包括缺失值。
    pub(crate) answered_count: u64,
    /// 进入有效路径且可见的完成答卷数，等于已答加适用未答。
    pub(crate) applicable_count: u64,
    /// 适用但没有回答的完成答卷数。
    pub(crate) unanswered_count: u64,
    /// 被分支或显示规则跳过的完成答卷数。
    pub(crate) skipped_count: u64,
    #[serde(flatten)]
    pub(crate) statistics: QuestionStatisticsData,
}

#[derive(Serialize, ToSchema)]
struct StatisticsResponse {
    #[serde(flatten)]
    selection: ReportSelection,
    /// 本次筛选下的全部正式提交数，等于完成数加筛选结束数。
    total_count: u64,
    /// `outcome = complete` 的样本数；各题统计与分母只使用这些样本。
    complete_count: u64,
    /// `outcome = screen_out` 的样本数；计入总数与趋势，不计入各题统计。
    screen_out_count: u64,
    /// 有效完成率 `complete_count / total_count`；无提交时为 null。
    completion_rate: Option<f64>,
    /// 甄别淘汰率 `screen_out_count / total_count`；无提交时为 null。
    screen_out_rate: Option<f64>,
    /// 同版本、同时间与渠道范围内，因未达到 `min_duration_seconds` 被排除的正式提交份数。
    excluded_fast_count: u64,
    /// 过滤后有效完成样本的填答耗时摘要。
    duration_summary: DurationSummary,
    /// 按上海自然日统计全部正式提交及完成/甄别双序列。
    trend: Vec<DailyCount>,
    /// 按渠道维度聚合的样本分布（按总提交数降序）。
    channels: Vec<ChannelCount>,
    questions: Vec<QuestionStatistics>,
}

/// 双题交叉列联分析与 Pearson 卡方独立性检验响应。
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub(crate) struct CrossTabResponse {
    #[serde(flatten)]
    pub(crate) selection: ReportSelection,
    pub(crate) sample_summary: CrossTabSampleSummary,
    pub(crate) row_question: CrossTabQuestionMeta,
    pub(crate) col_question: CrossTabQuestionMeta,
    pub(crate) columns: Vec<CrossTabColumn>,
    pub(crate) rows: Vec<CrossTabRow>,
    pub(crate) column_totals: Vec<CrossTabColumnTotal>,
    pub(crate) chi_square: Option<CrossTabChiSquare>,
    pub(crate) chi_square_note: Option<String>,
}

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_responses))
        .routes(routes!(response_detail))
        .routes(routes!(question_responses))
        .routes(routes!(statistics))
        .routes(routes!(export_csv))
        .routes(routes!(cross_tab))
        .routes(routes!(cross_tab_csv))
}

/// 分页查看本人问卷答卷
///
/// 按提交时间升序、回执 UUID 升序稳定排列；总数与分页分别查询。
/// 每行带 `outcome`（`complete` / `screen_out`）。管理员也只能读取自己拥有的问卷；
/// 省略 `version_id` 且问卷未发布时返回 409。
#[utoipa::path(
    get, path = "/api/surveys/{id}/responses", tag = "答卷与报表",
    params(
        ("id" = Uuid, Path, description = "本人问卷 UUID"),
        ReportFilter,
        Pagination
    ),
    responses(
        (status = 200, description = "选定版本的答卷分页，时间为 +08:00", body = ResponsePage),
        (status = 400, description = "路径或查询参数格式错误", body = ErrorResponse),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "问卷或版本不可访问", body = ErrorResponse),
        (status = 409, description = "问卷尚无发布版本，code=not_published", body = ErrorResponse),
        (status = 422, description = "分页范围或时间区间无效", body = ErrorResponse),
        (status = 500, description = "服务内部错误", body = ErrorResponse)
    ),
    security(("cookieAuth" = []))
)]
async fn list_responses(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<ResponseListQuery>,
) -> AppResult<Json<ResponsePage>> {
    let bounds = query.pagination.bounds()?;
    let range = TimeRange::parse(&query.filter)?;
    let min_duration_ms = parse_min_duration_ms(query.filter.min_duration_seconds)?;
    let channel = ChannelFilter::parse(query.filter.channel.as_deref())?;
    let (version_id, version_number) =
        selected_version_meta(&state.db, user.id, id, query.filter.version_id).await?;
    let responses = filtered_responses(
        id,
        version_id,
        &range,
        &channel,
        query.filter.outcome,
        min_duration_ms,
    );
    let total = responses.clone().count(&state.db).await?;
    let rows = responses
        .select_only()
        .columns([
            response::Column::Id,
            response::Column::SubmittedAt,
            response::Column::Outcome,
            response::Column::Channel,
            response::Column::DurationMs,
        ])
        .order_by_asc(response::Column::SubmittedAt)
        .order_by_asc(response::Column::Id)
        .offset(bounds.offset)
        .limit(bounds.limit)
        .into_model::<ResponseHead>()
        .all(&state.db)
        .await?;
    Ok(Json(ResponsePage {
        selection: range.selection(version_id, version_number),
        page: Page::new(
            rows.into_iter()
                .map(|row| ResponseSummary {
                    receipt_id: row.id,
                    submitted_at: row.submitted_at.with_timezone(&SHANGHAI_OFFSET),
                    outcome: row.outcome,
                    channel: row.channel,
                    duration_ms: row.duration_ms,
                })
                .collect(),
            total,
            bounds,
        ),
    }))
}

/// 查看本人问卷的一份答卷及原始版本题面
///
/// 不受当前发布版本、关闭或归档状态影响；不暴露填写者账号和幂等秘密。
/// 三态读取提交时持久化的结果，因此历史答卷与当时的规则判定一致。
#[utoipa::path(
    get, path = "/api/surveys/{id}/responses/{receipt_id}", tag = "答卷与报表",
    params(
        ("id" = Uuid, Path, description = "本人问卷 UUID"),
        ("receipt_id" = Uuid, Path, description = "答卷回执 UUID")
    ),
    responses(
        (status = 200, description = "原版本题面与完整答案，提交时间为 +08:00", body = ResponseDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "问卷或答卷不可访问", body = ErrorResponse),
        (status = 400, description = "路径参数格式错误", body = ErrorResponse),
        (status = 500, description = "服务内部错误", body = ErrorResponse)
    ),
    security(("cookieAuth" = []))
)]
async fn response_detail(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath((id, receipt_id)): ApiPath<(Uuid, Uuid)>,
) -> AppResult<Json<ResponseDetail>> {
    repository::owned_survey_meta(&state.db, user.id, id).await?;
    // 显式投影需要的字段，连查询结果也不携带内部身份或幂等哈希。
    let row = response::Entity::find_by_id(receipt_id)
        .filter(response::Column::SurveyId.eq(id))
        .select_only()
        .columns([
            response::Column::Id,
            response::Column::VersionId,
            response::Column::SubmittedAt,
            response::Column::Answers,
            response::Column::QuestionStates,
            response::Column::Outcome,
            response::Column::Channel,
            response::Column::DurationMs,
        ])
        .into_model::<ResponseContent>()
        .one(&state.db)
        .await?
        .ok_or_else(AppError::not_found)?;
    // 版本不可变且受 `(survey_id, version_id)` 外键约束；已查出的答卷必有对应版本。
    let version = repository::load_version(&state.db, &state.versions, id, row.version_id)
        .await?
        .ok_or_else(|| AppError::internal("response version is missing"))?;
    Ok(Json(ResponseDetail {
        receipt_id: row.id,
        version_id: version.id,
        version_number: version.number,
        submitted_at: row.submitted_at.with_timezone(&SHANGHAI_OFFSET),
        timezone: TIMEZONE,
        document: version.prepared.document_arc(),
        answers: serde_json::from_value(row.answers)?,
        question_states: serde_json::from_value(row.question_states)?,
        outcome: row.outcome,
        channel: row.channel,
        duration_ms: row.duration_ms,
    }))
}

/// 分页读取某道文本题的答案正文
///
/// 只返回 `outcome = complete` 的答卷；`version_id` 省略时使用当前发布版本。
/// 题目必须属于该版本且为 `text` / `textarea`，否则返回 404 或 422。
/// 文本过滤与分页都在 PostgreSQL 完成，不会把整表答卷读入内存。
#[utoipa::path(
    get, path = "/api/surveys/{id}/questions/{question_id}/responses", tag = "答卷与报表",
    params(
        ("id" = Uuid, Path, description = "本人问卷 UUID"),
        ("question_id" = Uuid, Path, description = "文本题目 UUID"),
        ReportFilter,
        Pagination
    ),
    responses(
        (status = 200, description = "按提交时间升序的文本答案分页", body = Page<TextResponse>),
        (status = 400, description = "路径或查询参数格式错误", body = ErrorResponse),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "问卷、版本或题目不可访问", body = ErrorResponse),
        (status = 409, description = "问卷尚无发布版本，code=not_published", body = ErrorResponse),
        (status = 422, description = "题目不是文本题、分页或时间区间无效", body = ErrorResponse),
        (status = 500, description = "服务内部错误", body = ErrorResponse)
    ),
    security(("cookieAuth" = []))
)]
async fn question_responses(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath((id, question_id)): ApiPath<(Uuid, Uuid)>,
    ApiQuery(query): ApiQuery<ResponseListQuery>,
) -> AppResult<Json<Page<TextResponse>>> {
    let bounds = query.pagination.bounds()?;
    let range = TimeRange::parse(&query.filter)?;
    let min_duration_ms = parse_min_duration_ms(query.filter.min_duration_seconds)?;
    let survey = repository::owned_survey_meta(&state.db, user.id, id).await?;
    let version_id = resolve_version_id(survey.current_version_id, query.filter.version_id)?;
    let version = repository::load_version(&state.db, &state.versions, id, version_id)
        .await?
        .ok_or_else(AppError::not_found)?;
    let is_text = version
        .prepared
        .document()
        .questions
        .iter()
        .find(|question| question.id == question_id)
        .map(|question| {
            matches!(
                &question.kind,
                QuestionKind::Text { .. } | QuestionKind::Textarea { .. }
            )
        })
        .ok_or_else(AppError::not_found)?;
    if !is_text {
        return Err(AppError::validation(
            "该题目不是文本题，不能按文本答案分页读取",
        ));
    }
    // JSONB 存在性过滤与分页都交给 PostgreSQL；只投影当前页需要的三列。
    let question_key = question_id.to_string();
    let channel = ChannelFilter::parse(query.filter.channel.as_deref())?;
    let responses = filtered_responses(
        id,
        version_id,
        &range,
        &channel,
        Some(Outcome::Complete),
        min_duration_ms,
    )
    .filter(Expr::cust_with_values(
        "\"responses\".\"answers\" ? $1",
        [question_key.clone()],
    ));
    let total = responses.clone().count(&state.db).await?;
    let rows = responses
        .select_only()
        .columns([response::Column::Id, response::Column::SubmittedAt])
        .column_as(
            Expr::cust_with_values("\"responses\".\"answers\" -> $1", [question_key]),
            "answer",
        )
        .order_by_asc(response::Column::SubmittedAt)
        .order_by_asc(response::Column::Id)
        .offset(bounds.offset)
        .limit(bounds.limit)
        .into_model::<TextRow>()
        .all(&state.db)
        .await?;
    let items = rows
        .into_iter()
        .map(|row| -> AppResult<TextResponse> {
            let Value::String(value) = row.answer else {
                return Err(invalid_stored_answer());
            };
            Ok(TextResponse {
                receipt_id: row.id,
                submitted_at: row.submitted_at.with_timezone(&SHANGHAI_OFFSET),
                value,
            })
        })
        .collect::<AppResult<Vec<_>>>()?;
    Ok(Json(Page::new(items, total, bounds)))
}

/// 统计本人问卷选定版本
///
/// 总数、完成数、筛选结束数、趋势与各题分布都由一次固定结果计算，不会混合版本。
/// `total_count = complete_count + screen_out_count`；趋势按全部正式提交的上海自然日分组。
/// 各题分布、均值与三态计数只统计 `outcome = complete` 的样本，页面必须清晰标明该口径。
/// 选择题占比以该题有效回答数为分母，多选占比之和可超过 100%。
/// 缺失不参与数值统计，合法 0 参与；零分母的占比和均值返回 null。
/// 适用数等于已答加适用未答；适用数加规则跳过数等于完成样本数。
#[utoipa::path(
    get, path = "/api/surveys/{id}/statistics", tag = "答卷与报表",
    params(("id" = Uuid, Path, description = "本人问卷 UUID"), ReportFilter),
    responses(
        (status = 200, description = "完成样本统计；趋势含筛选结束", body = StatisticsResponse),
        (status = 400, description = "路径或查询参数格式错误", body = ErrorResponse),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "问卷或版本不可访问", body = ErrorResponse),
        (status = 409, description = "问卷尚无发布版本，code=not_published", body = ErrorResponse),
        (status = 422, description = "时间格式或时间区间无效", body = ErrorResponse),
        (status = 500, description = "服务内部错误", body = ErrorResponse)
    ),
    security(("cookieAuth" = []))
)]
async fn statistics(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(filter): ApiQuery<ReportFilter>,
) -> AppResult<Json<StatisticsResponse>> {
    let range = TimeRange::parse(&filter)?;
    let min_duration_ms = parse_min_duration_ms(filter.min_duration_seconds)?;
    let channel = ChannelFilter::parse(filter.channel.as_deref())?;
    let survey = repository::owned_survey_meta(&state.db, user.id, id).await?;
    let version_id = resolve_version_id(survey.current_version_id, filter.version_id)?;
    // 校验版本归属并编译题面；答卷随后按同一版本读取，解码与汇总交给阻塞线程。
    // 统计概览保留完整的完成/甄别漏斗，不应用 filter.outcome。
    let version = repository::load_version(&state.db, &state.versions, id, version_id)
        .await?
        .ok_or_else(AppError::not_found)?;
    let excluded_fast_count = if let Some(min_ms) = min_duration_ms {
        filtered_responses(id, version_id, &range, &channel, None, None)
            .filter(
                Condition::any()
                    .add(response::Column::DurationMs.is_null())
                    .add(response::Column::DurationMs.lt(min_ms)),
            )
            .count(&state.db)
            .await?
    } else {
        0
    };
    let version_number = version.number;
    let document = version.prepared.document_arc();
    let with_states = document.logic.is_some();
    let base_query = filtered_responses(id, version_id, &range, &channel, None, min_duration_ms)
        .order_by_asc(response::Column::SubmittedAt)
        .order_by_asc(response::Column::Id);
    // 无规则版本不拉取也不解析 `question_states`；直接消费 JSONB 对象避免整行重建 BTreeMap。
    let summary = if with_states {
        let stored = base_query
            .select_only()
            .columns(STORED_COLUMNS)
            .into_model::<StoredResponseRow>()
            .all(&state.db)
            .await?;
        tokio::task::spawn_blocking(move || summarize_report(&document, &stored))
            .await
            .map_err(|error| AppError::internal(error))??
    } else {
        let stored = base_query
            .select_only()
            .columns(PLAIN_STORED_COLUMNS)
            .into_model::<PlainStoredRow>()
            .all(&state.db)
            .await?;
        tokio::task::spawn_blocking(move || summarize_report(&document, &stored))
            .await
            .map_err(|error| AppError::internal(error))??
    };
    Ok(Json(StatisticsResponse {
        selection: range.selection(version_id, version_number),
        total_count: summary.total_count,
        complete_count: summary.complete_count,
        screen_out_count: summary.screen_out_count,
        completion_rate: summary.completion_rate,
        screen_out_rate: summary.screen_out_rate,
        excluded_fast_count,
        duration_summary: summary.duration_summary,
        trend: summary.trend,
        channels: summary.channels,
        questions: summary.questions,
    }))
}

/// 导出本人问卷选定版本的 UTF-8 CSV
///
/// 每次下载重新认证并校验归属；按 `(submitted_at, id)` 键集每 500 行批量读取，逐批编码后按序拼装响应体。
/// 表头固定为回执、流程终点、版本、提交时间（Asia/Shanghai +08:00），随后是题目 UUID 与标题；
/// 带规则的版本在每题后增加状态列。多选是一个字段内的 JSON 数组，缺失留空。
/// 所有字段统一防护公式注入，再按 CSV 规则转义；数据库按 500 行分批读取，
/// 但编码后的 CSV 仍在内存中拼成整体后才返回。
#[utoipa::path(
    get, path = "/api/surveys/{id}/export.csv", tag = "答卷与报表",
    params(("id" = Uuid, Path, description = "本人问卷 UUID"), ReportFilter),
    responses(
        (status = 200, description = "UTF-8 CSV；公式风险单元格以单引号作为文本保护", body = String,
            content_type = "text/csv; charset=utf-8",
            headers(("Content-Disposition" = String, description = "attachment，文件名只使用问卷和版本 UUID"))),
        (status = 400, description = "路径或查询参数格式错误", body = ErrorResponse),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "问卷或版本不可访问", body = ErrorResponse),
        (status = 409, description = "问卷尚无发布版本，code=not_published", body = ErrorResponse),
        (status = 422, description = "时间格式或时间区间无效", body = ErrorResponse),
        (status = 500, description = "服务内部错误", body = ErrorResponse)
    ),
    security(("cookieAuth" = []))
)]
async fn export_csv(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(filter): ApiQuery<ReportFilter>,
) -> AppResult<Response> {
    let range = TimeRange::parse(&filter)?;
    let min_duration_ms = parse_min_duration_ms(filter.min_duration_seconds)?;
    let channel = ChannelFilter::parse(filter.channel.as_deref())?;
    let outcome = filter.outcome;
    let survey = repository::owned_survey_meta(&state.db, user.id, id).await?;
    let version_id = resolve_version_id(survey.current_version_id, filter.version_id)?;
    let version = repository::load_version(&state.db, &state.versions, id, version_id)
        .await?
        .ok_or_else(AppError::not_found)?;
    let document = version.prepared.document_arc();
    let version_number = version.number;
    let with_states = document.logic.is_some();
    // 表头只编码一次，随后按 `(submitted_at, id)` 键集每 500 行读取一批；
    // 批次有界，既不会把整表答案一次性读入，也不会重复解析版本题面。
    // BOM 只在导出入口写入，让电子表格正确识别 UTF-8；内部编码函数不感知响应封装。
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend_from_slice(&encode_csv_header(&document)?);
    let mut cursor: Option<(DateTime<Utc>, Uuid)> = None;
    loop {
        let stored = fetch_export_batch(
            &state.db,
            id,
            version_id,
            &range,
            &channel,
            outcome,
            min_duration_ms,
            cursor,
            EXPORT_BATCH_ROWS,
            with_states,
        )
        .await?;
        let (batch_len, last_cursor) = match &stored {
            ExportBatch::Plain(rows) => (
                rows.len(),
                rows.last().map(|row| (row.submitted_at, row.id)),
            ),
            ExportBatch::WithStates(rows) => (
                rows.len(),
                rows.last().map(|row| (row.submitted_at, row.id)),
            ),
        };
        let Some(next_cursor) = last_cursor else {
            break;
        };
        cursor = Some(next_cursor);
        let batch_is_partial = (batch_len as u64) < EXPORT_BATCH_ROWS;
        let document = Arc::clone(&document);
        let batch = tokio::task::spawn_blocking(move || match &stored {
            ExportBatch::Plain(rows) => {
                encode_csv_rows(&document, version_id, version_number, rows)
            }
            ExportBatch::WithStates(rows) => {
                encode_csv_rows(&document, version_id, version_number, rows)
            }
        })
        .await
        .map_err(|error| AppError::internal(error))??;
        bytes.extend_from_slice(&batch);
        if batch_is_partial {
            break;
        }
    }
    let mut response = Response::new(Body::from(bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"survey-{id}-{version_id}.csv\""
        ))
        .map_err(|error| AppError::internal(error))?,
    );
    // no-store / nosniff 由 security::guard 统一添加，这里不重复维护。
    Ok(response)
}

/// 双题交叉列联分析与 Pearson 卡方独立性检验
///
/// 仅统计选定版本下 `outcome = complete` 且满足时间、渠道与最短耗时过滤条件的样本。
/// 任一题被规则跳过的样本计入 `excluded_skipped_count` 且绝不混入未答或列联表分母。
/// 只读查询不加行锁，列联聚合与卡方检验在阻塞线程池中执行。
#[utoipa::path(
    get, path = "/api/surveys/{id}/cross-tab", tag = "答卷与报表",
    params(
        ("id" = Uuid, Path, description = "本人问卷 UUID"),
        ReportFilter,
        ("row_question_id" = Uuid, Query, description = "分组行题 UUID（单选、多选、矩阵量表子行或跨度 <= 20 的评分题）"),
        ("col_question_id" = Uuid, Query, description = "统计列题 UUID（单选、多选、矩阵量表子行、跨度 <= 20 的评分题或数字题）"),
        ("row_sub_id" = Option<Uuid>, Query, description = "分组行题为矩阵题时必须指定的子行 UUID"),
        ("col_sub_id" = Option<Uuid>, Query, description = "统计列题为矩阵题时必须指定的子行 UUID")
    ),
    responses(
        (status = 200, description = "双题交叉列联表、分组数值统计与卡方检验结果", body = CrossTabResponse),
        (status = 400, description = "路径或查询参数格式错误", body = ErrorResponse),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "问卷、版本或题目不可访问", body = ErrorResponse),
        (status = 409, description = "问卷尚无发布版本，code=not_published", body = ErrorResponse),
        (status = 422, description = "题型不支持、同一题自身交叉或筛选参数无效", body = ErrorResponse),
        (status = 500, description = "服务内部错误", body = ErrorResponse)
    ),
    security(("cookieAuth" = []))
)]
async fn cross_tab(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<CrossTabQuery>,
) -> AppResult<Json<CrossTabResponse>> {
    let (response, _) = load_cross_tab(&state, user.id, id, &query).await?;
    Ok(Json(response))
}

/// 导出双题交叉列联分析 UTF-8 BOM CSV
///
/// 复用与 `GET /api/surveys/{id}/cross-tab` 完全一致的筛选与统计口径，
/// 依次输出样本三态与过滤说明、列联频次与行/列占比、分组数值均值（若适用）及 Pearson 卡方摘要，
/// 所有单元格均执行公式注入防护。
#[utoipa::path(
    get, path = "/api/surveys/{id}/cross-tab.csv", tag = "答卷与报表",
    params(
        ("id" = Uuid, Path, description = "本人问卷 UUID"),
        ReportFilter,
        ("row_question_id" = Uuid, Query, description = "分组行题 UUID（单选、多选、矩阵量表子行或跨度 <= 20 的评分题）"),
        ("col_question_id" = Uuid, Query, description = "统计列题 UUID（单选、多选、矩阵量表子行、跨度 <= 20 的评分题或数字题）"),
        ("row_sub_id" = Option<Uuid>, Query, description = "分组行题为矩阵题时必须指定的子行 UUID"),
        ("col_sub_id" = Option<Uuid>, Query, description = "统计列题为矩阵题时必须指定的子行 UUID")
    ),
    responses(
        (status = 200, description = "UTF-8 BOM CSV；所有单元格均防护公式注入", body = String,
            content_type = "text/csv; charset=utf-8",
            headers(("Content-Disposition" = String, description = "attachment，文件名只使用问卷和版本 UUID"))),
        (status = 400, description = "路径或查询参数格式错误", body = ErrorResponse),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "问卷、版本或题目不可访问", body = ErrorResponse),
        (status = 409, description = "问卷尚无发布版本，code=not_published", body = ErrorResponse),
        (status = 422, description = "题型不支持、同一题自身交叉或筛选参数无效", body = ErrorResponse),
        (status = 500, description = "服务内部错误", body = ErrorResponse)
    ),
    security(("cookieAuth" = []))
)]
async fn cross_tab_csv(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(query): ApiQuery<CrossTabQuery>,
) -> AppResult<Response> {
    let (result, channel) = load_cross_tab(&state, user.id, id, &query).await?;
    let version_id = result.selection.version_id;
    let min_duration_seconds = query.filter.min_duration_seconds;
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    let encoded = tokio::task::spawn_blocking(move || {
        encode_cross_tab_csv(&result, &channel, min_duration_seconds)
    })
    .await
    .map_err(|error| AppError::internal(error))??;
    bytes.extend_from_slice(&encoded);
    let mut response = Response::new(Body::from(bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"crosstab-{id}-{version_id}.csv\""
        ))
        .map_err(|error| AppError::internal(error))?,
    );
    Ok(response)
}

async fn load_cross_tab(
    state: &AppState,
    owner_id: Uuid,
    survey_id: Uuid,
    query: &CrossTabQuery,
) -> AppResult<(CrossTabResponse, ChannelFilter)> {
    let range = TimeRange::parse(&query.filter)?;
    let min_duration_ms = parse_min_duration_ms(query.filter.min_duration_seconds)?;
    let channel = ChannelFilter::parse(query.filter.channel.as_deref())?;
    let survey = repository::owned_survey_meta(&state.db, owner_id, survey_id).await?;
    let version_id = resolve_version_id(survey.current_version_id, query.filter.version_id)?;
    let version = repository::load_version(&state.db, &state.versions, survey_id, version_id)
        .await?
        .ok_or_else(AppError::not_found)?;
    // 查答卷之前一次性校验两题归属、题型与矩阵子行并构建执行计划，非法请求快速返回 404/422。
    let plan = CrossTabPlan::parse(
        &version.prepared.document().questions,
        query.row_question_id,
        query.row_sub_id,
        query.col_question_id,
        query.col_sub_id,
    )?;
    // 交叉分析只统计有效完成样本；无规则版本不查询 `question_states` 列。
    let with_states = version.prepared.document().logic.is_some();
    let base_query = filtered_responses(
        survey_id,
        version_id,
        &range,
        &channel,
        Some(Outcome::Complete),
        min_duration_ms,
    );
    enum CrossTabRows {
        Plain(Vec<Value>),
        WithStates(Vec<CrossTabStoredRow>),
    }
    let rows = if with_states {
        CrossTabRows::WithStates(
            base_query
                .select_only()
                .columns([response::Column::Answers, response::Column::QuestionStates])
                .into_model::<CrossTabStoredRow>()
                .all(&state.db)
                .await?,
        )
    } else {
        CrossTabRows::Plain(
            base_query
                .select_only()
                .column(response::Column::Answers)
                .into_tuple::<Value>()
                .all(&state.db)
                .await?,
        )
    };
    let computed = tokio::task::spawn_blocking(move || {
        let row_key = plan.row_key();
        let col_key = plan.col_key();
        match &rows {
            CrossTabRows::Plain(stored) => {
                let mut samples = Vec::with_capacity(stored.len());
                for item in stored {
                    let answers = item.as_object().ok_or_else(invalid_stored_answer)?;
                    let row_answer = answers.get(row_key);
                    let col_answer = answers.get(col_key);
                    samples.push(CrossTabSample {
                        row_state: if row_answer.is_some() {
                            AnswerState::Answered
                        } else {
                            AnswerState::Unanswered
                        },
                        row_answer,
                        col_state: if col_answer.is_some() {
                            AnswerState::Answered
                        } else {
                            AnswerState::Unanswered
                        },
                        col_answer,
                    });
                }
                plan.compute(&samples)
            }
            CrossTabRows::WithStates(stored) => {
                let mut samples = Vec::with_capacity(stored.len());
                for item in stored {
                    let answers = item.answers.as_object().ok_or_else(invalid_stored_answer)?;
                    let states = item
                        .question_states
                        .as_object()
                        .ok_or_else(invalid_stored_answer)?;
                    samples.push(CrossTabSample {
                        row_state: parse_stored_answer_state(states, row_key)?,
                        row_answer: answers.get(row_key),
                        col_state: parse_stored_answer_state(states, col_key)?,
                        col_answer: answers.get(col_key),
                    });
                }
                plan.compute(&samples)
            }
        }
    })
    .await
    .map_err(|error| AppError::internal(error))??;

    let response = CrossTabResponse {
        selection: range.selection(version_id, version.number),
        sample_summary: computed.sample_summary,
        row_question: computed.row_question,
        col_question: computed.col_question,
        columns: computed.columns,
        rows: computed.rows,
        column_totals: computed.column_totals,
        chi_square: computed.chi_square,
        chi_square_note: computed.chi_square_note,
    };
    Ok((response, channel))
}

fn parse_stored_answer_state(
    states: &serde_json::Map<String, Value>,
    question_key: &str,
) -> AppResult<AnswerState> {
    let text = states
        .get(question_key)
        .and_then(Value::as_str)
        .ok_or_else(invalid_stored_answer)?;
    match text {
        "answered" => Ok(AnswerState::Answered),
        "unanswered" => Ok(AnswerState::Unanswered),
        "skipped" => Ok(AnswerState::Skipped),
        _ => Err(invalid_stored_answer()),
    }
}

/// 校验并换算最短填答耗时阈值（秒 -> 毫秒）；`None` 或 `Some(0)` 表示不启用过滤。
pub(crate) fn parse_min_duration_ms(min_duration_seconds: Option<u32>) -> AppResult<Option<i64>> {
    match min_duration_seconds {
        None | Some(0) => Ok(None),
        Some(seconds) if seconds <= MAX_MIN_DURATION_SECONDS => {
            Ok(Some(i64::from(seconds) * 1_000))
        }
        Some(_) => Err(AppError::validation("最短填答耗时阈值须在 0—86400 秒之间")),
    }
}

pub(crate) struct TimeRange {
    pub(crate) from: Option<DateTime<Utc>>,
    pub(crate) to: Option<DateTime<Utc>>,
}

impl TimeRange {
    pub(crate) fn parse(filter: &ReportFilter) -> AppResult<Self> {
        fn timestamp(value: &str) -> AppResult<DateTime<Utc>> {
            DateTime::parse_from_rfc3339(value)
                .map(|time| time.with_timezone(&Utc))
                .map_err(|_| AppError::validation("时间必须是包含时区的 RFC3339 格式"))
        }
        let from = filter.from.as_deref().map(timestamp).transpose()?;
        let to = filter.to.as_deref().map(timestamp).transpose()?;
        if let (Some(from), Some(to)) = (from, to)
            && from >= to
        {
            return Err(AppError::validation("开始时间必须早于结束时间"));
        }
        Ok(Self { from, to })
    }

    pub(crate) fn selection(&self, version_id: Uuid, version_number: i32) -> ReportSelection {
        ReportSelection {
            version_id,
            version_number,
            timezone: TIMEZONE,
            from: self.from.map(|time| time.with_timezone(&SHANGHAI_OFFSET)),
            to: self.to.map(|time| time.with_timezone(&SHANGHAI_OFFSET)),
        }
    }
}

/// 显式版本优先；省略时回退到当前发布版本。未发布问卷没有可读取的答卷版本。
pub(crate) fn resolve_version_id(
    current_version_id: Option<Uuid>,
    version_id: Option<Uuid>,
) -> AppResult<Uuid> {
    version_id
        .or(current_version_id)
        .ok_or_else(|| AppError::conflict("not_published", "问卷尚未发布，没有可查看的答卷版本"))
}

/// 答卷列表只需要版本 ID 与编号，不加载版本题面 JSONB。
async fn selected_version_meta(
    db: &impl ConnectionTrait,
    owner_id: Uuid,
    survey_id: Uuid,
    version_id: Option<Uuid>,
) -> AppResult<(Uuid, i32)> {
    let survey = repository::owned_survey_meta(db, owner_id, survey_id).await?;
    let version_id = resolve_version_id(survey.current_version_id, version_id)?;
    version::Entity::find_by_id(version_id)
        .filter(version::Column::SurveyId.eq(survey_id))
        .select_only()
        .columns([version::Column::Id, version::Column::Number])
        .into_tuple::<(Uuid, i32)>()
        .one(db)
        .await?
        .ok_or_else(AppError::not_found)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChannelFilter {
    All,
    Direct,
    Named(String),
}

impl ChannelFilter {
    /// 解析渠道筛选参数：`None` 或空串不过滤，`"__direct__"` 匹配 `channel IS NULL`，
    /// 其余具名渠道经提交渠道标签规则校验后按字面精确匹配。
    pub(crate) fn parse(raw: Option<&str>) -> AppResult<Self> {
        match raw {
            None | Some("") => Ok(Self::All),
            Some(DIRECT_CHANNEL_FILTER) => Ok(Self::Direct),
            Some(name) => {
                crate::submissions::validate_channel(Some(name))?;
                Ok(Self::Named(name.to_owned()))
            }
        }
    }
}

#[derive(FromQueryResult)]
struct ResponseHead {
    id: Uuid,
    submitted_at: DateTime<Utc>,
    outcome: Outcome,
    channel: Option<String>,
    duration_ms: Option<i64>,
}

#[derive(FromQueryResult)]
struct ResponseContent {
    id: Uuid,
    version_id: Uuid,
    submitted_at: DateTime<Utc>,
    answers: Value,
    question_states: Value,
    outcome: Outcome,
    channel: Option<String>,
    duration_ms: Option<i64>,
}

#[derive(FromQueryResult)]
struct TextRow {
    id: Uuid,
    submitted_at: DateTime<Utc>,
    answer: Value,
}

/// 交叉分析专用的最小列投影：仅读取答案与三态两列。
#[derive(FromQueryResult)]
struct CrossTabStoredRow {
    answers: Value,
    question_states: Value,
}

/// 无规则版本导出与统计共用的持久化行投影：不拉取 `question_states`，也不携带填写者身份或幂等哈希。
#[derive(FromQueryResult)]
struct PlainStoredRow {
    id: Uuid,
    submitted_at: DateTime<Utc>,
    answers: Value,
    outcome: Outcome,
    channel: Option<String>,
    duration_ms: Option<i64>,
}

/// 与 `PlainStoredRow` 字段同序的列投影。
const PLAIN_STORED_COLUMNS: [response::Column; 6] = [
    response::Column::Id,
    response::Column::SubmittedAt,
    response::Column::Answers,
    response::Column::Outcome,
    response::Column::Channel,
    response::Column::DurationMs,
];

/// 有规则版本导出与统计共用的持久化行投影；不携带填写者身份或幂等哈希。
#[derive(FromQueryResult)]
struct StoredResponseRow {
    id: Uuid,
    submitted_at: DateTime<Utc>,
    answers: Value,
    question_states: Value,
    outcome: Outcome,
    channel: Option<String>,
    duration_ms: Option<i64>,
}

/// 与 `StoredResponseRow` 字段同序的列投影。
const STORED_COLUMNS: [response::Column; 7] = [
    response::Column::Id,
    response::Column::SubmittedAt,
    response::Column::Answers,
    response::Column::QuestionStates,
    response::Column::Outcome,
    response::Column::Channel,
    response::Column::DurationMs,
];

enum ExportBatch {
    Plain(Vec<PlainStoredRow>),
    WithStates(Vec<StoredResponseRow>),
}

fn filtered_responses(
    survey_id: Uuid,
    version_id: Uuid,
    range: &TimeRange,
    channel: &ChannelFilter,
    outcome: Option<Outcome>,
    min_duration_ms: Option<i64>,
) -> Select<response::Entity> {
    let mut query = response::Entity::find()
        .filter(response::Column::SurveyId.eq(survey_id))
        .filter(response::Column::VersionId.eq(version_id));
    if let Some(from) = range.from {
        query = query.filter(response::Column::SubmittedAt.gte(from));
    }
    if let Some(to) = range.to {
        query = query.filter(response::Column::SubmittedAt.lt(to));
    }
    match channel {
        ChannelFilter::All => {}
        ChannelFilter::Direct => {
            query = query.filter(response::Column::Channel.is_null());
        }
        ChannelFilter::Named(name) => {
            query = query.filter(response::Column::Channel.eq(name.as_str()));
        }
    }
    if let Some(outcome) = outcome {
        query = query.filter(response::Column::Outcome.eq(outcome));
    }
    if let Some(min_ms) = min_duration_ms {
        // SQL `duration_ms >= min_ms` 自动排除 NULL 与过快提交的样本。
        query = query.filter(response::Column::DurationMs.gte(min_ms));
    }
    query
}

/// 键集分页读取导出行：时间与回执同时比较，避免同一微秒内的记录被跳过或重复；
/// 无规则版本不查询 `question_states` 列。
#[allow(clippy::too_many_arguments)]
async fn fetch_export_batch(
    db: &impl ConnectionTrait,
    survey_id: Uuid,
    version_id: Uuid,
    range: &TimeRange,
    channel: &ChannelFilter,
    outcome: Option<Outcome>,
    min_duration_ms: Option<i64>,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: u64,
    with_states: bool,
) -> AppResult<ExportBatch> {
    let mut query = filtered_responses(
        survey_id,
        version_id,
        range,
        channel,
        outcome,
        min_duration_ms,
    );
    if let Some((submitted_at, id)) = after {
        query = query.filter(
            Condition::any()
                .add(response::Column::SubmittedAt.gt(submitted_at))
                .add(
                    Condition::all()
                        .add(response::Column::SubmittedAt.eq(submitted_at))
                        .add(response::Column::Id.gt(id)),
                ),
        );
    }
    let query = query
        .order_by_asc(response::Column::SubmittedAt)
        .order_by_asc(response::Column::Id)
        .limit(limit);
    if with_states {
        Ok(ExportBatch::WithStates(
            query
                .select_only()
                .columns(STORED_COLUMNS)
                .into_model::<StoredResponseRow>()
                .all(db)
                .await?,
        ))
    } else {
        Ok(ExportBatch::Plain(
            query
                .select_only()
                .columns(PLAIN_STORED_COLUMNS)
                .into_model::<PlainStoredRow>()
                .all(db)
                .await?,
        ))
    }
}

/// 报表统计与 CSV 导出共用的只读答卷视图：生产路径直接借用 JSONB 对象零分配访问，
/// 单元测试通过 `SnapshotRow` 传入内存夹具。
pub(crate) trait ReportRow {
    fn receipt_id(&self) -> Uuid;
    fn submitted_at(&self) -> DateTime<Utc>;
    fn outcome(&self) -> Outcome;
    fn channel(&self) -> Option<&str>;
    fn duration_ms(&self) -> Option<i64>;
    fn has_states(&self) -> bool;
    fn answer(&self, question_id: Uuid, question_key: &str) -> AppResult<Option<&Value>>;
    fn state(&self, question_id: Uuid, question_key: &str) -> AppResult<AnswerState>;
}

impl ReportRow for PlainStoredRow {
    fn receipt_id(&self) -> Uuid {
        self.id
    }

    fn submitted_at(&self) -> DateTime<Utc> {
        self.submitted_at
    }

    fn outcome(&self) -> Outcome {
        self.outcome
    }

    fn channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }

    fn duration_ms(&self) -> Option<i64> {
        self.duration_ms
    }

    fn has_states(&self) -> bool {
        false
    }

    fn answer(&self, _question_id: Uuid, question_key: &str) -> AppResult<Option<&Value>> {
        let answers = self.answers.as_object().ok_or_else(invalid_stored_answer)?;
        Ok(answers.get(question_key))
    }

    fn state(&self, question_id: Uuid, question_key: &str) -> AppResult<AnswerState> {
        Ok(if self.answer(question_id, question_key)?.is_some() {
            AnswerState::Answered
        } else {
            AnswerState::Unanswered
        })
    }
}

impl ReportRow for StoredResponseRow {
    fn receipt_id(&self) -> Uuid {
        self.id
    }

    fn submitted_at(&self) -> DateTime<Utc> {
        self.submitted_at
    }

    fn outcome(&self) -> Outcome {
        self.outcome
    }

    fn channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }

    fn duration_ms(&self) -> Option<i64> {
        self.duration_ms
    }

    fn has_states(&self) -> bool {
        true
    }

    fn answer(&self, _question_id: Uuid, question_key: &str) -> AppResult<Option<&Value>> {
        let answers = self.answers.as_object().ok_or_else(invalid_stored_answer)?;
        Ok(answers.get(question_key))
    }

    fn state(&self, _question_id: Uuid, question_key: &str) -> AppResult<AnswerState> {
        let states = self
            .question_states
            .as_object()
            .ok_or_else(invalid_stored_answer)?;
        parse_stored_answer_state(states, question_key)
    }
}

/// 单元测试专用的内存答卷夹具：携带显式答案与三态映射。
#[cfg(test)]
pub(crate) struct SnapshotRow {
    pub(crate) receipt_id: Uuid,
    pub(crate) submitted_at: DateTime<Utc>,
    pub(crate) answers: BTreeMap<Uuid, Value>,
    pub(crate) question_states: BTreeMap<Uuid, AnswerState>,
    pub(crate) outcome: Outcome,
    pub(crate) channel: Option<String>,
    pub(crate) duration_ms: Option<i64>,
}

#[cfg(test)]
impl ReportRow for SnapshotRow {
    fn receipt_id(&self) -> Uuid {
        self.receipt_id
    }

    fn submitted_at(&self) -> DateTime<Utc> {
        self.submitted_at
    }

    fn outcome(&self) -> Outcome {
        self.outcome
    }

    fn channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }

    fn duration_ms(&self) -> Option<i64> {
        self.duration_ms
    }

    fn has_states(&self) -> bool {
        true
    }

    fn answer(&self, question_id: Uuid, _question_key: &str) -> AppResult<Option<&Value>> {
        Ok(self.answers.get(&question_id))
    }

    fn state(&self, question_id: Uuid, _question_key: &str) -> AppResult<AnswerState> {
        self.question_states
            .get(&question_id)
            .copied()
            .ok_or_else(invalid_stored_answer)
    }
}

/// 统计响应的固定部分：总数、完成/甄别率、耗时摘要、分日双序列趋势、渠道聚合与逐题统计。
pub(crate) struct ReportStatistics {
    pub(crate) total_count: u64,
    pub(crate) complete_count: u64,
    pub(crate) screen_out_count: u64,
    pub(crate) completion_rate: Option<f64>,
    pub(crate) screen_out_rate: Option<f64>,
    pub(crate) duration_summary: DurationSummary,
    pub(crate) trend: Vec<DailyCount>,
    pub(crate) channels: Vec<ChannelCount>,
    pub(crate) questions: Vec<QuestionStatistics>,
}

pub(crate) fn summarize_report<R: ReportRow>(
    document: &Document,
    rows: &[R],
) -> AppResult<ReportStatistics> {
    let mut dates = BTreeMap::<NaiveDate, (u64, u64)>::new();
    let mut channel_buckets = BTreeMap::<Option<&str>, (u64, u64)>::new();
    let mut complete: Vec<&R> = Vec::new();
    let mut screen_out_count = 0u64;
    for row in rows {
        // 趋势与渠道聚合均覆盖全部正式提交（含筛选结束），与 total_count 一致。
        let day = dates
            .entry(
                row.submitted_at()
                    .with_timezone(&SHANGHAI_OFFSET)
                    .date_naive(),
            )
            .or_insert((0, 0));
        let channel = channel_buckets.entry(row.channel()).or_insert((0, 0));
        match row.outcome() {
            Outcome::Complete => {
                day.0 += 1;
                channel.0 += 1;
                complete.push(row);
            }
            Outcome::ScreenOut => {
                day.1 += 1;
                channel.1 += 1;
                screen_out_count += 1;
            }
        }
    }
    let complete_count = complete.len() as u64;
    let total_count = complete_count + screen_out_count;
    let (completion_rate, screen_out_rate) = if total_count > 0 {
        (
            Some(complete_count as f64 / total_count as f64),
            Some(screen_out_count as f64 / total_count as f64),
        )
    } else {
        (None, None)
    };
    let mut channels: Vec<ChannelCount> = channel_buckets
        .into_iter()
        .map(
            |(channel, (complete_count, screen_out_count))| ChannelCount {
                channel: channel.map(str::to_owned),
                total_count: complete_count + screen_out_count,
                complete_count,
                screen_out_count,
            },
        )
        .collect();
    // 按总提交数降序排列，同计数下按渠道名字典序保持稳定输出。
    channels.sort_by(|left, right| {
        right
            .total_count
            .cmp(&left.total_count)
            .then_with(|| left.channel.cmp(&right.channel))
    });
    let duration_summary = summarize_duration(&complete);
    let questions = document
        .questions
        .iter()
        .map(|question| summarize_complete_question(question, &complete))
        .collect::<AppResult<Vec<_>>>()?;
    Ok(ReportStatistics {
        total_count,
        complete_count,
        screen_out_count,
        completion_rate,
        screen_out_rate,
        duration_summary,
        trend: dates
            .into_iter()
            .map(|(date, (complete_count, screen_out_count))| DailyCount {
                date,
                count: complete_count + screen_out_count,
                complete_count,
                screen_out_count,
            })
            .collect(),
        channels,
        questions,
    })
}

/// 汇总过滤后有效完成样本的填答耗时（仅统计非空 `duration_ms`）。
fn summarize_duration<R: ReportRow>(rows: &[&R]) -> DurationSummary {
    let mut durations: Vec<i64> = rows.iter().filter_map(|row| row.duration_ms()).collect();
    let n = durations.len();
    if n == 0 {
        return DurationSummary {
            count: 0,
            mean_ms: None,
            median_ms: None,
            min_ms: None,
            max_ms: None,
        };
    }
    durations.sort_unstable();
    let sum: i128 = durations.iter().map(|&ms| i128::from(ms)).sum();
    let mean_ms = Some(sum as f64 / n as f64);
    let median_ms = Some(if n % 2 == 1 {
        durations[n / 2] as f64
    } else {
        (durations[n / 2 - 1] as f64 + durations[n / 2] as f64) / 2.0
    });
    DurationSummary {
        count: n as u64,
        mean_ms,
        median_ms,
        min_ms: Some(durations[0]),
        max_ms: Some(durations[n - 1]),
    }
}

/// 各题只统计 `outcome = complete` 的样本；筛选结束不计入任何题目分母。
fn summarize_complete_question<R: ReportRow>(
    question: &Question,
    rows: &[&R],
) -> AppResult<QuestionStatistics> {
    let mut answered_count = 0u64;
    let mut skipped_count = 0u64;
    let mut id_buf = Uuid::encode_buffer();
    let question_key: &str = question.id.hyphenated().encode_lower(&mut id_buf);
    let is_multiple = matches!(&question.kind, QuestionKind::MultipleChoice { .. });
    let is_textarea = matches!(&question.kind, QuestionKind::Textarea { .. });
    let statistics = match &question.kind {
        QuestionKind::SingleChoice { options } | QuestionKind::MultipleChoice { options, .. } => {
            let options = summarize_choices(
                options,
                is_multiple,
                question.id,
                question_key,
                rows,
                &mut answered_count,
                &mut skipped_count,
            )?;
            if is_multiple {
                QuestionStatisticsData::MultipleChoice {
                    options,
                    proportion_note: "各选项频次除以本题有效回答数，占比合计可以超过 100%",
                }
            } else {
                QuestionStatisticsData::SingleChoice { options }
            }
        }
        QuestionKind::Text { .. } | QuestionKind::Textarea { .. } => {
            // 正文通过文本答案分页接口读取；统计只保留计数与三态。
            for &row in rows {
                if let Some(value) = observe_row(
                    row,
                    question.id,
                    question_key,
                    &mut answered_count,
                    &mut skipped_count,
                )? && !value.is_string()
                {
                    return Err(invalid_stored_answer());
                }
            }
            if is_textarea {
                QuestionStatisticsData::Textarea {}
            } else {
                QuestionStatisticsData::Text {}
            }
        }
        QuestionKind::Number { .. } => {
            let mut mean = 0.0;
            let mut min: Option<f64> = None;
            let mut max: Option<f64> = None;
            for &row in rows {
                if let Some(value) = observe_row(
                    row,
                    question.id,
                    question_key,
                    &mut answered_count,
                    &mut skipped_count,
                )? {
                    let value = value.as_f64().ok_or_else(invalid_stored_answer)?;
                    update_mean(&mut mean, value, answered_count);
                    min = Some(min.map_or(value, |previous| previous.min(value)));
                    max = Some(max.map_or(value, |previous| previous.max(value)));
                }
            }
            QuestionStatisticsData::Number {
                mean: (answered_count > 0).then_some(mean),
                min,
                max,
            }
        }
        QuestionKind::Rating { min, max, .. } => {
            let mut distribution = BTreeMap::<i32, u64>::new();
            let mut sum: i128 = 0;
            for &row in rows {
                if let Some(value) = observe_row(
                    row,
                    question.id,
                    question_key,
                    &mut answered_count,
                    &mut skipped_count,
                )? {
                    // 写入前已校验整数与 i32 范围；规范化 JSON 可能保存为 0.0。
                    let value = value.as_f64().ok_or_else(invalid_stored_answer)? as i32;
                    *distribution.entry(value).or_default() += 1;
                    sum += i128::from(value);
                }
            }
            QuestionStatisticsData::Rating {
                min: *min,
                max: *max,
                distribution: distribution
                    .into_iter()
                    .map(|(value, count)| RatingFrequency { value, count })
                    .collect(),
                mean: if answered_count == 0 {
                    None
                } else {
                    Some(sum as f64 / answered_count as f64)
                },
            }
        }
        QuestionKind::MatrixSingle {
            rows: matrix_rows,
            columns,
        } => summarize_matrix_single(
            matrix_rows,
            columns,
            question.id,
            question_key,
            rows,
            &mut answered_count,
            &mut skipped_count,
        )?,
    };
    let applicable_count = rows.len() as u64 - skipped_count;
    Ok(QuestionStatistics {
        question_id: question.id,
        title: question.title.clone(),
        answered_count,
        applicable_count,
        unanswered_count: applicable_count - answered_count,
        skipped_count,
        statistics,
    })
}

/// 统计单行答题状态：显式携带三态表时严格校验 `(state, answer)` 一致性，
/// 无规则生产行直接以答案是否存在区分已答与未答。
fn observe_row<'a, R: ReportRow>(
    row: &'a R,
    question_id: Uuid,
    question_key: &str,
    answered_count: &mut u64,
    skipped_count: &mut u64,
) -> AppResult<Option<&'a Value>> {
    let answer = row.answer(question_id, question_key)?;
    if row.has_states() {
        match (row.state(question_id, question_key)?, answer) {
            (AnswerState::Skipped, None) => {
                *skipped_count += 1;
                Ok(None)
            }
            (AnswerState::Unanswered, None) => Ok(None),
            (AnswerState::Answered, Some(value)) => {
                *answered_count += 1;
                Ok(Some(value))
            }
            _ => Err(invalid_stored_answer()),
        }
    } else if let Some(value) = answer {
        *answered_count += 1;
        Ok(Some(value))
    } else {
        Ok(None)
    }
}

fn summarize_choices<R: ReportRow>(
    options: &[Choice],
    multiple: bool,
    question_id: Uuid,
    question_key: &str,
    rows: &[&R],
    answered_count: &mut u64,
    skipped_count: &mut u64,
) -> AppResult<Vec<OptionFrequency>> {
    let option_index: HashMap<String, usize> = options
        .iter()
        .enumerate()
        .map(|(idx, option)| (option.id.to_string(), idx))
        .collect();
    let mut counts = vec![0u64; options.len()];
    let mut seen = Vec::with_capacity(if multiple { options.len().min(8) } else { 0 });
    for &row in rows {
        let Some(value) = observe_row(
            row,
            question_id,
            question_key,
            answered_count,
            skipped_count,
        )?
        else {
            continue;
        };
        if multiple {
            let items = value.as_array().ok_or_else(invalid_stored_answer)?;
            if items.is_empty() {
                return Err(invalid_stored_answer());
            }
            seen.clear();
            for item in items {
                let option_id = item.as_str().ok_or_else(invalid_stored_answer)?;
                let &idx = option_index
                    .get(option_id)
                    .ok_or_else(invalid_stored_answer)?;
                if seen.contains(&idx) {
                    return Err(invalid_stored_answer());
                }
                seen.push(idx);
                counts[idx] += 1;
            }
        } else {
            let option_id = value.as_str().ok_or_else(invalid_stored_answer)?;
            let &idx = option_index
                .get(option_id)
                .ok_or_else(invalid_stored_answer)?;
            counts[idx] += 1;
        }
    }
    let total_answered = *answered_count;
    Ok(options
        .iter()
        .enumerate()
        .map(|(idx, option)| {
            let count = counts[idx];
            OptionFrequency {
                option_id: option.id,
                label: option.label.clone(),
                count,
                proportion: (total_answered > 0).then_some(count as f64 / total_answered as f64),
            }
        })
        .collect())
}

/// 矩阵单选 / 李克特量表题聚合：统计各子行已答/未答数、列频次占比、子行均分与总体均分。
fn summarize_matrix_single<R: ReportRow>(
    matrix_rows: &[MatrixRow],
    columns: &[MatrixColumn],
    question_id: Uuid,
    question_key: &str,
    rows: &[&R],
    answered_count: &mut u64,
    skipped_count: &mut u64,
) -> AppResult<QuestionStatisticsData> {
    let row_index: HashMap<String, usize> = matrix_rows
        .iter()
        .enumerate()
        .map(|(idx, row)| (row.id.to_string(), idx))
        .collect();
    let col_index: HashMap<String, usize> = columns
        .iter()
        .enumerate()
        .map(|(idx, col)| (col.id.to_string(), idx))
        .collect();
    let mut counts = vec![vec![0u64; columns.len()]; matrix_rows.len()];

    for &row in rows {
        let Some(value) = observe_row(
            row,
            question_id,
            question_key,
            answered_count,
            skipped_count,
        )?
        else {
            continue;
        };
        let Value::Object(entries) = value else {
            return Err(invalid_stored_answer());
        };
        for (row_key, col_value) in entries {
            let Some(&r_idx) = row_index.get(row_key) else {
                return Err(invalid_stored_answer());
            };
            let Some(col_key) = col_value.as_str() else {
                return Err(invalid_stored_answer());
            };
            let Some(&c_idx) = col_index.get(col_key) else {
                return Err(invalid_stored_answer());
            };
            counts[r_idx][c_idx] += 1;
        }
    }

    let applicable = rows.len() as u64 - *skipped_count;
    let mut row_mean_sum = 0.0_f64;
    let mut non_empty_rows = 0u64;
    let mut row_stats = Vec::with_capacity(matrix_rows.len());
    for (r_idx, matrix_row) in matrix_rows.iter().enumerate() {
        let row_counts = &counts[r_idx];
        let row_answered: u64 = row_counts.iter().sum();
        let row_unanswered = applicable
            .checked_sub(row_answered)
            .ok_or_else(invalid_stored_answer)?;
        let options: Vec<OptionFrequency> = columns
            .iter()
            .enumerate()
            .map(|(c_idx, col)| {
                let count = row_counts[c_idx];
                OptionFrequency {
                    option_id: col.id,
                    label: col.label.clone(),
                    count,
                    proportion: (row_answered > 0).then_some(count as f64 / row_answered as f64),
                }
            })
            .collect();
        let mean = if row_answered > 0 {
            let score_sum: i128 = row_counts
                .iter()
                .enumerate()
                .map(|(c_idx, &count)| i128::from(columns[c_idx].score) * i128::from(count))
                .sum();
            let value = score_sum as f64 / row_answered as f64;
            row_mean_sum += value;
            non_empty_rows += 1;
            Some(value)
        } else {
            None
        };
        row_stats.push(MatrixRowStatistics {
            row_id: matrix_row.id,
            label: matrix_row.label.clone(),
            answered_count: row_answered,
            unanswered_count: row_unanswered,
            options,
            mean,
        });
    }
    let overall_mean = (non_empty_rows > 0).then_some(row_mean_sum / non_empty_rows as f64);

    Ok(QuestionStatisticsData::MatrixSingle {
        columns: columns
            .iter()
            .map(|column| MatrixColumnSummary {
                option_id: column.id,
                label: column.label.clone(),
                score: column.score,
            })
            .collect(),
        rows: row_stats,
        overall_mean,
    })
}

pub(crate) fn invalid_stored_answer() -> AppError {
    // 不在诊断信息里拼接答案正文。
    AppError::internal("已保存答案与发布题型不一致")
}

/// 运行均值：`mean + (value / n - mean / n)`；`count` 从 1 开始。
///
/// 先各自除以 `count` 再相减，避免把旧均值乘回计数后中间总和超过 `f64` 上限；
/// 同一个数值重复出现时两次除法结果逐位相同，差值恰为 0，均值不会被舍入误差推离原值。
pub(crate) fn update_mean(mean: &mut f64, value: f64, count: u64) {
    let n = count as f64;
    *mean += value / n - *mean / n;
}

fn outcome_text(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Complete => "complete",
        Outcome::ScreenOut => "screen_out",
    }
}

fn state_text(state: AnswerState) -> &'static str {
    match state {
        AnswerState::Answered => "已答",
        AnswerState::Unanswered => "适用未答",
        AnswerState::Skipped => "规则跳过",
    }
}

fn csv_writer() -> csv::Writer<Vec<u8>> {
    csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(Vec::with_capacity(4 << 10))
}

#[track_caller]
fn write_cell(writer: &mut csv::Writer<Vec<u8>>, cell: &str) -> AppResult<()> {
    writer
        .write_field(formula_safe(cell).as_bytes())
        .map_err(|error| AppError::internal(error))
}

fn finish_writer(writer: csv::Writer<Vec<u8>>) -> AppResult<Vec<u8>> {
    writer
        .into_inner()
        .map_err(|error| AppError::internal(error))
}

/// CSV 表头：固定前缀列 + 题目列（有规则时每题后追加状态列）。
pub(crate) fn encode_csv_header(document: &Document) -> AppResult<Vec<u8>> {
    let mut writer = csv_writer();
    for header in CSV_HEADER {
        write_cell(&mut writer, header)?;
    }
    let with_states = document.logic.is_some();
    // 单个缓冲区复用整次表头编码，避免每个单元格都分配新字符串。
    let mut header_buf: String = String::with_capacity(128);
    for question in &document.questions {
        match &question.kind {
            QuestionKind::MatrixSingle { rows, .. } => {
                for matrix_row in rows {
                    header_buf.clear();
                    write!(
                        &mut header_buf,
                        "{} · {} [{}:{}]",
                        question.title, matrix_row.label, question.id, matrix_row.id
                    )
                    .map_err(|error| AppError::internal(error))?;
                    write_cell(&mut writer, &header_buf)?;
                }
            }
            _ => {
                header_buf.clear();
                write!(&mut header_buf, "{} [{}]", question.title, question.id)
                    .map_err(|error| AppError::internal(error))?;
                write_cell(&mut writer, &header_buf)?;
            }
        }
        if with_states {
            header_buf.clear();
            write!(&mut header_buf, "状态 [{}]", question.id)
                .map_err(|error| AppError::internal(error))?;
            write_cell(&mut writer, &header_buf)?;
        }
    }
    writer
        .write_record(std::iter::empty::<&[u8]>())
        .map_err(|error| AppError::internal(error))?;
    finish_writer(writer)
}

/// 一批答卷的 CSV 记录（不含表头）；调用方按批拼接。
pub(crate) fn encode_csv_rows<R: ReportRow>(
    document: &Document,
    version_id: Uuid,
    version_number: i32,
    rows: &[R],
) -> AppResult<Vec<u8>> {
    let mut writer = csv_writer();
    let version_id = version_id.to_string();
    let version_number = version_number.to_string();
    let with_states = document.logic.is_some();
    let mut id_buf = Uuid::encode_buffer();
    let mut question_key_buf = Uuid::encode_buffer();
    let mut duration_buf = String::with_capacity(16);
    let mut json_buf: Vec<u8> = Vec::with_capacity(128);
    for row in rows {
        write_cell(
            &mut writer,
            row.receipt_id().hyphenated().encode_lower(&mut id_buf),
        )?;
        write_cell(&mut writer, outcome_text(row.outcome()))?;
        write_cell(&mut writer, row.channel().unwrap_or(""))?;
        duration_buf.clear();
        if let Some(ms) = row.duration_ms() {
            write!(&mut duration_buf, "{ms}").map_err(|error| AppError::internal(error))?;
        }
        write_cell(&mut writer, &duration_buf)?;
        write_cell(&mut writer, &version_id)?;
        write_cell(&mut writer, &version_number)?;
        let timestamp = row
            .submitted_at()
            .with_timezone(&SHANGHAI_OFFSET)
            .to_rfc3339_opts(SecondsFormat::AutoSi, false);
        write_cell(&mut writer, &timestamp)?;
        for question in &document.questions {
            let question_key: &str = question.id.hyphenated().encode_lower(&mut question_key_buf);
            let answer = row.answer(question.id, question_key)?;
            match &question.kind {
                QuestionKind::MatrixSingle {
                    rows: matrix_rows, ..
                } => match answer {
                    None => {
                        for _ in matrix_rows {
                            write_cell(&mut writer, "")?;
                        }
                    }
                    Some(Value::Object(entries)) => {
                        for matrix_row in matrix_rows {
                            let row_key: &str =
                                matrix_row.id.hyphenated().encode_lower(&mut id_buf);
                            match entries.get(row_key) {
                                None => write_cell(&mut writer, "")?,
                                Some(Value::String(col_id)) => write_cell(&mut writer, col_id)?,
                                Some(_) => return Err(invalid_stored_answer()),
                            }
                        }
                    }
                    Some(_) => return Err(invalid_stored_answer()),
                },
                _ => match answer {
                    None => write_cell(&mut writer, "")?,
                    Some(Value::String(value)) => write_cell(&mut writer, value)?,
                    // 多选保持 JSON 数组，不用逗号连接，以免丢失集合与 CSV 字段边界。
                    Some(value) => {
                        json_buf.clear();
                        serde_json::to_writer(&mut json_buf, value)?;
                        let json = std::str::from_utf8(&json_buf)
                            .map_err(|error| AppError::internal(error))?;
                        write_cell(&mut writer, json)?;
                    }
                },
            }
            if with_states {
                let state = row.state(question.id, question_key)?;
                write_cell(&mut writer, state_text(state))?;
            }
        }
        writer
            .write_record(std::iter::empty::<&[u8]>())
            .map_err(|error| AppError::internal(error))?;
    }
    finish_writer(writer)
}

fn flexible_csv_writer() -> csv::Writer<Vec<u8>> {
    csv::WriterBuilder::new()
        .flexible(true)
        .terminator(csv::Terminator::CRLF)
        .from_writer(Vec::with_capacity(4 << 10))
}

fn write_csv_row(writer: &mut csv::Writer<Vec<u8>>, cells: &[&str]) -> AppResult<()> {
    for cell in cells {
        write_cell(writer, cell)?;
    }
    writer
        .write_record(std::iter::empty::<&[u8]>())
        .map_err(|error| AppError::internal(error))
}

fn format_opt_percent(value: Option<f64>) -> String {
    value.map_or_else(String::new, |ratio| format!("{:.2}%", ratio * 100.0))
}

fn format_opt_f64(value: Option<f64>, decimals: usize) -> String {
    value.map_or_else(String::new, |v| format!("{v:.decimals$}"))
}

/// 将双题交叉分析结果编码为多段 UTF-8 CSV（不含 BOM；响应入口统一前置 BOM）。
///
/// 依次包含：样本三态与过滤说明、列联频次与行/列占比、分组数值均值（若适用）与 Pearson 卡方检验摘要；
/// 所有单元格均经 `formula_safe` 防护电子表格公式注入。
pub(crate) fn encode_cross_tab_csv(
    result: &CrossTabResponse,
    channel: &ChannelFilter,
    min_duration_seconds: Option<u32>,
) -> AppResult<Vec<u8>> {
    let mut writer = flexible_csv_writer();

    // 1. 样本三态与过滤说明表
    write_csv_row(&mut writer, &["样本三态与过滤说明"])?;
    let version_text = format!(
        "v{} ({})",
        result.selection.version_number, result.selection.version_id
    );
    write_csv_row(&mut writer, &["发布版本", &version_text])?;
    write_csv_row(&mut writer, &["展示时区", result.selection.timezone])?;
    let time_range_text = match (result.selection.from, result.selection.to) {
        (None, None) => "全部时间".to_owned(),
        (Some(from), None) => format!("{} 起", from.to_rfc3339_opts(SecondsFormat::AutoSi, false)),
        (None, Some(to)) => format!("{} 之前", to.to_rfc3339_opts(SecondsFormat::AutoSi, false)),
        (Some(from), Some(to)) => format!(
            "{} ~ {}",
            from.to_rfc3339_opts(SecondsFormat::AutoSi, false),
            to.to_rfc3339_opts(SecondsFormat::AutoSi, false)
        ),
    };
    write_csv_row(&mut writer, &["时间范围", &time_range_text])?;
    let channel_text = match channel {
        ChannelFilter::All => "全部渠道",
        ChannelFilter::Direct => "无渠道直达",
        ChannelFilter::Named(name) => name.as_str(),
    };
    write_csv_row(&mut writer, &["渠道筛选", channel_text])?;
    let duration_filter_text = match min_duration_seconds {
        Some(seconds) if seconds > 0 => format!(">= {seconds} 秒"),
        _ => "不限制".to_owned(),
    };
    write_csv_row(&mut writer, &["最短填答耗时过滤", &duration_filter_text])?;
    let row_title = format!(
        "{} [{}]",
        result.row_question.title, result.row_question.question_id
    );
    let col_title = format!(
        "{} [{}]",
        result.col_question.title, result.col_question.question_id
    );
    write_csv_row(&mut writer, &["分组行题", &row_title])?;
    write_csv_row(&mut writer, &["统计列题", &col_title])?;

    let summary = &result.sample_summary;
    write_csv_row(
        &mut writer,
        &[
            "有效完成样本数 (complete_count)",
            &summary.complete_count.to_string(),
        ],
    )?;
    write_csv_row(
        &mut writer,
        &[
            "规则跳过剔除数 (excluded_skipped_count)",
            &summary.excluded_skipped_count.to_string(),
        ],
    )?;
    write_csv_row(
        &mut writer,
        &[
            "双题均适用样本数 (both_applicable_count)",
            &summary.both_applicable_count.to_string(),
        ],
    )?;
    write_csv_row(
        &mut writer,
        &[
            "任一题未答样本数 (unanswered_either_count)",
            &summary.unanswered_either_count.to_string(),
        ],
    )?;
    write_csv_row(
        &mut writer,
        &[
            "双题均已答样本数 (joint_answered_count)",
            &summary.joint_answered_count.to_string(),
        ],
    )?;

    // 2. 列联频次与行/列占比表（列题含离散分类桶时输出）
    if !result.columns.is_empty() {
        write_csv_row(&mut writer, &[""])?;
        write_csv_row(&mut writer, &["列联频次与行/列占比"])?;
        let mut headers = Vec::with_capacity(2 + result.columns.len() * 5);
        headers.push("行选项".to_owned());
        headers.push("行有效样本数".to_owned());
        for col in &result.columns {
            headers.push(format!("{} (频次)", col.label));
            headers.push(format!("{} (行占比)", col.label));
            headers.push(format!("{} (列占比)", col.label));
            headers.push(format!("{} (总占比)", col.label));
            headers.push(format!("{} (期望频数)", col.label));
        }
        let header_refs: Vec<&str> = headers.iter().map(String::as_str).collect();
        write_csv_row(&mut writer, &header_refs)?;

        for row in &result.rows {
            let mut fields = Vec::with_capacity(2 + row.cells.len() * 5);
            fields.push(row.label.clone());
            fields.push(row.row_answered_count.to_string());
            for cell in &row.cells {
                fields.push(cell.count.to_string());
                fields.push(format_opt_percent(cell.row_proportion));
                fields.push(format_opt_percent(cell.col_proportion));
                fields.push(format_opt_percent(cell.total_proportion));
                fields.push(format_opt_f64(cell.expected_count, 4));
            }
            let refs: Vec<&str> = fields.iter().map(String::as_str).collect();
            write_csv_row(&mut writer, &refs)?;
        }

        let mut total_fields = Vec::with_capacity(2 + result.column_totals.len() * 5);
        total_fields.push("列合计".to_owned());
        total_fields.push(summary.joint_answered_count.to_string());
        for col_total in &result.column_totals {
            total_fields.push(col_total.count.to_string());
            total_fields.push(String::new());
            total_fields.push(String::new());
            total_fields.push(format_opt_percent(col_total.proportion));
            total_fields.push(String::new());
        }
        let total_refs: Vec<&str> = total_fields.iter().map(String::as_str).collect();
        write_csv_row(&mut writer, &total_refs)?;
    }

    // 3. 分组数值均值表（数字题与评分列题适用）
    if result.rows.iter().any(|row| row.numeric_summary.is_some()) {
        write_csv_row(&mut writer, &[""])?;
        write_csv_row(&mut writer, &["分组数值统计"])?;
        write_csv_row(
            &mut writer,
            &[
                "行选项",
                "有效样本数",
                "均值",
                "样本标准差",
                "中位数",
                "最小值",
                "最大值",
            ],
        )?;
        for row in &result.rows {
            if let Some(num) = &row.numeric_summary {
                let count = num.count.to_string();
                let mean = format_opt_f64(num.mean, 4);
                let std_dev = format_opt_f64(num.std_dev, 4);
                let median = format_opt_f64(num.median, 4);
                let min = format_opt_f64(num.min, 4);
                let max = format_opt_f64(num.max, 4);
                write_csv_row(
                    &mut writer,
                    &[&row.label, &count, &mean, &std_dev, &median, &min, &max],
                )?;
            }
        }
    }

    // 4. Pearson 卡方检验摘要
    write_csv_row(&mut writer, &[""])?;
    write_csv_row(&mut writer, &["Pearson 卡方独立性检验摘要"])?;
    if let Some(chi) = &result.chi_square {
        let value = format!("{:.6}", chi.value);
        let df = chi.degrees_of_freedom.to_string();
        let p_value = format!("{:.6}", chi.p_value);
        let cramers_v = format_opt_f64(chi.cramers_v, 6);
        let min_expected = format!("{:.4}", chi.min_expected);
        let low_ratio = format!("{:.2}%", chi.low_expected_ratio * 100.0);
        let warning = chi.warning.as_deref().unwrap_or("满足 Cochran 近似条件");
        write_csv_row(&mut writer, &["卡方统计量 (chi2)", &value])?;
        write_csv_row(&mut writer, &["自由度 (df)", &df])?;
        write_csv_row(&mut writer, &["显著性水平 (p_value)", &p_value])?;
        write_csv_row(&mut writer, &["效应量 (Cramer's V)", &cramers_v])?;
        write_csv_row(&mut writer, &["最小期望频数", &min_expected])?;
        write_csv_row(&mut writer, &["期望频数 < 5 占比", &low_ratio])?;
        write_csv_row(&mut writer, &["Cochran 近似提示", warning])?;
    } else {
        write_csv_row(&mut writer, &["检验状态", "不适用或未计算"])?;
        write_csv_row(
            &mut writer,
            &["说明", result.chi_square_note.as_deref().unwrap_or("")],
        )?;
    }

    finish_writer(writer)
}

pub(crate) fn formula_safe(value: &str) -> Cow<'_, str> {
    // 只检查前缀，不删除用户原文。除了空白和控制字符，还覆盖 BOM 与常见不可见格式符。
    let visible = value.trim_start_matches(|ch: char| {
        ch.is_whitespace()
            || ch.is_control()
            || matches!(ch,
                '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' |
                '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            )
    });
    if visible.starts_with(['=', '+', '-', '@']) {
        Cow::Owned(format!("'{value}"))
    } else {
        Cow::Borrowed(value)
    }
}
