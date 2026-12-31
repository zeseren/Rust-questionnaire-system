//! 本人问卷管理：HTTP 函数处理输入输出，下面的业务函数统一负责授权和事务。
//!
//! 草稿与发布版本分别保存；修改草稿不会影响填写者已经读取的题面。

use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use sea_orm::{
    AccessMode, ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, EntityTrait, ExprTrait,
    FromQueryResult, IsolationLevel, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    Statement, TransactionOptions, TransactionTrait, sea_query::Expr,
};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;
use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};
use uuid::Uuid;

use crate::{
    AppState,
    auth::AuthUser,
    domain::{Document, ValidationError},
    entities::{survey, version},
    error::{AppError, AppResult, ErrorResponse},
    http::{ApiJson, ApiPath, ApiQuery, Page, Pagination},
    repository::{self, SurveyMetaRow},
    security,
};

pub(crate) use crate::entities::{CampusCategory, FillingMode, SurveyStatus};

/// 创建时可以提交空文档；不完整的题面可以保存，但不能发布。
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateSurvey {
    pub document: Document,
}

/// 保存整个草稿；题目数组和选项数组的顺序就是显示顺序。
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SaveDraft {
    /// 必须等于最后一次读取或保存成功返回的修订号。
    #[schema(minimum = 1)]
    pub revision: i64,
    pub document: Document,
}

/// 发布的是服务器上已保存的这一修订，不接受另一个隐式草稿。
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublishSurvey {
    #[schema(minimum = 1)]
    pub revision: i64,
}

/// 有效回收份数上限的最大允许值。
pub(crate) const MAX_RESPONSES_LIMIT: i32 = 1_000_000;

/// 局部修改回收设置：字段省略保留原值，null 清空对应配置，非空值替换。
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CollectionSettings {
    /// 首次发布前必须选定；发布后只能传原模式，不能更换。
    pub mode: Option<FillingMode>,
    /// 是否公开收录至校园问卷广场；开启前须先选择校园分类。
    pub is_public: Option<bool>,
    /// 校园问卷广场分类（省略保留原值，null 清空，非空值替换）。
    #[serde(default, deserialize_with = "deserialize_tri_state")]
    #[schema(value_type = Option<CampusCategory>)]
    pub category: Option<Option<CampusCategory>>,
    /// 定时开放时间（RFC 3339），服务端按 UTC 微秒比较；必须早于截止时间。
    #[serde(default, deserialize_with = "deserialize_collection_time")]
    #[schema(value_type = Option<DateTime<Utc>>)]
    pub open_at: Option<Option<DateTime<Utc>>>,
    /// RFC 3339 时间，服务端按 UTC 微秒比较；到期后调整不会自动恢复回收。
    #[serde(default, deserialize_with = "deserialize_collection_time")]
    #[schema(value_type = Option<DateTime<Utc>>)]
    pub deadline: Option<Option<DateTime<Utc>>>,
    /// 有效回收份数上限（1..=1_000_000）；仅统计 complete 样本，null 表示不限份数。
    #[serde(default, deserialize_with = "deserialize_tri_state")]
    #[schema(value_type = Option<i32>)]
    pub max_responses: Option<Option<i32>>,
    /// 访问口令（4..=16 位 ASCII 字母或数字）；服务端只存 SHA-256 摘要，绝不回显明文。
    #[serde(default, deserialize_with = "deserialize_tri_state")]
    #[schema(value_type = Option<String>)]
    pub access_code: Option<Option<String>>,
}

// 普通 Option 会混淆“没有这个字段”和 null，所以 PATCH 的可清空字段统一保留三态。
fn deserialize_tri_state<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

// 在合并已有字段、比较窗口和写库前，统一截断到 PostgreSQL 的微秒精度。
fn deserialize_collection_time<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<DateTime<Utc>>>, D::Error> {
    Option::<DateTime<Utc>>::deserialize(deserializer)?
        .map(|time| {
            DateTime::from_timestamp_micros(time.timestamp_micros())
                .ok_or_else(|| serde::de::Error::custom("回收时间超出有效范围"))
        })
        .transpose()
        .map(Some)
}

#[derive(Debug, Deserialize)]
pub(crate) struct SurveyFilters {
    /// 按草稿标题进行不区分大小写的字面子串筛选。
    pub(crate) title: Option<String>,
    pub(crate) status: Option<SurveyStatus>,
    #[serde(flatten)]
    pub(crate) pagination: Pagination,
}

/// 管理详情不暴露数据库 Entity，也不包含任何答卷、账号认证或门禁口令明文/摘要。
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SurveyDetail {
    pub id: Uuid,
    pub status: SurveyStatus,
    pub mode: Option<FillingMode>,
    pub is_public: bool,
    pub category: Option<CampusCategory>,
    pub open_at: Option<DateTime<Utc>>,
    pub deadline: Option<DateTime<Utc>>,
    pub max_responses: Option<i32>,
    pub complete_count: i32,
    pub has_access_code: bool,
    pub taken_down: bool,
    pub revision: i64,
    pub current_version_id: Option<Uuid>,
    pub draft: Document,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SurveySummary {
    pub id: Uuid,
    pub title: String,
    pub status: SurveyStatus,
    pub mode: Option<FillingMode>,
    pub is_public: bool,
    pub category: Option<CampusCategory>,
    pub open_at: Option<DateTime<Utc>>,
    pub deadline: Option<DateTime<Utc>>,
    pub max_responses: Option<i32>,
    pub complete_count: i32,
    pub has_access_code: bool,
    pub taken_down: bool,
    pub revision: i64,
    pub current_version_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 预览只读取已保存草稿并提供发布校验结果，不保存或提交正式答卷。
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SurveyPreview {
    pub survey_id: Uuid,
    pub revision: i64,
    pub document: Document,
    pub mode: Option<FillingMode>,
    /// 仅表示题面校验通过；实际发布还会检查状态、修订、模式和截止时间。
    pub publishable: bool,
    pub validation_error: Option<ValidationError>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct VersionSummary {
    pub id: Uuid,
    pub number: i32,
    pub published_at: DateTime<Utc>,
    pub is_current: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct PublishedSurvey {
    pub survey: SurveyDetail,
    pub version: VersionSummary,
}

// 列表只从 JSONB 中取标题，不把每份问卷的全部题目都加载到内存。
#[derive(FromQueryResult)]
struct SurveyListRow {
    id: Uuid,
    title: String,
    status: SurveyStatus,
    mode: Option<FillingMode>,
    is_public: bool,
    category: Option<CampusCategory>,
    open_at: Option<DateTime<Utc>>,
    deadline: Option<DateTime<Utc>>,
    max_responses: Option<i32>,
    complete_count: i32,
    access_code_hash: Option<String>,
    taken_down: bool,
    revision: i64,
    current_version_id: Option<Uuid>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(FromQueryResult)]
struct VersionListRow {
    id: Uuid,
    number: i32,
    published_at: DateTime<Utc>,
}

pub(crate) fn router() -> OpenApiRouter<AppState> {
    // 只有创建/保存草稿接受最大 8 MiB；其余管理接口沿用全局 1 MiB 默认值。
    let draft_limit = DefaultBodyLimit::max(crate::MAX_DRAFT_BYTES);
    OpenApiRouter::new()
        .routes(routes!(list, create).layer(draft_limit))
        .routes(routes!(detail, delete))
        .routes(routes!(save_draft).layer(draft_limit))
        .routes(routes!(preview))
        .routes(routes!(copy))
        .routes(routes!(publish))
        .routes(routes!(collection))
        .routes(routes!(close))
        .routes(routes!(resume))
        .routes(routes!(archive))
        .routes(routes!(versions))
        .routes(routes!(published_title))
        .routes(routes!(counts))
}

/// 首页聚合：按读取时刻的有效状态统计本人问卷数量，单条 SQL 完成。
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SurveyCounts {
    pub unpublished: u64,
    pub collecting: u64,
    pub closed: u64,
    pub archived: u64,
}

/// 创建本人未发布问卷
#[utoipa::path(
    post, path = "/api/surveys", tag = "问卷管理", request_body = CreateSurvey,
    security(("cookieAuth" = [])),
    responses(
        (status = 201, description = "草稿已创建，revision 从 1 开始", body = SurveyDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 400, description = "JSON 格式或字段类型错误", body = ErrorResponse),
        (status = 413, description = "请求体超过 8 MiB", body = ErrorResponse),
        (status = 422, description = "输入或草稿基础约束不合法", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<AppState>,
    user: AuthUser,
    ApiJson(input): ApiJson<CreateSurvey>,
) -> AppResult<(StatusCode, Json<SurveyDetail>)> {
    let result = create_survey(&state, user.id, input.document).await?;
    Ok((StatusCode::CREATED, Json(result)))
}

/// 分页筛选本人的问卷
///
/// 标题采用字面子串匹配，% 和 _ 不作为通配符。状态筛选包含尚未落库的到期事实。
#[utoipa::path(
    get, path = "/api/surveys", tag = "问卷管理", security(("cookieAuth" = [])),
    params(
        ("title" = Option<String>, Query, description = "草稿标题子串，不区分大小写"),
        ("status" = Option<SurveyStatus>, Query, description = "业务状态，到期即视为 closed"),
        ("page" = Option<u64>, Query, description = "页码，从 1 开始，默认 1"),
        ("page_size" = Option<u64>, Query, description = "每页条数，默认 20，最大 100")
    ),
    responses(
        (status = 200, description = "按更新时间和问卷 ID 倒序的本人问卷", body = Page<SurveySummary>),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 400, description = "查询参数格式错误", body = ErrorResponse),
        (status = 422, description = "筛选或分页参数不合法", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    ApiQuery(filters): ApiQuery<SurveyFilters>,
) -> AppResult<Json<Page<SurveySummary>>> {
    Ok(Json(list_surveys(&state, user.id, filters).await?))
}

/// 按业务状态聚合本人问卷数量
///
/// 到期即视为 closed：`collecting` 且已过截止时间的问卷计入 closed，其余状态按原值计数。
#[utoipa::path(
    get, path = "/api/surveys/counts", tag = "问卷管理", security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "四种有效状态的问卷数量", body = SurveyCounts),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn counts(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<SurveyCounts>> {
    Ok(Json(count_surveys(&state, user.id).await?))
}

// 单条聚合避免为首页发出四次 COUNT；`$2` 是读取时刻，与 `SurveyStatus::effective` 口径一致。
const COUNTS_SQL: &str = r#"SELECT
    count(*) FILTER (WHERE "status" = 'unpublished') AS unpublished,
    count(*) FILTER (WHERE "status" = 'collecting'
        AND ("deadline" IS NULL OR "deadline" > $2)
        AND ("max_responses" IS NULL OR "complete_count" < "max_responses")) AS collecting,
    count(*) FILTER (WHERE "status" = 'closed'
        OR ("status" = 'collecting'
            AND ("deadline" <= $2
                OR ("max_responses" IS NOT NULL AND "complete_count" >= "max_responses")))) AS closed,
    count(*) FILTER (WHERE "status" = 'archived') AS archived
FROM "surveys"
WHERE "owner_id" = $1"#;

async fn count_surveys(state: &AppState, owner_id: Uuid) -> AppResult<SurveyCounts> {
    let statement = Statement::from_sql_and_values(
        state.db.get_database_backend(),
        COUNTS_SQL,
        [owner_id.into(), Utc::now().into()],
    );
    let row = state
        .db
        .query_one_raw(statement)
        .await?
        .ok_or_else(|| AppError::internal("问卷计数聚合没有返回行"))?;
    let count = |name: &str| -> AppResult<u64> {
        let value: i64 = row.try_get("", name)?;
        u64::try_from(value).map_err(|_| AppError::internal("问卷计数为负数"))
    };
    Ok(SurveyCounts {
        unpublished: count("unpublished")?,
        collecting: count("collecting")?,
        closed: count("closed")?,
        archived: count("archived")?,
    })
}

/// 查看本人问卷的管理详情和草稿
#[utoipa::path(
    get, path = "/api/surveys/{id}", tag = "问卷管理", security(("cookieAuth" = [])),
    params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 200, description = "管理详情；草稿与当前发布版本相互独立", body = SurveyDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 400, description = "路径参数格式错误", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn detail(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<Json<SurveyDetail>> {
    let record = repository::owned_survey(&state.db, user.id, id).await?;
    let meta = SurveyMetaRow::from(&record);
    let document = serde_json::from_value(record.draft)?;
    Ok(Json(survey_detail(
        meta,
        document,
        repository::now_micros(),
    )))
}

/// 按修订号保存整个草稿
///
/// 成功后 revision 加一；旧修订返回冲突，不覆盖其他窗口的新内容。已归档问卷不能编辑。
#[utoipa::path(
    put, path = "/api/surveys/{id}/draft", tag = "问卷管理", request_body = SaveDraft,
    security(("cookieAuth" = [])), params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 200, description = "已保存；使用返回的新 revision 继续编辑", body = SurveyDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 409, description = "修订冲突或问卷已归档", body = ErrorResponse),
        (status = 400, description = "路径或 JSON 格式错误", body = ErrorResponse),
        (status = 413, description = "请求体超过 8 MiB", body = ErrorResponse),
        (status = 422, description = "输入或草稿基础约束不合法", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn save_draft(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(input): ApiJson<SaveDraft>,
) -> AppResult<Json<SurveyDetail>> {
    Ok(Json(save_survey_draft(&state, user.id, id, input).await?))
}

/// 预览已保存草稿，不产生正式答卷
///
/// 返回的纯文本题面可用于电脑和手机布局预览。发布校验失败仍返回草稿和可定位的错误。
#[utoipa::path(
    get, path = "/api/surveys/{id}/preview", tag = "问卷管理", security(("cookieAuth" = [])),
    params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 200, description = "已保存的预览内容及发布校验结果", body = SurveyPreview),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 400, description = "路径参数格式错误", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn preview(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<Json<SurveyPreview>> {
    let record = repository::owned_survey(&state.db, user.id, id).await?;
    let document: Document = serde_json::from_value(record.draft)?;
    let validation_error = document.validate_publish().err();
    Ok(Json(SurveyPreview {
        survey_id: record.id,
        revision: record.revision,
        document,
        mode: record.mode,
        publishable: validation_error.is_none(),
        validation_error,
    }))
}

/// 复制本人问卷为独立的新草稿
///
/// 归档问卷取最后一个发布版本，其他问卷取已保存草稿。所有题目和选项重新生成 ID，
/// 不复制回收设置、发布状态、答卷或限次资格。
#[utoipa::path(
    post, path = "/api/surveys/{id}/copy", tag = "问卷管理", security(("cookieAuth" = [])),
    params(("id" = Uuid, Path, description = "本人来源问卷 ID")),
    responses(
        (status = 201, description = "新的未发布问卷，revision 为 1", body = SurveyDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 400, description = "路径参数格式错误", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn copy(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<(StatusCode, Json<SurveyDetail>)> {
    let result = copy_survey(&state, user.id, id).await?;
    Ok((StatusCode::CREATED, Json(result)))
}

/// 彻底删除本人从未发布过的问卷
#[utoipa::path(
    delete, path = "/api/surveys/{id}", tag = "问卷管理", security(("cookieAuth" = [])),
    params(("id" = Uuid, Path, description = "本人未发布问卷 ID")),
    responses(
        (status = 204, description = "已删除，无响应体"),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 409, description = "发布过的问卷只能归档", body = ErrorResponse),
        (status = 400, description = "路径参数格式错误", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<StatusCode> {
    delete_survey(&state, user.id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 发布指定修订的不可变内容快照
///
/// 首次发布前须设置填写模式且截止时间未到期。重新发布只切换当前版本；
/// 关闭状态不会被发布操作恢复，历史版本和历史答卷始终保留。
/// 草稿未变且内容与当前版本完全一致时按幂等重放返回现有版本，不新增版本号；
/// 重放判定先于当前内容上限校验，历史版本未改动内容仍可重复发布。
#[utoipa::path(
    post, path = "/api/surveys/{id}/publish", tag = "问卷管理", request_body = PublishSurvey,
    security(("cookieAuth" = [])), params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 201, description = "新版本已创建并成为当前版本", body = PublishedSurvey),
        (status = 200, description = "内容与当前版本一致：未新增版本，返回当前版本", body = PublishedSurvey),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 409, description = "修订冲突、已归档、未选模式或首次发布时已到期", body = ErrorResponse),
        (status = 400, description = "路径或 JSON 格式错误", body = ErrorResponse),
        (status = 413, description = "请求体超过 1 MiB", body = ErrorResponse),
        (status = 422, description = "完整题面校验失败，或最坏情况答卷超出单次提交上限", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn publish(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(input): ApiJson<PublishSurvey>,
) -> AppResult<(StatusCode, Json<PublishedSurvey>)> {
    let (status, result) = publish_survey(&state, user.id, id, input.revision).await?;
    Ok((status, Json(result)))
}

/// 设置填写模式、公开收录分类、定时开放、截止时间、有效份数上限与访问口令
///
/// 先记录旧截止时间或旧上限已触发关闭的事实，再应用新配置；延后截止或扩容上限不会自动恢复回收。
/// 填写模式在首次发布后永久冻结；若新上限小于等于当前已完成份数，同事务将回收中问卷置为已关闭。
/// 启用公开收录到校园问卷广场前必须配置有效的校园分类。
#[utoipa::path(
    patch, path = "/api/surveys/{id}/collection", tag = "问卷管理", request_body = CollectionSettings,
    security(("cookieAuth" = [])), params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 200, description = "回收设置已更新；检查返回的业务状态", body = SurveyDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 409, description = "已归档或试图更改已冻结的填写模式", body = ErrorResponse),
        (status = 400, description = "路径或 JSON 格式错误", body = ErrorResponse),
        (status = 413, description = "请求体超过 1 MiB", body = ErrorResponse),
        (status = 422, description = "定时开放/截止窗口、有效上限或访问口令不合法", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn collection(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(input): ApiJson<CollectionSettings>,
) -> AppResult<Json<SurveyDetail>> {
    Ok(Json(update_collection(&state, user.id, id, input).await?))
}

/// 主动关闭回收
///
/// 与提交使用同一问卷行锁；关闭完成后发起的新提交不能成功。重复关闭不重新开放问卷。
#[utoipa::path(
    post, path = "/api/surveys/{id}/close", tag = "问卷管理", security(("cookieAuth" = [])),
    params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 200, description = "回收已关闭", body = SurveyDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 409, description = "未发布或已归档", body = ErrorResponse),
        (status = 400, description = "路径参数格式错误", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn close(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<Json<SurveyDetail>> {
    Ok(Json(
        change_status(&state, user.id, id, CollectionAction::Close).await?,
    ))
}

/// 显式恢复已关闭问卷的回收状态
///
/// 截止时间必须为空或晚于服务端当前时间，且有效回收份数不能已达上限。本操作不清除管理员下架标志。
#[utoipa::path(
    post, path = "/api/surveys/{id}/resume", tag = "问卷管理", security(("cookieAuth" = [])),
    params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 200, description = "业务状态恢复为 collecting；下架标志仍独立生效", body = SurveyDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 409, description = "不是已关闭问卷、已归档、截止时间已到或有效份数已达上限", body = ErrorResponse),
        (status = 400, description = "路径参数格式错误", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn resume(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<Json<SurveyDetail>> {
    Ok(Json(
        change_status(&state, user.id, id, CollectionAction::Resume).await?,
    ))
}

/// 归档已经发布过的问卷
///
/// 归档不可撤销；禁止继续编辑、发布或恢复，但保留历史版本、答卷、统计及复制能力。
#[utoipa::path(
    post, path = "/api/surveys/{id}/archive", tag = "问卷管理", security(("cookieAuth" = [])),
    params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 200, description = "已归档", body = SurveyDetail),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 403, description = "请求来源未通过 CSRF 检查", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 409, description = "未发布问卷应使用删除接口", body = ErrorResponse),
        (status = 400, description = "路径参数格式错误", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn archive(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<Json<SurveyDetail>> {
    Ok(Json(
        change_status(&state, user.id, id, CollectionAction::Archive).await?,
    ))
}

#[derive(Serialize, ToSchema, FromQueryResult)]
struct PublishedTitle {
    title: String,
}

/// 为分享海报读取本人问卷当前发布版本的标题，关闭或尚未开放时同样可用。
#[utoipa::path(
    get, path = "/api/surveys/{id}/published-title", tag = "问卷管理", security(("cookieAuth" = [])),
    params(("id" = Uuid, Path, description = "本人问卷 ID")),
    responses(
        (status = 200, description = "当前发布标题", body = PublishedTitle),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "问卷未发布、不存在或不属于当前用户", body = ErrorResponse)
    )
)]
async fn published_title(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<Json<PublishedTitle>> {
    let query = Statement::from_sql_and_values(
        state.db.get_database_backend(),
        "SELECT v.document ->> 'title' AS title FROM surveys s \
         JOIN versions v ON v.survey_id = s.id AND v.id = s.current_version_id \
         WHERE s.id = $1 AND s.owner_id = $2",
        [id.into(), user.id.into()],
    );
    PublishedTitle::find_by_statement(query)
        .one(&state.db)
        .await?
        .map(Json)
        .ok_or_else(AppError::not_found)
}

/// 分页列出本人问卷的发布版本
///
/// 按版本号倒序返回，已归档问卷仍可查询；历史版本仅供授权查看和统计，不能继续收集答卷。
#[utoipa::path(
    get, path = "/api/surveys/{id}/versions", tag = "问卷管理", security(("cookieAuth" = [])),
    params(
        ("id" = Uuid, Path, description = "本人问卷 ID"),
        ("page" = Option<u64>, Query, description = "页码，从 1 开始，默认 1"),
        ("page_size" = Option<u64>, Query, description = "每页条数，默认 20，最大 100")
    ),
    responses(
        (status = 200, description = "发布版本元数据和当前版本标志", body = Page<VersionSummary>),
        (status = 401, description = "未登录或账号不可用", body = ErrorResponse),
        (status = 404, description = "资源不存在或不属于当前用户", body = ErrorResponse),
        (status = 400, description = "路径或查询参数格式错误", body = ErrorResponse),
        (status = 422, description = "路径或分页参数不合法", body = ErrorResponse),
        (status = 500, description = "服务端错误", body = ErrorResponse)
    )
)]
async fn versions(
    State(state): State<AppState>,
    user: AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiQuery(pagination): ApiQuery<Pagination>,
) -> AppResult<Json<Page<VersionSummary>>> {
    Ok(Json(list_versions(&state, user.id, id, pagination).await?))
}

// 以下是业务层。所有写入只使用同一个 tx，绝不在事务中绕回连接池执行写入；授权主体是 owner_id。

async fn create_survey(
    state: &AppState,
    owner_id: Uuid,
    document: Document,
) -> AppResult<SurveyDetail> {
    document.validate_draft()?;
    let tx = state.db.begin().await?;
    let now = repository::now_micros();
    let meta = insert_draft(&tx, owner_id, &document, now).await?;
    // 直接使用请求中的已校验文档，无需把刚写入的 JSONB 再读回并反序列化。
    let result = survey_detail(meta, document, now);
    tx.commit().await?;
    Ok(result)
}

async fn insert_draft(
    db: &impl ConnectionTrait,
    owner_id: Uuid,
    document: &Document,
    now: DateTime<Utc>,
) -> AppResult<SurveyMetaRow> {
    let id = Uuid::now_v7();
    survey::Entity::insert(survey::ActiveModel {
        id: Set(id),
        owner_id: Set(owner_id),
        status: Set(SurveyStatus::Unpublished),
        mode: Set(None),
        open_at: Set(None),
        deadline: Set(None),
        max_responses: Set(None),
        complete_count: Set(0),
        access_code_hash: Set(None),
        is_public: Set(false),
        category: Set(None),
        taken_down: Set(false),
        draft: Set(serde_json::to_value(document)?),
        revision: Set(1),
        current_version_id: Set(None),
        created_at: Set(now),
        updated_at: Set(now),
    })
    // 不取回整行，避免把刚写入的草稿 JSONB 再解码一次。
    .exec_without_returning(db)
    .await?;
    Ok(SurveyMetaRow {
        id,
        owner_id,
        status: SurveyStatus::Unpublished,
        mode: None,
        open_at: None,
        deadline: None,
        max_responses: None,
        complete_count: 0,
        access_code_hash: None,
        is_public: false,
        category: None,
        taken_down: false,
        revision: 1,
        current_version_id: None,
        created_at: now,
        updated_at: now,
    })
}

/// 业务状态筛选：到期或满额即视为 closed，与 DTO 的 `effective` 及 `COUNTS_SQL` 口径一致。
///
/// 本人列表与管理员列表共用同一条件，避免两处筛选语义漂移。
pub(crate) fn effective_status_condition(status: SurveyStatus, now: DateTime<Utc>) -> Condition {
    match status {
        SurveyStatus::Collecting => Condition::all()
            .add(survey::Column::Status.eq(SurveyStatus::Collecting))
            .add(
                Condition::any()
                    .add(survey::Column::Deadline.is_null())
                    .add(survey::Column::Deadline.gt(now)),
            )
            .add(
                Condition::any()
                    .add(survey::Column::MaxResponses.is_null())
                    .add(
                        Expr::col(survey::Column::CompleteCount)
                            .lt(Expr::col(survey::Column::MaxResponses)),
                    ),
            ),
        SurveyStatus::Closed => Condition::any()
            .add(survey::Column::Status.eq(SurveyStatus::Closed))
            .add(
                Condition::all()
                    .add(survey::Column::Status.eq(SurveyStatus::Collecting))
                    .add(
                        Condition::any().add(survey::Column::Deadline.lte(now)).add(
                            Condition::all()
                                .add(survey::Column::MaxResponses.is_not_null())
                                .add(
                                    Expr::col(survey::Column::CompleteCount)
                                        .gte(Expr::col(survey::Column::MaxResponses)),
                                ),
                        ),
                    ),
            ),
        SurveyStatus::Unpublished | SurveyStatus::Archived => {
            Condition::all().add(survey::Column::Status.eq(status))
        }
    }
}

async fn list_surveys(
    state: &AppState,
    owner_id: Uuid,
    filters: SurveyFilters,
) -> AppResult<Page<SurveySummary>> {
    let bounds = filters.pagination.bounds()?;
    let now = Utc::now();
    let mut query = survey::Entity::find().filter(survey::Column::OwnerId.eq(owner_id));
    if let Some(title) = filters.title {
        query = query.filter(repository::title_contains(title));
    }
    if let Some(status) = filters.status {
        query = query.filter(effective_status_condition(status, now));
    }
    let total = query.clone().count(&state.db).await?;
    let rows = query
        .select_only()
        .columns([
            survey::Column::Id,
            survey::Column::Status,
            survey::Column::Mode,
            survey::Column::IsPublic,
            survey::Column::Category,
            survey::Column::OpenAt,
            survey::Column::Deadline,
            survey::Column::MaxResponses,
            survey::Column::CompleteCount,
            survey::Column::AccessCodeHash,
            survey::Column::TakenDown,
            survey::Column::Revision,
            survey::Column::CurrentVersionId,
            survey::Column::CreatedAt,
            survey::Column::UpdatedAt,
        ])
        .column_as(repository::title_column(), "title")
        .order_by_desc(survey::Column::UpdatedAt)
        .order_by_desc(survey::Column::Id)
        .offset(bounds.offset)
        .limit(bounds.limit)
        .into_model::<SurveyListRow>()
        .all(&state.db)
        .await?;
    let items = rows
        .into_iter()
        .map(|row| SurveySummary {
            id: row.id,
            title: row.title,
            status: row
                .status
                .effective(row.deadline, row.max_responses, row.complete_count, now),
            mode: row.mode,
            is_public: row.is_public,
            category: row.category,
            open_at: row.open_at,
            deadline: row.deadline,
            max_responses: row.max_responses,
            complete_count: row.complete_count,
            has_access_code: row.access_code_hash.is_some(),
            taken_down: row.taken_down,
            revision: row.revision,
            current_version_id: row.current_version_id,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
        .collect();
    Ok(Page::new(items, total, bounds))
}

async fn save_survey_draft(
    state: &AppState,
    owner_id: Uuid,
    id: Uuid,
    input: SaveDraft,
) -> AppResult<SurveyDetail> {
    input.document.validate_draft()?;
    // 只锁元数据行；旧草稿内容与本请求无关，不读取也不解码。
    let (tx, meta, now) = repository::begin_owned_survey_write(&state.db, owner_id, id).await?;
    ensure_editable(&meta)?;
    ensure_revision(&meta, input.revision)?;
    let next_revision = meta
        .revision
        .checked_add(1)
        .ok_or_else(|| AppError::internal("草稿修订号溢出"))?;
    survey::ActiveModel {
        id: Set(id),
        draft: Set(serde_json::to_value(&input.document)?),
        revision: Set(next_revision),
        updated_at: Set(now),
        ..Default::default()
    }
    // 不取回整行：响应直接复用本次请求中的文档与新元数据。
    .update_without_returning(&tx)
    .await?;
    let meta = SurveyMetaRow {
        revision: next_revision,
        updated_at: now,
        ..meta
    };
    let result = survey_detail(meta, input.document, now);
    tx.commit().await?;
    Ok(result)
}

async fn copy_survey(state: &AppState, owner_id: Uuid, id: Uuid) -> AppResult<SurveyDetail> {
    #[derive(FromQueryResult)]
    struct CopySource {
        status: SurveyStatus,
        current_version_id: Option<Uuid>,
    }

    // 只读来源问卷绝不加 FOR UPDATE 行锁，避免阻塞并发提交；
    // 同一只读快照保证状态判定与后续读取草稿/发布版本一致。
    let read_tx = state
        .db
        .begin_with_options(TransactionOptions {
            isolation_level: Some(IsolationLevel::RepeatableRead),
            access_mode: Some(AccessMode::ReadOnly),
            ..Default::default()
        })
        .await?;
    let source = survey::Entity::find_by_id(id)
        .filter(survey::Column::OwnerId.eq(owner_id))
        .select_only()
        .columns([survey::Column::Status, survey::Column::CurrentVersionId])
        .into_model::<CopySource>()
        .one(&read_tx)
        .await?
        .ok_or_else(AppError::not_found)?;
    let mut document: Document = if source.status == SurveyStatus::Archived {
        let version_id = source
            .current_version_id
            .ok_or_else(|| AppError::internal("归档问卷缺少发布版本"))?;
        let doc = version::Entity::find_by_id(version_id)
            .filter(version::Column::SurveyId.eq(id))
            .select_only()
            .column(version::Column::Document)
            .into_tuple::<serde_json::Value>()
            .one(&read_tx)
            .await?
            .ok_or_else(|| AppError::internal("归档问卷缺少发布版本"))?;
        serde_json::from_value(doc)?
    } else {
        let draft = survey::Entity::find_by_id(id)
            .select_only()
            .column(survey::Column::Draft)
            .into_tuple::<serde_json::Value>()
            .one(&read_tx)
            .await?
            .ok_or_else(|| AppError::internal("同一只读快照内的来源问卷草稿缺失"))?;
        serde_json::from_value(draft)?
    };
    read_tx.commit().await?;

    document.renew_ids();
    let now = repository::now_micros();
    let meta = insert_draft(&state.db, owner_id, &document, now).await?;
    Ok(survey_detail(meta, document, now))
}

async fn delete_survey(state: &AppState, owner_id: Uuid, id: Uuid) -> AppResult<()> {
    let tx = state.db.begin().await?;
    // 删除响应是 204，只需元数据判断是否从未发布，不读取草稿。
    let meta = repository::lock_owned_survey_meta(&tx, owner_id, id).await?;
    match meta.status {
        SurveyStatus::Unpublished => {}
        SurveyStatus::Archived => {
            return Err(AppError::conflict("survey_archived", "已归档问卷不可删除"));
        }
        _ => {
            return Err(AppError::conflict(
                "survey_published",
                "发布过的问卷不能删除，请使用归档",
            ));
        }
    }
    survey::Entity::delete_by_id(id).exec(&tx).await?;
    tx.commit().await?;
    Ok(())
}

async fn publish_survey(
    state: &AppState,
    owner_id: Uuid,
    id: Uuid,
    revision: i64,
) -> AppResult<(StatusCode, PublishedSurvey)> {
    let (tx, record, now) = repository::begin_owned_survey_write(&state.db, owner_id, id).await?;
    ensure_editable(&record)?;
    ensure_revision(&record, revision)?;
    if record.mode.is_none() {
        return Err(AppError::conflict("mode_required", "请先设置填写模式"));
    }

    // 只读取草稿列；重放判定先于内容校验，历史版本未改动内容仍可重复发布。
    let draft = repository::load_survey_draft(&tx, id).await?;
    // 内容与当前版本完全一致的重复发布（例如响应丢失后的重试）是幂等重放：
    // 不新增版本，直接返回当前版本，避免同一份题面出现两个版本号。
    // `publish_survey` 在行锁下严格递增更新 `current_version_id`，当前版本号即为最大版本号。
    let previous_number = if let Some(current_id) = record.current_version_id {
        let current = version::Entity::find_by_id(current_id)
            .one(&tx)
            .await?
            .ok_or_else(|| AppError::internal("当前发布版本缺失"))?;
        if current.document == draft {
            let result = PublishedSurvey {
                survey: survey_detail(record, serde_json::from_value(draft)?, now),
                version: VersionSummary {
                    id: current.id,
                    number: current.number,
                    published_at: current.published_at,
                    is_current: true,
                },
            };
            tx.commit().await?;
            return Ok((StatusCode::OK, result));
        }
        current.number
    } else {
        0
    };

    let prepared = Document::deserialize(&draft)?.prepare_publish()?;

    let first_publish = record.current_version_id.is_none();
    if first_publish {
        ensure_future_deadline(record.deadline, now)?;
    }
    let number = previous_number
        .checked_add(1)
        .ok_or_else(|| AppError::internal("发布版本号溢出"))?;
    let version_id = Uuid::now_v7();
    // 只首次发布进入回收中。后续发布沿用刚刚物化的 closed/collecting 状态。
    let status = if first_publish {
        SurveyStatus::Collecting
    } else {
        record.status
    };
    // 先复制需要的元数据，再移走 1 MiB 草稿写入版本表。
    let meta = SurveyMetaRow {
        status,
        current_version_id: Some(version_id),
        updated_at: now,
        ..record
    };
    version::Entity::insert(version::ActiveModel {
        id: Set(version_id),
        survey_id: Set(id),
        number: Set(number),
        document: Set(draft),
        published_at: Set(now),
    })
    .exec_without_returning(&tx)
    .await?;
    survey::ActiveModel {
        id: Set(id),
        status: Set(status),
        current_version_id: Set(Some(version_id)),
        updated_at: Set(now),
        ..Default::default()
    }
    .update_without_returning(&tx)
    .await?;
    let result = PublishedSurvey {
        survey: survey_detail(meta, prepared.into_document(), now),
        version: VersionSummary {
            id: version_id,
            number,
            published_at: now,
            is_current: true,
        },
    };
    tx.commit().await?;
    Ok((StatusCode::CREATED, result))
}

async fn update_collection(
    state: &AppState,
    owner_id: Uuid,
    id: Uuid,
    input: CollectionSettings,
) -> AppResult<SurveyDetail> {
    if let Some(max_responses) = input.max_responses {
        validate_max_responses(max_responses)?;
    }
    if let Some(Some(code)) = &input.access_code {
        validate_access_code(code)?;
    }
    // 必须在覆盖 deadline / max_responses 之前执行，否则延期或扩容会抹掉“已经关闭”的事实。
    let (tx, mut meta, now) = repository::begin_owned_survey_write(&state.db, owner_id, id).await?;
    ensure_editable(&meta)?;
    validate_mode_change(meta.current_version_id, meta.mode, input.mode)?;
    let next_open_at = input.open_at.unwrap_or(meta.open_at);
    let next_deadline = input.deadline.unwrap_or(meta.deadline);
    validate_collection_window(next_open_at, next_deadline)?;
    let next_is_public = input.is_public.unwrap_or(meta.is_public);
    let next_category = input.category.unwrap_or(meta.category);
    validate_public_listing(next_is_public, next_category)?;

    let any_change = input.mode.is_some()
        || input.is_public.is_some()
        || input.category.is_some()
        || input.open_at.is_some()
        || input.deadline.is_some()
        || input.max_responses.is_some()
        || input.access_code.is_some();
    let expiry_recheck = input.deadline.is_some() || input.max_responses.is_some();
    // 全部字段都省略时不写库，也不推进 updated_at；响应直接使用当前元数据。
    if any_change {
        let mut active = survey::ActiveModel {
            id: Set(id),
            updated_at: Set(now),
            ..Default::default()
        };
        if let Some(mode) = input.mode {
            meta.mode = Some(mode);
            active.mode = Set(Some(mode));
        }
        if let Some(is_public) = input.is_public {
            meta.is_public = is_public;
            active.is_public = Set(is_public);
        }
        if let Some(category) = input.category {
            meta.category = category;
            active.category = Set(category);
        }
        if let Some(open_at) = input.open_at {
            meta.open_at = open_at;
            active.open_at = Set(open_at);
        }
        if let Some(deadline) = input.deadline {
            meta.deadline = deadline;
            active.deadline = Set(deadline);
        }
        if let Some(max_responses) = input.max_responses {
            meta.max_responses = max_responses;
            active.max_responses = Set(max_responses);
        }
        if let Some(access_code) = input.access_code {
            let hash = access_code
                .as_deref()
                .map(|code| security::hash_access_code(id, code));
            meta.access_code_hash = hash.clone();
            active.access_code_hash = Set(hash);
        }
        // 不取回整行：避免把未改动的 1 MiB 草稿经 RETURNING 搬回内存。
        active.update_without_returning(&tx).await?;
        meta.updated_at = now;
    }
    // 写入新截止时间或新上限时可能触发新的到期/满额；它永远不会把 closed 改成 collecting。
    let meta = if expiry_recheck {
        repository::expire_survey(&tx, meta, now).await?
    } else {
        meta
    };
    let document = serde_json::from_value(repository::load_survey_draft(&tx, id).await?)?;
    let result = survey_detail(meta, document, now);
    tx.commit().await?;
    Ok(result)
}

#[derive(Clone, Copy)]
pub(crate) enum CollectionAction {
    Close,
    Resume,
    Archive,
}

async fn change_status(
    state: &AppState,
    owner_id: Uuid,
    id: Uuid,
    action: CollectionAction,
) -> AppResult<SurveyDetail> {
    let (tx, mut meta, now) = repository::begin_owned_survey_write(&state.db, owner_id, id).await?;
    let current = meta.status;
    let target = next_collection_status(
        action,
        current,
        meta.deadline,
        meta.max_responses,
        meta.complete_count,
        now,
    )?;
    if target != current {
        survey::ActiveModel {
            id: Set(id),
            status: Set(target),
            updated_at: Set(now),
            ..Default::default()
        }
        .update_without_returning(&tx)
        .await?;
        meta.status = target;
        meta.updated_at = now;
    }
    let document = serde_json::from_value(repository::load_survey_draft(&tx, id).await?)?;
    let result = survey_detail(meta, document, now);
    tx.commit().await?;
    Ok(result)
}

async fn list_versions(
    state: &AppState,
    owner_id: Uuid,
    id: Uuid,
    pagination: Pagination,
) -> AppResult<Page<VersionSummary>> {
    let bounds = pagination.bounds()?;
    // 同一只读快照内读取元数据、总数与分页行，保证 is_current 与返回版本一致。
    let tx = state
        .db
        .begin_with_options(TransactionOptions {
            isolation_level: Some(IsolationLevel::RepeatableRead),
            access_mode: Some(AccessMode::ReadOnly),
            ..Default::default()
        })
        .await?;
    let meta = repository::owned_survey_meta(&tx, owner_id, id).await?;
    let query = version::Entity::find().filter(version::Column::SurveyId.eq(meta.id));
    let total = query.clone().count(&tx).await?;
    let rows = query
        .select_only()
        .columns([
            version::Column::Id,
            version::Column::Number,
            version::Column::PublishedAt,
        ])
        .order_by_desc(version::Column::Number)
        .offset(bounds.offset)
        .limit(bounds.limit)
        .into_model::<VersionListRow>()
        .all(&tx)
        .await?;
    let items = rows
        .into_iter()
        .map(|row| VersionSummary {
            id: row.id,
            number: row.number,
            published_at: row.published_at,
            is_current: meta.current_version_id == Some(row.id),
        })
        .collect();
    tx.commit().await?;
    Ok(Page::new(items, total, bounds))
}

/// 纯状态转移：动作与当前状态的组合决定目标状态或冲突错误，不读写数据库。
///
/// 归档优先于其它规则；未发布问卷不能关闭、恢复或归档；恢复回收还要求截止时间未到且未满额。
pub(crate) fn next_collection_status(
    action: CollectionAction,
    current: SurveyStatus,
    deadline: Option<DateTime<Utc>>,
    max_responses: Option<i32>,
    complete_count: i32,
    now: DateTime<Utc>,
) -> AppResult<SurveyStatus> {
    match (action, current) {
        (
            CollectionAction::Archive,
            SurveyStatus::Collecting | SurveyStatus::Closed | SurveyStatus::Archived,
        ) => Ok(SurveyStatus::Archived),
        (_, SurveyStatus::Archived) => Err(AppError::conflict(
            "survey_archived",
            "已归档问卷不能更改状态",
        )),
        (_, SurveyStatus::Unpublished) => {
            Err(AppError::conflict("survey_not_published", "问卷尚未发布"))
        }
        (CollectionAction::Close, SurveyStatus::Collecting | SurveyStatus::Closed) => {
            Ok(SurveyStatus::Closed)
        }
        (CollectionAction::Resume, SurveyStatus::Closed) => {
            ensure_future_deadline(deadline, now)?;
            ensure_quota_remaining(max_responses, complete_count)?;
            Ok(SurveyStatus::Collecting)
        }
        (CollectionAction::Resume, SurveyStatus::Collecting) => Err(AppError::conflict(
            "survey_not_closed",
            "只有已关闭问卷可以恢复回收",
        )),
    }
}

/// 公开收录到校园问卷广场前必须先选定校园分类。
pub(crate) fn validate_public_listing(
    is_public: bool,
    category: Option<CampusCategory>,
) -> AppResult<()> {
    if is_public && category.is_none() {
        return Err(AppError::validation("公开收录到问卷广场前请选择校园分类"));
    }
    Ok(())
}

/// 定时开放时间与截止时间同时配置时，`open_at` 必须严格早于 `deadline`。
pub(crate) fn validate_collection_window(
    open_at: Option<DateTime<Utc>>,
    deadline: Option<DateTime<Utc>>,
) -> AppResult<()> {
    if let (Some(open_at), Some(deadline)) = (open_at, deadline)
        && open_at >= deadline
    {
        return Err(AppError::validation("定时开放时间必须早于截止时间"));
    }
    Ok(())
}

/// 有效回收份数上限须位于 `1..=1_000_000`。
pub(crate) fn validate_max_responses(max_responses: Option<i32>) -> AppResult<()> {
    if let Some(limit) = max_responses
        && !(1..=MAX_RESPONSES_LIMIT).contains(&limit)
    {
        return Err(AppError::validation(
            "有效回收份数上限须在 1 到 1000000 之间",
        ));
    }
    Ok(())
}

/// 访问口令须为 4..=16 位 ASCII 字母或数字，防止空白、控制字符或弱短码。
pub(crate) fn validate_access_code(code: &str) -> AppResult<()> {
    if !(4..=16).contains(&code.len()) || !code.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(AppError::validation(
            "访问口令须为 4—16 位 ASCII 字母或数字",
        ));
    }
    Ok(())
}

/// 恢复回收要求仍有剩余有效名额，否则必须先调高或清空回收上限。
pub(crate) fn ensure_quota_remaining(
    max_responses: Option<i32>,
    complete_count: i32,
) -> AppResult<()> {
    if max_responses.is_some_and(|limit| complete_count >= limit) {
        return Err(AppError::conflict(
            "quota_reached",
            "有效回收份数已达上限，请先调高或清空回收上限",
        ));
    }
    Ok(())
}

/// 纯模式冻结检查：首次发布之后只能在请求中重复原模式。
pub(crate) fn validate_mode_change(
    current_version_id: Option<Uuid>,
    current_mode: Option<FillingMode>,
    requested_mode: Option<FillingMode>,
) -> AppResult<()> {
    if let Some(mode) = requested_mode
        && current_version_id.is_some()
        && current_mode != Some(mode)
    {
        return Err(AppError::conflict(
            "mode_frozen",
            "首次发布后不能更改填写模式",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_editable(meta: &SurveyMetaRow) -> AppResult<()> {
    if meta.status == SurveyStatus::Archived {
        return Err(AppError::conflict(
            "survey_archived",
            "已归档问卷不能编辑或发布，可以复制为新问卷",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_revision(meta: &SurveyMetaRow, revision: i64) -> AppResult<()> {
    if meta.revision != revision {
        return Err(AppError::conflict(
            "revision_conflict",
            "草稿已在其他窗口修改，请重新读取后核对内容",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_future_deadline(
    deadline: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> AppResult<()> {
    if deadline.is_some_and(|deadline| deadline <= now) {
        return Err(AppError::conflict(
            "deadline_expired",
            "截止时间已到，请先调整截止时间",
        ));
    }
    Ok(())
}

/// 管理详情直接由元数据与已解析文档构造，避免把刚使用的文档再序列化后解析一次。
pub(crate) fn survey_detail(
    meta: SurveyMetaRow,
    draft: Document,
    now: DateTime<Utc>,
) -> SurveyDetail {
    SurveyDetail {
        id: meta.id,
        status: meta
            .status
            .effective(meta.deadline, meta.max_responses, meta.complete_count, now),
        mode: meta.mode,
        is_public: meta.is_public,
        category: meta.category,
        open_at: meta.open_at,
        deadline: meta.deadline,
        max_responses: meta.max_responses,
        complete_count: meta.complete_count,
        has_access_code: meta.access_code_hash.is_some(),
        taken_down: meta.taken_down,
        revision: meta.revision,
        current_version_id: meta.current_version_id,
        draft,
        created_at: meta.created_at,
        updated_at: meta.updated_at,
    }
}
