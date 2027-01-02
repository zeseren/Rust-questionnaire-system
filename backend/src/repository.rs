//! 共享的归属查询和行锁。涉及问卷的写操作先锁问卷元数据行，再在同一事务内完成写入。
//!
//! 列表查询共用 `title_column` 与 `owned_survey_meta`，避免把整份 `JsonBinary` 草稿搬进内存；
//! 已发布版本不可变，`load_version` 统一加载并编译发布版本题面。

use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction,
    EntityTrait, FromQueryResult, QueryFilter, QuerySelect, Set, TransactionTrait,
    sea_query::{Expr, LockType, SimpleExpr, extension::postgres::PgExpr},
};
use std::sync::{Arc, Mutex, PoisonError};
use uuid::Uuid;

use crate::{
    domain::PreparedDocument,
    entities::{CampusCategory, FillingMode, SurveyStatus, survey, version},
    error::{AppError, AppResult},
};

/// 只从草稿 JSONB 中取出标题列，供各列表投影复用。
pub(crate) fn title_column() -> SimpleExpr {
    Expr::col(survey::Column::Draft).cast_json_field("title")
}

/// 草稿标题的字面子串筛选：本人列表与治理列表共用同一条绑定参数表达式。
pub(crate) fn title_contains(title: String) -> SimpleExpr {
    // strpos 是字面子串搜索：参数仍绑定，不拼接 SQL，也不存在 LIKE 通配符绕过。
    Expr::cust_with_values(
        "strpos(lower(\"surveys\".\"draft\" ->> 'title'), lower($1)) > 0",
        [title],
    )
}

/// 与 PostgreSQL `timestamptz` 一致的微秒时间：写响应与后续读回值不再有亚微秒差异。
pub(crate) fn now_micros() -> DateTime<Utc> {
    DateTime::from_timestamp_micros(Utc::now().timestamp_micros())
        .expect("当前系统时间在合法微秒范围内")
}

/// 问卷元数据投影：包含行锁、回收门禁与到期/满额物化所需的全部列，但不含 1 MiB 的 `draft`。
#[derive(FromQueryResult)]
pub(crate) struct SurveyMetaRow {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub status: SurveyStatus,
    pub mode: Option<FillingMode>,
    pub open_at: Option<DateTime<Utc>>,
    pub deadline: Option<DateTime<Utc>>,
    pub max_responses: Option<i32>,
    pub complete_count: i32,
    pub access_code_hash: Option<String>,
    pub is_public: bool,
    pub category: Option<CampusCategory>,
    pub taken_down: bool,
    pub revision: i64,
    pub current_version_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<&survey::Model> for SurveyMetaRow {
    fn from(record: &survey::Model) -> Self {
        Self {
            id: record.id,
            owner_id: record.owner_id,
            status: record.status,
            mode: record.mode,
            open_at: record.open_at,
            deadline: record.deadline,
            max_responses: record.max_responses,
            complete_count: record.complete_count,
            access_code_hash: record.access_code_hash.clone(),
            is_public: record.is_public,
            category: record.category,
            taken_down: record.taken_down,
            revision: record.revision,
            current_version_id: record.current_version_id,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

/// 元数据投影的列清单，供只读题面与行锁共用，避免两处字段顺序漂移。
pub(crate) fn survey_meta_columns() -> [survey::Column; 16] {
    [
        survey::Column::Id,
        survey::Column::OwnerId,
        survey::Column::Status,
        survey::Column::Mode,
        survey::Column::OpenAt,
        survey::Column::Deadline,
        survey::Column::MaxResponses,
        survey::Column::CompleteCount,
        survey::Column::AccessCodeHash,
        survey::Column::IsPublic,
        survey::Column::Category,
        survey::Column::TakenDown,
        survey::Column::Revision,
        survey::Column::CurrentVersionId,
        survey::Column::CreatedAt,
        survey::Column::UpdatedAt,
    ]
}

/// 按版本行编译出的发布版本；发布后不可变，可安全跨请求共享。
pub(crate) struct PublishedVersion {
    pub id: Uuid,
    pub number: i32,
    pub prepared: PreparedDocument,
}

/// 已发布版本不可变；进程内有界 LRU 缓存编译结果，避免每个请求重复解析题面 JSONB。
///
/// 只缓存最多 256 条；键是（问卷 UUID，版本 UUID），命中后移到队尾，超限淘汰最久未用条目。
/// 键包含问卷身份，缓存命中不会绕过「版本必须属于该问卷」的归属校验。
type CachedVersionEntry = ((Uuid, Uuid), Arc<PublishedVersion>);

pub(crate) struct VersionCache {
    entries: Mutex<Vec<CachedVersionEntry>>,
}

impl VersionCache {
    const CAPACITY: usize = 256;

    pub(crate) fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::with_capacity(Self::CAPACITY)),
        }
    }

    fn get(&self, key: (Uuid, Uuid)) -> Option<Arc<PublishedVersion>> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let index = entries.iter().rposition(|(cached, _)| *cached == key)?;
        let version = Arc::clone(&entries[index].1);
        if index + 1 != entries.len() {
            let entry = entries.remove(index);
            entries.push(entry);
        }
        Some(version)
    }

    fn put(&self, key: (Uuid, Uuid), version: Arc<PublishedVersion>) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = entries.iter().rposition(|(cached, _)| *cached == key) {
            entries.remove(index);
        } else if entries.len() >= Self::CAPACITY {
            entries.remove(0);
        }
        entries.push((key, version));
    }
}

/// 只投影编译所需的版本列；不搬运整行元数据。
#[derive(FromQueryResult)]
struct VersionRow {
    id: Uuid,
    number: i32,
    document: serde_json::Value,
}

/// 按问卷归属加载并编译发布版本；缓存命中不访问数据库。
///
/// 不存在或不属于该问卷时返回 `None`。
pub(crate) async fn load_version(
    db: &impl ConnectionTrait,
    cache: &VersionCache,
    survey_id: Uuid,
    version_id: Uuid,
) -> AppResult<Option<Arc<PublishedVersion>>> {
    let key = (survey_id, version_id);
    if let Some(version) = cache.get(key) {
        return Ok(Some(version));
    }
    let Some(row) = version::Entity::find_by_id(version_id)
        .filter(version::Column::SurveyId.eq(survey_id))
        .select_only()
        .columns([
            version::Column::Id,
            version::Column::Number,
            version::Column::Document,
        ])
        .into_model::<VersionRow>()
        .one(db)
        .await?
    else {
        return Ok(None);
    };
    let document = serde_json::from_value(row.document)?;
    let version = Arc::new(PublishedVersion {
        id: row.id,
        number: row.number,
        prepared: PreparedDocument::new(document).map_err(|error| AppError::internal(error))?,
    });
    cache.put(key, Arc::clone(&version));
    Ok(Some(version))
}

/// 只读取已锁定问卷的草稿单列投影；调用方须已在 `tx` 内持有该行锁，缺失视为内部不一致。
pub(crate) async fn load_survey_draft(
    tx: &DatabaseTransaction,
    id: Uuid,
) -> AppResult<serde_json::Value> {
    survey::Entity::find_by_id(id)
        .select_only()
        .column(survey::Column::Draft)
        .into_tuple::<serde_json::Value>()
        .one(tx)
        .await?
        .ok_or_else(|| AppError::internal("已锁定的问卷草稿缺失"))
}

/// 锁问卷元数据行，不读取草稿；锁序仍与所有写路径一致。
pub(crate) async fn lock_survey_meta(
    tx: &DatabaseTransaction,
    id: Uuid,
) -> AppResult<SurveyMetaRow> {
    lock_survey_meta_by(tx, id, None).await
}

/// 所有者写入的元数据入口：归属过滤与 `FOR UPDATE` 同一条查询，别人的行不会被锁定。
pub(crate) async fn lock_owned_survey_meta(
    tx: &DatabaseTransaction,
    owner_id: Uuid,
    id: Uuid,
) -> AppResult<SurveyMetaRow> {
    lock_survey_meta_by(tx, id, Some(owner_id)).await
}

/// 行锁查询的单一实现；`owner_id` 为 `None` 时不限归属（管理员路径）。
async fn lock_survey_meta_by(
    tx: &DatabaseTransaction,
    id: Uuid,
    owner_id: Option<Uuid>,
) -> AppResult<SurveyMetaRow> {
    let mut query = survey::Entity::find_by_id(id)
        .select_only()
        .columns(survey_meta_columns());
    if let Some(owner_id) = owner_id {
        query = query.filter(survey::Column::OwnerId.eq(owner_id));
    }
    query
        .lock(LockType::Update)
        .into_model::<SurveyMetaRow>()
        .one(tx)
        .await?
        .ok_or_else(AppError::not_found)
}

/// 把“回收中但已过截止时间或已达有效份数上限”物化为已关闭；只写状态与更新时间，不重写草稿列。
pub(crate) async fn expire_survey(
    tx: &DatabaseTransaction,
    mut survey: SurveyMetaRow,
    now: DateTime<Utc>,
) -> AppResult<SurveyMetaRow> {
    if survey.status.effective(
        survey.deadline,
        survey.max_responses,
        survey.complete_count,
        now,
    ) == survey.status
    {
        return Ok(survey);
    }
    survey::ActiveModel {
        id: Set(survey.id),
        status: Set(SurveyStatus::Closed),
        updated_at: Set(now),
        ..Default::default()
    }
    .update_without_returning(tx)
    .await?;
    survey.status = SurveyStatus::Closed;
    survey.updated_at = now;
    Ok(survey)
}

/// 所有者写路径的统一前缀：开事务、按归属锁元数据行、取当前时刻并物化到期。
///
/// 固定顺序是先锁行再取时间，到期判断使用锁内时刻；错误原样向上传播，提交仍由调用方在同一事务内完成。
pub(crate) async fn begin_owned_survey_write(
    db: &DatabaseConnection,
    owner_id: Uuid,
    id: Uuid,
) -> AppResult<(DatabaseTransaction, SurveyMetaRow, DateTime<Utc>)> {
    let tx = db.begin().await?;
    let meta = lock_owned_survey_meta(&tx, owner_id, id).await?;
    let now = now_micros();
    let meta = expire_survey(&tx, meta, now).await?;
    Ok((tx, meta, now))
}

/// 归属校验只需要 ID 与当前版本，不加载 1 MiB 的草稿。
#[derive(FromQueryResult)]
pub(crate) struct SurveyMeta {
    pub id: Uuid,
    pub current_version_id: Option<Uuid>,
}

pub(crate) async fn owned_survey_meta(
    db: &impl ConnectionTrait,
    owner_id: Uuid,
    id: Uuid,
) -> AppResult<SurveyMeta> {
    survey::Entity::find_by_id(id)
        .filter(survey::Column::OwnerId.eq(owner_id))
        .select_only()
        .columns([survey::Column::Id, survey::Column::CurrentVersionId])
        .into_model::<SurveyMeta>()
        .one(db)
        .await?
        .ok_or_else(AppError::not_found)
}

pub(crate) async fn owned_survey(
    db: &impl ConnectionTrait,
    owner_id: Uuid,
    id: Uuid,
) -> AppResult<survey::Model> {
    survey::Entity::find_by_id(id)
        .filter(survey::Column::OwnerId.eq(owner_id))
        .one(db)
        .await?
        .ok_or_else(AppError::not_found)
}

/// 配置了有效份数上限时返回剩余有效名额 `max(0, max - complete_count)`；未设上限返回 `None`。
pub(crate) fn remaining_responses(max_responses: Option<i32>, complete_count: i32) -> Option<i32> {
    max_responses.map(|limit| limit.saturating_sub(complete_count).max(0))
}

/// 新提交与公开读取的回收资格检查；成功重试不调用本函数。
///
/// 不拦截尚未到达的 `open_at`：`/meta` 在 `open_at > now` 时仍须返回 200 供前端渲染倒计时，
/// 题面读取与正式提交另行调用 `ensure_open` 拒绝未开放问卷。
pub(crate) fn ensure_collecting(
    status: SurveyStatus,
    deadline: Option<DateTime<Utc>>,
    max_responses: Option<i32>,
    complete_count: i32,
    taken_down: bool,
    now: DateTime<Utc>,
) -> AppResult<()> {
    if taken_down {
        return Err(AppError::conflict("taken_down", "问卷已被下架"));
    }
    match status {
        SurveyStatus::Unpublished => return Err(AppError::not_found()),
        SurveyStatus::Archived => return Err(AppError::conflict("archived", "问卷已归档")),
        SurveyStatus::Collecting | SurveyStatus::Closed => {}
    }
    if deadline.is_some_and(|limit| limit <= now) {
        return Err(AppError::conflict("deadline_passed", "问卷已到截止时间"));
    }
    if max_responses.is_some_and(|limit| complete_count >= limit) {
        return Err(AppError::conflict("quota_reached", "有效回收份数已达上限"));
    }
    if status == SurveyStatus::Closed {
        return Err(AppError::conflict("collection_closed", "问卷已关闭回收"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PublishedVersion, VersionCache};
    use crate::{domain::PreparedDocument, tests::support::survey_document};
    use std::sync::Arc;
    use uuid::Uuid;

    /// 反复命中最早条目后，新问卷只应挤掉次早条目；同一版本号不能跨问卷命中。
    #[test]
    fn version_cache_promotes_hits_and_isolates_surveys() {
        let cache = VersionCache::new();
        let version = Arc::new(PublishedVersion {
            id: Uuid::new_v4(),
            number: 1,
            prepared: PreparedDocument::new(survey_document()).expect("最小题面应可编译"),
        });
        let key = |survey| (Uuid::from_u128(survey), version.id);
        let capacity = VersionCache::CAPACITY as u128;
        for survey in 1..=capacity {
            cache.put(key(survey), Arc::clone(&version));
        }
        assert!(cache.get(key(1)).is_some());
        assert!(cache.get(key(1)).is_some());
        let new_key = key(capacity + 1);
        assert!(cache.get(new_key).is_none());
        cache.put(new_key, Arc::clone(&version));
        assert!(cache.get(key(1)).is_some());
        assert!(cache.get(key(2)).is_none());
        assert!(cache.get(new_key).is_some());
    }
}
