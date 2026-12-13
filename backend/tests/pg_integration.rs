//! 真实 PostgreSQL 集成测试：受 `TEST_DATABASE_URL` 门控。
//!
//! 未设置该环境变量时直接返回，`cargo test --workspace` 在纯内存下不依赖任何外部服务。
//! 设置后会在目标库上重建 `schema.sql` 的表结构，验证标题子串筛选、`login_once`
//! 与 `screen_out` 共享的唯一约束、`question_states` 持久化以及首页计数聚合。
//!
//! 该测试会删除并重建下列表，只能指向一次性测试库：
//! `audits`、`responses`、`versions`、`surveys`、`sessions`、`users`。

use chrono::{Duration, Utc};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, DbErr, Statement, TransactionTrait,
    Value,
};
use serde_json::json;
use uuid::Uuid;

const 建表脚本: &str = include_str!("../src/schema.sql");
const 清理脚本: &str =
    "DROP TABLE IF EXISTS audits, responses, versions, surveys, sessions, users CASCADE;";

/// 未设置 `TEST_DATABASE_URL` 时返回 `None`；设置时清理并重建全部表。
async fn 测试库() -> Option<DatabaseConnection> {
    let url = std::env::var("TEST_DATABASE_URL").ok()?;
    let db = Database::connect(url)
        .await
        .expect("TEST_DATABASE_URL 必须可以连接 PostgreSQL");
    db.execute_unprepared(清理脚本)
        .await
        .expect("清理旧测试表失败");
    db.execute_unprepared(建表脚本)
        .await
        .expect("执行 schema.sql 失败");
    Some(db)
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
    let Some(db) = 测试库().await else {
        return;
    };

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

    db.close().await.expect("关闭测试连接失败");
}

/// 真实_postgresql_高并发抢名额防超发与自动关闭
#[tokio::test]
async fn real_postgresql_concurrent_quota_prevents_oversubscription() {
    let Some(db) = 测试库().await else {
        return;
    };

    let 发布者 = 创建用户(&db, "owner_quota").await;
    let 未来 = Utc::now() + Duration::hours(2);
    let 问卷 = 创建问卷(
        &db,
        发布者,
        "限额报名问卷",
        "collecting",
        Some("anonymous"),
        Some(未来),
    )
    .await;
    let version_id = 读取当前版本(&db, 问卷).await;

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

    // 设置有效份数上限为 5，并发发起 20 个 complete + 5 个 screen_out 抢占。
    执行(
        &db,
        "UPDATE surveys SET max_responses = 5, complete_count = 0 WHERE id = $1",
        vec![问卷.into()],
    )
    .await
    .expect("设置限额失败");

    async fn 尝试提交(
        db: DatabaseConnection,
        survey_id: Uuid,
        version_id: Uuid,
        outcome: &'static str,
        channel: Option<&'static str>,
    ) -> Result<&'static str, &'static str> {
        let tx = db.begin().await.expect("开启提交事务失败");
        let row = tx
            .query_one_raw(语句(
                "SELECT status, max_responses, complete_count FROM surveys WHERE id = $1 FOR UPDATE",
                vec![survey_id.into()],
            ))
            .await
            .expect("加锁读取问卷失败")
            .expect("问卷必须存在");
        let status: String = row.try_get("", "status").expect("status");
        let max_responses: Option<i32> = row.try_get("", "max_responses").expect("max_responses");
        let complete_count: i32 = row.try_get("", "complete_count").expect("complete_count");
        if max_responses.is_some_and(|limit| complete_count >= limit) {
            tx.rollback().await.expect("回滚事务失败");
            return Err("quota_reached");
        }
        if status != "collecting" {
            tx.rollback().await.expect("回滚事务失败");
            return Err("collection_closed");
        }
        let receipt_id = Uuid::now_v7();
        tx.execute_raw(语句(
            r#"INSERT INTO responses
               (id, survey_id, version_id, respondent_id, scope, key_hash, payload_hash,
                answers, outcome, question_states, channel, submitted_at)
               VALUES ($1, $2, $3, NULL, 'anonymous', $4, $5, '{}'::jsonb, $6, '{}'::jsonb, $7, $8)"#,
            vec![
                receipt_id.into(),
                survey_id.into(),
                version_id.into(),
                Uuid::new_v4().to_string().into(),
                Uuid::new_v4().to_string().into(),
                outcome.to_owned().into(),
                channel.map(str::to_owned).into(),
                Utc::now().into(),
            ],
        ))
        .await
        .expect("插入答卷失败");

        if outcome == "complete" {
            let next_complete = complete_count + 1;
            let auto_close = max_responses.is_some_and(|limit| next_complete >= limit);
            if auto_close {
                tx.execute_raw(语句(
                    "UPDATE surveys SET complete_count = $2, status = 'closed', updated_at = $3 WHERE id = $1",
                    vec![survey_id.into(), next_complete.into(), Utc::now().into()],
                ))
                .await
                .expect("累加并自动关闭失败");
            } else {
                tx.execute_raw(语句(
                    "UPDATE surveys SET complete_count = $2 WHERE id = $1",
                    vec![survey_id.into(), next_complete.into()],
                ))
                .await
                .expect("累加计数失败");
            }
        }
        tx.commit().await.expect("提交事务失败");
        Ok(outcome)
    }

    let mut handles = Vec::with_capacity(25);
    for idx in 0..20 {
        let db_clone = db.clone();
        let ch = if idx % 2 == 0 { Some("wechat") } else { None };
        handles.push(tokio::spawn(尝试提交(
            db_clone, 问卷, version_id, "complete", ch,
        )));
    }
    for _ in 0..5 {
        let db_clone = db.clone();
        handles.push(tokio::spawn(尝试提交(
            db_clone,
            问卷,
            version_id,
            "screen_out",
            Some("poster"),
        )));
    }

    let mut complete_ok = 0usize;
    let mut screen_out_ok = 0usize;
    let mut quota_rejected = 0usize;
    for handle in handles {
        match handle.await.expect("并发任务不应 panic") {
            Ok("complete") => complete_ok += 1,
            Ok("screen_out") => screen_out_ok += 1,
            Err("quota_reached") => quota_rejected += 1,
            其他 => panic!("非预期的并发结果：{其他:?}"),
        }
    }

    assert_eq!(
        complete_ok, 5,
        "恰好只能有 5 份 complete 成功落库，严禁超发"
    );
    assert_eq!(
        complete_ok + screen_out_ok + quota_rejected,
        25,
        "其余并发提交均须精确返回 quota_reached"
    );

    let survey_row = db
        .query_one_raw(语句(
            "SELECT status, complete_count FROM surveys WHERE id = $1",
            vec![问卷.into()],
        ))
        .await
        .expect("读取问卷状态失败")
        .expect("问卷必须存在");
    assert_eq!(
        survey_row
            .try_get::<String>("", "status")
            .expect("status 列"),
        "closed",
        "满额后必须自动落库关闭"
    );
    assert_eq!(
        survey_row
            .try_get::<i32>("", "complete_count")
            .expect("complete_count 列"),
        5,
        "物化计数必须精确等于 5"
    );

    let db_complete = 读取整数(
        &db,
        "SELECT count(*)::bigint AS value FROM responses WHERE survey_id = $1 AND outcome = 'complete'",
        vec![问卷.into()],
    )
    .await;
    assert_eq!(db_complete, 5, "落库 complete 答卷数必须精确等于 5");

    let db_screen_out = 读取整数(
        &db,
        "SELECT count(*)::bigint AS value FROM responses WHERE survey_id = $1 AND outcome = 'screen_out'",
        vec![问卷.into()],
    )
    .await;
    assert_eq!(
        db_screen_out as usize, screen_out_ok,
        "screen_out 落库数须与成功次数一致且不占满额名额"
    );

    // 验证 channel 字段约束（控制字符应被拒绝）
    let 非法渠道 = 执行(
        &db,
        r#"INSERT INTO responses
           (id, survey_id, version_id, respondent_id, scope, key_hash, payload_hash,
            answers, outcome, question_states, channel, submitted_at)
           VALUES ($1, $2, $3, NULL, 'anonymous', $4, $5, '{}'::jsonb, 'complete', '{}'::jsonb, $6, $7)"#,
        vec![
            Uuid::now_v7().into(),
            问卷.into(),
            version_id.into(),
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

    // 验证 duration_ms 约束（0..=604800000）与废卷过滤查询口径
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
                version_id.into(),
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

    db.close().await.expect("关闭测试连接失败");
}
