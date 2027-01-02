//! 公开填写入口：题面只读与新答卷共用回收资格检查，成功重试不重新占用填写次数。

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter,
    QuerySelect, Set, SqlErr, TransactionTrait, sea_query::LockType,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::{Uuid, Variant, Version};

use crate::{
    AppState, auth,
    domain::{Answer, Document},
    entities::{FillingMode, Outcome, SurveyStatus, response, survey, user},
    error::{AppError, AppResult, ErrorResponse},
    http::{ApiJson, ApiPath},
    repository,
    security::{self, ClientIp},
};

/// 公开题面只含当前发布内容及知情提示，不包含发布者账号、草稿或门禁口令。
#[derive(Serialize, ToSchema)]
pub(crate) struct PublicSurvey {
    pub survey_id: Uuid,
    pub version_id: Uuid,
    pub version_number: i32,
    /// `anonymous` 为公开匿名；`login_once` 为同一账号跨版本仅提交一次。
    pub mode: FillingMode,
    pub open_at: Option<DateTime<Utc>>,
    pub deadline: Option<DateTime<Utc>>,
    pub max_responses: Option<i32>,
    /// 仅当配置了 `max_responses` 时返回剩余有效名额；未设上限时为 `null`。
    pub remaining_responses: Option<i32>,
    /// purpose 是发布者说明的收集目的；文本只能作为普通文本展示。
    #[schema(value_type = Document)]
    pub document: Arc<Document>,
    pub privacy: PrivacyNotice,
}

/// 公开元信息只含填写前需要展示的字段，不返回题面、发布版本或任何答卷。
#[derive(Serialize, ToSchema)]
pub(crate) struct PublicSurveyMeta {
    pub survey_id: Uuid,
    pub title: String,
    pub description: String,
    pub purpose: String,
    pub mode: FillingMode,
    pub open_at: Option<DateTime<Utc>>,
    pub server_now: DateTime<Utc>,
    pub deadline: Option<DateTime<Utc>>,
    pub max_responses: Option<i32>,
    /// 仅当配置了 `max_responses` 时返回剩余有效名额；未设上限时为 `null`。
    pub remaining_responses: Option<i32>,
    pub requires_access_code: bool,
    pub privacy: PrivacyNotice,
}

/// 填写前应展示这些提示，不将登录限次误称为完全匿名。
#[derive(Serialize, ToSchema)]
pub(crate) struct PrivacyNotice {
    pub mode_notice: &'static str,
    pub data_visibility: &'static str,
    pub sensitive_data_notice: &'static str,
    pub public_link_notice: &'static str,
}

/// 一个逻辑提交只生成一次 `UUIDv4` 或 `UUIDv7` 秘密；网络重试必须保留原秘密与输入。
/// 不实现 Debug，避免排错时顺手输出答案正文或提交秘密。
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SubmitRequest {
    pub version_id: Uuid,
    /// 使用安全随机 UUIDv4 或时间有序 UUIDv7，例如浏览器 crypto.randomUUID()；不要放进 URL 或日志。
    pub idempotency_key: Uuid,
    pub answers: Vec<Answer>,
    /// 可选轻量分发渠道标签（1..=32 个非控制字符，首尾无空白，且不得为报表筛选保留字 `__direct__`）。
    #[serde(default)]
    pub channel: Option<String>,
    /// 可选填答耗时（毫秒，0..=604_800_000，即最多 7 天）。
    #[serde(default)]
    pub duration_ms: Option<i64>,
}

/// 新提交与重试都只返回状态、回执、流程终点与最终展示结束语，不回传答案、账号或提交秘密。
#[derive(Serialize, ToSchema)]
pub(crate) struct SubmissionReceipt {
    pub status: SubmissionStatus,
    pub receipt_id: Uuid,
    /// `complete` 为正常完成；`screen_out` 为筛选结束，同样占用了本账号的填写次数。
    pub outcome: Outcome,
    /// 最终展示结束语：节点或问卷级结束语（领域层已插值）优先，缺失时为系统默认文案。
    pub message: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SubmissionStatus {
    Submitted,
}

// 把锁及其读取结果一起交给业务函数，避免取得锁后误用连接池执行查询。
struct LockedSurvey {
    tx: DatabaseTransaction,
    survey: repository::SurveyMetaRow,
    respondent_id: Option<Uuid>,
    owner_disabled: bool,
}

#[derive(Serialize)]
struct NormalizedPayload<'a> {
    version_id: Uuid,
    answers: &'a BTreeMap<Uuid, Value>,
    channel: Option<&'a str>,
    duration_ms: Option<i64>,
}

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(public_survey))
        .routes(routes!(public_survey_meta))
        .routes(routes!(submit))
        // 公开提交只接受合法的答卷大小；其余路由沿用全局 1 MiB 默认值。
        .layer(axum::extract::DefaultBodyLimit::max(
            crate::domain::MAX_SUBMISSION_BYTES,
        ))
}

/// 读取当前可填写题面。
///
/// `anonymous` 完全忽略 Cookie；`login_once` 要求有效会话且尚未提交。
/// 未到开放时间、已关闭、到期、满额、下架或发布者禁用时不返回题面；启用门禁口令时须经 `X-Survey-Access-Code` 核验。
/// 隐私提示与 purpose 应在填写前展示。
#[utoipa::path(
    get,
    path = "/api/public/surveys/{id}",
    tag = "公开填写",
    params(
        ("id" = Uuid, Path, description = "问卷编号，不是发布版本编号"),
        ("X-Survey-Access-Code" = Option<String>, Header, description = "启用口令门禁时必填，4..=16 位 ASCII 字母或数字")
    ),
    security((), ("cookieAuth" = [])),
    responses(
        (status = 200, description = "当前可填写版本及隐私提示", body = PublicSurvey),
        (status = 401, description = "登录限次模式的会话无效或账号禁用", body = ErrorResponse),
        (status = 403, description = "访问口令错误或未提供：invalid_access_code", body = ErrorResponse),
        (status = 404, description = "问卷不存在或不可访问", body = ErrorResponse),
        (status = 409, description = "未到开放时间、回收不可用、满额、填写模式已变或该账号已经提交", body = ErrorResponse),
        (status = 429, description = "口令校验频率超限", body = ErrorResponse),
        (status = 400, description = "路径参数无效：invalid_path", body = ErrorResponse),
        (status = 500, description = "内部错误，不暴露数据库细节", body = ErrorResponse)
    )
)]
async fn public_survey(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ClientIp(client_ip): ClientIp,
    headers: HeaderMap,
) -> AppResult<Json<PublicSurvey>> {
    read_public_survey(&state, &headers, client_ip, id)
        .await
        .map(Json)
}

/// 读取公开元信息，供未登录页面展示标题、目的与隐私提示。
///
/// 不返回题面、发布版本或答卷，也不触发登录：`login_once` 的会话校验只发生在题面与提交接口。
/// 已关闭、到期、下架或发布者禁用时返回冲突错误。
#[utoipa::path(
    get,
    path = "/api/public/surveys/{id}/meta",
    tag = "公开填写",
    params(("id" = Uuid, Path, description = "问卷编号")),
    responses(
        (status = 200, description = "标题、说明、目的、模式与隐私提示", body = PublicSurveyMeta),
        (status = 404, description = "问卷不存在或不可访问", body = ErrorResponse),
        (status = 409, description = "回收不可用或发布者账号禁用", body = ErrorResponse),
        (status = 400, description = "路径参数无效：invalid_path", body = ErrorResponse),
        (status = 500, description = "内部错误，不暴露数据库细节", body = ErrorResponse)
    )
)]
async fn public_survey_meta(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<Json<PublicSurveyMeta>> {
    read_public_survey_meta(&state, id).await.map(Json)
}

/// 提交完整答卷或重试同一次提交。
///
/// 首次成功返回 201，合法重试返回 200 和原回执（含原始流程终点与最终结束语）。相同作用域中改变版本、
/// 渠道或规范化答案返回 `idempotency_conflict`。题目顺序及多选集合顺序不影响幂等性，但重复题目
/// 和选项仍会拒绝。成功后的原载荷重试可跨关闭、满额、口令变更、下架、发布者禁用及版本切换；`login_once`
/// 仍须验证填写者身份。没有成功记录的旧版本提交返回 `version_changed`；未知版本、非法渠道和非法答案返回
/// `validation_failed`。`screen_out` 与 `complete` 都是正式记录，共享 `login_once` 的唯一约束；
/// 仅 `complete` 计入有效份数上限 `max_responses`，达到上限时同事务自动置为 `closed`。
/// 可选 `X-Expected-Account` 仅用于在 Cookie 认证后核对浏览器冻结的账号；缺失时保持旧行为，
/// 重复、不一致或格式非法返回 `409 account_changed`，不查询回执、不写入任何数据。
#[utoipa::path(
    post,
    path = "/api/public/surveys/{id}/responses",
    tag = "公开填写",
    params(
        ("id" = Uuid, Path, description = "问卷编号"),
        ("X-Expected-Account" = Option<Uuid>, Header, description = "浏览器冻结的原提交账号；仅在 Cookie 认证后核对，重复、不一致或格式非法返回 409 account_changed，不作为身份来源，匿名填写不传"),
        ("X-Survey-Access-Code" = Option<String>, Header, description = "启用口令门禁时必填，4..=16 位 ASCII 字母或数字")
    ),
    request_body = SubmitRequest,
    security((), ("cookieAuth" = [])),
    responses(
        (status = 201, description = "答卷、三态与幂等记录已原子提交", body = SubmissionReceipt),
        (status = 200, description = "相同规范化载荷的成功重试，返回原回执", body = SubmissionReceipt),
        (status = 400, description = "路径参数或 JSON 结构无效：invalid_path、invalid_json", body = ErrorResponse),
        (status = 401, description = "登录限次模式的会话无效或账号禁用", body = ErrorResponse),
        (status = 403, description = "跨站状态变更被拒绝或访问口令错误（invalid_access_code）", body = ErrorResponse),
        (status = 404, description = "问卷不存在或不可访问", body = ErrorResponse),
        (status = 409, description = "idempotency_conflict、version_changed、already_submitted、account_changed、not_yet_open、quota_reached 或回收不可用", body = ErrorResponse),
        (status = 413, description = "请求体超过限制", body = ErrorResponse),
        (status = 422, description = "非 UUIDv4/UUIDv7 秘密、非法渠道、未知版本或答案校验失败；题目错误含 question_id", body = ErrorResponse),
        (status = 429, description = "提交或口令校验频率超限", body = ErrorResponse),
        (status = 500, description = "内部错误；未成功提交时不会占用填写次数", body = ErrorResponse)
    )
)]
async fn submit(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    ClientIp(client_ip): ClientIp,
    headers: HeaderMap,
    ApiJson(request): ApiJson<SubmitRequest>,
) -> AppResult<(StatusCode, Json<SubmissionReceipt>)> {
    let (status, receipt) = submit_response(&state, &headers, client_ip, id, request).await?;
    Ok((status, Json(receipt)))
}

/// 题面读取不需要写锁，也不开启只读事务：元数据、题面与是否已提交各自直接查询。
async fn read_public_survey(
    state: &AppState,
    headers: &HeaderMap,
    client_ip: Option<IpAddr>,
    id: Uuid,
) -> AppResult<PublicSurvey> {
    let now = repository::now_micros();
    let (survey, mode, version) = load_public_survey(state, id, now).await?;
    // 未到定时开放时间直接拒绝，避免提前抓包读取题目内容。
    ensure_open(survey.open_at, now)?;
    enforce_access_code_gate(
        &state.limits,
        headers,
        client_ip,
        id,
        survey.access_code_hash.as_deref(),
    )?;
    // anonymous 完全不解释 Cookie；只有 login_once 才要求有效会话。
    if mode == FillingMode::LoginOnce {
        let respondent_id = auth::authenticate(headers, &state.db).await?.id;
        ensure_not_submitted(&state.db, id, respondent_id).await?;
    }
    Ok(PublicSurvey {
        survey_id: id,
        version_id: version.id,
        version_number: version.number,
        mode,
        open_at: survey.open_at,
        deadline: survey.deadline,
        max_responses: survey.max_responses,
        remaining_responses: repository::remaining_responses(
            survey.max_responses,
            survey.complete_count,
        ),
        document: version.prepared.document_arc(),
        privacy: privacy_notice(mode),
    })
}

/// 元信息读取与题面读取共用同一套回收资格检查，但从不解释 Cookie 且免口令；
/// `open_at > now` 时正常返回 200，供前端以 `server_now` 校准倒计时。
async fn read_public_survey_meta(state: &AppState, id: Uuid) -> AppResult<PublicSurveyMeta> {
    let now = repository::now_micros();
    let (survey, mode, version) = load_public_survey(state, id, now).await?;
    // 标题、说明与目的来自不可变的当前发布版本，不是仍可编辑的草稿。
    let document = version.prepared.document();
    Ok(PublicSurveyMeta {
        survey_id: id,
        title: document.title.clone(),
        description: document.description.clone(),
        purpose: document.purpose.clone(),
        mode,
        open_at: survey.open_at,
        server_now: now,
        deadline: survey.deadline,
        max_responses: survey.max_responses,
        remaining_responses: repository::remaining_responses(
            survey.max_responses,
            survey.complete_count,
        ),
        requires_access_code: survey.access_code_hash.is_some(),
        privacy: privacy_notice(mode),
    })
}

/// 读取发布者账号的禁用标志；只读题面与提交事务共用同一投影。
async fn publisher_disabled(db: &impl ConnectionTrait, owner_id: Uuid) -> AppResult<bool> {
    user::Entity::find_by_id(owner_id)
        .select_only()
        .column(user::Column::Disabled)
        .into_tuple::<bool>()
        .one(db)
        .await?
        .ok_or_else(|| AppError::internal("survey publisher is missing"))
}

/// 只读的公开可见性检查：发布者未禁用、回收可用且当前版本存在。
async fn load_public_survey(
    state: &AppState,
    id: Uuid,
    now: DateTime<Utc>,
) -> AppResult<(
    repository::SurveyMetaRow,
    FillingMode,
    Arc<repository::PublishedVersion>,
)> {
    // 元数据投影不包含 1 MiB 草稿；题面来自不可变的发布版本。
    let survey = survey::Entity::find_by_id(id)
        .select_only()
        .columns(repository::survey_meta_columns())
        .into_model::<repository::SurveyMetaRow>()
        .one(&state.db)
        .await?
        .ok_or_else(AppError::not_found)?;
    if publisher_disabled(&state.db, survey.owner_id).await? {
        return Err(AppError::conflict(
            "publisher_disabled",
            "发布者账号暂不可用，问卷暂停接受填写",
        ));
    }
    repository::ensure_collecting(
        survey.status,
        survey.deadline,
        survey.max_responses,
        survey.complete_count,
        survey.taken_down,
        now,
    )?;
    let mode = survey
        .mode
        .ok_or_else(|| AppError::internal("collecting survey has no mode"))?;
    let version_id = survey
        .current_version_id
        .ok_or_else(|| AppError::internal("collecting survey has no version"))?;
    let version = repository::load_version(&state.db, &state.versions, id, version_id)
        .await?
        .ok_or_else(|| AppError::internal("current version is missing"))?;
    Ok((survey, mode, version))
}

async fn submit_response(
    state: &AppState,
    headers: &HeaderMap,
    client_ip: Option<IpAddr>,
    id: Uuid,
    request: SubmitRequest,
) -> AppResult<(StatusCode, SubmissionReceipt)> {
    validate_idempotency_key(request.idempotency_key)?;
    validate_channel(request.channel.as_deref())?;
    validate_duration_ms(request.duration_ms)?;
    // 只保存秘密的 SHA-256；UUID 的文本大小写、连字符格式不会改变其身份。
    let key_hash = auth::hash_secret_bytes(request.idempotency_key.as_bytes());
    let locked = lock_public_survey(state, headers, id).await?;
    // Cookie 已决定真实填写者；浏览器声明的冻结账号只做条件核对，绝不覆盖认证结果。
    ensure_expected_account(headers, locked.respondent_id)?;
    let scope = submission_scope(locked.respondent_id);
    let previous = find_previous(&locked.tx, id, &scope, &key_hash).await?;
    if let Some((_, original_version, _, _)) = &previous
        && *original_version != request.version_id
    {
        return Err(idempotency_conflict());
    }

    let submitted_at = repository::now_micros();
    if previous.is_none() {
        // 必须在取得问卷排他锁之后读取时间；首次提交先限流再核验口令，
        // 成功重试跳过口令、开放时间、截止与配额拦截。
        ensure_available(&locked, submitted_at)?;
        enforce_access_code_gate(
            &state.limits,
            headers,
            client_ip,
            id,
            locked.survey.access_code_hash.as_deref(),
        )?;
        if let Some(respondent_id) = locked.respondent_id {
            ensure_not_submitted(&locked.tx, id, respondent_id).await?;
        }
    }
    let published = repository::load_version(&locked.tx, &state.versions, id, request.version_id)
        .await?
        .ok_or_else(|| AppError::validation("version_id 不属于本问卷的已发布版本"))?;
    if previous.is_none() && locked.survey.current_version_id != Some(request.version_id) {
        return Err(AppError::conflict(
            "version_changed",
            "问卷已更新，请保留当前输入并重新加载题面核对",
        ));
    }

    // 历史版本不可变：旧版本重试仍按旧规则规范化；有逻辑时从入口重建路径，
    // 只有已校验且适用的答案进入下游条件，客户端不能指定可信历史或可见题目。
    // 加载版本时已编译规则与流程，提交校验直接复用同一份编译结果。
    // 一次求值同时得到规范化答案、三态、终点与最终结束语：筛选结束与正常完成都落库。
    let evaluated = published.prepared.evaluate_submission(request.answers)?;
    let outcome = Outcome::from(evaluated.outcome);
    let message = resolve_end_message(evaluated.end_message, outcome);
    let payload_hash = submission_payload_hash(
        request.version_id,
        &evaluated.answers,
        request.channel.as_deref(),
        request.duration_ms,
    )?;
    if let Some(previous) = previous {
        let receipt = replay_receipt(previous, &payload_hash, message)?;
        locked.tx.commit().await?;
        return Ok((StatusCode::OK, receipt));
    }

    let receipt_id = Uuid::now_v7();
    // 一条记录同时存完整答案、三态、终点、渠道与幂等指纹；数据库还约束同问卷账号唯一，
    // 跨版本同样限次，筛选结束与正常完成共享这条唯一约束。
    // 不使用 upsert：失败不得覆盖答案、占用次数或修改已有成功记录。
    let answers_json = serde_json::Value::Object(
        evaluated
            .answers
            .into_iter()
            .map(|(question_id, value)| (question_id.to_string(), value))
            .collect(),
    );
    let inserted = response::Entity::insert(response::ActiveModel {
        id: Set(receipt_id),
        survey_id: Set(id),
        version_id: Set(request.version_id),
        respondent_id: Set(locked.respondent_id),
        scope: Set(scope.clone()),
        key_hash: Set(key_hash.clone()),
        payload_hash: Set(payload_hash.clone()),
        answers: Set(answers_json),
        outcome: Set(outcome),
        question_states: Set(serde_json::to_value(evaluated.question_states)?),
        channel: Set(request.channel),
        duration_ms: Set(request.duration_ms),
        submitted_at: Set(submitted_at),
    })
    .exec_without_returning(&locked.tx)
    .await;
    match inserted {
        Ok(_) => {
            if outcome == Outcome::Complete {
                let (next_complete, auto_close) = next_quota_state(
                    locked.survey.max_responses,
                    locked.survey.complete_count,
                    outcome,
                )?;
                let mut update = survey::ActiveModel {
                    id: Set(id),
                    complete_count: Set(next_complete),
                    ..Default::default()
                };
                if auto_close {
                    update.status = Set(SurveyStatus::Closed);
                    update.updated_at = Set(submitted_at);
                }
                update.update_without_returning(&locked.tx).await?;
            }
            locked.tx.commit().await?;
            Ok((
                StatusCode::CREATED,
                SubmissionReceipt {
                    status: SubmissionStatus::Submitted,
                    receipt_id,
                    outcome,
                    message,
                },
            ))
        }
        // 前置查询之后可能有并发提交抢先落库：PostgreSQL 事务已中止，不能继续使用，
        // 此时尚未更新 surveys.complete_count，回滚后从连接池重新判定幂等重放与登录限次。
        Err(error) => match error.sql_err() {
            Some(SqlErr::UniqueConstraintViolation(_)) => {
                locked.tx.rollback().await?;
                resolve_insert_conflict(state, id, &scope, &key_hash, &payload_hash, message).await
            }
            _ => Err(AppError::from(error)),
        },
    }
}

/// 唯一约束冲突后的重判：同幂等键记录存在则按重放语义返回，否则是登录限次已占用。
async fn resolve_insert_conflict(
    state: &AppState,
    survey_id: Uuid,
    scope: &str,
    key_hash: &str,
    payload_hash: &str,
    message: String,
) -> AppResult<(StatusCode, SubmissionReceipt)> {
    match find_previous(&state.db, survey_id, scope, key_hash).await? {
        Some(previous) => {
            replay_receipt(previous, payload_hash, message).map(|receipt| (StatusCode::OK, receipt))
        }
        None => Err(already_submitted()),
    }
}

/// 查询同一作用域与幂等键的历史回执；新提交与并发冲突后的重判共用。
async fn find_previous(
    db: &impl ConnectionTrait,
    survey_id: Uuid,
    scope: &str,
    key_hash: &str,
) -> AppResult<Option<(Uuid, Uuid, String, Outcome)>> {
    Ok(response::Entity::find()
        .select_only()
        .column(response::Column::Id)
        .column(response::Column::VersionId)
        .column(response::Column::PayloadHash)
        .column(response::Column::Outcome)
        .filter(response::Column::SurveyId.eq(survey_id))
        .filter(response::Column::Scope.eq(scope))
        .filter(response::Column::KeyHash.eq(key_hash))
        .into_tuple::<(Uuid, Uuid, String, Outcome)>()
        .one(db)
        .await?)
}

/// 成功重试的公共语义：同载荷返回原回执，不同载荷返回幂等冲突。
pub(crate) fn replay_receipt(
    (receipt_id, _, original_hash, original_outcome): (Uuid, Uuid, String, Outcome),
    payload_hash: &str,
    message: String,
) -> AppResult<SubmissionReceipt> {
    if original_hash != payload_hash {
        return Err(idempotency_conflict());
    }
    Ok(SubmissionReceipt {
        status: SubmissionStatus::Submitted,
        receipt_id,
        outcome: original_outcome,
        message,
    })
}

/// 浏览器声明的「冻结提交账号」。它只在 Cookie 认证得到真实身份后做一致性核对，
/// 绝不能作为身份来源，也不能让匿名提交获得账号作用域。
const EXPECTED_ACCOUNT_HEADER: &str = "x-expected-account";
/// 访问口令门禁请求头；仅做常量时间摘要核对，绝不落库或写入 Cookie。
const ACCESS_CODE_HEADER: &str = "x-survey-access-code";

/// 定时开放检查：当前时刻早于 `open_at` 时拒绝访问题面与提交。
pub(crate) fn ensure_open(open_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> AppResult<()> {
    if open_at.is_some_and(|open| now < open) {
        return Err(AppError::conflict("not_yet_open", "问卷尚未到达开放时间"));
    }
    Ok(())
}

/// 常量时间核对 `X-Survey-Access-Code` 请求头；缺失、重复或不匹配均返回 403。
pub(crate) fn verify_access_code_header(
    headers: &HeaderMap,
    survey_id: Uuid,
    expected_hash: &str,
) -> AppResult<()> {
    let mut values = headers.get_all(ACCESS_CODE_HEADER).iter();
    let provided = match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok(),
        _ => None,
    };
    match provided {
        Some(code) if security::verify_access_code(survey_id, code, expected_hash) => Ok(()),
        _ => Err(invalid_access_code()),
    }
}

/// 统一口令门禁：启用口令时先占用限流配额再核验请求头，GET 题面与首次提交共用；
/// 未设口令时既不限流也不要求请求头，成功幂等重放由调用方在进入前跳过。
pub(crate) fn enforce_access_code_gate(
    limits: &security::Limits,
    headers: &HeaderMap,
    client_ip: Option<IpAddr>,
    survey_id: Uuid,
    expected_hash: Option<&str>,
) -> AppResult<()> {
    let Some(expected_hash) = expected_hash else {
        return Ok(());
    };
    security::admit_access_code(limits, client_ip, survey_id)?;
    verify_access_code_header(headers, survey_id, expected_hash)
}

pub(crate) fn invalid_access_code() -> AppError {
    AppError::new(
        StatusCode::FORBIDDEN,
        "invalid_access_code",
        "访问口令错误或未提供",
    )
}

/// 填答耗时上限：最多 7 天（毫秒）。
pub(crate) const MAX_DURATION_MS: i64 = 604_800_000;

/// 填答耗时边界校验：可选，非空时必须在 `0..=604_800_000` 毫秒范围内。
pub(crate) fn validate_duration_ms(duration_ms: Option<i64>) -> AppResult<()> {
    let Some(ms) = duration_ms else {
        return Ok(());
    };
    if !(0..=MAX_DURATION_MS).contains(&ms) {
        return Err(AppError::validation("填答耗时超出合法范围"));
    }
    Ok(())
}

/// 渠道标签边界校验：1..=32 个 Unicode 标量值、首尾无空白、无控制字符，且不得使用报表筛选保留字。
pub(crate) fn validate_channel(channel: Option<&str>) -> AppResult<()> {
    let Some(raw) = channel else {
        return Ok(());
    };
    let count = raw.chars().take(33).count();
    if !(1..=32).contains(&count) {
        return Err(AppError::validation("渠道标识长度须为 1—32 个字符"));
    }
    if raw.trim() != raw {
        return Err(AppError::validation("渠道标识首尾不能包含空白字符"));
    }
    if raw.chars().any(char::is_control) {
        return Err(AppError::validation("渠道标识不能包含控制字符"));
    }
    if raw == crate::reports::DIRECT_CHANNEL_FILTER {
        return Err(AppError::validation("渠道标识不能使用报表筛选保留字"));
    }
    Ok(())
}

/// 最终展示结束语：直接消费领域层已插值的非空节点或问卷级文案，仅缺失时按流程终点使用系统默认文案。
pub(crate) fn resolve_end_message(end_message: Option<String>, outcome: Outcome) -> String {
    match end_message {
        Some(message) => message,
        None => match outcome {
            Outcome::Complete => "感谢填写，您的答卷已提交".to_owned(),
            Outcome::ScreenOut => "感谢您的参与，根据您的回答本次调查已结束".to_owned(),
        },
    }
}

/// 根据本次提交结果计算新的有效完成计数与是否触发满额自动关闭。
pub(crate) fn next_quota_state(
    max_responses: Option<i32>,
    complete_count: i32,
    outcome: Outcome,
) -> AppResult<(i32, bool)> {
    if outcome != Outcome::Complete {
        return Ok((complete_count, false));
    }
    let next_complete = complete_count
        .checked_add(1)
        .ok_or_else(|| AppError::internal("有效完成样本计数溢出"))?;
    let auto_close = max_responses.is_some_and(|limit| next_complete >= limit);
    Ok((next_complete, auto_close))
}

/// 幂等作用域：匿名固定为 `anonymous`，即使请求恰好携带登录 Cookie 也不采集用户 ID。
pub(crate) fn submission_scope(respondent_id: Option<Uuid>) -> String {
    respondent_id.map_or_else(|| "anonymous".to_owned(), |id| id.to_string())
}

/// 多标签页中 Pinia 缓存的账号可能落后于真实 Cookie：有声明头时，认证后的
/// `respondent_id` 必须与声明完全一致；声明头缺失时保持旧行为，重复（即使值相同）、
/// 格式错误、身份缺失或不匹配均在写库前拒绝。
pub(crate) fn ensure_expected_account(
    headers: &HeaderMap,
    respondent_id: Option<Uuid>,
) -> AppResult<()> {
    let mut values = headers.get_all(EXPECTED_ACCOUNT_HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(());
    };
    if values.next().is_some() {
        return Err(account_changed());
    }
    let expected = value
        .to_str()
        .ok()
        .and_then(|text| Uuid::parse_str(text).ok())
        .ok_or_else(account_changed)?;
    if respondent_id != Some(expected) {
        return Err(account_changed());
    }
    Ok(())
}

pub(crate) fn account_changed() -> AppError {
    AppError::conflict(
        "account_changed",
        "浏览器当前登录账号与原提交账号不一致，请切回原账号后重试",
    )
}

fn already_submitted() -> AppError {
    AppError::conflict(
        "already_submitted",
        "此账号已经提交过本问卷，跨发布版本也不能重复提交",
    )
}

async fn lock_public_survey(
    state: &AppState,
    headers: &HeaderMap,
    id: Uuid,
) -> AppResult<LockedSurvey> {
    let tx = state.db.begin().await?;
    // 排他行锁读取元数据行：与关闭、下架及并发提交串行，原子校验配额并更新 complete_count 防超发。
    let survey = survey::Entity::find_by_id(id)
        .select_only()
        .columns(repository::survey_meta_columns())
        .lock(LockType::Update)
        .into_model::<repository::SurveyMetaRow>()
        .one(&tx)
        .await?
        .ok_or_else(AppError::not_found)?;
    // anonymous 与尚未设置的模式绝不解释 Cookie；login_once 只在这里认证一次。
    let respondent_id = match survey.mode {
        Some(FillingMode::LoginOnce) => Some(auth::authenticate(headers, &tx).await?.id),
        Some(FillingMode::Anonymous) | None => None,
    };
    // 发布者禁用状态在同一事务内读取；禁用不能阻止已经成功的合法重试。
    let owner_disabled = publisher_disabled(&tx, survey.owner_id).await?;
    Ok(LockedSurvey {
        tx,
        survey,
        respondent_id,
        owner_disabled,
    })
}

fn ensure_available(locked: &LockedSurvey, now: DateTime<Utc>) -> AppResult<()> {
    if locked.owner_disabled {
        return Err(AppError::conflict(
            "publisher_disabled",
            "发布者账号暂不可用，问卷暂停接受填写",
        ));
    }
    repository::ensure_collecting(
        locked.survey.status,
        locked.survey.deadline,
        locked.survey.max_responses,
        locked.survey.complete_count,
        locked.survey.taken_down,
        now,
    )?;
    ensure_open(locked.survey.open_at, now)
}

async fn ensure_not_submitted(
    db: &impl ConnectionTrait,
    survey_id: Uuid,
    respondent_id: Uuid,
) -> AppResult<()> {
    let receipt = response::Entity::find()
        .select_only()
        .column(response::Column::Id)
        .filter(response::Column::SurveyId.eq(survey_id))
        .filter(response::Column::RespondentId.eq(respondent_id))
        .into_tuple::<Uuid>()
        .one(db)
        .await?;
    if receipt.is_some() {
        return Err(already_submitted());
    }
    Ok(())
}

/// 幂等秘密必须是浏览器安全随机生成的 UUIDv4 或时间有序 UUIDv7（RFC 4122 变体）。
///
/// 随机或时间有序版本都能保证「同一逻辑提交只生成一次」的熵；其它版本或自定义
/// 变体会让不同客户端猜中同一作用域记录。
pub(crate) fn validate_idempotency_key(key: Uuid) -> AppResult<()> {
    let supported = matches!(key.get_version(), Some(Version::Random | Version::SortRand));
    if !supported || key.get_variant() != Variant::RFC4122 {
        return Err(AppError::validation(
            "idempotency_key 必须是 UUIDv4 或 UUIDv7",
        ));
    }
    Ok(())
}

/// 把 `std::io::Write` 直接接到 SHA-256：`digest` 0.11 不再提供该实现，
/// 这里用零分配的适配器保持与 `serde_json::to_writer` 的流式写入。
struct HashWriter(Sha256);

impl std::io::Write for HashWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0.update(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 规范化载荷的稳定摘要：同一版本、渠道、填答耗时与规范化答案必然得到同一哈希。
///
/// 直接流式写入 SHA-256，避免先把整份载荷序列化成中间字节缓冲。
pub(crate) fn submission_payload_hash(
    version_id: Uuid,
    answers: &BTreeMap<Uuid, Value>,
    channel: Option<&str>,
    duration_ms: Option<i64>,
) -> AppResult<String> {
    let payload = NormalizedPayload {
        version_id,
        answers,
        channel,
        duration_ms,
    };
    let mut hasher = HashWriter(Sha256::new());
    serde_json::to_writer(&mut hasher, &payload)?;
    Ok(hex::encode(hasher.0.finalize()))
}

/// 填写前的知情提示：只有登录限次模式保留账号关联用于限次，不能宣称为完全匿名。
pub(crate) fn privacy_notice(mode: FillingMode) -> PrivacyNotice {
    let mode_notice = match mode {
        FillingMode::Anonymous => {
            "公开匿名：即使已登录，答卷也不关联账号。不承诺按自然人限次，也不宣称不可追踪或严格一人一票。"
        }
        FillingMode::LoginOnce => {
            "登录限次：同一账号对本问卷跨版本最多提交一次。平台保留内部账号关联用于限次，不能称为完全匿名；发布者页面及导出不提供账号信息。"
        }
    };
    PrivacyNotice {
        mode_notice,
        data_visibility: "答卷、统计和导出仅向本问卷发布者开放，不默认公开结果；管理员治理接口不提供他人答卷。数据库运维权限与业务角色不同。",
        sensitive_data_notice: "请阅读调查目的，仅提交调查所需的非敏感信息，不要填写密码、证件号码等不必要的敏感信息。当前系统用于教学演示及知情同意的非敏感调查。",
        public_link_notice: "公开链接不是保密访问控制，获得链接的人可能访问题面。系统不采集设备指纹或地理位置进入答卷，匿名不意味着数据库运维人员无法接触数据。",
    }
}

pub(crate) fn idempotency_conflict() -> AppError {
    AppError::conflict(
        "idempotency_conflict",
        "此提交标识已用于不同载荷，请使用原版本与原答案重试",
    )
}
