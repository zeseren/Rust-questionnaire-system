//! 真实 PostgreSQL 集成测试：受 `TEST_DATABASE_URL` 门控。
//!
//! 未设置该环境变量时直接返回，`cargo test --workspace` 在纯内存下不依赖任何外部服务。
//! 每个用例只在 `TEST_DATABASE_URL` 指向的库中创建独立 UUID schema，连接池所有连接
//! 统一设置该 schema 的 `search_path`，建表、业务读写与清理都只落在本 schema 内，
//! 绝不删除公共表，也不会读取生产连接串。
//!
//! 覆盖迁移与数据库契约、`login_once` 与 `screen_out` 共享唯一约束、三态及耗时/渠道约束，
//! 以及经真实 Axum 路由发布含 `complete`/`screen_out` 两路流程的版本后，验证筛选不占额、
//! 并发抢名额不超发、自动关闭及关闭后重放原回执。

use std::sync::Arc;

use axum::http::StatusCode;
use chrono::{Duration, Utc};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, DbErr, Statement,
    Value,
};
use sea_orm_migration::MigratorTrait;
use serde_json::{Value as JsonValue, json};
use uuid::Uuid;

use crate::{
    AppState,
    tests::support::{send_raw_http, test_config, test_state},
};

/// 每个用例独占一个 schema。用例任务断言失败时，外层仍会清理该 schema。
async fn 在独立测试库运行<F>(case: impl FnOnce(DatabaseConnection) -> F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let schema = format!("wenxu_test_{}", Uuid::now_v7().simple());
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(20)
        .min_connections(1)
        .connect_timeout(std::time::Duration::from_secs(5))
        .acquire_timeout(std::time::Duration::from_secs(5))
        .sqlx_logging(false)
        .set_schema_search_path(schema.clone());
    let db = Database::connect(options)
        .await
        .expect("TEST_DATABASE_URL 必须可以连接 PostgreSQL");
    db.execute_unprepared(&format!(r#"CREATE SCHEMA "{schema}""#))
        .await
        .expect("创建独立测试 schema 失败");
    let current = db
        .query_one_raw(语句("SELECT current_schema() AS value", Vec::new()))
        .await
        .expect("读取当前 schema 失败")
        .expect("current_schema() 必须返回一行")
        .try_get::<String>("", "value")
        .expect("current_schema() 必须是字符串");
    assert_eq!(current, schema, "连接 search_path 必须落在本用例 schema");
    let connection = db.clone();
    let task = case(connection.clone());
    let result = tokio::spawn(async move {
        crate::migration::Migrator::up(&connection, None)
            .await
            .expect("测试库迁移失败");
        crate::migration::verify_schema(&connection)
            .await
            .expect("测试库结构指纹不一致");
        task.await;
    })
    .await;
    db.execute_unprepared(&format!(r#"DROP SCHEMA "{schema}" CASCADE"#))
        .await
        .expect("清理测试 schema 失败");
    db.close().await.expect("关闭测试连接失败");
    result.expect("数据库契约用例失败");
}

fn 语句(sql: &str, values: Vec<Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

async fn 执行(db: &DatabaseConnection, sql: &str, values: Vec<Value>) -> Result<(), DbErr> {
    db.execute_raw(语句(sql, values)).await.map(|_| ())
}

async fn 创建用户(db: &DatabaseConnection, 用户名: &str) -> Uuid {
    let id = Uuid::now_v7();
    执行(
        db,
        r#"INSERT INTO users (id, username, password_hash, role, disabled, created_at)
           VALUES ($1, $2, $3, 'user', false, $4)"#,
        vec![
            id.into(),
            用户名.to_owned().into(),
            "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$hash"
                .to_owned()
                .into(),
            Utc::now().into(),
        ],
    )
    .await
    .expect("创建测试用户失败");
    id
}

/// 插入一份问卷；非未发布状态会同时创建一个发布版本以满足 CHECK 与外键约束。
async fn 创建问卷(
    db: &DatabaseConnection,
    owner_id: Uuid,
    title: &str,
    status: &str,
    mode: Option<&str>,
    deadline: Option<chrono::DateTime<Utc>>,
) -> Uuid {
    let id = Uuid::now_v7();
    let now = Utc::now();
    let draft = json!({
        "logic": null,
        "title": title,
        "description": "",
        "purpose": "集成测试",
        "thank_you": "谢谢",
        "questions": [],
    });
    执行(
        db,
        r#"INSERT INTO surveys
           (id, owner_id, status, mode, deadline, taken_down, draft, revision,
            current_version_id, created_at, updated_at)
           VALUES ($1, $2, 'unpublished', NULL, NULL, false, $3, 1, NULL, $4, $4)"#,
        vec![id.into(), owner_id.into(), draft.clone().into(), now.into()],
    )
    .await
    .expect("插入问卷失败");
    if status == "unpublished" {
        return id;
    }
    let version_id = Uuid::now_v7();
    执行(
        db,
        r#"INSERT INTO versions (id, survey_id, number, document, published_at)
           VALUES ($1, $2, 1, $3, $4)"#,
        vec![version_id.into(), id.into(), draft.into(), now.into()],
    )
    .await
    .expect("插入发布版本失败");
    执行(
        db,
        r#"UPDATE surveys
           SET status = $2, mode = $3, deadline = $4, current_version_id = $5, updated_at = $6
           WHERE id = $1"#,
        vec![
            id.into(),
            status.to_owned().into(),
            mode.map(str::to_owned).into(),
            deadline.into(),
            version_id.into(),
            now.into(),
        ],
    )
    .await
    .expect("更新问卷状态失败");
    id
}

/// 读取问卷当前的发布版本 ID；问卷必须存在且已有发布版本。
async fn 读取当前版本(db: &DatabaseConnection, 问卷: Uuid) -> Uuid {
    db.query_one_raw(语句(
        "SELECT current_version_id AS value FROM surveys WHERE id = $1",
        vec![问卷.into()],
    ))
    .await
    .expect("读取版本失败")
    .expect("问卷必须存在")
    .try_get::<Uuid>("", "value")
    .expect("current_version_id 必须存在")
}

async fn 创建答卷(
    db: &DatabaseConnection,
    survey_id: Uuid,
    version_id: Uuid,
    respondent_id: Option<Uuid>,
    outcome: &str,
    question_states: serde_json::Value,
) -> Result<Uuid, DbErr> {
    let id = Uuid::now_v7();
    let scope = respondent_id.map_or_else(|| "anonymous".to_owned(), |id| id.to_string());
    let result = 执行(
        db,
        r#"INSERT INTO responses
           (id, survey_id, version_id, respondent_id, scope, key_hash, payload_hash,
            answers, outcome, question_states, submitted_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, '{}'::jsonb, $8, $9, $10)"#,
        vec![
            id.into(),
            survey_id.into(),
            version_id.into(),
            respondent_id.into(),
            scope.into(),
            Uuid::new_v4().to_string().into(),
            Uuid::new_v4().to_string().into(),
            outcome.to_owned().into(),
            question_states.into(),
            Utc::now().into(),
        ],
    )
    .await;
    result.map(|()| id)
}

async fn 读取整数(db: &DatabaseConnection, sql: &str, values: Vec<Value>) -> i64 {
    let row = db
        .query_one_raw(语句(sql, values))
        .await
        .expect("聚合查询失败")
        .expect("聚合查询必须返回一行");
    row.try_get("", "value").expect("聚合查询必须返回整数")
}

/// 真实_postgresql_迁移与契约
#[tokio::test]
async fn real_postgresql_migration_and_contract() {
    在独立测试库运行(|db| async move {

    // 1. 标题子串是字面匹配：`%` 不作为 LIKE 通配符。
    let 所有者 = 创建用户(&db, "owner_title").await;
    创建问卷(&db, 所有者, "春季问卷", "unpublished", None, None).await;
    创建问卷(&db, 所有者, "秋季问卷", "unpublished", None, None).await;
    let 字面标题 = 创建问卷(&db, 所有者, "100% 满意度", "unpublished", None, None).await;
    assert_ne!(字面标题, Uuid::nil());
    let 标题查询 = r#"SELECT count(*)::bigint AS value FROM surveys
           WHERE owner_id = $1
             AND strpos(lower(draft ->> 'title'), lower($2)) > 0"#;
    let 标题计数 = 读取整数(&db, 标题查询, vec![所有者.into(), "问卷".to_owned().into()]).await;
    assert_eq!(标题计数, 2, "标题子串应命中两份问卷");
    let 百分号计数 = 读取整数(&db, 标题查询, vec![所有者.into(), "%".to_owned().into()]).await;
    assert_eq!(百分号计数, 1, "% 必须按字面匹配");

    // 2. 首页计数：收集中的过期问卷计入 closed，总数与各状态一致。
    let 计数所有者 = 创建用户(&db, "owner_counts").await;
    let 未来 = Utc::now() + Duration::hours(1);
    let 过去 = Utc::now() - Duration::hours(1);
    创建问卷(&db, 计数所有者, "未发布", "unpublished", None, None).await;
    创建问卷(
        &db,
        计数所有者,
        "收集中",
        "collecting",
        Some("anonymous"),
        Some(未来),
    )
    .await;
    创建问卷(
        &db,
        计数所有者,
        "已过期",
        "collecting",
        Some("anonymous"),
        Some(过去),
    )
    .await;
    let 满额 = 创建问卷(
        &db,
        计数所有者,
        "已满额",
        "collecting",
        Some("anonymous"),
        Some(未来),
    )
    .await;
    执行(
        &db,
        "UPDATE surveys SET max_responses = 5, complete_count = 5 WHERE id = $1",
        vec![满额.into()],
    )
    .await
    .expect("设置满额状态失败");
    创建问卷(&db, 计数所有者, "已关闭", "closed", Some("anonymous"), None).await;
    创建问卷(
        &db,
        计数所有者,
        "已归档",
        "archived",
        Some("anonymous"),
        None,
    )
    .await;
    let row = db
        .query_one_raw(语句(
            r#"SELECT
                   count(*) FILTER (WHERE status = 'unpublished') AS unpublished,
                   count(*) FILTER (WHERE status = 'collecting'
                       AND (deadline IS NULL OR deadline > $2)
                       AND (max_responses IS NULL OR complete_count < max_responses)) AS collecting,
                   count(*) FILTER (WHERE status = 'closed'
                       OR (status = 'collecting'
                           AND (deadline <= $2
                               OR (max_responses IS NOT NULL AND complete_count >= max_responses)))) AS closed,
                   count(*) FILTER (WHERE status = 'archived') AS archived
               FROM surveys WHERE owner_id = $1"#,
            vec![计数所有者.into(), Utc::now().into()],
        ))
        .await
        .expect("计数查询失败")
        .expect("计数查询必须返回一行");
    let 计数 = |列: &str| -> i64 { row.try_get("", 列).expect("计数列必须存在") };
    assert_eq!(计数("unpublished"), 1);
    assert_eq!(计数("collecting"), 1);
    assert_eq!(计数("closed"), 3, "到期、满额与手动关闭均计入 closed");
    assert_eq!(计数("archived"), 1);
    assert_eq!(
        计数("unpublished") + 计数("collecting") + 计数("closed") + 计数("archived"),
        6,
        "四类状态必须覆盖全部问卷"
    );

    // 3. login_once 下 complete 与 screen_out 共享 (survey_id, respondent_id) 唯一约束。
    let 发布者 = 创建用户(&db, "owner_login_once").await;
    let 问卷 = 创建问卷(
        &db,
        发布者,
        "登录限次",
        "collecting",
        Some("login_once"),
        None,
    )
    .await;
    let version_id = 读取当前版本(&db, 问卷).await;
    let 填写者 = 创建用户(&db, "respondent_login_once").await;
    创建答卷(&db, 问卷, version_id, Some(填写者), "complete", json!({}))
        .await
        .expect("首份完成答卷必须插入");
    let 冲突 = 创建答卷(&db, 问卷, version_id, Some(填写者), "screen_out", json!({}))
        .await
        .expect_err("同一账号的第二份答卷必须被唯一约束拒绝");
    assert!(
        matches!(
            冲突.sql_err(),
            Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
        ),
        "筛选结束与正常完成必须共享唯一约束：{冲突}"
    );

    // 3.1 并发提交同样只能有一份成功。
    let 并发问卷 = 创建问卷(
        &db,
        发布者,
        "并发登录限次",
        "collecting",
        Some("login_once"),
        None,
    )
    .await;
    let 并发版本 = 读取当前版本(&db, 并发问卷).await;
    let 并发填写者 = 创建用户(&db, "respondent_concurrent").await;
    let 第一份 = 创建答卷(
        &db,
        并发问卷,
        并发版本,
        Some(并发填写者),
        "complete",
        json!({}),
    );
    let 第二份 = 创建答卷(
        &db,
        并发问卷,
        并发版本,
        Some(并发填写者),
        "screen_out",
        json!({}),
    );
    let (第一份, 第二份) = tokio::join!(第一份, 第二份);
    assert_eq!(
        (第一份.is_ok() as usize) + (第二份.is_ok() as usize),
        1,
        "并发提交必须恰好一份成功：{第一份:?} / {第二份:?}"
    );

    // 4. question_states 持久化为对象，并拒绝非对象 JSONB。
    let 题目 = Uuid::now_v7();
    let mut 状态 = serde_json::Map::new();
    状态.insert(题目.to_string(), json!("skipped"));
    let 状态 = serde_json::Value::Object(状态);
    let 答卷 = 创建答卷(&db, 并发问卷, 并发版本, None, "screen_out", 状态.clone())
        .await
        .expect("匿名答卷必须可以插入");
    let 读取 = db
        .query_one_raw(语句(
            "SELECT outcome, question_states FROM responses WHERE id = $1",
            vec![答卷.into()],
        ))
        .await
        .expect("读取答卷失败")
        .expect("答卷必须存在");
    assert_eq!(
        读取
            .try_get::<String>("", "outcome")
            .expect("outcome 必须存在"),
        "screen_out"
    );
    assert_eq!(
        读取
            .try_get::<serde_json::Value>("", "question_states")
            .expect("question_states 必须存在"),
        状态,
        "三态必须按 JSON 对象原样持久化"
    );
    let 非对象 = 创建答卷(&db, 并发问卷, 并发版本, None, "complete", json!([])).await;
    assert!(
        非对象.is_err(),
        "question_states 必须是 JSON 对象，数组应被 CHECK 拒绝"
    );

    }).await;
}

const 完成结束语: &str = "感谢参与完整调查";
const 筛选结束语: &str = "本次调查已结束";

/// 构造最小合法原始 HTTP 报文；写请求自动携带同源 Origin 与 CSRF 防护头。
fn 报文(method: &str, path: &str, cookie: Option<&str>, body: Option<&JsonValue>) -> String {
    let serialized = body.map(|value| serde_json::to_string(value).expect("请求体必须可序列化"));
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if !matches!(method, "GET" | "HEAD" | "OPTIONS") {
        request.push_str("Origin: http://localhost:3000\r\nX-CSRF-Protection: 1\r\n");
    }
    if let Some(cookie) = cookie {
        request.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if let Some(serialized) = &serialized {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", serialized.len()));
    } else if !matches!(method, "GET" | "HEAD" | "OPTIONS") {
        request.push_str("Content-Length: 0\r\n");
    }
    request.push_str("\r\n");
    if let Some(serialized) = serialized {
        request.push_str(&serialized);
    }
    request
}

/// 直接写入生产会话表，返回可通过 `Cookie: session=...` 使用的 64 位十六进制秘密。
async fn 创建会话(db: &DatabaseConnection, user_id: Uuid) -> String {
    let token = crate::auth::new_session_token().expect("生成测试会话令牌");
    执行(
        db,
        "INSERT INTO sessions (id_hash, user_id, expires_at) VALUES ($1, $2, $3)",
        vec![
            crate::auth::hash_secret(&token).into(),
            user_id.into(),
            (Utc::now() + Duration::hours(1)).into(),
        ],
    )
    .await
    .expect("创建测试会话失败");
    token
}

fn 解析_uuid(value: &JsonValue) -> Uuid {
    value
        .as_str()
        .expect("UUID 字段必须是字符串")
        .parse()
        .expect("UUID 字段格式必须合法")
}

/// 包含完整 `complete` 与 `screen_out` 两条终止路径的已发布版本题面夹具。
struct 两路问卷 {
    document: JsonValue,
    question_id: Uuid,
    complete_option: Uuid,
    screen_out_option: Uuid,
}

fn 创建两路问卷文档() -> 两路问卷 {
    let question_id = Uuid::now_v7();
    let complete_option = Uuid::now_v7();
    let screen_out_option = Uuid::now_v7();
    let page = Uuid::now_v7();
    let branch = Uuid::now_v7();
    let complete_end = Uuid::now_v7();
    let screen_out_end = Uuid::now_v7();
    let document = json!({
        "logic": {
            "flow": {
                "entry": page,
                "nodes": [
                    {
                        "type": "page",
                        "id": page,
                        "question_ids": [question_id],
                        "next": branch
                    },
                    {
                        "type": "branch",
                        "id": branch,
                        "branches": [{
                            "when": {
                                "op": "selected",
                                "question_id": question_id,
                                "option_id": complete_option
                            },
                            "target": complete_end
                        }],
                        "otherwise": screen_out_end
                    },
                    {
                        "type": "end",
                        "id": complete_end,
                        "outcome": "complete",
                        "message": 完成结束语
                    },
                    {
                        "type": "end",
                        "id": screen_out_end,
                        "outcome": "screen_out",
                        "message": 筛选结束语
                    }
                ]
            },
            "dsl_version": 1,
            "semantics_version": 1,
            "variables": [],
            "rules": []
        },
        "title": "HTTP 提交限额问卷",
        "description": "",
        "purpose": "验证真实 HTTP 提交、并发名额与关闭后重放",
        "thank_you": "感谢填写",
        "questions": [{
            "id": question_id,
            "title": "选择提交路径",
            "required": true,
            "type": "single_choice",
            "options": [
                {"id": complete_option, "label": "完成"},
                {"id": screen_out_option, "label": "筛选结束"}
            ]
        }]
    });
    两路问卷 {
        document,
        question_id,
        complete_option,
        screen_out_option,
    }
}

fn 提交请求(
    version_id: Uuid,
    idempotency_key: Uuid,
    question_id: Uuid,
    option_id: Uuid,
    channel: Option<&str>,
    duration_ms: Option<i64>,
) -> JsonValue {
    let mut request = json!({
        "version_id": version_id,
        "idempotency_key": idempotency_key,
        "answers": [{"question_id": question_id, "value": option_id}],
    });
    if let Some(channel) = channel {
        request["channel"] = json!(channel);
    }
    if let Some(duration_ms) = duration_ms {
        request["duration_ms"] = json!(duration_ms);
    }
    request
}

/// 真实_postgresql_经_http_提交_筛选不占额_并发抢名额_关闭后重放原回执
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_postgresql_concurrent_quota_prevents_oversubscription() {
    在独立测试库运行(|db| async move {

    let 发布者 = 创建用户(&db, "owner_quota").await;
    let 发布者_token = 创建会话(&db, 发布者).await;
    let 发布者_cookie = format!("session={发布者_token}");
    let mut config = test_config();
    // 本用例专门验证数据库名额锁；提交限流桶放宽以避免 20+ 并发请求被 429 拦截。
    config.submissions_per_minute = 1_000;
    let state = AppState {
        db: db.clone(),
        config: Arc::new(config),
        ..test_state()
    };
    let app = crate::router(state);
    let 未来 = Utc::now() + Duration::hours(2);
    let 夹具 = 创建两路问卷文档();

    // 1. 通过真实 HTTP 管理路由创建草稿、设置模式/截止/上限并发布含两条终止路径的版本。
    let (状态, _, 创建响应) = send_raw_http(
        app.clone(),
        &报文(
            "POST",
            "/api/surveys",
            Some(&发布者_cookie),
            Some(&json!({"document": 夹具.document})),
        ),
    )
    .await;
    assert_eq!(状态, StatusCode::CREATED, "创建问卷失败：{创建响应}");
    let 问卷 = 解析_uuid(&创建响应["id"]);

    let (状态, _, 回收响应) = send_raw_http(
        app.clone(),
        &报文(
            "PATCH",
            &format!("/api/surveys/{问卷}/collection"),
            Some(&发布者_cookie),
            Some(&json!({
                "mode": "anonymous",
                "deadline": 未来,
                "max_responses": 5,
            })),
        ),
    )
    .await;
    assert_eq!(状态, StatusCode::OK, "设置回收配置失败：{回收响应}");
    assert_eq!(回收响应["mode"], "anonymous");
    assert_eq!(回收响应["max_responses"], 5);

    let (状态, _, 发布响应) = send_raw_http(
        app.clone(),
        &报文(
            "POST",
            &format!("/api/surveys/{问卷}/publish"),
            Some(&发布者_cookie),
            Some(&json!({"revision": 1})),
        ),
    )
    .await;
    assert_eq!(状态, StatusCode::CREATED, "发布问卷失败：{发布响应}");
    assert_eq!(发布响应["version"]["number"], 1);
    assert_eq!(发布响应["survey"]["status"], "collecting");
    let 版本 = 解析_uuid(&发布响应["version"]["id"]);

    // 发布后只改草稿标题，海报仍必须使用公开版本标题。
    let mut draft = 夹具.document;
    draft["title"] = json!("未发布的新标题");
    let (状态, _, 草稿) = send_raw_http(
        app.clone(),
        &报文(
            "PUT",
            &format!("/api/surveys/{问卷}/draft"),
            Some(&发布者_cookie),
            Some(&json!({"revision": 发布响应["survey"]["revision"], "document": draft})),
        ),
    )
    .await;
    assert_eq!(状态, StatusCode::OK, "保存新标题失败：{草稿}");
    let (状态, _, 标题) = send_raw_http(
        app.clone(),
        &报文(
            "GET",
            &format!("/api/surveys/{问卷}/published-title"),
            Some(&发布者_cookie),
            None,
        ),
    )
    .await;
    assert_eq!(状态, StatusCode::OK);
    assert_eq!(标题["title"], "HTTP 提交限额问卷");

    // 校验 schema 约束：open_at >= deadline、越界 max_responses、非法 access_code_hash 均被拒绝。
    let 非法窗口 = 执行(
        &db,
        "UPDATE surveys SET open_at = $2 WHERE id = $1",
        vec![问卷.into(), (未来 + Duration::minutes(1)).into()],
    )
    .await;
    assert!(非法窗口.is_err(), "open_at >= deadline 必须被 CHECK 拒绝");

    let 非法上限 = 执行(
        &db,
        "UPDATE surveys SET max_responses = 0 WHERE id = $1",
        vec![问卷.into()],
    )
    .await;
    assert!(非法上限.is_err(), "max_responses = 0 必须被 CHECK 拒绝");

    let 非法口令哈希 = 执行(
        &db,
        "UPDATE surveys SET access_code_hash = 'too_short' WHERE id = $1",
        vec![问卷.into()],
    )
    .await;
    assert!(
        非法口令哈希.is_err(),
        "非 64 位 access_code_hash 必须被 CHECK 拒绝"
    );

    // 2. 先确定性提交一次真实 screen_out 路径，验证其落库但不占有效名额。
    let 提交路径 = format!("/api/public/surveys/{问卷}/responses");
    let 筛选请求 = 提交请求(
        版本,
        Uuid::new_v4(),
        夹具.question_id,
        夹具.screen_out_option,
        Some("poster"),
        None,
    );
    let (状态, _, 原回执) =
        send_raw_http(app.clone(), &报文("POST", &提交路径, None, Some(&筛选请求))).await;
    assert_eq!(
        状态,
        StatusCode::CREATED,
        "screen_out 提交必须成功：{原回执}"
    );
    assert_eq!(原回执["status"], "submitted");
    assert_eq!(原回执["outcome"], "screen_out");
    assert_eq!(原回执["message"], 筛选结束语);
    let 原回执_id = 解析_uuid(&原回执["receipt_id"]);

    assert_eq!(
        读取整数(
            &db,
            "SELECT complete_count::bigint AS value FROM surveys WHERE id = $1",
            vec![问卷.into()],
        )
        .await,
        0,
        "screen_out 不得占用有效名额计数"
    );
    assert_eq!(
        读取整数(
            &db,
            "SELECT count(*)::bigint AS value FROM responses WHERE survey_id = $1 AND outcome = 'screen_out'",
            vec![问卷.into()],
        )
        .await,
        1,
        "screen_out 必须作为正式记录落库"
    );
    let (状态, _, 元信息) = send_raw_http(
        app.clone(),
        &报文(
            "GET",
            &format!("/api/public/surveys/{问卷}/meta"),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(状态, StatusCode::OK, "读取公开元信息失败：{元信息}");
    assert_eq!(
        元信息["remaining_responses"], 5,
        "screen_out 后剩余名额必须仍为 5"
    );

    // 3. 并发提交 20 份 complete，只允许 5 份占额并自动关闭。
    let 并发数 = 20;
    let mut 请求们 = Vec::with_capacity(并发数);
    for index in 0..并发数 {
        let channel = if index % 2 == 0 { Some("wechat") } else { None };
        请求们.push(提交请求(
            版本,
            Uuid::new_v4(),
            夹具.question_id,
            夹具.complete_option,
            channel,
            Some(5_000),
        ));
    }
    let mut handles = Vec::with_capacity(并发数);
    for request_body in &请求们 {
        let app = app.clone();
        let request = 报文("POST", &提交路径, None, Some(request_body));
        handles.push(tokio::spawn(
            async move { send_raw_http(app, &request).await },
        ));
    }

    let mut 成功数 = 0usize;
    let mut 配额拒绝 = 0usize;
    let mut 完成原回执: Option<(JsonValue, JsonValue)> = None;
    for (index, handle) in handles.into_iter().enumerate() {
        let (状态, _, 回执) = handle.await.expect("并发提交任务不应 panic");
        match 状态 {
            StatusCode::CREATED => {
                assert_eq!(回执["status"], "submitted");
                assert_eq!(
                    回执["outcome"], "complete",
                    "满额前成功提交必须是 complete：{回执}"
                );
                assert_eq!(回执["message"], 完成结束语);
                if 完成原回执.is_none() {
                    完成原回执 = Some((请求们[index].clone(), 回执.clone()));
                }
                成功数 += 1;
            }
            StatusCode::CONFLICT => {
                assert_eq!(
                    回执["error"]["code"], "quota_reached",
                    "满额后的并发提交必须精确返回 quota_reached：{回执}"
                );
                配额拒绝 += 1;
            }
            其他 => panic!("非预期的并发提交响应状态 {其他}：{回执}"),
        }
    }
    assert_eq!(成功数, 5, "恰好 5 份 complete 成功落库，严禁超发");
    assert_eq!(配额拒绝, 15, "其余 15 份并发提交必须全部因满额拒绝");

    let 问卷行 = db
        .query_one_raw(语句(
            "SELECT status, complete_count FROM surveys WHERE id = $1",
            vec![问卷.into()],
        ))
        .await
        .expect("读取问卷状态失败")
        .expect("问卷必须存在");
    assert_eq!(
        问卷行.try_get::<String>("", "status").expect("status 列"),
        "closed",
        "满额后必须自动落库关闭"
    );
    assert_eq!(
        问卷行
            .try_get::<i32>("", "complete_count")
            .expect("complete_count 列"),
        5,
        "物化计数必须精确等于 5"
    );
    assert_eq!(
        读取整数(
            &db,
            "SELECT count(*)::bigint AS value FROM responses WHERE survey_id = $1 AND outcome = 'complete'",
            vec![问卷.into()],
        )
        .await,
        5,
        "落库 complete 答卷数必须精确等于 5"
    );
    assert_eq!(
        读取整数(
            &db,
            "SELECT count(*)::bigint AS value FROM responses WHERE survey_id = $1 AND outcome = 'screen_out'",
            vec![问卷.into()],
        )
        .await,
        1,
        "screen_out 仍只保留首次确定性提交的一条记录"
    );

    // 4. 满额已自动关闭；再走生产关闭接口确认幂等关闭，并在关闭后重放两份原回执。
    let (状态, _, 关闭响应) = send_raw_http(
        app.clone(),
        &报文(
            "POST",
            &format!("/api/surveys/{问卷}/close"),
            Some(&发布者_cookie),
            None,
        ),
    )
    .await;
    assert_eq!(状态, StatusCode::OK, "关闭问卷失败：{关闭响应}");
    assert_eq!(关闭响应["status"], "closed");

    let (状态, _, 重放筛选) =
        send_raw_http(app.clone(), &报文("POST", &提交路径, None, Some(&筛选请求))).await;
    assert_eq!(
        状态,
        StatusCode::OK,
        "关闭后重放原 screen_out 载荷必须返回 200 与原回执：{重放筛选}"
    );
    assert_eq!(重放筛选, 原回执, "重放必须返回与首次提交完全相同的回执");
    assert_eq!(解析_uuid(&重放筛选["receipt_id"]), 原回执_id);

    let (完成请求, 完成回执) = 完成原回执.expect("至少有一份 complete 成功返回回执");
    let (状态, _, 重放完成) =
        send_raw_http(app.clone(), &报文("POST", &提交路径, None, Some(&完成请求))).await;
    assert_eq!(
        状态,
        StatusCode::OK,
        "关闭后重放原 complete 载荷必须返回 200 与原回执：{重放完成}"
    );
    assert_eq!(重放完成, 完成回执, "complete 重放必须返回完全相同的回执");
    assert_eq!(
        读取整数(
            &db,
            "SELECT count(*)::bigint AS value FROM responses WHERE survey_id = $1",
            vec![问卷.into()],
        )
        .await,
        6,
        "重放不得新增答卷记录或重新占用名额"
    );

    // 验证 channel 字段约束（控制字符应被拒绝）。
    let 非法渠道 = 执行(
        &db,
        r#"INSERT INTO responses
           (id, survey_id, version_id, respondent_id, scope, key_hash, payload_hash,
            answers, outcome, question_states, channel, submitted_at)
           VALUES ($1, $2, $3, NULL, 'anonymous', $4, $5, '{}'::jsonb, 'complete', '{}'::jsonb, $6, $7)"#,
        vec![
            Uuid::now_v7().into(),
            问卷.into(),
            版本.into(),
            Uuid::new_v4().to_string().into(),
            Uuid::new_v4().to_string().into(),
            "bad\nchannel".to_owned().into(),
            Utc::now().into(),
        ],
    )
    .await;
    assert!(
        非法渠道.is_err(),
        "包含控制字符的 channel 必须被 CHECK 拒绝"
    );

    // 验证 duration_ms 约束（0..=604800000）与废卷过滤查询口径。
    for 非法耗时 in [-1_i64, 604_800_001_i64] {
        let 越界 = 执行(
            &db,
            r#"INSERT INTO responses
               (id, survey_id, version_id, respondent_id, scope, key_hash, payload_hash,
                answers, outcome, question_states, duration_ms, submitted_at)
               VALUES ($1, $2, $3, NULL, 'anonymous', $4, $5, '{}'::jsonb, 'complete', '{}'::jsonb, $6, $7)"#,
            vec![
                Uuid::now_v7().into(),
                问卷.into(),
                版本.into(),
                Uuid::new_v4().to_string().into(),
                Uuid::new_v4().to_string().into(),
                非法耗时.into(),
                Utc::now().into(),
            ],
        )
        .await;
        assert!(
            越界.is_err(),
            "越界 duration_ms={非法耗时} 必须被 CHECK 拒绝"
        );
    }

    let 耗时问卷 = 创建问卷(
        &db,
        发布者,
        "耗时过滤测试",
        "collecting",
        Some("anonymous"),
        None,
    )
    .await;
    let 耗时版本 = 读取当前版本(&db, 耗时问卷).await;
    for 耗时 in [
        None,
        Some(0_i64),
        Some(4_999_i64),
        Some(5_000_i64),
        Some(604_800_000_i64),
    ] {
        执行(
            &db,
            r#"INSERT INTO responses
               (id, survey_id, version_id, respondent_id, scope, key_hash, payload_hash,
                answers, outcome, question_states, duration_ms, submitted_at)
               VALUES ($1, $2, $3, NULL, 'anonymous', $4, $5, '{}'::jsonb, 'complete', '{}'::jsonb, $6, $7)"#,
            vec![
                Uuid::now_v7().into(),
                耗时问卷.into(),
                耗时版本.into(),
                Uuid::new_v4().to_string().into(),
                Uuid::new_v4().to_string().into(),
                耗时.into(),
                Utc::now().into(),
            ],
        )
        .await
        .expect("合法 duration_ms 必须插入成功");
    }
    let 保留数 = 读取整数(
        &db,
        "SELECT count(*)::bigint AS value FROM responses WHERE survey_id = $1 AND version_id = $2 AND duration_ms >= $3",
        vec![耗时问卷.into(), 耗时版本.into(), 5_000_i64.into()],
    )
    .await;
    assert_eq!(保留数, 2, "duration_ms >= 5000 应排除 NULL 与过快样本");
    let 剔除数 = 读取整数(
        &db,
        "SELECT count(*)::bigint AS value FROM responses WHERE survey_id = $1 AND version_id = $2 AND (duration_ms IS NULL OR duration_ms < $3)",
        vec![耗时问卷.into(), 耗时版本.into(), 5_000_i64.into()],
    )
    .await;
    assert_eq!(剔除数, 3, "被排除的废卷应精确包含 NULL 与 < 5000 的样本");

    }).await;
}

async fn 创建管理员(db: &DatabaseConnection, 用户名: &str) -> Uuid {
    let id = Uuid::now_v7();
    执行(
        db,
        r#"INSERT INTO users (id, username, password_hash, role, disabled, created_at)
           VALUES ($1, $2, $3, 'admin', false, $4)"#,
        vec![
            id.into(),
            用户名.to_owned().into(),
            "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$hash"
                .to_owned()
                .into(),
            Utc::now().into(),
        ],
    )
    .await
    .expect("创建测试管理员失败");
    id
}

/// 真实_postgresql_校园问卷广场筛选排序草稿隔离自动隐藏与管理员下架闭环
#[tokio::test]
async fn real_postgresql_plaza_filtering_sorting_isolation_and_governance_loop() {
    在独立测试库运行(|db| async move {
        let 发布者 = 创建用户(&db, "plaza_owner").await;
        let 被禁用户 = 创建用户(&db, "plaza_disabled_owner").await;
        let 管理员 = 创建管理员(&db, "plaza_admin").await;
        let 发布者_cookie = format!("session={}", 创建会话(&db, 发布者).await);
        let 管理员_cookie = format!("session={}", 创建会话(&db, 管理员).await);
        let state = AppState {
            db: db.clone(),
            ..test_state()
        };
        let app = crate::router(state);

        // 1. 验证数据库 CHECK 约束：is_public = true 且 category IS NULL 必须被拒绝；未知分类被拒绝。
        let 未发布 = 创建问卷(&db, 发布者, "约束测试", "unpublished", None, None).await;
        assert!(
            执行(
                &db,
                "UPDATE surveys SET is_public = true WHERE id = $1",
                vec![未发布.into()],
            )
            .await
            .is_err(),
            "is_public = true 且 category IS NULL 必须被 CHECK 拒绝"
        );
        assert!(
            执行(
                &db,
                "UPDATE surveys SET category = 'unknown_cat' WHERE id = $1",
                vec![未发布.into()],
            )
            .await
            .is_err(),
            "非法校园分类必须被 CHECK 拒绝"
        );

        // 2. 通过真实 HTTP 校验 PATCH /collection 强制先选分类。
        let (状态, _, 拒绝响应) = send_raw_http(
            app.clone(),
            &报文(
                "PATCH",
                &format!("/api/surveys/{未发布}/collection"),
                Some(&发布者_cookie),
                Some(&json!({"is_public": true})),
            ),
        )
        .await;
        assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(拒绝响应["error"]["code"], "validation_failed");
        assert_eq!(
            拒绝响应["error"]["message"],
            "公开收录到问卷广场前请选择校园分类"
        );

        // 3. 准备多份公开与隐藏问卷，覆盖分类、字面关键词、三种排序、草稿隔离、满额/过期/禁用隐藏。
        let now = Utc::now();
        let 问卷甲 = 创建问卷(
            &db,
            发布者,
            "100% 课程评教",
            "collecting",
            Some("anonymous"),
            Some(now + Duration::hours(2)),
        )
        .await;
        let 问卷乙 = 创建问卷(
            &db,
            发布者,
            "秋季社团纳新",
            "collecting",
            Some("login_once"),
            Some(now + Duration::hours(24)),
        )
        .await;
        let 问卷丙 = 创建问卷(
            &db,
            发布者,
            "校园饮食调研",
            "collecting",
            Some("anonymous"),
            None,
        )
        .await;
        let 已过期 = 创建问卷(
            &db,
            发布者,
            "已过期公开问卷",
            "collecting",
            Some("anonymous"),
            Some(now - Duration::minutes(5)),
        )
        .await;
        let 已满额 = 创建问卷(
            &db,
            发布者,
            "已满额公开问卷",
            "collecting",
            Some("anonymous"),
            Some(now + Duration::hours(5)),
        )
        .await;
        let 未公开 = 创建问卷(
            &db,
            发布者,
            "仅限链接问卷",
            "collecting",
            Some("anonymous"),
            None,
        )
        .await;
        let 禁用发布者问卷 = 创建问卷(
            &db,
            被禁用户,
            "被禁用发布者公开问卷",
            "collecting",
            Some("anonymous"),
            None,
        )
        .await;
        assert_ne!(未公开, Uuid::nil());

        // 配置公开分类、名额、访问口令与发布时间差
        执行(
            &db,
            "UPDATE surveys SET is_public = true, category = 'course_feedback', max_responses = 100, complete_count = 10, access_code_hash = repeat('a', 64) WHERE id = $1",
            vec![问卷甲.into()],
        )
        .await
        .expect("配置问卷甲失败");
        执行(
            &db,
            "UPDATE versions SET published_at = $2 WHERE survey_id = $1",
            vec![问卷甲.into(), (now - Duration::minutes(30)).into()],
        )
        .await
        .expect("设置问卷甲发布时间");
        // 修改问卷甲未发布草稿标题，验证草稿绝不泄露到广场
        执行(
            &db,
            r#"UPDATE surveys SET draft = jsonb_set(draft, '{title}', '"未发布草稿新标题"'::jsonb) WHERE id = $1"#,
            vec![问卷甲.into()],
        )
        .await
        .expect("更新草稿失败");

        执行(
            &db,
            "UPDATE surveys SET is_public = true, category = 'event_signup', max_responses = 20, complete_count = 18 WHERE id = $1",
            vec![问卷乙.into()],
        )
        .await
        .expect("配置问卷乙失败");
        执行(
            &db,
            "UPDATE versions SET published_at = $2 WHERE survey_id = $1",
            vec![问卷乙.into(), (now - Duration::minutes(10)).into()],
        )
        .await
        .expect("设置问卷乙发布时间");

        执行(
            &db,
            "UPDATE surveys SET is_public = true, category = 'campus_life' WHERE id = $1",
            vec![问卷丙.into()],
        )
        .await
        .expect("配置问卷丙失败");
        执行(
            &db,
            "UPDATE versions SET published_at = $2 WHERE survey_id = $1",
            vec![问卷丙.into(), (now - Duration::minutes(1)).into()],
        )
        .await
        .expect("设置问卷丙发布时间");

        执行(
            &db,
            "UPDATE surveys SET is_public = true, category = 'campus_life' WHERE id = $1",
            vec![已过期.into()],
        )
        .await
        .expect("配置已过期问卷");
        执行(
            &db,
            "UPDATE surveys SET is_public = true, category = 'campus_life', max_responses = 5, complete_count = 5 WHERE id = $1",
            vec![已满额.into()],
        )
        .await
        .expect("配置已满额问卷");
        执行(
            &db,
            "UPDATE surveys SET is_public = true, category = 'campus_life' WHERE id = $1",
            vec![禁用发布者问卷.into()],
        )
        .await
        .expect("配置被禁用户问卷");
        执行(
            &db,
            "UPDATE users SET disabled = true WHERE id = $1",
            vec![被禁用户.into()],
        )
        .await
        .expect("禁用用户");

        // 4. 免 Cookie 查询默认排序（latest）：仅返回 丙 -> 乙 -> 甲，过期/满额/未公开/禁用发布者均自动隐藏。
        let (状态, _, 广场) =
            send_raw_http(app.clone(), &报文("GET", "/api/public/plaza", None, None)).await;
        assert_eq!(状态, StatusCode::OK, "广场查询失败：{广场}");
        assert_eq!(广场["total"], 3);
        let ids: Vec<Uuid> = 广场["items"]
            .as_array()
            .expect("items 是数组")
            .iter()
            .map(|item| 解析_uuid(&item["id"]))
            .collect();
        assert_eq!(ids, vec![问卷丙, 问卷乙, 问卷甲], "latest 须按发布时间倒序");
        assert_eq!(
            广场["items"][2]["title"], "100% 课程评教",
            "广场必须显示已发布标题而非未发布草稿标题"
        );
        assert_eq!(广场["items"][2]["remaining_responses"], 90);
        assert_eq!(广场["items"][2]["requires_access_code"], true);
        assert!(广场["items"][2].get("owner_id").is_none());

        // 5. closing_soon 排序：甲（+2h）-> 乙（+24h）-> 丙（NULL）
        let (状态, _, 即将截止) = send_raw_http(
            app.clone(),
            &报文("GET", "/api/public/plaza?sort=closing_soon", None, None),
        )
        .await;
        assert_eq!(状态, StatusCode::OK);
        let closing_ids: Vec<Uuid> = 即将截止["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| 解析_uuid(&item["id"]))
            .collect();
        assert_eq!(closing_ids, vec![问卷甲, 问卷乙, 问卷丙]);

        // 6. quota_tight 排序：乙（剩 2）-> 甲（剩 90）-> 丙（不限 NULL）
        let (状态, _, 名额紧俏) = send_raw_http(
            app.clone(),
            &报文("GET", "/api/public/plaza?sort=quota_tight", None, None),
        )
        .await;
        assert_eq!(状态, StatusCode::OK);
        let tight_ids: Vec<Uuid> = 名额紧俏["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| 解析_uuid(&item["id"]))
            .collect();
        assert_eq!(tight_ids, vec![问卷乙, 问卷甲, 问卷丙]);

        // 7. 字面关键词（% 不当通配符，且不匹配未发布草稿）与分类筛选
        let (状态, _, 字面搜索) = send_raw_http(
            app.clone(),
            &报文("GET", "/api/public/plaza?keyword=%25", None, None),
        )
        .await;
        assert_eq!(状态, StatusCode::OK);
        assert_eq!(字面搜索["total"], 1, "% 仅按字面命中 100% 课程评教");
        assert_eq!(解析_uuid(&字面搜索["items"][0]["id"]), 问卷甲);

        let (状态, _, 分类筛选) = send_raw_http(
            app.clone(),
            &报文("GET", "/api/public/plaza?category=event_signup", None, None),
        )
        .await;
        assert_eq!(状态, StatusCode::OK);
        assert_eq!(分类筛选["total"], 1);
        assert_eq!(解析_uuid(&分类筛选["items"][0]["id"]), 问卷乙);

        // 8. 管理员列表展示 is_public / category，且 take_down 下架后广场实时消失、恢复后重新出现。
        let (状态, _, 治理列表) = send_raw_http(
            app.clone(),
            &报文("GET", "/api/admin/surveys", Some(&管理员_cookie), None),
        )
        .await;
        assert_eq!(状态, StatusCode::OK);
        let 治理甲 = 治理列表["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| 解析_uuid(&item["id"]) == 问卷甲)
            .expect("治理列表包含问卷甲");
        assert_eq!(治理甲["is_public"], true);
        assert_eq!(治理甲["category"], "course_feedback");

        let (状态, _, _) = send_raw_http(
            app.clone(),
            &报文(
                "PATCH",
                &format!("/api/admin/surveys/{问卷甲}"),
                Some(&管理员_cookie),
                Some(&json!({"taken_down": true, "reason": "内容审核下架"})),
            ),
        )
        .await;
        assert_eq!(状态, StatusCode::NO_CONTENT);

        let (状态, _, 下架后广场) =
            send_raw_http(app.clone(), &报文("GET", "/api/public/plaza", None, None)).await;
        assert_eq!(状态, StatusCode::OK);
        assert_eq!(下架后广场["total"], 2, "下架后广场必须立即隐藏该问卷");

        let (状态, _, _) = send_raw_http(
            app.clone(),
            &报文(
                "PATCH",
                &format!("/api/admin/surveys/{问卷甲}"),
                Some(&管理员_cookie),
                Some(&json!({"taken_down": false, "reason": "复审恢复"})),
            ),
        )
        .await;
        assert_eq!(状态, StatusCode::NO_CONTENT);

        let (状态, _, 恢复后广场) =
            send_raw_http(app.clone(), &报文("GET", "/api/public/plaza", None, None)).await;
        assert_eq!(状态, StatusCode::OK);
        assert_eq!(恢复后广场["total"], 3, "恢复后广场必须重新展示该问卷");
    })
    .await;
}
