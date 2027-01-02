//! 问卷状态机、回收资格与公开提交契约：全部为纯函数，不触碰数据库。

use std::collections::BTreeMap;

use axum::{
    body::Body,
    extract::FromRequestParts,
    http::{HeaderMap, HeaderValue, Request, StatusCode},
};
use chrono::{Duration, Utc};
use sea_orm::ActiveEnum;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    domain::Document,
    entities::{AuditAction, CampusCategory, FillingMode, Outcome, SurveyStatus, UserRole},
    error::AppError,
    http::{ApiQuery, Page},
    plaza::{
        DEFAULT_PLAZA_PAGE_SIZE, MAX_PLAZA_PAGE_SIZE, PlazaFilters, PlazaPage, PlazaRow, PlazaSort,
        build_plaza_queries, normalize_keyword, order_by_clause,
    },
    repository::{SurveyMetaRow, ensure_collecting, remaining_responses},
    security,
    submissions::{
        MAX_DURATION_MS, PublicSurveyMeta, SubmitRequest, account_changed,
        enforce_access_code_gate, ensure_expected_account, ensure_open, idempotency_conflict,
        next_quota_state, privacy_notice, replay_receipt, resolve_end_message,
        submission_payload_hash, submission_scope, validate_channel, validate_duration_ms,
        validate_idempotency_key, verify_access_code_header,
    },
    surveys::{
        CollectionAction, CollectionSettings, SurveyFilters, ensure_editable,
        ensure_future_deadline, ensure_quota_remaining, ensure_revision, next_collection_status,
        survey_detail, validate_access_code, validate_collection_window, validate_max_responses,
        validate_mode_change, validate_public_listing,
    },
    tests::support::{error_json, send_raw_http, survey_model, test_state},
};

async fn 三元组(error: AppError) -> (StatusCode, String, String) {
    let (状态, _, body) = error_json(error).await;
    (
        状态,
        body["error"]["code"]
            .as_str()
            .expect("错误码必须是字符串")
            .to_owned(),
        body["error"]["message"]
            .as_str()
            .expect("错误消息必须是字符串")
            .to_owned(),
    )
}

/// 断言冲突错误的状态码、错误码与消息。
async fn 断言冲突(error: AppError, 期望码: &str, 期望消息: &str) {
    let (状态, 码, 消息) = 三元组(error).await;
    assert_eq!(状态, StatusCode::CONFLICT, "{期望码}");
    assert_eq!(码, 期望码);
    assert_eq!(消息, 期望消息);
}

/// 问卷状态在截止时间与满额上限边界上物化
#[test]
fn survey_status_materializes_at_deadline_boundary() {
    let now = Utc::now();
    let 未来 = now + Duration::seconds(1);
    let 过去 = now - Duration::seconds(1);
    for (status, deadline, max_responses, complete_count, 期望) in [
        (
            SurveyStatus::Collecting,
            None,
            None,
            0,
            SurveyStatus::Collecting,
        ),
        (
            SurveyStatus::Collecting,
            Some(未来),
            Some(10),
            9,
            SurveyStatus::Collecting,
        ),
        (
            SurveyStatus::Collecting,
            Some(未来),
            Some(10),
            10,
            SurveyStatus::Closed,
        ),
        (
            SurveyStatus::Collecting,
            None,
            Some(5),
            6,
            SurveyStatus::Closed,
        ),
        (
            SurveyStatus::Collecting,
            Some(now),
            None,
            0,
            SurveyStatus::Closed,
        ),
        (
            SurveyStatus::Collecting,
            Some(过去),
            None,
            0,
            SurveyStatus::Closed,
        ),
        (SurveyStatus::Closed, None, None, 0, SurveyStatus::Closed),
        (
            SurveyStatus::Closed,
            Some(未来),
            Some(10),
            0,
            SurveyStatus::Closed,
        ),
        (
            SurveyStatus::Unpublished,
            Some(过去),
            Some(1),
            1,
            SurveyStatus::Unpublished,
        ),
        (
            SurveyStatus::Archived,
            Some(过去),
            Some(1),
            1,
            SurveyStatus::Archived,
        ),
    ] {
        assert_eq!(
            status.effective(deadline, max_responses, complete_count, now),
            期望,
            "{status:?} 在 deadline={deadline:?}, max={max_responses:?}, count={complete_count} 时必须映射为 {期望:?}"
        );
    }
}

/// 实体枚举与数据库检查和序列化值严格对齐
#[test]
fn entity_enums_align_with_database_checks_and_serialized_values() {
    /// 从 schema.sql 的 CHECK 约束解析允许的文本集合。
    fn 约束值集合(列名: &str) -> std::collections::BTreeSet<String> {
        let 前缀 = format!("{列名} IN (");
        let 行 = include_str!("../schema.sql")
            .lines()
            .find(|行| 行.contains(&前缀))
            .expect("schema.sql 必须包含该列的 CHECK 约束");
        let 开始 = 行.find(&前缀).expect("前缀已匹配") + 前缀.len();
        let 结束 = 开始 + 行[开始..].find(')').expect("CHECK 约束必须以右括号结束");
        行[开始..结束]
            .split(',')
            .map(|文本| 文本.trim().trim_matches('\'').to_owned())
            .collect()
    }

    fn 断言枚举<T: ActiveEnum<Value = String> + Serialize>(变体: &[(T, &str)], 列名: &str) {
        let 期望: std::collections::BTreeSet<String> =
            变体.iter().map(|(_, 文本)| (*文本).to_owned()).collect();
        assert_eq!(
            约束值集合(列名),
            期望,
            "{列名} 的 CHECK 约束变化时必须同步枚举定义"
        );
        for (值, 期望文本) in 变体 {
            let 数据库值 = 值.to_value();
            let 序列化值 = serde_json::to_value(值).expect("枚举必须可序列化");
            assert_eq!(
                Value::String(数据库值.clone()),
                序列化值,
                "SeaORM 与 serde 的字符串值必须一致"
            );
            assert_eq!(数据库值.as_str(), *期望文本);
        }
    }

    断言枚举(
        &[
            (SurveyStatus::Unpublished, "unpublished"),
            (SurveyStatus::Collecting, "collecting"),
            (SurveyStatus::Closed, "closed"),
            (SurveyStatus::Archived, "archived"),
        ],
        "status",
    );
    断言枚举(
        &[
            (FillingMode::Anonymous, "anonymous"),
            (FillingMode::LoginOnce, "login_once"),
        ],
        "mode",
    );
    断言枚举(
        &[(UserRole::User, "user"), (UserRole::Admin, "admin")],
        "role",
    );
    断言枚举(
        &[
            (AuditAction::DisableUser, "disable_user"),
            (AuditAction::EnableUser, "enable_user"),
            (AuditAction::TakedownSurvey, "take_down"),
            (AuditAction::RestoreSurvey, "restore_survey"),
        ],
        "action",
    );
    断言枚举(
        &[
            (Outcome::Complete, "complete"),
            (Outcome::ScreenOut, "screen_out"),
        ],
        "outcome",
    );
    断言枚举(
        &[
            (CampusCategory::CourseFeedback, "course_feedback"),
            (CampusCategory::EventSignup, "event_signup"),
            (CampusCategory::AcademicResearch, "academic_research"),
            (CampusCategory::CampusLife, "campus_life"),
            (CampusCategory::SelfAssessment, "self_assessment"),
        ],
        "category",
    );
}

/// 新提交资格按问卷状态与满额上限给出具体错误
#[tokio::test]
async fn new_submission_eligibility_reports_specific_error_per_survey_status() {
    let now = Utc::now();
    let 未来 = now + Duration::seconds(60);
    let 过去 = now - Duration::seconds(60);
    ensure_collecting(SurveyStatus::Collecting, None, None, 0, false, now)
        .expect("无限期回收可提交");
    ensure_collecting(SurveyStatus::Collecting, Some(未来), Some(5), 4, false, now)
        .expect("未到期且未满额可提交");

    for (status, deadline, max_responses, complete_count, taken_down, 期望状态, 期望码, 期望消息) in [
        (
            SurveyStatus::Unpublished,
            None,
            None,
            0,
            true,
            StatusCode::CONFLICT,
            "taken_down",
            "问卷已被下架",
        ),
        (
            SurveyStatus::Archived,
            Some(过去),
            Some(1),
            1,
            true,
            StatusCode::CONFLICT,
            "taken_down",
            "问卷已被下架",
        ),
        (
            SurveyStatus::Unpublished,
            None,
            None,
            0,
            false,
            StatusCode::NOT_FOUND,
            "not_found",
            "资源不存在或不可访问",
        ),
        (
            SurveyStatus::Collecting,
            Some(过去),
            None,
            0,
            false,
            StatusCode::CONFLICT,
            "deadline_passed",
            "问卷已到截止时间",
        ),
        (
            SurveyStatus::Collecting,
            Some(now),
            None,
            0,
            false,
            StatusCode::CONFLICT,
            "deadline_passed",
            "问卷已到截止时间",
        ),
        (
            SurveyStatus::Collecting,
            Some(未来),
            Some(5),
            5,
            false,
            StatusCode::CONFLICT,
            "quota_reached",
            "有效回收份数已达上限",
        ),
        (
            SurveyStatus::Closed,
            Some(未来),
            Some(5),
            5,
            false,
            StatusCode::CONFLICT,
            "quota_reached",
            "有效回收份数已达上限",
        ),
        (
            SurveyStatus::Closed,
            None,
            Some(5),
            3,
            false,
            StatusCode::CONFLICT,
            "collection_closed",
            "问卷已关闭回收",
        ),
        (
            SurveyStatus::Closed,
            None,
            None,
            0,
            false,
            StatusCode::CONFLICT,
            "collection_closed",
            "问卷已关闭回收",
        ),
        (
            SurveyStatus::Archived,
            Some(过去),
            Some(1),
            1,
            false,
            StatusCode::CONFLICT,
            "archived",
            "问卷已归档",
        ),
    ] {
        let error = ensure_collecting(
            status,
            deadline,
            max_responses,
            complete_count,
            taken_down,
            now,
        )
        .expect_err("必须拒绝");
        let (状态, 码, 消息) = 三元组(error).await;
        assert_eq!(状态, 期望状态, "{status:?}");
        assert_eq!(码, 期望码, "{status:?}");
        assert_eq!(消息, 期望消息, "{status:?}");
    }
}

/// 回收设置的可清空字段区分省略清空与设定
#[test]
fn collection_settings_deadline_distinguishes_omitted_cleared_and_set() {
    let 省略 = serde_json::from_str::<CollectionSettings>(r#"{"mode":"anonymous"}"#)
        .expect("省略可清空字段合法");
    assert_eq!(省略.mode, Some(FillingMode::Anonymous));
    assert_eq!(省略.is_public, None, "省略 is_public 保留原值");
    assert_eq!(省略.category, None, "省略 category 保留原值");
    assert_eq!(省略.open_at, None, "省略 open_at 保留原值");
    assert_eq!(省略.deadline, None, "省略 deadline 保留原值");
    assert_eq!(省略.max_responses, None, "省略 max_responses 保留原值");
    assert_eq!(省略.access_code, None, "省略 access_code 保留原值");

    let 清空 = serde_json::from_str::<CollectionSettings>(
        r#"{"mode":"anonymous","is_public":false,"category":null,"open_at":null,"deadline":null,"max_responses":null,"access_code":null}"#,
    )
    .expect("显式 null 合法");
    assert_eq!(清空.is_public, Some(false));
    assert_eq!(清空.category, Some(None), "显式 null 表示清空 category");
    assert_eq!(清空.open_at, Some(None), "显式 null 表示清空 open_at");
    assert_eq!(清空.deadline, Some(None), "显式 null 表示清空 deadline");
    assert_eq!(
        清空.max_responses,
        Some(None),
        "显式 null 表示清空 max_responses"
    );
    assert_eq!(
        清空.access_code,
        Some(None),
        "显式 null 表示清空 access_code"
    );

    let 设定 = serde_json::from_str::<CollectionSettings>(
        r#"{"mode":"login_once","is_public":true,"category":"course_feedback","open_at":"2026-09-01T01:00:00Z","deadline":"2026-12-31T12:00:00Z","max_responses":120,"access_code":"CS2401"}"#,
    )
    .expect("设定全部回收字段合法");
    assert_eq!(设定.mode, Some(FillingMode::LoginOnce));
    assert_eq!(设定.is_public, Some(true));
    assert_eq!(设定.category, Some(Some(CampusCategory::CourseFeedback)));
    assert_eq!(
        设定.open_at.flatten().map(|t| t.to_rfc3339()),
        Some("2026-09-01T01:00:00+00:00".to_owned())
    );
    assert_eq!(
        设定.deadline.flatten().map(|t| t.to_rfc3339()),
        Some("2026-12-31T12:00:00+00:00".to_owned())
    );
    assert_eq!(设定.max_responses, Some(Some(120)));
    assert_eq!(设定.access_code, Some(Some("CS2401".to_owned())));

    let result = serde_json::from_str::<CollectionSettings>(r#"{"mode":"匿名"}"#);
    let Err(error) = result else {
        panic!("未知填写模式必须拒绝");
    };
    assert!(
        error.to_string().contains("unknown variant"),
        "未知填写模式必须定位到枚举变体：{error}"
    );
}

/// 回收设置反序列化统一截断到微秒使亚微秒开放与截止时间相等并被校验拒绝
#[tokio::test]
async fn collection_settings_truncates_submicrosecond_timestamps_to_microseconds_before_validation()
{
    let 设定 = serde_json::from_str::<CollectionSettings>(
        r#"{"mode":"anonymous","open_at":"2026-09-01T01:00:00.0000001Z","deadline":"2026-09-01T01:00:00.0000002Z"}"#,
    )
    .expect("亚微秒时间必须在反序列化时截断为微秒精度");
    let open_at = 设定.open_at.flatten().expect("open_at 必须存在");
    let deadline = 设定.deadline.flatten().expect("deadline 必须存在");
    assert_eq!(
        open_at.to_rfc3339(),
        "2026-09-01T01:00:00+00:00",
        "open_at 必须截断到微秒精度"
    );
    assert_eq!(
        deadline.to_rfc3339(),
        "2026-09-01T01:00:00+00:00",
        "deadline 必须截断到微秒精度"
    );
    assert_eq!(open_at, deadline, "截断后开放时间与截止时间必须相等");

    let error = validate_collection_window(Some(open_at), Some(deadline))
        .expect_err("截断后开放时间不早于截止时间必须返回 422");
    let (状态, 码, 消息) = 三元组(error).await;
    assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(码, "validation_failed");
    assert_eq!(消息, "定时开放时间必须早于截止时间");
}

/// 归档问卷不能编辑或发布
#[tokio::test]
async fn archived_survey_cannot_be_edited_or_published() {
    let mut record = survey_model();
    ensure_editable(&SurveyMetaRow::from(&record)).expect("未发布草稿可编辑");
    record.status = SurveyStatus::Collecting;
    ensure_editable(&SurveyMetaRow::from(&record)).expect("回收中可编辑");
    record.status = SurveyStatus::Closed;
    ensure_editable(&SurveyMetaRow::from(&record)).expect("已关闭仍可归档或复制");

    record.status = SurveyStatus::Archived;
    断言冲突(
        ensure_editable(&SurveyMetaRow::from(&record)).expect_err("归档必须拒绝"),
        "survey_archived",
        "已归档问卷不能编辑或发布，可以复制为新问卷",
    )
    .await;
}

/// 修订号必须与读取时一致
#[tokio::test]
async fn revision_must_match_the_value_read() {
    let record = survey_model();
    let meta = SurveyMetaRow::from(&record);
    ensure_revision(&meta, 1).expect("修订号一致");
    for 冲突 in [0, 2, -1] {
        断言冲突(
            ensure_revision(&meta, 冲突).expect_err("必须拒绝"),
            "revision_conflict",
            "草稿已在其他窗口修改，请重新读取后核对内容",
        )
        .await;
    }
}

/// 恢复与首次发布要求截止时间未到
#[tokio::test]
async fn resume_and_first_publish_require_future_deadline() {
    let now = Utc::now();
    ensure_future_deadline(None, now).expect("没有截止时间合法");
    ensure_future_deadline(Some(now + Duration::seconds(1)), now).expect("未来时间合法");
    for 已到 in [now, now - Duration::seconds(1)] {
        断言冲突(
            ensure_future_deadline(Some(已到), now).expect_err("到期必须拒绝"),
            "deadline_expired",
            "截止时间已到，请先调整截止时间",
        )
        .await;
    }
}

/// 管理详情不包含分享链接字段且按读取时刻物化状态
#[test]
fn admin_detail_omits_share_url_and_materializes_status_at_read_time() {
    let now = Utc::now();
    let record = survey_model();
    let 编号 = record.id;
    let 文档: Document = serde_json::from_value(record.draft.clone()).expect("草稿必须是合法文档");

    let 草案 = survey_detail(SurveyMetaRow::from(&record), 文档.clone(), now);
    assert_eq!(草案.id, 编号);
    assert_eq!(草案.status, SurveyStatus::Unpublished);
    assert_eq!(草案.revision, 1);
    assert!(草案.current_version_id.is_none());
    assert_eq!(草案.draft.title, "测试问卷");
    // 分享链接由前端统一按 `/s/{id}` 拼接，服务端 DTO 不再返回虚构字段。
    let 序列化 = serde_json::to_value(&草案).expect("详情可序列化");
    assert!(序列化.get("share_url").is_none());

    let mut 已发布 = record.clone();
    已发布.status = SurveyStatus::Collecting;
    已发布.current_version_id = Some(Uuid::new_v4());
    已发布.mode = Some(FillingMode::Anonymous);
    已发布.max_responses = Some(50);
    已发布.complete_count = 12;
    已发布.access_code_hash = Some(security::hash_access_code(已发布.id, "CS2401"));
    let 详情 = survey_detail(SurveyMetaRow::from(&已发布), 文档.clone(), now);
    assert_eq!(详情.mode, Some(FillingMode::Anonymous));
    assert_eq!(详情.max_responses, Some(50));
    assert_eq!(详情.complete_count, 12);
    assert!(详情.has_access_code, "设置口令后只返回布尔标志");
    let 已发布序列化 = serde_json::to_value(&详情).expect("详情可序列化");
    assert!(已发布序列化.get("share_url").is_none());
    assert!(
        已发布序列化.get("access_code_hash").is_none(),
        "详情绝不能泄露口令摘要"
    );
    assert!(
        已发布序列化.get("access_code").is_none(),
        "详情绝不能回显口令明文"
    );

    let mut 已到期 = 已发布.clone();
    已到期.deadline = Some(now - Duration::seconds(1));
    assert_eq!(
        survey_detail(SurveyMetaRow::from(&已到期), 文档.clone(), now).status,
        SurveyStatus::Closed,
        "详情必须按读取时刻物化状态"
    );

    let mut 已满额 = 已发布;
    已满额.complete_count = 50;
    assert_eq!(
        survey_detail(SurveyMetaRow::from(&已满额), 文档, now).status,
        SurveyStatus::Closed,
        "满额时详情必须按读取时刻物化为已关闭"
    );
}

/// 状态转移矩阵覆盖三个动作与四个状态
#[tokio::test]
async fn status_transition_matrix_covers_three_actions_and_four_states() {
    let now = Utc::now();
    let 未来 = now + Duration::seconds(60);
    for (动作, action, current, 期望) in [
        (
            "关闭回收中",
            CollectionAction::Close,
            SurveyStatus::Collecting,
            SurveyStatus::Closed,
        ),
        (
            "重复关闭",
            CollectionAction::Close,
            SurveyStatus::Closed,
            SurveyStatus::Closed,
        ),
        (
            "归档回收中",
            CollectionAction::Archive,
            SurveyStatus::Collecting,
            SurveyStatus::Archived,
        ),
        (
            "归档已关闭",
            CollectionAction::Archive,
            SurveyStatus::Closed,
            SurveyStatus::Archived,
        ),
        (
            "重复归档",
            CollectionAction::Archive,
            SurveyStatus::Archived,
            SurveyStatus::Archived,
        ),
        (
            "恢复已关闭",
            CollectionAction::Resume,
            SurveyStatus::Closed,
            SurveyStatus::Collecting,
        ),
    ] {
        assert_eq!(
            next_collection_status(action, current, Some(未来), Some(10), 2, now)
                .expect("合法转移"),
            期望,
            "{动作}"
        );
    }

    for (动作, action, current, 期望码) in [
        (
            "关闭未发布",
            CollectionAction::Close,
            SurveyStatus::Unpublished,
            "survey_not_published",
        ),
        (
            "关闭已归档",
            CollectionAction::Close,
            SurveyStatus::Archived,
            "survey_archived",
        ),
        (
            "恢复回收中",
            CollectionAction::Resume,
            SurveyStatus::Collecting,
            "survey_not_closed",
        ),
    ] {
        let error = next_collection_status(action, current, Some(未来), Some(10), 2, now)
            .expect_err("非法转移必须拒绝");
        let (状态, 码, _) = 三元组(error).await;
        assert_eq!(状态, StatusCode::CONFLICT, "{动作}");
        assert_eq!(码, 期望码, "{动作}");
    }

    assert_eq!(
        next_collection_status(
            CollectionAction::Resume,
            SurveyStatus::Closed,
            None,
            None,
            0,
            now
        )
        .expect("没有截止时间与上限可以恢复"),
        SurveyStatus::Collecting
    );

    let 满额恢复 = next_collection_status(
        CollectionAction::Resume,
        SurveyStatus::Closed,
        Some(未来),
        Some(10),
        10,
        now,
    )
    .expect_err("满额问卷恢复前必须先扩容或清空上限");
    断言冲突(
        满额恢复,
        "quota_reached",
        "有效回收份数已达上限，请先调高或清空回收上限",
    )
    .await;
}

/// 填写模式在首次发布后冻结
#[tokio::test]
async fn filling_mode_freezes_after_first_publish() {
    let 版本 = Uuid::new_v4();
    validate_mode_change(None, None, Some(FillingMode::Anonymous)).expect("未发布可设置模式");
    validate_mode_change(None, None, None).expect("可以省略模式");
    validate_mode_change(
        None,
        Some(FillingMode::Anonymous),
        Some(FillingMode::LoginOnce),
    )
    .expect("未发布可以更改模式");
    validate_mode_change(
        Some(版本),
        Some(FillingMode::Anonymous),
        Some(FillingMode::Anonymous),
    )
    .expect("重复原模式允许");
    validate_mode_change(Some(版本), Some(FillingMode::Anonymous), None)
        .expect("省略模式不改变已冻结的设置");

    for (current, requested) in [
        (Some(FillingMode::Anonymous), Some(FillingMode::LoginOnce)),
        (None, Some(FillingMode::Anonymous)),
    ] {
        断言冲突(
            validate_mode_change(Some(版本), current, requested).expect_err("已发布必须冻结"),
            "mode_frozen",
            "首次发布后不能更改填写模式",
        )
        .await;
    }
}

/// 列表筛选接受标题状态与分页
#[test]
fn list_filters_accept_title_status_and_pagination() {
    let 筛选: SurveyFilters =
        serde_json::from_str(r#"{"title":"甲","status":"closed","page":2,"page_size":50}"#)
            .expect("合法筛选必须解析");
    assert_eq!(筛选.title.as_deref(), Some("甲"));
    assert_eq!(筛选.status, Some(SurveyStatus::Closed));

    let 空筛选: SurveyFilters = serde_json::from_str("{}").expect("全部字段可省略");
    assert_eq!(空筛选.title, None);
    assert_eq!(空筛选.status, None);

    assert!(serde_json::from_str::<SurveyFilters>(r#"{"status":"deleted"}"#).is_err());
}

/// 构造指定版本与变体位的最小 UUID。
fn 带版本(version: u8, variant: u8) -> Uuid {
    let mut bytes = [0x3f_u8; 16];
    bytes[6] = (bytes[6] & 0x0f) | (version << 4);
    bytes[8] = (bytes[8] & 0x3f) | variant;
    Uuid::from_bytes(bytes)
}

/// 幂等秘密接受_uuidv4_与_uuidv7
#[tokio::test]
async fn idempotency_key_accepts_uuidv4_and_uuidv7() {
    validate_idempotency_key(Uuid::new_v4()).expect("UUIDv4 合法");
    validate_idempotency_key(Uuid::now_v7()).expect("UUIDv7 合法");
    validate_idempotency_key(带版本(7, 0x80)).expect("RFC 变体的 UUIDv7 合法");
    for (说明, key) in [
        ("Nil", Uuid::nil()),
        ("版本 1", 带版本(1, 0x80)),
        ("版本 3", 带版本(3, 0x80)),
        ("版本 5", 带版本(5, 0x80)),
        ("版本 8", 带版本(8, 0x80)),
        ("Microsoft 变体", 带版本(4, 0xc0)),
        ("UUIDv7 非 RFC 变体", 带版本(7, 0xc0)),
    ] {
        let error = validate_idempotency_key(key).expect_err("必须拒绝");
        let (状态, 码, 消息) = 三元组(error).await;
        assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY, "{说明}");
        assert_eq!(码, "validation_failed", "{说明}");
        assert_eq!(消息, "idempotency_key 必须是 UUIDv4 或 UUIDv7");
    }
}

/// 载荷摘要只取决于版本渠道填答耗时与规范化答案
#[test]
fn payload_digest_depends_only_on_version_and_normalized_answers() {
    let 版本 = Uuid::new_v4();
    let 题目 = Uuid::new_v4();
    let mut 答案 = BTreeMap::new();
    答案.insert(题目, json!("选项甲"));
    let 摘要 = submission_payload_hash(版本, &答案, None, None).expect("摘要成功");
    assert_eq!(摘要.len(), 64, "SHA-256 十六进制");
    assert_eq!(
        submission_payload_hash(版本, &答案, None, None).expect("摘要可重算"),
        摘要,
        "相同输入必须得到同一摘要"
    );
    assert_ne!(
        submission_payload_hash(Uuid::new_v4(), &答案, None, None).expect("摘要成功"),
        摘要,
        "版本是载荷的一部分"
    );
    assert_ne!(
        submission_payload_hash(版本, &答案, Some("wechat"), None).expect("摘要成功"),
        摘要,
        "渠道是载荷的一部分"
    );
    assert_ne!(
        submission_payload_hash(版本, &答案, None, Some(15_000)).expect("摘要成功"),
        摘要,
        "填答耗时是载荷的一部分"
    );
    assert_ne!(
        submission_payload_hash(版本, &答案, None, Some(15_000)).expect("摘要成功"),
        submission_payload_hash(版本, &答案, None, Some(16_000)).expect("摘要成功"),
        "不同填答耗时必须产生不同摘要"
    );

    let mut 其他答案 = 答案.clone();
    其他答案.insert(题目, json!("选项乙"));
    assert_ne!(
        submission_payload_hash(版本, &其他答案, None, None).expect("摘要成功"),
        摘要,
        "答案变化必须改变摘要"
    );
    assert_ne!(
        submission_payload_hash(版本, &BTreeMap::new(), None, None).expect("摘要成功"),
        摘要,
        "空答案与有答案是不同载荷"
    );
}

/// 隐私提示按填写模式区分且不宣称完全匿名
#[test]
fn privacy_notice_varies_by_filling_mode_and_does_not_claim_full_anonymity() {
    let 匿名 = privacy_notice(FillingMode::Anonymous);
    let 登录 = privacy_notice(FillingMode::LoginOnce);
    assert_ne!(匿名.mode_notice, 登录.mode_notice, "两种模式的提示必须不同");
    assert!(
        !匿名.mode_notice.contains("完全匿名"),
        "匿名模式不能宣称完全匿名"
    );
    assert!(
        登录.mode_notice.contains("不能称为完全匿名"),
        "登录模式必须明确否认完全匿名"
    );
}

/// 公开元信息只暴露声明的字段
#[test]
fn public_meta_exposes_only_declared_fields() {
    let now = Utc::now();
    let meta = PublicSurveyMeta {
        survey_id: Uuid::now_v7(),
        title: "标题".to_owned(),
        description: "说明".to_owned(),
        purpose: "目的".to_owned(),
        mode: FillingMode::LoginOnce,
        open_at: Some(now + Duration::minutes(5)),
        server_now: now,
        deadline: None,
        max_responses: Some(100),
        remaining_responses: Some(80),
        requires_access_code: true,
        privacy: privacy_notice(FillingMode::LoginOnce),
    };
    let serialized = serde_json::to_value(&meta).expect("元信息可序列化");
    let keys: std::collections::BTreeSet<&str> = serialized
        .as_object()
        .expect("元信息是对象")
        .keys()
        .map(String::as_str)
        .collect();
    let expected: std::collections::BTreeSet<&str> = [
        "survey_id",
        "title",
        "description",
        "purpose",
        "mode",
        "open_at",
        "server_now",
        "deadline",
        "max_responses",
        "remaining_responses",
        "requires_access_code",
        "privacy",
    ]
    .into_iter()
    .collect();
    assert_eq!(keys, expected, "公开元信息不能返回题面、口令摘要或答卷字段");
    assert!(serialized.get("document").is_none());
    assert!(serialized.get("version_id").is_none());
    assert!(serialized.get("access_code_hash").is_none());
}

/// 幂等冲突使用独立错误码
#[tokio::test]
async fn idempotency_conflict_uses_dedicated_error_code() {
    let (状态, 码, _) = 三元组(idempotency_conflict()).await;
    assert_eq!(状态, StatusCode::CONFLICT);
    assert_eq!(码, "idempotency_conflict");
}

fn 预期账号头(声明: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for 值 in 声明 {
        headers.append(
            "x-expected-account",
            HeaderValue::from_str(值).expect("测试头必须是合法 ASCII"),
        );
    }
    headers
}

/// 预期账号头不替代认证且拒绝跨账号
/// 声明头只在真实 Cookie 身份之后做条件核对：同账号重试放行，跨账号或匿名冒充拒绝。
#[tokio::test]
async fn expected_account_header_does_not_replace_auth_and_rejects_cross_account() {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    assert!(
        ensure_expected_account(&HeaderMap::new(), None).is_ok(),
        "匿名旧客户端不带头必须保持可用"
    );
    assert!(
        ensure_expected_account(&HeaderMap::new(), Some(a)).is_ok(),
        "登录限次旧客户端不带头必须保持可用"
    );
    let 账号 = a.to_string();
    ensure_expected_account(&预期账号头(&[&账号]), Some(a)).expect("同账号重试必须放行");
    ensure_expected_account(&预期账号头(&[&账号.to_uppercase()]), Some(a))
        .expect("UUID 文本大小写不影响身份核对");

    for (说明, headers, respondent) in [
        ("已读 A 但 Cookie 是 B", 预期账号头(&[&账号]), Some(b)),
        ("匿名不可声明账号", 预期账号头(&[&账号]), None),
        ("格式错误", 预期账号头(&["not-a-uuid"]), Some(a)),
        ("空值", 预期账号头(&[""]), Some(a)),
        ("重复相同账号", 预期账号头(&[&账号, &账号]), Some(a)),
        (
            "首个匹配但后值不同",
            预期账号头(&[&账号, &b.to_string()]),
            Some(a),
        ),
    ] {
        let error = ensure_expected_account(&headers, respondent).expect_err("声明不一致必须拒绝");
        let (状态, 码, 消息) = 三元组(error).await;
        assert_eq!(状态, StatusCode::CONFLICT, "{说明}");
        assert_eq!(码, "account_changed", "{说明}");
        assert_eq!(
            消息, "浏览器当前登录账号与原提交账号不一致，请切回原账号后重试",
            "{说明}"
        );
    }

    let (状态, 码, 消息) = 三元组(account_changed()).await;
    assert_eq!(状态, StatusCode::CONFLICT);
    assert_eq!(码, "account_changed");
    assert_eq!(
        消息,
        "浏览器当前登录账号与原提交账号不一致，请切回原账号后重试"
    );
}

/// 提交作用域匿名固定且登录账号稳定
#[test]
fn submission_scope_is_fixed_anonymous_and_stable_per_account() {
    assert_eq!(submission_scope(None), "anonymous");
    let 账号 = Uuid::new_v4();
    assert_eq!(submission_scope(Some(账号)), 账号.to_string());
    assert_eq!(
        submission_scope(Some(账号)),
        账号.to_string(),
        "同一账号的每次重试必须落在同一作用域"
    );
}

/// 同账号同载荷重试复用回执而不同载荷冲突
#[tokio::test]
async fn same_account_same_payload_retry_reuses_receipt_but_payload_change_conflicts() {
    let 回执 = Uuid::now_v7();
    let 版本 = Uuid::new_v4();
    let 历史 = (回执, 版本, "载荷摘要".to_owned(), Outcome::ScreenOut);

    let 重放 = replay_receipt(历史.clone(), "载荷摘要", "仅面向本科生开放".to_owned())
        .expect("同载荷必须重放");
    assert_eq!(重放.receipt_id, 回执);
    assert_eq!(重放.outcome, Outcome::ScreenOut);
    assert_eq!(重放.message, "仅面向本科生开放");

    let 错误 = replay_receipt(历史, "另一摘要", "任意结束语".to_owned())
        .err()
        .expect("不同载荷必须拒绝");
    let (状态, 码, _) = 三元组(错误).await;
    assert_eq!(状态, StatusCode::CONFLICT);
    assert_eq!(码, "idempotency_conflict");
}

/// 回收时间窗口有效上限与访问口令边界校验
#[tokio::test]
async fn collection_window_quota_and_access_code_validation_rejects_invalid_inputs() {
    let now = Utc::now();
    validate_collection_window(Some(now), Some(now + Duration::seconds(1)))
        .expect("开放时间早于截止时间合法");
    validate_collection_window(Some(now), None).expect("仅设开放时间合法");
    validate_collection_window(None, Some(now)).expect("仅设截止时间合法");
    for (open_at, deadline) in [(now, now), (now + Duration::seconds(1), now)] {
        let error = validate_collection_window(Some(open_at), Some(deadline))
            .expect_err("开放时间不早于截止时间必须拒绝");
        let (状态, 码, 消息) = 三元组(error).await;
        assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(码, "validation_failed");
        assert_eq!(消息, "定时开放时间必须早于截止时间");
    }

    for 合法 in [None, Some(1), Some(1_000_000)] {
        validate_max_responses(合法).expect("合法回收上限");
    }
    for 非法 in [Some(0), Some(-5), Some(1_000_001)] {
        let error = validate_max_responses(非法).expect_err("越界回收上限必须拒绝");
        let (状态, 码, _) = 三元组(error).await;
        assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(码, "validation_failed");
    }

    for 合法 in ["abcd", "CS2401", "A1b2C3d4E5f6G7h8"] {
        validate_access_code(合法).expect("合法口令");
    }
    for 非法 in ["", "abc", "12345678901234567", "CS-24", "CS 24", "中文口令"] {
        let error = validate_access_code(非法).expect_err("非法口令必须拒绝");
        let (状态, 码, _) = 三元组(error).await;
        assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY, "{非法}");
        assert_eq!(码, "validation_failed", "{非法}");
    }

    ensure_quota_remaining(None, 100).expect("无上限始终可恢复");
    ensure_quota_remaining(Some(10), 9).expect("未满额可恢复");
    断言冲突(
        ensure_quota_remaining(Some(10), 10).expect_err("满额拒绝恢复"),
        "quota_reached",
        "有效回收份数已达上限，请先调高或清空回收上限",
    )
    .await;
}

/// 定时开放未到前拒绝访问题面与提交
#[tokio::test]
async fn ensure_open_rejects_before_open_at_with_not_yet_open() {
    let now = Utc::now();
    ensure_open(None, now).expect("未设定时开放直接放行");
    ensure_open(Some(now), now).expect("恰好到达开放时间放行");
    ensure_open(Some(now - Duration::seconds(1)), now).expect("已过开放时间放行");

    let 未开放 = ensure_open(Some(now + Duration::seconds(1)), now)
        .expect_err("未到达开放时间必须返回 409 not_yet_open");
    断言冲突(未开放, "not_yet_open", "问卷尚未到达开放时间").await;
}

/// 访问口令请求头严格匹配并拒绝缺失重复或错误值
#[tokio::test]
async fn access_code_header_verification_enforces_exact_match() {
    let 问卷 = Uuid::now_v7();
    let 摘要 = security::hash_access_code(问卷, "CS2401");

    let mut 正确头 = HeaderMap::new();
    正确头.insert("x-survey-access-code", HeaderValue::from_static("CS2401"));
    verify_access_code_header(&正确头, 问卷, &摘要).expect("口令匹配必须放行");

    let mut 错误头 = HeaderMap::new();
    错误头.insert("x-survey-access-code", HeaderValue::from_static("WRONG1"));
    let mut 重复头 = HeaderMap::new();
    重复头.append("x-survey-access-code", HeaderValue::from_static("CS2401"));
    重复头.append("x-survey-access-code", HeaderValue::from_static("CS2401"));

    for (说明, headers) in [
        ("缺失口令头", HeaderMap::new()),
        ("错误口令", 错误头),
        ("重复口令头", 重复头),
    ] {
        let error = verify_access_code_header(&headers, 问卷, &摘要).expect_err("必须拒绝");
        let (状态, 码, 消息) = 三元组(error).await;
        assert_eq!(状态, StatusCode::FORBIDDEN, "{说明}");
        assert_eq!(码, "invalid_access_code", "{说明}");
        assert_eq!(消息, "访问口令错误或未提供", "{说明}");
    }
}

/// 口令门禁先限流后核验且正确口令不能绕过已耗尽配额
#[tokio::test]
async fn access_code_gate_limits_first_and_correct_code_cannot_bypass_exhausted_quota() {
    let 问卷 = Uuid::now_v7();
    let 摘要 = security::hash_access_code(问卷, "CS2401");
    let 客户端 = Some("203.0.113.10".parse().expect("合法 IP"));
    let 空头 = HeaderMap::new();
    let mut 正确头 = HeaderMap::new();
    正确头.insert("x-survey-access-code", HeaderValue::from_static("CS2401"));
    let mut 错误头 = HeaderMap::new();
    错误头.insert("x-survey-access-code", HeaderValue::from_static("WRONG1"));

    // 未设置口令时保持原行为：不要求请求头，也不消耗口令限流配额。
    let limits = security::Limits::new();
    for _ in 0..25 {
        enforce_access_code_gate(&limits, &空头, 客户端, 问卷, None)
            .expect("未设置口令不得要求请求头或触发限流");
    }

    // 前 20 次错误口令消耗配额并返回 403。
    for _ in 0..20 {
        let error = enforce_access_code_gate(&limits, &错误头, 客户端, 问卷, Some(&摘要))
            .expect_err("配额内错误口令必须返回无效口令错误");
        let (状态, 码, _) = 三元组(error).await;
        assert_eq!(状态, StatusCode::FORBIDDEN);
        assert_eq!(码, "invalid_access_code");
    }
    // 第 21 次即使携带正确口令也必须先被限流，不能绕过已耗尽的守卫。
    let error = enforce_access_code_gate(&limits, &正确头, 客户端, 问卷, Some(&摘要))
        .expect_err("配额耗尽后正确口令也必须限流");
    let (状态, 码, _) = 三元组(error).await;
    assert_eq!(状态, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(码, "rate_limited");

    // 正确口令同样先占用配额：20 次通过，第 21 次仍被限流。
    let limits = security::Limits::new();
    for 次数 in 0..20 {
        enforce_access_code_gate(&limits, &正确头, 客户端, 问卷, Some(&摘要))
            .unwrap_or_else(|_| panic!("第 {} 次正确口令应在配额内", 次数 + 1));
    }
    let error = enforce_access_code_gate(&limits, &正确头, 客户端, 问卷, Some(&摘要))
        .expect_err("第 21 次正确口令必须限流");
    let (状态, 码, _) = 三元组(error).await;
    assert_eq!(状态, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(码, "rate_limited");
}

/// 渠道标签校验拒绝空串首尾空白控制字符超长文本与报表筛选保留字
#[tokio::test]
async fn channel_validation_rejects_empty_whitespace_control_overlong_and_reserved() {
    for 合法 in [
        None,
        Some("wechat"),
        Some("教室A-301"),
        Some(&"渠".repeat(32)),
        Some("__direct__x"),
        Some("x__direct__"),
        Some("__direct"),
        Some("direct"),
    ] {
        validate_channel(合法).expect("合法渠道必须通过");
    }
    let 超长 = "a".repeat(33);
    for (说明, 非法) in [
        ("空串", ""),
        ("前导空格", " poster"),
        ("尾随空格", "poster "),
        ("换行控制字符", "a\nb"),
        ("NUL 控制字符", "a\0b"),
        ("超过 32 字符", 超长.as_str()),
        ("报表筛选保留字", crate::reports::DIRECT_CHANNEL_FILTER),
    ] {
        let error = validate_channel(Some(非法)).expect_err("非法渠道必须拒绝");
        let (状态, 码, _) = 三元组(error).await;
        assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY, "{说明}");
        assert_eq!(码, "validation_failed", "{说明}");
    }
}

/// 配额递进只计完成样本并在达上限时触发自动关闭
#[test]
fn quota_state_counts_complete_only_and_auto_closes_at_limit() {
    assert_eq!(remaining_responses(None, 10), None);
    assert_eq!(remaining_responses(Some(5), 3), Some(2));
    assert_eq!(remaining_responses(Some(5), 8), Some(0));

    assert_eq!(
        next_quota_state(Some(5), 4, Outcome::ScreenOut).expect("甄别样本不占名额"),
        (4, false)
    );
    assert_eq!(
        next_quota_state(Some(5), 3, Outcome::Complete).expect("未达上限不自动关闭"),
        (4, false)
    );
    assert_eq!(
        next_quota_state(Some(5), 4, Outcome::Complete).expect("最后一席自动关闭"),
        (5, true)
    );
    assert_eq!(
        next_quota_state(None, 99, Outcome::Complete).expect("无上限只累加不关闭"),
        (100, false)
    );
}

/// 结束语直接消费领域层已插值文案并仅在缺失时按终点回退系统默认
#[test]
fn resolve_end_message_consumes_domain_message_and_defaults_only_on_none() {
    assert_eq!(
        resolve_end_message(Some("仅面向本科生开放".to_owned()), Outcome::ScreenOut),
        "仅面向本科生开放",
        "领域层提供的甄别结束语必须原样消费"
    );
    assert_eq!(
        resolve_end_message(Some("感谢张三，得分 90".to_owned()), Outcome::Complete),
        "感谢张三，得分 90",
        "领域层已插值的完成文案必须原样消费，服务端不再回退原始 thank_you"
    );
    assert_eq!(
        resolve_end_message(None, Outcome::Complete),
        "感谢填写，您的答卷已提交",
        "领域层缺失文案时 complete 使用系统默认完成文案"
    );
    assert_eq!(
        resolve_end_message(None, Outcome::ScreenOut),
        "感谢您的参与，根据您的回答本次调查已结束",
        "领域层缺失文案时 screen_out 使用系统默认甄别文案"
    );
}

/// 填答耗时边界校验拒绝负数与超过七天的数值并支持反序列化
#[tokio::test]
async fn duration_ms_validation_enforces_bounds_and_deserializes_optionally() {
    for 合法 in [None, Some(0), Some(1), Some(42_500), Some(MAX_DURATION_MS)] {
        validate_duration_ms(合法).expect("合法耗时必须通过");
    }
    for (说明, 非法) in [
        ("负一毫秒", -1),
        ("最小整数", i64::MIN),
        ("超过七天一毫秒", MAX_DURATION_MS + 1),
        ("最大整数", i64::MAX),
    ] {
        let error = validate_duration_ms(Some(非法)).expect_err("越界耗时必须拒绝");
        let (状态, 码, 消息) = 三元组(error).await;
        assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY, "{说明}");
        assert_eq!(码, "validation_failed", "{说明}");
        assert_eq!(消息, "填答耗时超出合法范围", "{说明}");
    }

    let vid = Uuid::now_v7();
    let key = Uuid::new_v4();
    let 省略: SubmitRequest = serde_json::from_value(json!({
        "version_id": vid,
        "idempotency_key": key,
        "answers": []
    }))
    .expect("省略 duration_ms 必须合法");
    assert_eq!(省略.duration_ms, None);

    let 带耗时: SubmitRequest = serde_json::from_value(json!({
        "version_id": vid,
        "idempotency_key": key,
        "answers": [],
        "duration_ms": 12_345
    }))
    .expect("带 duration_ms 必须合法");
    assert_eq!(带耗时.duration_ms, Some(12_345));
}

/// 公开收录到问卷广场前必须先选择校园分类
#[tokio::test]
async fn public_listing_requires_campus_category_validation() {
    validate_public_listing(false, None).expect("未公开允许无分类");
    validate_public_listing(false, Some(CampusCategory::CampusLife)).expect("未公开允许预设分类");
    validate_public_listing(true, Some(CampusCategory::CourseFeedback)).expect("公开且有分类合法");

    let error = validate_public_listing(true, None).expect_err("公开但无分类必须拒绝");
    let (状态, 码, 消息) = 三元组(error).await;
    assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(码, "validation_failed");
    assert_eq!(消息, "公开收录到问卷广场前请选择校园分类");
}

/// 校园问卷广场筛选分页关键词与无行锁只读投影_sql_契约
#[tokio::test]
async fn plaza_filters_bounds_keyword_and_sort_sql_contract() {
    let 默认 = PlazaFilters::default().bounds().expect("默认分页合法");
    assert_eq!(默认.page, 1);
    assert_eq!(默认.page_size, DEFAULT_PLAZA_PAGE_SIZE);
    assert_eq!(默认.page_size, 12);
    assert_eq!(默认.offset, 0);

    let 上限 = PlazaFilters {
        page: Some(3),
        page_size: Some(MAX_PLAZA_PAGE_SIZE),
        ..Default::default()
    }
    .bounds()
    .expect("上限 50 合法");
    assert_eq!(上限.page, 3);
    assert_eq!(上限.page_size, 50);
    assert_eq!(上限.offset, 100);

    for (page, page_size) in [(Some(0), Some(12)), (Some(1), Some(0)), (Some(1), Some(51))] {
        let err = PlazaFilters {
            page,
            page_size,
            ..Default::default()
        }
        .bounds()
        .expect_err("越界分页必须 422");
        assert_eq!(error_json(err).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }

    assert_eq!(normalize_keyword(None).expect("省略"), None);
    assert_eq!(normalize_keyword(Some("")).expect("空串"), None);
    assert_eq!(normalize_keyword(Some("  \t ")).expect("纯空白"), None);
    assert_eq!(
        normalize_keyword(Some("  100% 评教  ")).expect("保留字面子串"),
        Some("100% 评教".to_owned())
    );
    let nul_err = normalize_keyword(Some("bad\0kw")).expect_err("NUL 必须拒绝");
    assert_eq!(
        error_json(nul_err).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // 验证 ApiQuery 可直接抽取广场查询串
    let state = test_state();
    let mut parts = Request::builder()
        .uri("/api/public/plaza?category=event_signup&keyword=讲座&sort=quota_tight&page=2&page_size=24")
        .body(Body::empty())
        .expect("测试请求可构造")
        .into_parts()
        .0;
    let ApiQuery(解析) = ApiQuery::<PlazaFilters>::from_request_parts(&mut parts, &state)
        .await
        .expect("广场查询串必须可抽取");
    assert_eq!(解析.category, Some(CampusCategory::EventSignup));
    assert_eq!(解析.keyword.as_deref(), Some("讲座"));
    assert_eq!(解析.sort, Some(PlazaSort::QuotaTight));
    assert_eq!(解析.page, Some(2));
    assert_eq!(解析.page_size, Some(24));

    let mut bad_parts = Request::builder()
        .uri("/api/public/plaza?sort=popular")
        .body(Body::empty())
        .expect("测试请求可构造")
        .into_parts()
        .0;
    let bad = ApiQuery::<PlazaFilters>::from_request_parts(&mut bad_parts, &state)
        .await
        .err()
        .expect("未知排序必须 400");
    assert_eq!(error_json(bad).await.0, StatusCode::BAD_REQUEST);

    // 验证三种排序 SQL 片段与只读/隐私/草稿隔离红线
    assert_eq!(
        order_by_clause(PlazaSort::Latest),
        "ORDER BY v.published_at DESC, s.id DESC"
    );
    assert_eq!(
        order_by_clause(PlazaSort::ClosingSoon),
        "ORDER BY s.deadline ASC NULLS LAST, v.published_at DESC, s.id DESC"
    );
    assert_eq!(
        order_by_clause(PlazaSort::QuotaTight),
        "ORDER BY (s.max_responses - s.complete_count) ASC NULLS LAST, v.published_at DESC, s.id DESC"
    );

    let now = Utc::now();
    let (count_sql, count_vals, list_sql, list_vals) = build_plaza_queries(
        now,
        Some(CampusCategory::CourseFeedback),
        Some("100%"),
        PlazaSort::ClosingSoon,
        默认,
    );
    assert_eq!(count_vals.len(), 3, "now + category + keyword");
    assert_eq!(
        list_vals.len(),
        5,
        "now + category + keyword + limit + offset"
    );
    for sql in [&count_sql, &list_sql] {
        assert!(sql.contains("s.is_public = true"));
        assert!(sql.contains("s.status = 'collecting'"));
        assert!(sql.contains("s.taken_down = false"));
        assert!(sql.contains("u.disabled = false"));
        assert!(sql.contains("s.deadline IS NULL OR s.deadline > $1"));
        assert!(sql.contains("s.max_responses IS NULL OR s.complete_count < s.max_responses"));
        assert!(sql.contains("strpos(lower(v.document ->> 'title'), lower($3)) > 0"));
        assert!(!sql.contains("COALESCE"), "已发布文档结构由边界保证");
        assert!(!sql.contains("s.category IS NOT NULL"), "DB 约束已保证");
        assert!(!sql.contains("s.mode IS NOT NULL"), "DB 约束已保证");
        assert!(!sql.contains("FOR UPDATE"), "只读广场绝不能加行锁");
        assert!(!sql.contains("FOR SHARE"), "只读广场绝不能加行锁");
        assert!(!sql.contains("draft"), "绝不能读取未发布草稿");
        assert!(!sql.contains("username"), "绝不能暴露发布者用户名");
    }
    assert!(list_sql.contains("left(v.document ->> 'description', 160)"));
    assert!(list_sql.contains("jsonb_array_length(v.document -> 'questions')::int"));
    assert!(list_sql.contains("(s.access_code_hash IS NOT NULL) AS requires_access_code"));
    assert!(!list_sql.contains("s.owner_id AS"), "绝不能投影发布者 ID");
}

/// 广场卡片与分页响应暴露声明字段并严格隐藏发布者与草稿信息
#[test]
fn plaza_item_and_page_serialization_matches_contract_and_hides_private_fields() {
    let now = Utc::now();
    let row = PlazaRow {
        id: Uuid::now_v7(),
        title: "春季教学评价".to_owned(),
        description_excerpt: "匿名收集本学期课堂反馈".to_owned(),
        question_count: 6,
        category: CampusCategory::CourseFeedback,
        mode: FillingMode::Anonymous,
        open_at: Some(now - Duration::hours(1)),
        deadline: Some(now + Duration::hours(24)),
        max_responses: Some(50),
        complete_count: 42,
        requires_access_code: true,
        published_at: now - Duration::minutes(30),
    };
    let item = row.into_item();
    assert_eq!(item.remaining_responses, Some(8));
    assert!(item.requires_access_code);

    let bounds = PlazaFilters::default().bounds().expect("默认分页合法");
    let page = PlazaPage {
        server_now: now,
        page: Page::new(vec![item], 1, bounds),
    };
    let serialized = serde_json::to_value(&page).expect("广场分页可序列化");
    let page_keys: std::collections::BTreeSet<&str> = serialized
        .as_object()
        .expect("分页是对象")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        page_keys,
        ["items", "page", "page_size", "server_now", "total"]
            .into_iter()
            .collect()
    );
    let item_keys: std::collections::BTreeSet<&str> = serialized["items"][0]
        .as_object()
        .expect("卡片是对象")
        .keys()
        .map(String::as_str)
        .collect();
    let expected_item_keys: std::collections::BTreeSet<&str> = [
        "category",
        "complete_count",
        "deadline",
        "description_excerpt",
        "id",
        "max_responses",
        "mode",
        "open_at",
        "published_at",
        "question_count",
        "remaining_responses",
        "requires_access_code",
        "title",
    ]
    .into_iter()
    .collect();
    assert_eq!(
        item_keys, expected_item_keys,
        "广场卡片字段必须与契约逐一对齐"
    );
    assert!(serialized["items"][0].get("owner_id").is_none());
    assert!(serialized["items"][0].get("username").is_none());
    assert!(serialized["items"][0].get("draft").is_none());
    assert!(serialized["items"][0].get("access_code_hash").is_none());
}

/// 开放文档登记免登录校园问卷广场接口且不要求_cookie_认证
#[tokio::test]
async fn openapi_includes_public_plaza_route_without_cookie_auth() {
    let app = crate::router(test_state());
    let req = "GET /api/openapi.json HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    let (status, _, doc) = send_raw_http(app, req).await;
    assert_eq!(status, StatusCode::OK);
    let get_plaza = &doc["paths"]["/api/public/plaza"]["get"];
    assert!(
        get_plaza.is_object(),
        "OpenAPI 必须声明 GET /api/public/plaza"
    );
    assert!(
        get_plaza.get("security").is_none(),
        "公开广场接口不能声明 cookieAuth 安全要求"
    );
}
