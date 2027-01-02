//! 报表边界：时间范围、版本选择、持久化三态、统计聚合与分批 CSV 注入防护。

use std::collections::BTreeMap;

use axum::{
    body::Body,
    extract::FromRequestParts,
    http::{Request, StatusCode},
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    domain::{
        AnswerState, Choice, Document, DocumentLogic, MatrixColumn, MatrixRow, Question,
        QuestionKind,
    },
    entities::Outcome,
    error::{AppError, AppResult},
    http::ApiQuery,
    reports::{
        ChannelCount, ChannelFilter, CrossTabQuery, CrossTabResponse, DIRECT_CHANNEL_FILTER,
        DurationSummary, MAX_MIN_DURATION_SECONDS, QuestionStatistics, QuestionStatisticsData,
        ReportFilter, ResponseListQuery, SnapshotRow, TimeRange, encode_cross_tab_csv,
        encode_csv_header, encode_csv_rows, formula_safe, parse_min_duration_ms,
        resolve_version_id, summarize_report, update_mean,
    },
    stats_math::{CrossTabPlan, CrossTabSample},
    tests::support::{error_json, send_raw_http, test_state},
};

fn 时刻(文本: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(文本)
        .expect("测试时间必须是合法 RFC3339")
        .with_timezone(&Utc)
}

fn 过滤(from: Option<&str>, to: Option<&str>) -> ReportFilter {
    ReportFilter {
        version_id: None,
        from: from.map(str::to_owned),
        to: to.map(str::to_owned),
        channel: None,
        outcome: None,
        min_duration_seconds: None,
    }
}

async fn 时间错误(from: Option<&str>, to: Option<&str>) -> String {
    let error = TimeRange::parse(&过滤(from, to))
        .err()
        .expect("非法时间必须拒绝");
    let (状态, _, body) = error_json(error).await;
    assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "validation_failed");
    body["error"]["message"]
        .as_str()
        .expect("错误消息必须是字符串")
        .to_owned()
}

async fn 抽取查询<T>(uri: &str) -> Result<T, AppError>
where
    T: DeserializeOwned + Send,
{
    let state = test_state();
    let mut parts = Request::builder()
        .uri(uri)
        .body(Body::empty())
        .expect("测试请求必须可构造")
        .into_parts()
        .0;
    ApiQuery::<T>::from_request_parts(&mut parts, &state)
        .await
        .map(|ApiQuery(value)| value)
}

async fn 查询拒绝<T>(uri: &str)
where
    T: DeserializeOwned + Send,
{
    let error = 抽取查询::<T>(uri).await.err().expect("非法查询必须拒绝");
    let (状态, _, body) = error_json(error).await;
    assert_eq!(状态, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_query");
    assert_eq!(body["error"]["message"], "查询参数格式错误");
}

/// 时间范围省略任一端都合法
#[test]
fn time_range_allows_missing_either_end() {
    let 仅起 = TimeRange::parse(&过滤(Some("2026-10-20T08:00:00Z"), None)).expect("只有开始时间");
    assert_eq!(仅起.from, Some(时刻("2026-10-20T08:00:00Z")));
    assert_eq!(仅起.to, None);

    let 仅止 = TimeRange::parse(&过滤(None, Some("2026-10-20T08:00:00Z"))).expect("只有结束时间");
    assert_eq!(仅止.from, None);
    assert_eq!(仅止.to, Some(时刻("2026-10-20T08:00:00Z")));

    let 双端 = TimeRange::parse(&过滤(
        Some("2026-10-20T08:00:00Z"),
        Some("2026-10-21T08:00:00Z"),
    ))
    .expect("双端合法");
    assert_eq!(双端.from, Some(时刻("2026-10-20T08:00:00Z")));
    assert_eq!(双端.to, Some(时刻("2026-10-21T08:00:00Z")));

    let 空 = TimeRange::parse(&过滤(None, None)).expect("都不传也合法");
    assert_eq!(空.from, None);
    assert_eq!(空.to, None);
}

/// 时间必须携带时区且由标准解析器换算
#[tokio::test]
async fn timestamps_require_timezone_and_use_standard_parser() {
    let 微秒 =
        TimeRange::parse(&过滤(Some("2026-10-20T08:00:00.123456Z"), None)).expect("6 位小数合法");
    let 别区写法 = TimeRange::parse(&过滤(Some("2026-10-20T16:00:00.123456+08:00"), None))
        .expect("带时区偏移的 RFC3339 合法");
    assert_eq!(微秒.from, 别区写法.from, "不同时区写法必须换算为同一时刻");
    // 标准解析器负责精度；超出微秒的输入不再手工切片校验。
    TimeRange::parse(&过滤(Some("2026-10-20T08:00:00.1234567Z"), None))
        .expect("7 位小数由 chrono 解析");
    TimeRange::parse(&过滤(Some("2026-10-20T08:00:00.123456789Z"), None))
        .expect("9 位小数由 chrono 解析");

    assert_eq!(
        时间错误(Some("2026-10-20T08:00:00"), None).await,
        "时间必须是包含时区的 RFC3339 格式"
    );
    assert_eq!(
        时间错误(Some("不是时间"), None).await,
        "时间必须是包含时区的 RFC3339 格式"
    );
}

/// 开始时间必须严格早于结束时间
#[tokio::test]
async fn start_must_be_strictly_before_end() {
    for (from, to) in [
        ("2026-10-20T08:00:00Z", "2026-10-20T08:00:00Z"),
        ("2026-10-20T09:00:00Z", "2026-10-20T08:00:00Z"),
    ] {
        assert_eq!(
            时间错误(Some(from), Some(to)).await,
            "开始时间必须早于结束时间",
            "{from} -> {to}"
        );
    }
}

/// 报表选择把时间换算为展示时区
#[test]
fn report_selection_converts_times_to_display_timezone() {
    let range = TimeRange::parse(&过滤(
        Some("2026-10-20T00:00:00Z"),
        Some("2026-10-21T00:00:00Z"),
    ))
    .expect("合法时间范围");
    let 版本 = Uuid::new_v4();
    let selection = range.selection(版本, 7);
    assert_eq!(selection.version_id, 版本);
    assert_eq!(selection.version_number, 7);
    assert_eq!(selection.timezone, "Asia/Shanghai (+08:00)");
    let from = selection.from.expect("有开始时间");
    let to = selection.to.expect("有结束时间");
    assert_eq!(from.to_rfc3339(), "2026-10-20T08:00:00+08:00");
    assert_eq!(to.to_rfc3339(), "2026-10-21T08:00:00+08:00");
    assert_eq!(from.offset().local_minus_utc(), 8 * 3_600);
}

/// 版本解析优先显式参数再回退当前版本
#[tokio::test]
async fn version_resolution_prefers_explicit_then_falls_back_to_current() {
    let 当前 = Uuid::new_v4();
    let 显式 = Uuid::new_v4();
    assert_eq!(
        resolve_version_id(Some(当前), Some(显式)).expect("显式版本优先"),
        显式
    );
    assert_eq!(
        resolve_version_id(Some(当前), None).expect("回退当前版本"),
        当前
    );

    let error = resolve_version_id(None, None).expect_err("未发布问卷没有可读版本");
    let (状态, _, body) = error_json(error).await;
    assert_eq!(状态, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "not_published");
    assert_eq!(
        body["error"]["message"],
        "问卷尚未发布，没有可查看的答卷版本"
    );
}

fn 答案(条目: &[(Uuid, Value)]) -> BTreeMap<Uuid, Value> {
    条目.iter().cloned().collect()
}

fn 状态(条目: &[(Uuid, AnswerState)]) -> BTreeMap<Uuid, AnswerState> {
    条目.iter().copied().collect()
}

fn 完成行(
    receipt_id: Uuid,
    submitted_at: DateTime<Utc>,
    answers: BTreeMap<Uuid, Value>,
    question_states: BTreeMap<Uuid, AnswerState>,
) -> SnapshotRow {
    SnapshotRow {
        receipt_id,
        submitted_at,
        answers,
        question_states,
        outcome: Outcome::Complete,
        channel: None,
        duration_ms: None,
    }
}

/// 只涉及一道题的完成样本：有值即带答案，无值只记录该题状态。
fn 单题行(
    时间: DateTime<Utc>, 题: Uuid, 值: Option<Value>, 态: AnswerState
) -> SnapshotRow {
    完成行(
        Uuid::new_v4(),
        时间,
        值.into_iter().map(|值| (题, 值)).collect(),
        状态(&[(题, 态)]),
    )
}

/// 测试侧经生产入口汇总单题：一次总数/趋势遍历后取唯一题目结果。
fn summarize_question(question: &Question, rows: &[SnapshotRow]) -> AppResult<QuestionStatistics> {
    let mut questions = summarize_report(&单题文档(question.clone()), rows)?.questions;
    Ok(questions.pop().expect("单题统计结果"))
}

fn 选项(label: &str) -> Choice {
    Choice {
        id: Uuid::new_v4(),
        label: label.to_owned(),
    }
}

fn 题目(id: Uuid, title: &str, kind: QuestionKind) -> Question {
    Question {
        id,
        title: title.to_owned(),
        description: String::new(),
        required: false,
        kind,
    }
}

fn 数字题目(title: &str) -> Question {
    题目(
        Uuid::new_v4(),
        title,
        QuestionKind::Number {
            integer: false,
            min: None,
            max: None,
        },
    )
}

fn 单选题目() -> (Question, Choice, Choice) {
    let 甲 = 选项("甲");
    let 乙 = 选项("乙");
    let 题 = 题目(
        Uuid::new_v4(),
        "单选题",
        QuestionKind::SingleChoice {
            options: vec![甲.clone(), 乙.clone()],
        },
    );
    (题, 甲, 乙)
}

fn 单题文档(题: Question) -> Document {
    Document {
        logic: None,
        title: "统计问卷".to_owned(),
        description: String::new(),
        purpose: "测试用途".to_owned(),
        thank_you: "谢谢".to_owned(),
        questions: vec![题],
    }
}

/// 统计区分完成与筛选结束且题目只统计完成样本
#[test]
fn statistics_separate_complete_and_screen_out_and_questions_count_complete_only() {
    let (题, 甲, _) = 单选题目();
    let 文档 = 单题文档(题.clone());
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered),
        单题行(时间, 题.id, None, AnswerState::Unanswered),
        SnapshotRow {
            outcome: Outcome::ScreenOut,
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
    ];
    let 统计 = summarize_report(&文档, &rows).expect("统计成功");
    assert_eq!(统计.total_count, 3);
    assert_eq!(统计.complete_count, 2);
    assert_eq!(统计.screen_out_count, 1);
    assert_eq!(
        统计.total_count,
        统计.complete_count + 统计.screen_out_count
    );
    assert_eq!(统计.trend.len(), 1);
    assert_eq!(统计.trend[0].count, 3, "趋势包含筛选结束样本");
    assert_eq!(统计.trend[0].complete_count, 2);
    assert_eq!(统计.trend[0].screen_out_count, 1);
    assert_eq!(统计.completion_rate, Some(2.0 / 3.0));
    assert_eq!(统计.screen_out_rate, Some(1.0 / 3.0));
    assert_eq!(
        统计.trend[0].date,
        NaiveDate::from_ymd_opt(2026, 10, 20).expect("日期合法")
    );
    let 题统计 = &统计.questions[0];
    assert_eq!(题统计.applicable_count, 2, "筛选结束不进入题目分母");
    assert_eq!(题统计.answered_count, 1);
    assert_eq!(题统计.unanswered_count, 1);
    assert_eq!(题统计.skipped_count, 0);
}

/// 单选统计按选项计数并以外答数为分母
#[test]
fn single_choice_counts_by_option_using_answered_as_denominator() {
    let (题, 甲, 乙) = 单选题目();
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered),
        单题行(时间, 题.id, Some(json!(乙.id)), AnswerState::Answered),
        单题行(时间, 题.id, None, AnswerState::Unanswered),
    ];
    let 统计 = summarize_question(&题, &rows).expect("统计成功");
    assert_eq!(统计.question_id, 题.id);
    assert_eq!(统计.title, "单选题");
    assert_eq!(统计.answered_count, 2);
    assert_eq!(统计.applicable_count, 3);
    assert_eq!(统计.unanswered_count, 1);
    assert_eq!(统计.skipped_count, 0);
    match 统计.statistics {
        QuestionStatisticsData::SingleChoice { options } => {
            assert_eq!(options.len(), 2);
            assert_eq!(options[0].option_id, 甲.id);
            assert_eq!(options[0].label, "甲");
            assert_eq!(options[0].count, 1);
            assert_eq!(options[0].proportion, Some(0.5));
            assert_eq!(options[1].option_id, 乙.id);
            assert_eq!(options[1].count, 1);
            assert_eq!(options[1].proportion, Some(0.5));
        }
        _ => panic!("单选题必须返回单选统计"),
    }
}

/// 多选占比合计可以超过百分之百
#[test]
fn multiple_choice_proportions_can_exceed_one_hundred_percent() {
    let 甲 = 选项("甲");
    let 乙 = 选项("乙");
    let 题 = 题目(
        Uuid::new_v4(),
        "多选题",
        QuestionKind::MultipleChoice {
            options: vec![甲.clone(), 乙.clone()],
            min_choices: 1,
            max_choices: 2,
        },
    );
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        单题行(
            时间,
            题.id,
            Some(json!([甲.id, 乙.id])),
            AnswerState::Answered,
        ),
        单题行(时间, 题.id, Some(json!([甲.id])), AnswerState::Answered),
    ];
    let 统计 = summarize_question(&题, &rows).expect("统计成功");
    assert_eq!(统计.answered_count, 2);
    match 统计.statistics {
        QuestionStatisticsData::MultipleChoice { options, .. } => {
            assert_eq!(options[0].count, 2);
            assert_eq!(options[0].proportion, Some(1.0));
            assert_eq!(options[1].count, 1);
            assert_eq!(options[1].proportion, Some(0.5));
            let 合计: f64 = options
                .iter()
                .map(|选项| 选项.proportion.expect("有回答时占比非空"))
                .sum();
            assert!(合计 > 1.0, "多选占比合计可以超过 100%：{合计}");
        }
        _ => panic!("多选题必须返回多选统计"),
    }
}

/// 文本题统计只返回计数不再内联正文
#[test]
fn text_question_statistics_return_counts_only_without_inlining_bodies() {
    let 单行 = 题目(
        Uuid::new_v4(),
        "单行文本",
        QuestionKind::Text { max_length: 200 },
    );
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        单题行(时间, 单行.id, Some(json!("第一条")), AnswerState::Answered),
        单题行(时间, 单行.id, None, AnswerState::Unanswered),
    ];
    let 统计 = summarize_question(&单行, &rows).expect("统计成功");
    assert_eq!(统计.answered_count, 1, "文本正文不回流到统计");
    assert_eq!(统计.applicable_count, 2);
    assert_eq!(统计.unanswered_count, 1);
    assert!(matches!(统计.statistics, QuestionStatisticsData::Text {}));
    let 序列化 = serde_json::to_value(&统计).expect("统计可序列化");
    assert_eq!(序列化["type"], "text");
    assert!(
        序列化.get("answers").is_none(),
        "文本统计不能再返回 answers 数组"
    );

    let 多行 = 题目(
        Uuid::new_v4(),
        "多行文本",
        QuestionKind::Textarea { max_length: 1_000 },
    );
    let 多行记录 = vec![单题行(
        时间,
        多行.id,
        Some(json!("第一行\n第二行")),
        AnswerState::Answered,
    )];
    let 统计 = summarize_question(&多行, &多行记录).expect("统计成功");
    assert!(matches!(
        统计.statistics,
        QuestionStatisticsData::Textarea {}
    ));
    assert_eq!(统计.answered_count, 1);
}

/// 数字统计排除缺失但把零当作有效值
#[test]
fn number_statistics_exclude_missing_but_treat_zero_as_valid() {
    let 题 = 数字题目("数字题");
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        单题行(时间, 题.id, Some(json!(0.0)), AnswerState::Answered),
        单题行(时间, 题.id, Some(json!(4.0)), AnswerState::Answered),
        单题行(时间, 题.id, None, AnswerState::Unanswered),
        单题行(时间, 题.id, None, AnswerState::Skipped),
    ];
    let 统计 = summarize_question(&题, &rows).expect("统计成功");
    assert_eq!(统计.answered_count, 2, "缺失值不计入回答数");
    assert_eq!(统计.applicable_count, 3);
    assert_eq!(统计.unanswered_count, 1);
    assert_eq!(统计.skipped_count, 1);
    match 统计.statistics {
        QuestionStatisticsData::Number { mean, min, max } => {
            assert_eq!(mean, Some(2.0), "0 是有效值，参与均值");
            assert_eq!(min, Some(0.0));
            assert_eq!(max, Some(4.0));
        }
        _ => panic!("数字题必须返回数字统计"),
    }
}

fn 评分题目() -> Question {
    题目(
        Uuid::new_v4(),
        "评分题",
        QuestionKind::Rating {
            min: 1,
            max: 5,
            min_label: "很差".to_owned(),
            max_label: "很好".to_owned(),
        },
    )
}

/// 评分统计按分值升序给出分布与均值
#[test]
fn rating_statistics_report_distribution_in_ascending_order_with_mean() {
    let 题 = 评分题目();
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        单题行(时间, 题.id, Some(json!(5)), AnswerState::Answered),
        单题行(时间, 题.id, Some(json!(3.0)), AnswerState::Answered),
        单题行(时间, 题.id, None, AnswerState::Unanswered),
    ];
    let 统计 = summarize_question(&题, &rows).expect("统计成功");
    assert_eq!(统计.answered_count, 2);
    assert_eq!(统计.applicable_count, 3);
    assert_eq!(统计.unanswered_count, 1);
    match 统计.statistics {
        QuestionStatisticsData::Rating {
            min,
            max,
            distribution,
            mean,
        } => {
            assert_eq!((min, max), (1, 5));
            assert_eq!(
                distribution
                    .iter()
                    .map(|项| (项.value, 项.count))
                    .collect::<Vec<_>>(),
                vec![(3, 1), (5, 1)],
                "分布必须按分值升序"
            );
            assert_eq!(mean, Some(4.0));
        }
        _ => panic!("评分题必须返回评分统计"),
    }
}

/// 无有效评分时分布为空且均值缺失
#[test]
fn rating_statistics_without_answered_values_keep_empty_distribution_and_no_mean() {
    let 题 = 评分题目();
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        单题行(时间, 题.id, None, AnswerState::Unanswered),
        单题行(时间, 题.id, None, AnswerState::Skipped),
    ];
    let 统计 = summarize_question(&题, &rows).expect("统计成功");
    assert_eq!(统计.answered_count, 0);
    assert_eq!(统计.applicable_count, 1);
    assert_eq!(统计.unanswered_count, 1);
    assert_eq!(统计.skipped_count, 1);
    match 统计.statistics {
        QuestionStatisticsData::Rating {
            min,
            max,
            distribution,
            mean,
        } => {
            assert_eq!((min, max), (1, 5));
            assert!(distribution.is_empty(), "无有效评分时分布必须为空");
            assert_eq!(mean, None, "无有效评分时均值缺失");
        }
        _ => panic!("评分题必须返回评分统计"),
    }
}

/// 空样本集返回零计数与空统计
#[test]
fn empty_sample_set_returns_zero_counts_and_empty_statistics() {
    let (单选, ..) = 单选题目();
    let 多选 = 题目(
        Uuid::new_v4(),
        "多选",
        QuestionKind::MultipleChoice {
            options: vec![选项("甲"), 选项("乙")],
            min_choices: 1,
            max_choices: 2,
        },
    );
    let 数字 = 数字题目("数字");
    let 评分 = 评分题目();
    let 文本 = 题目(
        Uuid::new_v4(),
        "文本",
        QuestionKind::Text { max_length: 200 },
    );
    let 空样本: Vec<SnapshotRow> = Vec::new();
    for 题 in [单选, 多选, 数字, 评分, 文本] {
        let 统计 = summarize_question(&题, &空样本).expect("空样本统计成功");
        assert_eq!(统计.applicable_count, 0);
        assert_eq!(统计.answered_count, 0);
        assert_eq!(统计.unanswered_count, 0);
        assert_eq!(统计.skipped_count, 0);
        match 统计.statistics {
            QuestionStatisticsData::SingleChoice { options }
            | QuestionStatisticsData::MultipleChoice { options, .. } => {
                assert!(options.iter().all(|选项| 选项.proportion.is_none()));
                assert!(options.iter().all(|选项| 选项.count == 0));
            }
            QuestionStatisticsData::Number { mean, min, max } => {
                assert_eq!((mean, min, max), (None, None, None));
            }
            QuestionStatisticsData::Rating {
                distribution, mean, ..
            } => {
                assert!(distribution.is_empty());
                assert_eq!(mean, None);
            }
            QuestionStatisticsData::Text {}
            | QuestionStatisticsData::Textarea {}
            | QuestionStatisticsData::MatrixSingle { .. } => {}
        }
    }
}

/// 三态计数满足适用加跳过等于完成样本数
#[test]
fn three_state_counts_satisfy_applicable_plus_skipped_equals_complete() {
    let (题, 甲, _) = 单选题目();
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered),
        单题行(时间, 题.id, None, AnswerState::Unanswered),
        单题行(时间, 题.id, None, AnswerState::Skipped),
        单题行(时间, 题.id, None, AnswerState::Skipped),
    ];
    let 统计 = summarize_question(&题, &rows).expect("统计成功");
    assert_eq!(统计.answered_count, 1);
    assert_eq!(统计.skipped_count, 2);
    assert_eq!(统计.applicable_count, 2);
    assert_eq!(统计.unanswered_count, 1);
    assert_eq!(
        统计.applicable_count + 统计.skipped_count,
        rows.len() as u64,
        "适用数加跳过数必须等于完成样本数"
    );
    assert_eq!(
        统计.unanswered_count,
        统计.applicable_count - 统计.answered_count
    );
}

/// 损坏的已存答案返回内部错误且不回显内容
#[tokio::test]
async fn corrupted_stored_answer_returns_internal_error_without_echoing_content() {
    let (单选, 甲, _) = 单选题目();
    let 多选甲 = 选项("甲");
    let 多选 = 题目(
        Uuid::new_v4(),
        "多选",
        QuestionKind::MultipleChoice {
            options: vec![多选甲.clone(), 选项("乙")],
            min_choices: 1,
            max_choices: 2,
        },
    );
    let 数字 = 数字题目("数字");
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    for (题, 值) in [
        (单选.clone(), json!(42)),
        (单选.clone(), json!([甲.id])),
        (单选.clone(), json!(Uuid::new_v4())),
        (多选.clone(), json!(多选甲.id)),
        (多选.clone(), json!([])),
        (多选, json!([多选甲.id, 多选甲.id])),
        (数字, json!("秘密数值")),
    ] {
        let rows = vec![单题行(
            时间,
            题.id,
            Some(值.clone()),
            AnswerState::Answered,
        )];
        let error = summarize_question(&题, &rows)
            .err()
            .expect("题型与已存答案不符必须报错");
        let (状态, _, body) = error_json(error).await;
        assert_eq!(状态, StatusCode::INTERNAL_SERVER_ERROR);
        let 响应文本 = body.to_string();
        assert!(
            !响应文本.contains("秘密数值"),
            "错误响应不能回显已存答案：{响应文本}"
        );
    }

    // 三态表缺失或与答案存在性矛盾必须报 500，不能静默吞错
    for bad_row in [
        完成行(
            Uuid::new_v4(),
            时间,
            答案(&[(单选.id, json!(甲.id))]),
            状态(&[]),
        ),
        单题行(时间, 单选.id, Some(json!(甲.id)), AnswerState::Skipped),
        单题行(时间, 单选.id, None, AnswerState::Answered),
    ] {
        let error = summarize_question(&单选, &[bad_row])
            .err()
            .expect("三态缺失或矛盾必须报错");
        assert_eq!(error_json(error).await.0, StatusCode::INTERNAL_SERVER_ERROR);
    }
}

/// 公式前缀与前导不可见字符被加上单引号
#[test]
fn formula_prefixes_and_leading_invisible_chars_get_single_quote() {
    assert_eq!(
        formula_safe("普通文本").as_ref(),
        "普通文本",
        "普通文本原样返回"
    );
    for 原文 in [
        "=SUM(A1)",
        "+1",
        "-1",
        "@cmd",
        " \t=1",
        "\u{feff}-2",
        "\u{200b}@cmd",
        "\u{0007}=1",
        "\u{202e}+1",
        "\u{2060}-1",
        "\u{00ad}@1",
    ] {
        let 安全 = formula_safe(原文);
        assert_eq!(
            安全.as_ref(),
            format!("'{原文}").as_str(),
            "只加单引号，不删除原文"
        );
    }
}

/// 表头与全部行的完整编码；测试用小批量一次生成完整 CSV。
fn encode_csv(
    document: &Document,
    version_id: Uuid,
    version_number: i32,
    rows: &[SnapshotRow],
) -> AppResult<Vec<u8>> {
    let mut bytes = encode_csv_header(document)?;
    bytes.extend_from_slice(&encode_csv_rows(
        document,
        version_id,
        version_number,
        rows,
    )?);
    Ok(bytes)
}

fn 解析_csv(字节: &[u8]) -> (csv::StringRecord, Vec<csv::StringRecord>) {
    let mut reader = csv::Reader::from_reader(字节);
    let 表头 = reader.headers().expect("表头可解析").clone();
    let 记录 = reader
        .records()
        .map(|记录| 记录.expect("CSV 行可解析"))
        .collect();
    (表头, 记录)
}

fn 导出文档(logic: Option<DocumentLogic>) -> (Document, Question, Question, Choice, Choice) {
    let 甲 = 选项("甲");
    let 乙 = 选项("乙");
    let 多选 = 题目(
        Uuid::new_v4(),
        "多选",
        QuestionKind::MultipleChoice {
            options: vec![甲.clone(), 乙.clone()],
            min_choices: 1,
            max_choices: 2,
        },
    );
    let 文本 = 题目(
        Uuid::new_v4(),
        "=SUM(A1)",
        QuestionKind::Text { max_length: 200 },
    );
    let 文档 = Document {
        logic,
        title: "导出问卷".to_owned(),
        description: String::new(),
        purpose: "测试".to_owned(),
        thank_you: "谢谢".to_owned(),
        questions: vec![多选.clone(), 文本.clone()],
    };
    (文档, 多选, 文本, 甲, 乙)
}

/// 无逻辑版本的_csv_覆盖全部六种题型且防护表头公式与空值留空
#[test]
fn csv_without_logic_covers_all_six_question_kinds_and_escapes_formula_headers_and_blanks_empties()
{
    let (mut 文档, 多选, 文本, 甲, 乙) = 导出文档(None);
    let 单甲 = 选项("甲");
    let 单乙 = 选项("乙");
    let 单选 = 题目(
        Uuid::new_v4(),
        "单选",
        QuestionKind::SingleChoice {
            options: vec![单甲.clone(), 单乙],
        },
    );
    let 多行 = 题目(
        Uuid::new_v4(),
        "多行",
        QuestionKind::Textarea { max_length: 1_000 },
    );
    let 数字 = 数字题目("数字");
    let 评分 = 题目(
        Uuid::new_v4(),
        "评分",
        QuestionKind::Rating {
            min: 1,
            max: 5,
            min_label: String::new(),
            max_label: String::new(),
        },
    );
    文档
        .questions
        .extend([单选.clone(), 多行.clone(), 数字.clone(), 评分.clone()]);

    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let 版本 = Uuid::new_v4();
    let 多选值 = json!([甲.id.to_string(), 乙.id.to_string()]);
    let states: BTreeMap<Uuid, AnswerState> = 文档
        .questions
        .iter()
        .map(|question| (question.id, AnswerState::Answered))
        .collect();
    let rows = vec![
        完成行(
            Uuid::new_v4(),
            时间,
            答案(&[
                (多选.id, 多选值.clone()),
                (文本.id, json!("普通文本")),
                (单选.id, json!(单甲.id)),
                (多行.id, json!("第一行\n第二行")),
                (数字.id, json!(4.5)),
                (评分.id, json!(5)),
            ]),
            states,
        ),
        完成行(
            Uuid::new_v4(),
            时间,
            答案(&[]),
            状态(&[
                (多选.id, AnswerState::Unanswered),
                (文本.id, AnswerState::Unanswered),
                (单选.id, AnswerState::Unanswered),
                (多行.id, AnswerState::Unanswered),
                (数字.id, AnswerState::Unanswered),
                (评分.id, AnswerState::Unanswered),
            ]),
        ),
    ];
    let 字节 = encode_csv(&文档, 版本, 3, &rows).expect("导出成功");
    assert!(
        字节.windows(2).any(|窗口| 窗口 == b"\r\n".as_slice()),
        "必须使用 CRLF 换行"
    );

    let (表头, 记录) = 解析_csv(&字节);
    assert_eq!(
        表头.iter().take(7).collect::<Vec<_>>(),
        vec![
            "receipt_id",
            "outcome",
            "channel",
            "duration_ms",
            "version_id",
            "version_number",
            "submitted_at (Asia/Shanghai +08:00)",
        ]
    );
    assert_eq!(
        表头.len(),
        13,
        "六道题且无状态列，另加 outcome、channel 与 duration_ms"
    );
    assert_eq!(&表头[7], format!("多选 [{}]", 多选.id).as_str());
    assert_eq!(
        &表头[8],
        format!("'=SUM(A1) [{}]", 文本.id).as_str(),
        "题目标题表头含公式前缀时同样转义"
    );
    assert_eq!(&表头[9], format!("单选 [{}]", 单选.id).as_str());
    assert_eq!(&表头[12], format!("评分 [{}]", 评分.id).as_str());

    assert_eq!(记录.len(), 2);
    assert_eq!(&记录[0][1], "complete", "每行带流程终点");
    assert_eq!(&记录[0][2], "", "无渠道直达留空");
    assert_eq!(&记录[0][3], "", "未上报耗时留空");
    assert_eq!(&记录[0][4], 版本.to_string().as_str());
    assert_eq!(&记录[0][5], "3");
    assert_eq!(&记录[0][6], "2026-10-20T08:00:00+08:00");
    assert_eq!(
        &记录[0][7],
        serde_json::to_string(&多选值)
            .expect("数组可序列化")
            .as_str(),
        "多选保持 JSON 数组"
    );
    assert_eq!(&记录[0][8], "普通文本");
    assert_eq!(
        &记录[0][9],
        单甲.id.to_string().as_str(),
        "单选导出选项 UUID 字符串"
    );
    assert_eq!(&记录[0][10], "第一行\n第二行", "多行文本保留原文与换行");
    assert_eq!(&记录[0][11], "4.5", "数字题导出 JSON 数字文本");
    assert_eq!(&记录[0][12], "5", "评分题导出整数文本");
    for 单元格 in 记录[1].iter().skip(7) {
        assert_eq!(单元格, "", "缺失答案留空单元格");
    }
}

/// 有逻辑版本的_csv_带状态列且多选保持_json_数组
#[test]
fn csv_with_logic_includes_state_columns_and_multiple_choice_keeps_json_array() {
    let 逻辑 = DocumentLogic {
        flow: None,
        dsl_version: 1u32.into(),
        semantics_version: 1u32.into(),
        variables: Vec::new(),
        rules: Vec::new(),
        aliases: BTreeMap::new(),
    };
    let (文档, 多选, 文本, 甲, 乙) = 导出文档(Some(逻辑));
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let 多选值 = json!([甲.id.to_string(), 乙.id.to_string()]);
    let rows = vec![
        完成行(
            Uuid::new_v4(),
            时间,
            答案(&[(多选.id, 多选值.clone()), (文本.id, json!("=cmd"))]),
            状态(&[
                (多选.id, AnswerState::Answered),
                (文本.id, AnswerState::Answered),
            ]),
        ),
        SnapshotRow {
            outcome: Outcome::ScreenOut,
            ..完成行(
                Uuid::new_v4(),
                时间,
                答案(&[]),
                状态(&[
                    (多选.id, AnswerState::Unanswered),
                    (文本.id, AnswerState::Skipped),
                ]),
            )
        },
    ];
    let 字节 = encode_csv(&文档, Uuid::new_v4(), 1, &rows).expect("导出成功");
    let (表头, 记录) = 解析_csv(&字节);
    assert_eq!(
        表头.len(),
        11,
        "两道题各带一个状态列，另加 outcome、channel 与 duration_ms"
    );
    assert_eq!(&表头[7], format!("多选 [{}]", 多选.id).as_str());
    assert_eq!(&表头[8], format!("状态 [{}]", 多选.id).as_str());
    assert_eq!(&表头[9], format!("'=SUM(A1) [{}]", 文本.id).as_str());
    assert_eq!(&表头[10], format!("状态 [{}]", 文本.id).as_str());

    assert_eq!(记录.len(), 2);
    assert_eq!(&记录[0][1], "complete");
    assert_eq!(&记录[1][1], "screen_out", "筛选结束同样导出并标注");
    assert_eq!(
        &记录[0][7],
        serde_json::to_string(&多选值)
            .expect("数组可序列化")
            .as_str(),
        "多选保持 JSON 数组，不用逗号拼接"
    );
    assert_eq!(&记录[0][8], "已答");
    assert_eq!(&记录[0][9], "'=cmd", "单元格公式前缀必须转义");
    assert_eq!(&记录[0][10], "已答");
    assert_eq!(&记录[1][7], "");
    assert_eq!(&记录[1][8], "适用未答");
    assert_eq!(&记录[1][9], "");
    assert_eq!(&记录[1][10], "规则跳过");
}

/// 导出把表头与行批次分开且批次不带重复表头
#[test]
fn export_splits_header_from_row_batches_and_batches_omit_duplicate_header() {
    let (文档, 多选, ..) = 导出文档(None);
    let 表头 =
        String::from_utf8(encode_csv_header(&文档).expect("表头编码成功")).expect("表头是 UTF-8");
    assert_eq!(表头.lines().count(), 1, "表头只有一行");
    assert!(
        表头.starts_with(
            "receipt_id,outcome,channel,duration_ms,version_id,version_number,submitted_at"
        ),
        "固定前缀列必须包含 outcome、channel 与 duration_ms：{表头}"
    );

    let rows = vec![单题行(
        时刻("2026-10-20T00:00:00Z"),
        多选.id,
        Some(json!([])),
        AnswerState::Unanswered,
    )];
    let 行 =
        String::from_utf8(encode_csv_rows(&文档, Uuid::new_v4(), 2, &rows).expect("行编码成功"))
            .expect("行是 UTF-8");
    assert_eq!(行.lines().count(), 1, "批次只包含数据行，不重复表头");
    assert!(
        行.starts_with(&format!("{},complete,", rows[0].receipt_id)),
        "{行}"
    );
}

/// 均值更新在异号大数之间不溢出
#[test]
fn mean_update_does_not_overflow_between_large_opposite_sign_numbers() {
    let mut 均值 = 0.0;
    update_mean(&mut 均值, 4.0, 1);
    assert_eq!(均值, 4.0);
    update_mean(&mut 均值, 6.0, 2);
    assert_eq!(均值, 5.0);
    update_mean(&mut 均值, 0.0, 3);
    assert!((均值 - 10.0 / 3.0).abs() < 1e-12, "{均值}");

    let mut 极值 = f64::MAX;
    update_mean(&mut 极值, -f64::MAX, 2);
    assert!(极值.is_finite(), "异号累加不能溢出为无穷：{极值}");
    assert_eq!(极值, 0.0);
}

/// 均值更新对重复出现的同一数值保持精确
#[test]
fn mean_update_stays_exact_for_repeated_identical_values() {
    // 每一步 `value / n` 与 `mean / n` 逐位相同，差值恰为 0，均值不能被舍入推离原值。
    for value in [0.1, 3.0, 5.0, 7.5, 1e300] {
        let mut 均值 = 0.0;
        for count in 1..=200 {
            update_mean(&mut 均值, value, count);
        }
        assert_eq!(均值, value, "{value}");
    }
}

/// 均值更新在两次同号最大值之间保持有限
#[test]
fn mean_update_stays_finite_between_two_max_values() {
    let mut 均值 = 0.0;
    update_mean(&mut 均值, f64::MAX, 1);
    update_mean(&mut 均值, f64::MAX, 2);
    assert!(均值.is_finite(), "同号最大值不能溢出为无穷：{均值}");
    assert_eq!(均值, f64::MAX);
}

/// 渠道筛选参数区分全部直达与命名渠道、拒绝非法渠道并支持结果筛选反序列化
#[tokio::test]
async fn channel_and_outcome_filters_parse_correctly() {
    assert_eq!(
        ChannelFilter::parse(None).expect("缺省为全部渠道"),
        ChannelFilter::All
    );
    assert_eq!(
        ChannelFilter::parse(Some("")).expect("空串为全部渠道"),
        ChannelFilter::All
    );
    assert_eq!(
        ChannelFilter::parse(Some(DIRECT_CHANNEL_FILTER)).expect("直达保留字"),
        ChannelFilter::Direct
    );
    assert_eq!(
        ChannelFilter::parse(Some("poster")).expect("合法具名渠道"),
        ChannelFilter::Named("poster".to_owned())
    );

    let long = "x".repeat(33);
    for invalid in ["bad\0channel", " poster", "poster ", long.as_str()] {
        let error = ChannelFilter::parse(Some(invalid)).expect_err("非法渠道必须拒绝");
        let (状态, _, body) = error_json(error).await;
        assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["error"]["code"], "validation_failed");
    }

    let 筛选: ReportFilter =
        serde_json::from_str(r#"{"channel":"__direct__","outcome":"screen_out"}"#)
            .expect("渠道与结果筛选必须解析");
    assert_eq!(筛选.channel.as_deref(), Some("__direct__"));
    assert_eq!(筛选.outcome, Some(Outcome::ScreenOut));
}

/// 统计按渠道与上海自然日聚合完成与甄别双序列并计算比率
#[test]
fn statistics_compute_funnel_rates_daily_split_and_channel_breakdown() {
    let (题, 甲, _) = 单选题目();
    let 文档 = 单题文档(题.clone());
    let 空统计 = summarize_report::<SnapshotRow>(&文档, &[]).expect("空样本统计成功");
    assert_eq!(空统计.completion_rate, None);
    assert_eq!(空统计.screen_out_rate, None);
    assert!(空统计.channels.is_empty());

    let 第一天 = 时刻("2026-10-20T02:00:00Z"); // 上海 10-20 10:00
    let 第二天 = 时刻("2026-10-20T18:00:00Z"); // 上海 10-21 02:00
    let rows = vec![
        SnapshotRow {
            channel: Some("wechat".to_owned()),
            ..单题行(第一天, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            channel: Some("wechat".to_owned()),
            outcome: Outcome::ScreenOut,
            ..单题行(第一天, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            channel: Some("wechat".to_owned()),
            ..单题行(第二天, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            channel: None,
            ..单题行(第二天, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
    ];
    let 统计 = summarize_report(&文档, &rows).expect("统计成功");
    assert_eq!(统计.total_count, 4);
    assert_eq!(统计.complete_count, 3);
    assert_eq!(统计.screen_out_count, 1);
    assert_eq!(统计.completion_rate, Some(0.75));
    assert_eq!(统计.screen_out_rate, Some(0.25));

    assert_eq!(统计.trend.len(), 2);
    assert_eq!(
        统计.trend[0].date,
        NaiveDate::from_ymd_opt(2026, 10, 20).expect("日期合法")
    );
    assert_eq!(
        (
            统计.trend[0].count,
            统计.trend[0].complete_count,
            统计.trend[0].screen_out_count
        ),
        (2, 1, 1)
    );
    assert_eq!(
        统计.trend[1].date,
        NaiveDate::from_ymd_opt(2026, 10, 21).expect("日期合法")
    );
    assert_eq!(
        (
            统计.trend[1].count,
            统计.trend[1].complete_count,
            统计.trend[1].screen_out_count
        ),
        (2, 2, 0)
    );

    assert_eq!(
        统计.channels,
        vec![
            ChannelCount {
                channel: Some("wechat".to_owned()),
                total_count: 3,
                complete_count: 2,
                screen_out_count: 1,
            },
            ChannelCount {
                channel: None,
                total_count: 1,
                complete_count: 1,
                screen_out_count: 0,
            },
        ]
    );
}

/// 导出的渠道列对公式前缀进行单引号转义防护
#[test]
fn csv_export_includes_channel_column_and_protects_formula_injection() {
    let (题, 甲, _) = 单选题目();
    let 文档 = 单题文档(题.clone());
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let rows = vec![
        SnapshotRow {
            channel: Some("poster".to_owned()),
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            channel: Some("=CMD()".to_owned()),
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            channel: None,
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
    ];
    let 字节 = encode_csv(&文档, Uuid::new_v4(), 1, &rows).expect("导出成功");
    let (_, 记录) = 解析_csv(&字节);
    assert_eq!(&记录[0][2], "poster");
    assert_eq!(&记录[1][2], "'=CMD()", "渠道列同样必须防电子表格公式注入");
    assert_eq!(&记录[2][2], "");
}

/// 最短填答耗时阈值经真实查询串抽取兼容直接查询、扁平查询、缺省与 JSON 数字
#[tokio::test]
async fn report_filter_min_duration_seconds_extracts_from_real_query_strings() {
    let row = Uuid::now_v7();
    let col = Uuid::now_v7();
    let cross_uri = |extra: &str| {
        format!("/api/surveys/s/cross-tab?row_question_id={row}&col_question_id={col}{extra}")
    };

    let direct: ReportFilter = 抽取查询("/api/surveys/s/statistics")
        .await
        .expect("缺省直接查询");
    assert_eq!(direct.min_duration_seconds, None);
    let list: ResponseListQuery = 抽取查询("/api/surveys/s/responses")
        .await
        .expect("缺省扁平查询");
    assert_eq!(list.filter.min_duration_seconds, None);
    let cross: CrossTabQuery = 抽取查询(&cross_uri("")).await.expect("缺省交叉查询");
    assert_eq!(cross.filter.min_duration_seconds, None);

    for (raw, expected, expected_ms) in [
        ("0", 0u32, None),
        ("15", 15, Some(15_000)),
        ("86400", MAX_MIN_DURATION_SECONDS, Some(86_400_000)),
    ] {
        let direct: ReportFilter = 抽取查询(&format!(
            "/api/surveys/s/statistics?min_duration_seconds={raw}"
        ))
        .await
        .expect("直接查询字符串数字");
        assert_eq!(direct.min_duration_seconds, Some(expected), "{raw}");

        let list: ResponseListQuery = 抽取查询(&format!(
            "/api/surveys/s/responses?min_duration_seconds={raw}"
        ))
        .await
        .expect("扁平列表查询字符串数字");
        assert_eq!(list.filter.min_duration_seconds, Some(expected), "{raw}");
        assert_eq!(
            parse_min_duration_ms(list.filter.min_duration_seconds).expect("边界内合法"),
            expected_ms,
            "{raw}"
        );

        let cross: CrossTabQuery =
            抽取查询(&cross_uri(&format!("&min_duration_seconds={raw}")))
                .await
                .expect("扁平交叉查询字符串数字");
        assert_eq!(cross.filter.min_duration_seconds, Some(expected), "{raw}");
        assert_eq!(
            parse_min_duration_ms(cross.filter.min_duration_seconds).expect("边界内合法"),
            expected_ms,
            "{raw}"
        );
    }

    let over: ResponseListQuery = 抽取查询(&format!(
        "/api/surveys/s/responses?min_duration_seconds={}",
        MAX_MIN_DURATION_SECONDS + 1
    ))
    .await
    .expect("超限值仍可抽取，交由业务校验");
    assert_eq!(
        over.filter.min_duration_seconds,
        Some(MAX_MIN_DURATION_SECONDS + 1)
    );
    let error = parse_min_duration_ms(over.filter.min_duration_seconds)
        .expect_err("超限值必须被业务校验拒绝");
    let (状态, _, body) = error_json(error).await;
    assert_eq!(状态, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "validation_failed");

    for invalid in ["abc", "-1", "1.5", "4294967296"] {
        let list_uri = format!("/api/surveys/s/responses?min_duration_seconds={invalid}");
        查询拒绝::<ResponseListQuery>(&list_uri).await;
        查询拒绝::<CrossTabQuery>(&cross_uri(&format!("&min_duration_seconds={invalid}"))).await;
        let direct_uri = format!("/api/surveys/s/statistics?min_duration_seconds={invalid}");
        查询拒绝::<ReportFilter>(&direct_uri).await;
    }

    let direct_json: ReportFilter =
        serde_json::from_str(r#"{"min_duration_seconds":15}"#).expect("JSON 数字必须兼容");
    assert_eq!(direct_json.min_duration_seconds, Some(15));
    let default_json: ReportFilter = serde_json::from_str("{}").expect("JSON 缺省必须兼容");
    assert_eq!(default_json.min_duration_seconds, None);
}

/// 最短填答耗时阈值校验与毫秒换算拦截超限值
#[tokio::test]
async fn min_duration_seconds_filter_validates_bounds_and_converts_to_ms() {
    assert_eq!(parse_min_duration_ms(None).expect("省略不过滤"), None);
    assert_eq!(parse_min_duration_ms(Some(0)).expect("0 秒不过滤"), None);
    assert_eq!(
        parse_min_duration_ms(Some(15)).expect("15 秒合法"),
        Some(15_000)
    );
    assert_eq!(
        parse_min_duration_ms(Some(MAX_MIN_DURATION_SECONDS)).expect("上限 86400 秒合法"),
        Some(86_400_000)
    );

    let err = parse_min_duration_ms(Some(MAX_MIN_DURATION_SECONDS + 1))
        .expect_err("超过 86400 秒必须拒绝");
    let (status, _, body) = error_json(err).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"]["code"], "validation_failed");

    let row_id = Uuid::now_v7();
    let col_id = Uuid::now_v7();
    let parsed: CrossTabQuery = serde_json::from_value(json!({
        "min_duration_seconds": 30,
        "channel": "wechat",
        "row_question_id": row_id,
        "col_question_id": col_id
    }))
    .expect("交叉分析查询参数必须解析");
    assert_eq!(parsed.filter.min_duration_seconds, Some(30));
    assert_eq!(parsed.filter.channel.as_deref(), Some("wechat"));
    assert_eq!(parsed.row_question_id, row_id);
    assert_eq!(parsed.col_question_id, col_id);
}

/// 耗时摘要只统计有效完成样本的非空耗时并正确计算中位数与均值
#[test]
fn duration_summary_counts_complete_non_null_durations_and_exports_csv_column() {
    let (题, 甲, _) = 单选题目();
    let 文档 = 单题文档(题.clone());
    let 时间 = 时刻("2026-10-20T00:00:00Z");

    let 空 = summarize_report::<SnapshotRow>(&文档, &[]).expect("空统计成功");
    assert_eq!(
        空.duration_summary,
        DurationSummary {
            count: 0,
            mean_ms: None,
            median_ms: None,
            min_ms: None,
            max_ms: None,
        }
    );

    // 4 份 complete 中 3 份有耗时 [10000, 30000, 50000]，1 份 None；另有 1 份 screen_out (500ms) 不计入耗时摘要
    let rows = vec![
        SnapshotRow {
            duration_ms: Some(50_000),
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            duration_ms: Some(10_000),
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            duration_ms: Some(30_000),
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            duration_ms: None,
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            outcome: Outcome::ScreenOut,
            duration_ms: Some(500),
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
    ];
    let 统计 = summarize_report(&文档, &rows).expect("统计成功");
    assert_eq!(
        统计.duration_summary,
        DurationSummary {
            count: 3,
            mean_ms: Some(30_000.0),
            median_ms: Some(30_000.0),
            min_ms: Some(10_000),
            max_ms: Some(50_000),
        }
    );

    // 偶数个非空耗时 -> 中位数取中间两项平均
    let even_rows = vec![
        SnapshotRow {
            duration_ms: Some(10_000),
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
        SnapshotRow {
            duration_ms: Some(25_000),
            ..单题行(时间, 题.id, Some(json!(甲.id)), AnswerState::Answered)
        },
    ];
    let 偶统计 = summarize_report(&文档, &even_rows).expect("偶数样本统计成功");
    assert_eq!(偶统计.duration_summary.median_ms, Some(17_500.0));

    // CSV 第 4 列（索引 3）为 duration_ms
    let 字节 = encode_csv(&文档, Uuid::new_v4(), 1, &rows).expect("导出成功");
    let (表头, 记录) = 解析_csv(&字节);
    assert_eq!(&表头[3], "duration_ms");
    assert_eq!(&记录[0][3], "50000");
    assert_eq!(&记录[3][3], "");
    assert_eq!(&记录[4][3], "500");
}

/// 交叉分析_csv_导出覆盖三态说明列联表分组均值卡方摘要并防护公式注入
#[test]
fn cross_tab_csv_export_encodes_all_sections_and_protects_formula_cells() {
    let g1 = 选项("=MALICIOUS()");
    let g2 = 选项("普通组");
    let row_q = 题目(
        Uuid::new_v4(),
        "+分组题",
        QuestionKind::SingleChoice {
            options: vec![g1.clone(), g2.clone()],
        },
    );
    let col_q = 题目(
        Uuid::new_v4(),
        "满意度评分",
        QuestionKind::Rating {
            min: 1,
            max: 2,
            min_label: "低".to_owned(),
            max_label: "高".to_owned(),
        },
    );
    let vg1 = json!(g1.id);
    let vg2 = json!(g2.id);
    let s1 = json!(1);
    let s2 = json!(2);
    let mut samples = Vec::new();
    for _ in 0..10 {
        samples.push(CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&s2),
        });
        samples.push(CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg2),
            col_state: AnswerState::Answered,
            col_answer: Some(&s1),
        });
    }
    samples.push(CrossTabSample {
        row_state: AnswerState::Skipped,
        row_answer: None,
        col_state: AnswerState::Answered,
        col_answer: Some(&s1),
    });

    let computed = CrossTabPlan::parse(
        &[row_q.clone(), col_q.clone()],
        row_q.id,
        None,
        col_q.id,
        None,
    )
    .expect("计划解析成功")
    .compute(&samples)
    .expect("计算成功");
    let range = TimeRange::parse(&过滤(None, None)).expect("空时间合法");
    let resp = CrossTabResponse {
        selection: range.selection(Uuid::now_v7(), 2),
        sample_summary: computed.sample_summary,
        row_question: computed.row_question,
        col_question: computed.col_question,
        columns: computed.columns,
        rows: computed.rows,
        column_totals: computed.column_totals,
        chi_square: computed.chi_square,
        chi_square_note: computed.chi_square_note,
    };

    let bytes = encode_cross_tab_csv(&resp, &ChannelFilter::Named("@evil".to_owned()), Some(15))
        .expect("交叉表 CSV 编码成功");
    assert!(bytes.windows(2).any(|w| w == b"\r\n"), "必须使用 CRLF");
    let text = String::from_utf8(bytes).expect("UTF-8 编码");
    assert!(text.contains("样本三态与过滤说明"));
    assert!(text.contains("列联频次与行/列占比"));
    assert!(text.contains("分组数值统计"));
    assert!(text.contains("Pearson 卡方独立性检验摘要"));
    assert!(text.contains(">= 15 秒"));
    assert!(text.contains("'@evil"), "渠道名公式前缀必须转义");
    assert!(text.contains("'+分组题"), "题干公式前缀必须转义");
    assert!(text.contains("'=MALICIOUS()"), "选项公式前缀必须转义");
    assert!(text.contains("规则跳过剔除数 (excluded_skipped_count),1"));
}

/// 开放文档包含阶段二双题交叉分析与导出路由
#[tokio::test]
async fn openapi_includes_cross_tab_json_and_csv_routes() {
    let app = crate::router(test_state());
    let req = "GET /api/openapi.json HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    let (status, _, doc) = send_raw_http(app, req).await;
    assert_eq!(status, StatusCode::OK);
    let paths = doc["paths"].as_object().expect("paths 必须是对象");
    for path in [
        "/api/surveys/{id}/cross-tab",
        "/api/surveys/{id}/cross-tab.csv",
    ] {
        let item = paths
            .get(path)
            .unwrap_or_else(|| panic!("OpenAPI 缺少路由：{path}"));
        assert!(item.get("get").is_some(), "{path} 必须声明 GET");
    }
}

fn 矩阵题目(title: &str) -> (Question, Vec<MatrixRow>, Vec<MatrixColumn>) {
    let rows = vec![
        MatrixRow {
            id: Uuid::now_v7(),
            label: "教学准备".to_owned(),
        },
        MatrixRow {
            id: Uuid::now_v7(),
            label: "课堂互动".to_owned(),
        },
        MatrixRow {
            id: Uuid::now_v7(),
            label: "作业反馈".to_owned(),
        },
    ];
    let columns = vec![
        MatrixColumn {
            id: Uuid::now_v7(),
            label: "不满意".to_owned(),
            score: 1,
        },
        MatrixColumn {
            id: Uuid::now_v7(),
            label: "一般".to_owned(),
            score: 3,
        },
        MatrixColumn {
            id: Uuid::now_v7(),
            label: "非常满意".to_owned(),
            score: 5,
        },
    ];
    let question = 题目(
        Uuid::now_v7(),
        title,
        QuestionKind::MatrixSingle {
            rows: rows.clone(),
            columns: columns.clone(),
        },
    );
    (question, rows, columns)
}

/// 矩阵量表题统计按子行计算频次占比与李克特均分并排除空子行求总均分
#[tokio::test]
async fn matrix_single_statistics_compute_row_frequencies_means_and_overall_mean() {
    let (题, mrows, mcols) = 矩阵题目("课程教学质量评价");
    let 时间 = 时刻("2026-10-20T00:00:00Z");

    // 1. 空样本集：均分与占比均为 None
    let 空统计 = summarize_question(&题, &[]).expect("空样本统计成功");
    match 空统计.statistics {
        QuestionStatisticsData::MatrixSingle {
            columns,
            rows,
            overall_mean,
        } => {
            assert_eq!(columns.len(), 3);
            assert_eq!(rows.len(), 3);
            assert_eq!(overall_mean, None);
            assert!(
                rows.iter()
                    .all(|r| r.answered_count == 0 && r.mean.is_none())
            );
        }
        _ => panic!("矩阵题必须返回矩阵统计"),
    }

    // 2. 4 份 complete（2 份作答含部分子行、1 份适用未答、1 份规则跳过）+ 1 份 screen_out
    // r0: [col2(5), col1(3)] -> answered=2, unanswered=1 (applicable=3), mean=4.0
    // r1: [col0(1)] -> answered=1, unanswered=2, mean=1.0
    // r2: [] -> answered=0, unanswered=3, mean=None
    // overall_mean = (4.0 + 1.0) / 2 = 2.5（仅平均非空子行均值）
    let rows = vec![
        单题行(
            时间,
            题.id,
            Some(json!({
                mrows[0].id.to_string(): mcols[2].id.to_string(),
                mrows[1].id.to_string(): mcols[0].id.to_string(),
            })),
            AnswerState::Answered,
        ),
        单题行(
            时间,
            题.id,
            Some(json!({
                mrows[0].id.to_string(): mcols[1].id.to_string(),
            })),
            AnswerState::Answered,
        ),
        单题行(时间, 题.id, None, AnswerState::Unanswered),
        单题行(时间, 题.id, None, AnswerState::Skipped),
        SnapshotRow {
            outcome: Outcome::ScreenOut,
            ..单题行(
                时间,
                题.id,
                Some(json!({
                    mrows[2].id.to_string(): mcols[2].id.to_string(),
                })),
                AnswerState::Answered,
            )
        },
    ];

    let 统计 = summarize_question(&题, &rows).expect("矩阵统计成功");
    assert_eq!(统计.answered_count, 2);
    assert_eq!(统计.applicable_count, 3);
    assert_eq!(统计.unanswered_count, 1);
    assert_eq!(统计.skipped_count, 1);
    match 统计.statistics {
        QuestionStatisticsData::MatrixSingle {
            columns,
            rows,
            overall_mean,
        } => {
            assert_eq!(columns.len(), 3);
            assert_eq!(columns[0].score, 1);
            assert_eq!(columns[2].score, 5);
            assert_eq!(rows[0].answered_count, 2);
            assert_eq!(rows[0].unanswered_count, 1);
            assert_eq!(rows[0].options[0].count, 0);
            assert_eq!(rows[0].options[1].count, 1);
            assert_eq!(rows[0].options[1].proportion, Some(0.5));
            assert_eq!(rows[0].options[2].count, 1);
            assert_eq!(rows[0].options[2].proportion, Some(0.5));
            assert_eq!(rows[0].mean, Some(4.0));

            assert_eq!(rows[1].answered_count, 1);
            assert_eq!(rows[1].unanswered_count, 2);
            assert_eq!(rows[1].options[0].count, 1);
            assert_eq!(rows[1].options[0].proportion, Some(1.0));
            assert_eq!(rows[1].mean, Some(1.0));

            assert_eq!(rows[2].answered_count, 0);
            assert_eq!(rows[2].unanswered_count, 3);
            assert!(
                rows[2]
                    .options
                    .iter()
                    .all(|o| o.count == 0 && o.proportion.is_none())
            );
            assert_eq!(rows[2].mean, None);

            assert_eq!(
                overall_mean,
                Some(2.5),
                "总体均分只对非空子行均值取算术平均"
            );
        }
        _ => panic!("矩阵题必须返回矩阵统计"),
    }

    // 3. 损坏的已存矩阵答案返回 500 且不泄露内容
    for bad in [
        json!("不是对象"),
        json!({ Uuid::now_v7().to_string(): mcols[0].id.to_string() }),
        json!({ mrows[0].id.to_string(): "未知列秘密" }),
    ] {
        let bad_rows = vec![单题行(时间, 题.id, Some(bad), AnswerState::Answered)];
        let err = summarize_question(&题, &bad_rows)
            .err()
            .expect("损坏矩阵答案必须报错");
        let (status, _, body) = error_json(err).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!body.to_string().contains("未知列秘密"));
    }
}

/// 矩阵量表题_csv_按子行展开为独立列防护公式注入且有规则时末尾附单列状态
#[test]
fn csv_export_expands_matrix_single_subrows_with_formula_protection_and_optional_state() {
    let (题, mrows, mcols) = 矩阵题目("=教学评教");
    let 时间 = 时刻("2026-10-20T00:00:00Z");
    let 版本 = Uuid::now_v7();

    let rows = vec![
        单题行(
            时间,
            题.id,
            Some(json!({
                mrows[0].id.to_string(): mcols[2].id.to_string(),
                mrows[2].id.to_string(): mcols[0].id.to_string(),
            })),
            AnswerState::Answered,
        ),
        单题行(时间, 题.id, None, AnswerState::Skipped),
    ];

    // 无逻辑版本：7 固定列 + 3 子行列 = 10 列
    let 无逻辑文档 = 单题文档(题.clone());
    let 字节 = encode_csv(&无逻辑文档, 版本, 1, &rows).expect("无逻辑导出成功");
    let (表头, 记录) = 解析_csv(&字节);
    assert_eq!(表头.len(), 10);
    for (idx, mrow) in mrows.iter().enumerate() {
        assert_eq!(
            &表头[7 + idx],
            format!("'=教学评教 · {} [{}:{}]", mrow.label, 题.id, mrow.id).as_str(),
            "矩阵子行表头必须按约定展开并防护公式注入"
        );
    }
    assert_eq!(&记录[0][7], mcols[2].id.to_string().as_str());
    assert_eq!(&记录[0][8], "", "未答子行必须留空");
    assert_eq!(&记录[0][9], mcols[0].id.to_string().as_str());
    assert_eq!(&记录[1][7], "");
    assert_eq!(&记录[1][8], "");
    assert_eq!(&记录[1][9], "");

    // 有逻辑版本：7 固定列 + 3 子行列 + 1 状态列 = 11 列
    let mut 有逻辑文档 = 无逻辑文档;
    有逻辑文档.logic = Some(DocumentLogic {
        flow: None,
        dsl_version: 1u32.into(),
        semantics_version: 1u32.into(),
        variables: Vec::new(),
        rules: Vec::new(),
        aliases: BTreeMap::new(),
    });
    let 字节 = encode_csv(&有逻辑文档, 版本, 1, &rows).expect("有逻辑导出成功");
    let (表头, 记录) = 解析_csv(&字节);
    assert_eq!(表头.len(), 11, "矩阵题有规则时只在最后一列后附 1 列状态");
    assert_eq!(&表头[10], format!("状态 [{}]", 题.id).as_str());
    assert_eq!(&记录[0][10], "已答");
    assert_eq!(&记录[1][10], "规则跳过");
}

/// 交叉分析查询支持矩阵子行参数并输出含李克特分组均值的交叉表_csv
#[tokio::test]
async fn cross_tab_query_extracts_matrix_sub_ids_and_exports_matrix_csv() {
    let (单选, 甲, 乙) = 单选题目();
    let (矩阵, mrows, mcols) = 矩阵题目("=课程量表");

    let uri = format!(
        "/api/surveys/s/cross-tab?row_question_id={}&col_question_id={}&col_sub_id={}",
        单选.id, 矩阵.id, mrows[0].id
    );
    let parsed: CrossTabQuery = 抽取查询(&uri).await.expect("带矩阵子行的查询必须可抽取");
    assert_eq!(parsed.row_question_id, 单选.id);
    assert_eq!(parsed.row_sub_id, None);
    assert_eq!(parsed.col_question_id, 矩阵.id);
    assert_eq!(parsed.col_sub_id, Some(mrows[0].id));

    查询拒绝::<CrossTabQuery>(&format!(
        "/api/surveys/s/cross-tab?row_question_id={}&col_question_id={}&col_sub_id=not-a-uuid",
        单选.id, 矩阵.id
    ))
    .await;

    let va = json!(甲.id);
    let vb = json!(乙.id);
    let m_high = json!({ mrows[0].id.to_string(): mcols[2].id.to_string() });
    let m_low = json!({ mrows[0].id.to_string(): mcols[0].id.to_string() });
    let mut samples = Vec::new();
    for _ in 0..8 {
        samples.push(CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&va),
            col_state: AnswerState::Answered,
            col_answer: Some(&m_high),
        });
        samples.push(CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vb),
            col_state: AnswerState::Answered,
            col_answer: Some(&m_low),
        });
    }
    let computed = CrossTabPlan::parse(
        &[单选.clone(), 矩阵.clone()],
        单选.id,
        None,
        矩阵.id,
        Some(mrows[0].id),
    )
    .expect("矩阵计划解析成功")
    .compute(&samples)
    .expect("矩阵交叉计算成功");
    let range = TimeRange::parse(&过滤(None, None)).expect("空时间合法");
    let resp = CrossTabResponse {
        selection: range.selection(Uuid::now_v7(), 1),
        sample_summary: computed.sample_summary,
        row_question: computed.row_question,
        col_question: computed.col_question,
        columns: computed.columns,
        rows: computed.rows,
        column_totals: computed.column_totals,
        chi_square: computed.chi_square,
        chi_square_note: computed.chi_square_note,
    };
    let bytes = encode_cross_tab_csv(&resp, &ChannelFilter::All, None).expect("矩阵交叉 CSV 成功");
    let text = String::from_utf8(bytes).expect("UTF-8");
    assert!(
        text.contains("'=课程量表 · 教学准备"),
        "矩阵子行题干公式前缀必须防护"
    );
    assert!(
        text.contains("分组数值统计"),
        "矩阵量表列题必须输出李克特分组数值统计"
    );
    assert!(text.contains("5.0000"), "高分组均值应为 5.0000");
    assert!(text.contains("1.0000"), "低分组均值应为 1.0000");
    assert!(
        text.contains("卡方统计量 (chi2)"),
        "矩阵子行互斥列联必须输出卡方摘要"
    );
}
