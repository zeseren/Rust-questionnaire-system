//! 校园问卷广场：免登录、无行锁的只读公开目录投影。
//!
//! 仅投影已发布版本（`versions.document`）中的标题、简介摘录与题目数量，
//! 绝不读取 `surveys.draft` 未发布草稿，绝不反序列化整份 `Document`，也绝不暴露发布者身份。

use axum::{Json, extract::State};
use chrono::{DateTime, Utc};
use sea_orm::{
    AccessMode, ActiveEnum, ConnectionTrait, FromQueryResult, IsolationLevel, Statement,
    TransactionOptions, TransactionTrait, Value as DbValue,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    AppState,
    entities::{CampusCategory, FillingMode},
    error::{AppError, AppResult, ErrorResponse},
    http::{ApiQuery, Page, PageBounds, optional_decimal},
    repository,
};

/// 校园问卷广场默认每页条数。
pub(crate) const DEFAULT_PLAZA_PAGE_SIZE: u64 = 12;
/// 校园问卷广场允许的最大每页条数。
pub(crate) const MAX_PLAZA_PAGE_SIZE: u64 = 50;

/// 校园问卷广场排序方式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PlazaSort {
    /// 最新发布优先（`versions.published_at DESC`）。
    #[default]
    Latest,
    /// 即将截止优先（`surveys.deadline ASC NULLS LAST`）。
    ClosingSoon,
    /// 剩余名额紧俏优先（`(max_responses - complete_count) ASC NULLS LAST`）。
    QuotaTight,
}

/// 校园问卷广场筛选与分页参数。
#[derive(Debug, Default, Deserialize)]
pub(crate) struct PlazaFilters {
    /// 五大校园分类筛选，省略时返回全部分类。
    pub(crate) category: Option<CampusCategory>,
    /// 已发布标题关键词（不区分大小写的字面子串匹配）。
    pub(crate) keyword: Option<String>,
    /// 排序方式，默认 `latest`。
    pub(crate) sort: Option<PlazaSort>,
    /// 页码，从 1 开始，默认 1。
    #[serde(default, deserialize_with = "optional_decimal")]
    pub(crate) page: Option<u64>,
    /// 每页条数，1..=50，默认 12。
    #[serde(default, deserialize_with = "optional_decimal")]
    pub(crate) page_size: Option<u64>,
}

impl PlazaFilters {
    /// 解析并校验广场分页边界（默认 12 条，上限 50 条）。
    pub(crate) fn bounds(&self) -> AppResult<PageBounds> {
        let page = self.page.unwrap_or(1);
        let page_size = self.page_size.unwrap_or(DEFAULT_PLAZA_PAGE_SIZE);
        if page == 0 || !(1..=MAX_PLAZA_PAGE_SIZE).contains(&page_size) {
            return Err(AppError::validation(
                "page 至少为 1，page_size 必须在 1..=50",
            ));
        }
        let offset = (page - 1)
            .checked_mul(page_size)
            .filter(|offset| *offset <= i64::MAX as u64)
            .ok_or_else(|| AppError::validation("页码过大"))?;
        Ok(PageBounds {
            page,
            page_size,
            offset,
            limit: page_size,
        })
    }
}

/// 校园问卷广场单条公开卡片投影；绝不包含草稿内容、发布者账号或门禁口令摘要。
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct PlazaItem {
    pub id: Uuid,
    pub title: String,
    pub description_excerpt: String,
    pub question_count: i32,
    pub category: CampusCategory,
    pub mode: FillingMode,
    pub open_at: Option<DateTime<Utc>>,
    pub deadline: Option<DateTime<Utc>>,
    pub max_responses: Option<i32>,
    pub complete_count: i32,
    /// 仅当配置了 `max_responses` 时返回剩余有效名额；未设上限时为 `null`。
    pub remaining_responses: Option<i32>,
    pub requires_access_code: bool,
    pub published_at: DateTime<Utc>,
}

/// 校园问卷广场分页响应（携带服务端校准时间 `server_now`）。
#[derive(Serialize, ToSchema)]
pub(crate) struct PlazaPage {
    pub server_now: DateTime<Utc>,
    #[serde(flatten)]
    pub page: Page<PlazaItem>,
}

/// 广场 SQL 只读投影行，仅取公开展示所需字段。
#[derive(Debug, FromQueryResult)]
pub(crate) struct PlazaRow {
    pub id: Uuid,
    pub title: String,
    pub description_excerpt: String,
    pub question_count: i32,
    pub category: CampusCategory,
    pub mode: FillingMode,
    pub open_at: Option<DateTime<Utc>>,
    pub deadline: Option<DateTime<Utc>>,
    pub max_responses: Option<i32>,
    pub complete_count: i32,
    pub requires_access_code: bool,
    pub published_at: DateTime<Utc>,
}

impl PlazaRow {
    pub(crate) fn into_item(self) -> PlazaItem {
        let remaining_responses =
            repository::remaining_responses(self.max_responses, self.complete_count);
        PlazaItem {
            id: self.id,
            title: self.title,
            description_excerpt: self.description_excerpt,
            question_count: self.question_count,
            category: self.category,
            mode: self.mode,
            open_at: self.open_at,
            deadline: self.deadline,
            max_responses: self.max_responses,
            complete_count: self.complete_count,
            remaining_responses,
            requires_access_code: self.requires_access_code,
            published_at: self.published_at,
        }
    }
}

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list_plaza))
}

/// 浏览校园问卷广场公开目录（免登录只读）
///
/// 仅展示已开启公开收录、处于回收态、未下架、发布者未禁用、未过期且未满额的已发布问卷。
/// 标题与简介摘录严格来自当前已发布版本，不泄露未发布草稿或发布者身份。
#[utoipa::path(
    get,
    path = "/api/public/plaza",
    tag = "问卷广场",
    params(
        ("category" = Option<CampusCategory>, Query, description = "五大校园分类筛选"),
        ("keyword" = Option<String>, Query, description = "已发布标题字面子串，不区分大小写"),
        ("sort" = Option<PlazaSort>, Query, description = "排序方式：latest（默认）/ closing_soon / quota_tight"),
        ("page" = Option<u64>, Query, description = "页码，从 1 开始，默认 1"),
        ("page_size" = Option<u64>, Query, description = "每页条数，1..=50，默认 12")
    ),
    responses(
        (status = 200, description = "校园问卷广场分页目录与服务端校准时间", body = PlazaPage),
        (status = 400, description = "查询参数格式错误", body = ErrorResponse),
        (status = 422, description = "筛选或分页参数不合法", body = ErrorResponse),
        (status = 500, description = "服务内部错误", body = ErrorResponse)
    )
)]
async fn list_plaza(
    State(state): State<AppState>,
    ApiQuery(filters): ApiQuery<PlazaFilters>,
) -> AppResult<Json<PlazaPage>> {
    Ok(Json(query_plaza(&state, &filters).await?))
}

/// 归一化广场关键词：拒绝 NUL 控制字符，纯空白视为无筛选。
pub(crate) fn normalize_keyword(raw: Option<&str>) -> AppResult<Option<String>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.contains('\0') {
        return Err(AppError::validation("搜索关键词不能包含 NUL 字符"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_owned()))
    }
}

/// 按排序参数返回固定白名单 `ORDER BY` 子句，绝不拼接外部输入。
pub(crate) fn order_by_clause(sort: PlazaSort) -> &'static str {
    match sort {
        PlazaSort::Latest => "ORDER BY v.published_at DESC, s.id DESC",
        PlazaSort::ClosingSoon => {
            "ORDER BY s.deadline ASC NULLS LAST, v.published_at DESC, s.id DESC"
        }
        PlazaSort::QuotaTight => {
            "ORDER BY (s.max_responses - s.complete_count) ASC NULLS LAST, v.published_at DESC, s.id DESC"
        }
    }
}

/// 构造校园问卷广场计数与投影 SQL 及绑定参数；所有用户输入均以位置参数绑定。
pub(crate) fn build_plaza_queries(
    now: DateTime<Utc>,
    category: Option<CampusCategory>,
    keyword: Option<&str>,
    sort: PlazaSort,
    bounds: PageBounds,
) -> (String, Vec<DbValue>, String, Vec<DbValue>) {
    let mut where_sql = String::from(
        "FROM surveys s \
         INNER JOIN versions v ON v.survey_id = s.id AND v.id = s.current_version_id \
         INNER JOIN users u ON u.id = s.owner_id \
         WHERE s.is_public = true \
           AND s.status = 'collecting' \
           AND s.taken_down = false \
           AND u.disabled = false \
           AND s.category IS NOT NULL \
           AND s.mode IS NOT NULL \
           AND (s.deadline IS NULL OR s.deadline > $1) \
           AND (s.max_responses IS NULL OR s.complete_count < s.max_responses)",
    );
    let mut base_values: Vec<DbValue> = vec![now.into()];
    let mut next_param = 2usize;

    if let Some(category) = category {
        where_sql.push_str(&format!(" AND s.category = ${next_param}"));
        base_values.push(category.to_value().into());
        next_param += 1;
    }
    if let Some(keyword) = keyword {
        where_sql.push_str(&format!(
            " AND strpos(lower(COALESCE(v.document ->> 'title', '')), lower(${next_param})) > 0"
        ));
        base_values.push(keyword.to_owned().into());
        next_param += 1;
    }

    let count_sql = format!("SELECT count(*)::bigint AS total {where_sql}");
    let count_values = base_values.clone();

    let limit_param = next_param;
    let offset_param = next_param + 1;
    let order_by = order_by_clause(sort);
    let list_sql = format!(
        "SELECT \
            s.id AS id, \
            COALESCE(v.document ->> 'title', '') AS title, \
            left(COALESCE(v.document ->> 'description', ''), 160) AS description_excerpt, \
            COALESCE(jsonb_array_length(v.document -> 'questions'), 0)::int AS question_count, \
            s.category AS category, \
            s.mode AS mode, \
            s.open_at AS open_at, \
            s.deadline AS deadline, \
            s.max_responses AS max_responses, \
            s.complete_count AS complete_count, \
            (s.access_code_hash IS NOT NULL) AS requires_access_code, \
            v.published_at AS published_at \
         {where_sql} \
         {order_by} \
         LIMIT ${limit_param} OFFSET ${offset_param}"
    );
    let mut list_values = base_values;
    list_values.push((bounds.limit as i64).into());
    list_values.push((bounds.offset as i64).into());

    (count_sql, count_values, list_sql, list_values)
}

async fn query_plaza(state: &AppState, filters: &PlazaFilters) -> AppResult<PlazaPage> {
    let bounds = filters.bounds()?;
    let keyword = normalize_keyword(filters.keyword.as_deref())?;
    let sort = filters.sort.unwrap_or_default();
    let now = repository::now_micros();
    let (count_sql, count_values, list_sql, list_values) =
        build_plaza_queries(now, filters.category, keyword.as_deref(), sort, bounds);
    let backend = state.db.get_database_backend();

    // 同一只读快照内读取总数与分页投影，不加任何行锁。
    let tx = state
        .db
        .begin_with_options(TransactionOptions {
            isolation_level: Some(IsolationLevel::RepeatableRead),
            access_mode: Some(AccessMode::ReadOnly),
            ..Default::default()
        })
        .await?;
    let total_raw = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            count_sql,
            count_values,
        ))
        .await?
        .ok_or_else(|| AppError::internal("广场总数查询没有返回行"))?
        .try_get::<i64>("", "total")?;
    let total = u64::try_from(total_raw).map_err(|_| AppError::internal("广场总数为负数"))?;
    let rows = PlazaRow::find_by_statement(Statement::from_sql_and_values(
        backend,
        list_sql,
        list_values,
    ))
    .all(&tx)
    .await?;
    tx.commit().await?;

    let items = rows.into_iter().map(PlazaRow::into_item).collect();
    Ok(PlazaPage {
        server_now: now,
        page: Page::new(items, total, bounds),
    })
}
