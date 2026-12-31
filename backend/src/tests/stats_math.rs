//! 纯 Rust 交叉列联分析与 Pearson 卡方数学引擎单元测试。

use axum::http::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    domain::{AnswerState, Choice, MatrixColumn, MatrixRow, Question, QuestionKind},
    error::AppResult,
    stats_math::{
        CrossTabPlan, CrossTabResult, CrossTabSample, chi_square_p_value, ln_gamma,
        numeric_summary, pearson_chi_square_from_counts, regularized_gamma_q,
    },
    tests::support::error_json,
};

fn 交叉计算(
    row_question: &Question,
    row_sub_id: Option<Uuid>,
    col_question: &Question,
    col_sub_id: Option<Uuid>,
    samples: &[CrossTabSample<'_>],
) -> AppResult<CrossTabResult> {
    let questions = if row_question.id == col_question.id {
        vec![row_question.clone()]
    } else {
        vec![row_question.clone(), col_question.clone()]
    };
    CrossTabPlan::parse(
        &questions,
        row_question.id,
        row_sub_id,
        col_question.id,
        col_sub_id,
    )?
    .compute(samples)
}

fn 选项(label: &str) -> Choice {
    Choice {
        id: Uuid::new_v4(),
        label: label.to_owned(),
    }
}

fn 题目(title: &str, kind: QuestionKind) -> Question {
    Question {
        id: Uuid::new_v4(),
        title: title.to_owned(),
        description: String::new(),
        required: false,
        kind,
    }
}

/// lanczos_对数伽马函数在正半轴与反射区间保持高精度
#[test]
fn lanczos_ln_gamma_matches_exact_identities() {
    let pi = std::f64::consts::PI;
    // Gamma(0.5) = sqrt(pi), Gamma(1) = 1, Gamma(2) = 1, Gamma(5) = 24, Gamma(10) = 362880
    let cases = [
        (0.25, 3.625_609_908_221_908_f64.ln()),
        (0.5, 0.5 * pi.ln()),
        (1.0, 0.0),
        (1.5, (0.5 * pi.sqrt()).ln()),
        (2.0, 0.0),
        (5.0, 24.0_f64.ln()),
        (10.0, 362_880.0_f64.ln()),
    ];
    for (z, expected) in cases {
        let actual = ln_gamma(z);
        assert!(
            (actual - expected).abs() < 1e-12,
            "ln_gamma({z}) 偏差过大：actual={actual}, expected={expected}"
        );
    }
}

/// 卡方分布上尾概率与经典统计学教材真值表误差小于_1e-9
#[test]
fn chi_square_p_value_matches_textbook_reference_tables_within_1e_9() {
    // 经典统计真值表（覆盖 df=1, 2, 3, 4, 10, 30, 100 及幂级数/连分式两侧分支）
    let cases: &[(f64, u64, f64)] = &[
        // df = 1
        (0.0, 1, 1.0),
        (0.015_790_774_093_431_426, 1, 0.90),
        (0.454_936_423_119_572, 1, 0.50),
        (2.705_543_454_095_404, 1, 0.10),
        (3.841_458_820_694_124, 1, 0.05),
        (6.634_896_601_021_214, 1, 0.01),
        (10.827_566_170_662_733, 1, 0.001),
        // df = 2: 解析解 Q(1, x) = exp(-x)
        (2.0, 2, (-1.0_f64).exp()),
        (5.991_464_547_107_979, 2, 0.05),
        (9.210_340_371_976_184, 2, 0.01),
        // df = 3, 4
        (7.814_727_903_251_179, 3, 0.05),
        (9.487_729_036_781_154, 4, 0.05),
        (13.276_704_135_987_622, 4, 0.01),
        // df = 10（包含 x < a + 1 级数分支与 x >= a + 1 连分式分支）
        (3.940_299_136_119_060_5, 10, 0.95),
        (9.341_817_765_591_97, 10, 0.50),
        (18.307_038_053_275_146, 10, 0.05),
        (23.209_251_158_954_356, 10, 0.01),
        // df = 30
        (18.492_660_981_953_47, 30, 0.95),
        (43.772_971_825_742_19, 30, 0.05),
        (50.892_181_311_517_07, 30, 0.01),
        // df = 100
        (77.929_465_165_017_2, 100, 0.95),
        (124.342_113_404_004_07, 100, 0.05),
        (135.806_723_171_026_76, 100, 0.01),
    ];

    for &(chi2, df, expected_p) in cases {
        let p = chi_square_p_value(chi2, df);
        assert!(
            (p - expected_p).abs() < 1e-9,
            "chi2={chi2}, df={df}: actual={p}, expected={expected_p}, diff={}",
            (p - expected_p).abs()
        );
    }

    // 正则化上不完全伽马单调与边界行为
    assert_eq!(regularized_gamma_q(2.0, 0.0), 1.0);
    assert!(regularized_gamma_q(1.0, 50.0) < 1e-20);
}

/// 经典列联表精确计算卡方值自由度显著性与效应量
#[test]
fn pearson_chi_square_matches_classic_contingency_table() {
    // 2×2 经典表：[[30, 10], [10, 30]]
    // 行合计 [40, 40]，列合计 [40, 40]，N = 80，每格期望 E = 20
    // chi2 = 4 * (10^2 / 20) = 20.0，df = 1，Cramer's V = sqrt(20 / 80) = 0.5
    let chi = pearson_chi_square_from_counts(&[vec![30, 10], vec![10, 30]])
        .expect("标准 2×2 列联表必须计算成功");
    assert!((chi.value - 20.0).abs() < 1e-12);
    assert_eq!(chi.degrees_of_freedom, 1);
    assert!(
        (chi.p_value - 7.744_216_431_044_07e-6).abs() < 1e-12,
        "p_value={}",
        chi.p_value
    );
    assert!((chi.cramers_v.expect("V 存在") - 0.5).abs() < 1e-12);
    assert!((chi.min_expected - 20.0).abs() < 1e-12);
    assert_eq!(chi.low_expected_ratio, 0.0);
    assert!(chi.warning.is_none());

    // 完全独立表：[[20, 30], [40, 60]] -> chi2 = 0, p = 1, V = 0
    let indep = pearson_chi_square_from_counts(&[vec![20, 30], vec![40, 60]])
        .expect("完全独立表必须计算成功");
    assert!(indep.value.abs() < 1e-12);
    assert_eq!(indep.degrees_of_freedom, 1);
    assert!((indep.p_value - 1.0).abs() < 1e-12);
    assert!(indep.cramers_v.expect("V 存在").abs() < 1e-12);
    assert!(indep.warning.is_none());
}

/// 零边缘行列自动剔除且不足二乘二时拒绝卡方计算
#[test]
fn zero_marginal_rows_and_columns_are_trimmed_before_chi_square() {
    // 含一个全零行和一个全零列的 3×3 矩阵，等价于 2×2 [[30, 10], [10, 30]]
    let with_zeros = vec![vec![30, 0, 10], vec![0, 0, 0], vec![10, 0, 30]];
    let chi = pearson_chi_square_from_counts(&with_zeros).expect("剔除零行列后仍为 2×2");
    assert_eq!(chi.degrees_of_freedom, 1);
    assert!((chi.value - 20.0).abs() < 1e-12);
    assert!(chi.warning.is_none());

    // 有效非零行列仅为 1×2 -> 不可计算卡方
    let single_row = vec![vec![15, 25], vec![0, 0]];
    let note = pearson_chi_square_from_counts(&single_row).expect_err("1×2 不可计算卡方");
    assert!(note.contains("1×2"), "说明须指明有效维度：{note}");

    // 全零空表 -> 不可计算卡方
    let empty = vec![vec![0, 0], vec![0, 0]];
    let empty_note = pearson_chi_square_from_counts(&empty).expect_err("空表不可计算卡方");
    assert!(empty_note.contains("无同时作答"), "{empty_note}");
}

/// cochran_低期望频数规则按百分之二十与小于一精准触发警告
#[test]
fn cochran_warning_triggers_at_exact_thresholds() {
    // 1. 2×5 表共 10 格，恰好 2 格期望 < 5（占比 20.0%）且最小期望 >= 1 -> 不触发警告
    // 行合计 [10, 90]，列合计 [20, 20, 20, 20, 20]，N = 100
    // 第 1 行每格期望 2.0（5 格 < 5 -> 50%），改用行合计 [25, 75] 列合计 [10, 20, 20, 25, 25]：
    // 第 1 行期望: [2.5, 5.0, 5.0, 6.25, 6.25]（1 格 < 5，占比 10%）；
    // 改用列合计 [12, 12, 24, 26, 26]：第 1 行期望 [3.0, 3.0, 6.0, 6.5, 6.5]，第 2 行期望 [9.0, 9.0, 18.0, 19.5, 19.5]
    // 共 10 格，恰好 2 格 < 5（20.0%），min_expected = 3.0 >= 1.0 -> 不触发警告！
    let exact_20_pct = vec![vec![3, 3, 6, 7, 6], vec![9, 9, 18, 19, 20]];
    let chi_ok = pearson_chi_square_from_counts(&exact_20_pct).expect("计算成功");
    assert!((chi_ok.min_expected - 3.0).abs() < 1e-12);
    assert!((chi_ok.low_expected_ratio - 0.2).abs() < 1e-12);
    assert!(
        chi_ok.warning.is_none(),
        "恰好 20% 且最小期望 >= 1 不应触发警告：{:?}",
        chi_ok.warning
    );

    // 2. 2×5 表，3 格期望 < 5（30% > 20%）且 min_expected >= 1 -> 触发 >20% 警告
    // 行合计 [25, 75]，列合计 [12, 12, 12, 32, 32] -> 第 1 行期望 [3, 3, 3, 8, 8]
    let over_20_pct = vec![vec![4, 2, 3, 8, 8], vec![8, 10, 9, 24, 24]];
    let chi_over = pearson_chi_square_from_counts(&over_20_pct).expect("计算成功");
    assert!((chi_over.min_expected - 3.0).abs() < 1e-12);
    assert!((chi_over.low_expected_ratio - 0.3).abs() < 1e-12);
    let warn_over = chi_over.warning.as_deref().expect("超过 20% 必须警告");
    assert!(warn_over.contains("20%"), "{warn_over}");
    assert!(!warn_over.contains("小于 1"), "{warn_over}");

    // 3. 2×5 表，仅 1 格期望 < 1（占比 10% <= 20%）-> 仍必须因 min_expected < 1 触发警告
    // 行合计 [25, 75]，列合计 [2, 24, 24, 25, 25] -> 第 1 行期望 [0.5, 6, 6, 6.25, 6.25]，第 2 行期望 [1.5, 18, 18, 18.75, 18.75]
    // 共 2 格 < 5（20% 不超），但 min_expected = 0.5 < 1 -> 触发小于 1 警告！
    let below_one = vec![vec![1, 6, 6, 6, 6], vec![1, 18, 18, 19, 19]];
    let chi_min1 = pearson_chi_square_from_counts(&below_one).expect("计算成功");
    assert!((chi_min1.min_expected - 0.5).abs() < 1e-12);
    let warn_min1 = chi_min1.warning.as_deref().expect("最小期望 < 1 必须警告");
    assert!(warn_min1.contains("小于 1"), "{warn_min1}");
}

/// 三态跳过样本严格剔除并满足恒等式与全跳过空表保护
#[test]
fn three_state_skipped_samples_are_excluded_and_preserve_identity() {
    let a = 选项("大一");
    let b = 选项("大二");
    let row_q = 题目(
        "年级",
        QuestionKind::SingleChoice {
            options: vec![a.clone(), b.clone()],
        },
    );
    let x = 选项("满意");
    let y = 选项("不满意");
    let col_q = 题目(
        "评价",
        QuestionKind::SingleChoice {
            options: vec![x.clone(), y.clone()],
        },
    );

    let va = json!(a.id);
    let vb = json!(b.id);
    let vx = json!(x.id);
    let vy = json!(y.id);

    let samples = vec![
        // 双题均已答（2 条）
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&va),
            col_state: AnswerState::Answered,
            col_answer: Some(&vx),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vb),
            col_state: AnswerState::Answered,
            col_answer: Some(&vy),
        },
        // 任一题适用未答（2 条）
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&va),
            col_state: AnswerState::Unanswered,
            col_answer: None,
        },
        CrossTabSample {
            row_state: AnswerState::Unanswered,
            row_answer: None,
            col_state: AnswerState::Answered,
            col_answer: Some(&vx),
        },
        // 任一题或两题规则跳过（3 条）
        CrossTabSample {
            row_state: AnswerState::Skipped,
            row_answer: None,
            col_state: AnswerState::Answered,
            col_answer: Some(&vx),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vb),
            col_state: AnswerState::Skipped,
            col_answer: None,
        },
        CrossTabSample {
            row_state: AnswerState::Skipped,
            row_answer: None,
            col_state: AnswerState::Skipped,
            col_answer: None,
        },
    ];

    let res = 交叉计算(&row_q, None, &col_q, None, &samples).expect("计算成功");
    let s = &res.sample_summary;
    assert_eq!(s.complete_count, 7);
    assert_eq!(s.excluded_skipped_count, 3);
    assert_eq!(s.both_applicable_count, 4);
    assert_eq!(s.unanswered_either_count, 2);
    assert_eq!(s.joint_answered_count, 2);
    assert_eq!(
        s.complete_count,
        s.joint_answered_count + s.unanswered_either_count + s.excluded_skipped_count,
        "三态样本恒等式必须严格成立"
    );
    assert_eq!(res.rows[0].row_answered_count, 1);
    assert_eq!(res.rows[1].row_answered_count, 1);
    assert_eq!(res.column_totals[0].count, 1);
    assert_eq!(res.column_totals[1].count, 1);

    // 全部跳过样本 -> 空表且 chi_square 为 None
    let all_skipped = vec![CrossTabSample {
        row_state: AnswerState::Skipped,
        row_answer: None,
        col_state: AnswerState::Skipped,
        col_answer: None,
    }];
    let empty_res = 交叉计算(&row_q, None, &col_q, None, &all_skipped).expect("全跳过空表合法");
    assert_eq!(empty_res.sample_summary.complete_count, 1);
    assert_eq!(empty_res.sample_summary.excluded_skipped_count, 1);
    assert_eq!(empty_res.sample_summary.joint_answered_count, 0);
    assert!(empty_res.chi_square.is_none());
    assert!(empty_res.chi_square_note.is_some());
    assert!(
        empty_res.rows[0]
            .cells
            .iter()
            .all(|cell| cell.expected_count.is_none() && cell.row_proportion.is_none())
    );
}

/// 多选题参与交叉分析时禁用卡方检验并给出中文说明
#[test]
fn multiple_choice_disables_chi_square_and_explains_reason() {
    let r1 = 选项("本科");
    let r2 = 选项("硕士");
    let row_q = 题目(
        "学历",
        QuestionKind::SingleChoice {
            options: vec![r1.clone(), r2.clone()],
        },
    );
    let c1 = 选项("图书馆");
    let c2 = 选项("自习室");
    let col_q = 题目(
        "学习地点",
        QuestionKind::MultipleChoice {
            options: vec![c1.clone(), c2.clone()],
            min_choices: 1,
            max_choices: 2,
        },
    );

    let vr1 = json!(r1.id);
    let vr2 = json!(r2.id);
    let vc_both = json!([c1.id, c2.id]);
    let vc_one = json!([c1.id]);

    let samples = vec![
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vr1),
            col_state: AnswerState::Answered,
            col_answer: Some(&vc_both),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vr2),
            col_state: AnswerState::Answered,
            col_answer: Some(&vc_one),
        },
    ];

    let res = 交叉计算(&row_q, None, &col_q, None, &samples).expect("计算成功");
    assert!(res.col_question.multiple);
    assert!(!res.row_question.multiple);
    assert!(res.chi_square.is_none(), "多选题不能输出卡方结果");
    let note = res.chi_square_note.as_deref().expect("必须给出中文说明");
    assert!(note.contains("多选题"), "{note}");

    // 第 1 行（本科，1 人）同时选了两个选项，行占比各为 1.0，合计 200%，期望频数为 None
    assert_eq!(res.rows[0].row_answered_count, 1);
    assert_eq!(res.rows[0].cells[0].count, 1);
    assert_eq!(res.rows[0].cells[1].count, 1);
    assert_eq!(res.rows[0].cells[0].row_proportion, Some(1.0));
    assert_eq!(res.rows[0].cells[1].row_proportion, Some(1.0));
    assert!(res.rows[0].cells[0].expected_count.is_none());
}

/// 评分列题同时输出列联分布卡方检验与分组数值均值标准差中位数
#[test]
fn rating_and_number_column_questions_compute_grouped_numeric_summaries() {
    let g1 = 选项("实验组");
    let g2 = 选项("对照组");
    let row_q = 题目(
        "分组",
        QuestionKind::SingleChoice {
            options: vec![g1.clone(), g2.clone()],
        },
    );
    let rating_q = 题目(
        "课程评分",
        QuestionKind::Rating {
            min: 1,
            max: 3,
            min_label: "差".to_owned(),
            max_label: "好".to_owned(),
        },
    );
    let number_q = 题目(
        "每周学习小时",
        QuestionKind::Number {
            integer: false,
            min: Some(0.0),
            max: None,
        },
    );

    let vg1 = json!(g1.id);
    let vg2 = json!(g2.id);
    let s1 = json!(1);
    let s2 = json!(2);
    let s3 = json!(3);

    // 实验组评分: [2, 3, 3] -> mean = 8/3, median = 3, sample std_dev = sqrt(1/3)
    // 对照组评分: [1] -> mean = 1, median = 1, sample std_dev = None
    let rating_samples = vec![
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&s2),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&s3),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&s3),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg2),
            col_state: AnswerState::Answered,
            col_answer: Some(&s1),
        },
    ];
    let rating_res =
        交叉计算(&row_q, None, &rating_q, None, &rating_samples).expect("评分交叉成功");
    assert_eq!(rating_res.columns.len(), 3);
    assert_eq!(rating_res.columns[0].key, "1");
    assert_eq!(rating_res.columns[0].label, "1 分");
    assert!(rating_res.chi_square.is_some(), "单选×评分应计算卡方");

    let num0 = rating_res.rows[0]
        .numeric_summary
        .as_ref()
        .expect("评分列题应输出分组数值摘要");
    assert_eq!(num0.count, 3);
    assert!((num0.mean.expect("mean") - (8.0 / 3.0)).abs() < 1e-12);
    assert!((num0.std_dev.expect("std_dev") - (1.0_f64 / 3.0).sqrt()).abs() < 1e-12);
    assert_eq!(num0.median, Some(3.0));
    assert_eq!(num0.min, Some(2.0));
    assert_eq!(num0.max, Some(3.0));

    let num1 = rating_res.rows[1]
        .numeric_summary
        .as_ref()
        .expect("单样本组也应输出数值摘要");
    assert_eq!(num1.count, 1);
    assert_eq!(num1.mean, Some(1.0));
    assert_eq!(num1.std_dev, None, "单样本无样本标准差");
    assert_eq!(num1.median, Some(1.0));

    // 纯数字列题：无列联格子，禁卡方并附说明，但输出完整分组数值统计
    let n10 = json!(10.0);
    let n20 = json!(20.0);
    let n30 = json!(30.0);
    let n40 = json!(40.0);
    let num_samples = vec![
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&n10),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&n20),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&n30),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&n40),
        },
    ];
    let num_res = 交叉计算(&row_q, None, &number_q, None, &num_samples).expect("数字列题交叉成功");
    assert!(num_res.columns.is_empty());
    assert!(num_res.column_totals.is_empty());
    assert!(num_res.rows[0].cells.is_empty());
    assert!(num_res.chi_square.is_none());
    assert!(
        num_res
            .chi_square_note
            .as_deref()
            .expect("数字列题须给说明")
            .contains("数字题")
    );
    let g1_stats = num_res.rows[0]
        .numeric_summary
        .as_ref()
        .expect("实验组数值摘要");
    assert_eq!(g1_stats.count, 4);
    assert_eq!(g1_stats.mean, Some(25.0));
    assert_eq!(g1_stats.median, Some(25.0));
    // 样本方差 = ((15^2 + 5^2 + 5^2 + 15^2) / 3) = 500 / 3
    assert!((g1_stats.std_dev.expect("std_dev") - (500.0_f64 / 3.0).sqrt()).abs() < 1e-12);
    let g2_stats = num_res.rows[1]
        .numeric_summary
        .as_ref()
        .expect("空组也应返回零计数摘要");
    assert_eq!(g2_stats.count, 0);
    assert_eq!(g2_stats.mean, None);

    // 验证大偏置数值下不因灾难抵消丢失精度
    let mut shifted = [1e9 + 1.0, 1e9 + 2.0, 1e9 + 3.0];
    let summary = numeric_summary(&mut shifted);
    assert!((summary.std_dev.expect("std_dev") - 1.0).abs() < 1e-9);
}

/// 大偏置相邻浮点样本正逆序与极端量级样本保持精确均值中位数与标准差
#[test]
fn numeric_summary_handles_large_offset_extreme_scales_and_overflow() {
    let adjacent_median = f64::midpoint(4503599627370497.0, 4503599627370496.0);
    for mut values in [
        [4503599627370497.0, 4503599627370496.0],
        [4503599627370496.0, 4503599627370497.0],
    ] {
        let summary = numeric_summary(&mut values);
        assert_eq!(summary.count, 2);
        assert_eq!(summary.median, Some(adjacent_median));
        assert_eq!(summary.min, Some(4503599627370496.0));
        assert_eq!(summary.max, Some(4503599627370497.0));
        let mean = summary.mean.expect("mean");
        assert!(
            (mean - 4503599627370496.5).abs() <= 0.5,
            "大偏置均值偏差过大：{mean}"
        );
        let std_dev = summary.std_dev.expect("std_dev");
        assert!(
            (std_dev - 0.5_f64.sqrt()).abs() < 1e-12,
            "大偏置相邻样本标准差应精确：{std_dev}"
        );
    }

    let mut opposite_huge = [1e308_f64, -1e308_f64];
    let opposite_summary = numeric_summary(&mut opposite_huge);
    assert_eq!(opposite_summary.mean, Some(0.0));
    assert_eq!(opposite_summary.median.expect("median").abs(), 0.0);
    let opposite_std = opposite_summary.std_dev.expect("标准差应有限可表示");
    assert!(opposite_std.is_finite());
    assert!(
        (opposite_std / 1e308 - 2_f64.sqrt()).abs() < 1e-12,
        "异号极值样本标准差错误：{opposite_std}"
    );

    let mut same_huge = [1e308_f64, 1e308_f64];
    let same_summary = numeric_summary(&mut same_huge);
    assert_eq!(same_summary.mean, Some(1e308));
    assert_eq!(same_summary.median, Some(1e308));
    assert_eq!(same_summary.std_dev, Some(0.0));

    let mut huge_scale = [0.0_f64, 1e200_f64];
    let huge_summary = numeric_summary(&mut huge_scale);
    assert_eq!(huge_summary.mean, Some(5e199));
    assert_eq!(huge_summary.median, Some(5e199));
    let huge_std = huge_summary.std_dev.expect("大尺度标准差应有限");
    let expected_huge_std = 0.5_f64.sqrt() * 1e200;
    assert!(
        ((huge_std - expected_huge_std) / expected_huge_std).abs() < 1e-12,
        "大尺度样本标准差错误：{huge_std}"
    );

    let mut tiny_scale = [0.0_f64, 1e-200_f64];
    let tiny_summary = numeric_summary(&mut tiny_scale);
    assert_eq!(tiny_summary.mean, Some(5e-201));
    assert_eq!(tiny_summary.median, Some(5e-201));
    let tiny_std = tiny_summary.std_dev.expect("小尺度标准差应保持可表示");
    let expected_tiny_std = 0.5_f64.sqrt() * 1e-200;
    assert!(tiny_std > 0.0 && tiny_std.is_finite());
    assert!(
        ((tiny_std - expected_tiny_std) / expected_tiny_std).abs() < 1e-12,
        "小尺度样本标准差错误：{tiny_std}"
    );

    let mut overflowing_std = [f64::MAX, -f64::MAX];
    let overflow_summary = numeric_summary(&mut overflowing_std);
    assert_eq!(overflow_summary.mean, Some(0.0));
    assert!(
        overflow_summary.std_dev.is_none(),
        "真实标准差溢出时必须返回 None"
    );
}

/// 交叉分析题目校验拦截缺失题自身交叉文本题数字行题与超跨度评分题
#[tokio::test]
async fn cross_tab_question_validation_enforces_type_and_span_boundaries() {
    let single = 题目(
        "单选",
        QuestionKind::SingleChoice {
            options: vec![选项("A"), 选项("B")],
        },
    );
    let number = 题目(
        "数字",
        QuestionKind::Number {
            integer: false,
            min: None,
            max: None,
        },
    );
    let text = 题目("文本", QuestionKind::Text { max_length: 100 });
    let rating_ok = 题目(
        "评分20跨度",
        QuestionKind::Rating {
            min: 0,
            max: 20,
            min_label: String::new(),
            max_label: String::new(),
        },
    );
    let rating_wide = 题目(
        "评分21跨度",
        QuestionKind::Rating {
            min: 0,
            max: 21,
            min_label: String::new(),
            max_label: String::new(),
        },
    );
    let questions = vec![
        single.clone(),
        number.clone(),
        text.clone(),
        rating_ok.clone(),
        rating_wide.clone(),
    ];

    CrossTabPlan::parse(&questions, single.id, None, rating_ok.id, None)
        .expect("单选 × 跨度 20 评分合法");
    CrossTabPlan::parse(&questions, rating_ok.id, None, number.id, None)
        .expect("跨度 20 评分 × 数字合法");

    // 缺失题目 -> 404
    let missing = CrossTabPlan::parse(&questions, Uuid::new_v4(), None, single.id, None)
        .err()
        .expect("未知题目应 404");
    assert_eq!(error_json(missing).await.0, StatusCode::NOT_FOUND);

    // 同一题自身交叉、行题为数字/文本/超跨度评分、列题为文本/超跨度评分 -> 422
    for (desc, row_id, col_id) in [
        ("同一题自身交叉", single.id, single.id),
        ("数字作行题", number.id, single.id),
        ("文本作行题", text.id, single.id),
        ("文本作列题", single.id, text.id),
        ("超跨度评分作行题", rating_wide.id, single.id),
        ("超跨度评分作列题", single.id, rating_wide.id),
    ] {
        let err = CrossTabPlan::parse(&questions, row_id, None, col_id, None)
            .err()
            .expect("非法组合必须 422");
        let (status, _, body) = error_json(err).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{desc}");
        assert_eq!(body["error"]["code"], "validation_failed", "{desc}");
    }
}

/// 损坏的已存答案返回内部错误且不泄露答案正文
#[tokio::test]
async fn cross_tab_rejects_corrupted_stored_answer_without_leaking_value() {
    let option_a = 选项("A");
    let row_q = 题目(
        "单选",
        QuestionKind::SingleChoice {
            options: vec![option_a.clone(), 选项("B")],
        },
    );
    let col_q = 题目(
        "数字",
        QuestionKind::Number {
            integer: false,
            min: None,
            max: None,
        },
    );
    let good_row: Value = json!(option_a.id);
    let bad_col: Value = json!("敏感文本");
    let samples = vec![CrossTabSample {
        row_state: AnswerState::Answered,
        row_answer: Some(&good_row),
        col_state: AnswerState::Answered,
        col_answer: Some(&bad_col),
    }];
    let err = 交叉计算(&row_q, None, &col_q, None, &samples).expect_err("损坏答案必须报错");
    let (status, _, body) = error_json(err).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!body.to_string().contains("敏感文本"));

    // 状态与答案矛盾同样必须报 500，不能静默归入未答
    let good_num = json!(1.0);
    for bad_sample in [
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: None,
            col_state: AnswerState::Answered,
            col_answer: Some(&good_num),
        },
        CrossTabSample {
            row_state: AnswerState::Skipped,
            row_answer: Some(&good_row),
            col_state: AnswerState::Answered,
            col_answer: Some(&good_num),
        },
    ] {
        let err = 交叉计算(&row_q, None, &col_q, None, &[bad_sample])
            .expect_err("三态与答案矛盾必须报错");
        assert_eq!(error_json(err).await.0, StatusCode::INTERNAL_SERVER_ERROR);
    }

    // 多选题损坏的空数组或重复选项必须报 500
    let multi_a = 选项("甲");
    let multi_q = 题目(
        "多选",
        QuestionKind::MultipleChoice {
            options: vec![multi_a.clone(), 选项("乙")],
            min_choices: 1,
            max_choices: 2,
        },
    );
    for bad_multi in [json!([]), json!([multi_a.id, multi_a.id])] {
        let err = 交叉计算(
            &row_q,
            None,
            &multi_q,
            None,
            &[CrossTabSample {
                row_state: AnswerState::Answered,
                row_answer: Some(&good_row),
                col_state: AnswerState::Answered,
                col_answer: Some(&bad_multi),
            }],
        )
        .expect_err("多选空数组或重复选项必须报错");
        assert_eq!(error_json(err).await.0, StatusCode::INTERNAL_SERVER_ERROR);
    }
}

fn 矩阵夹具() -> (Question, Vec<MatrixRow>, Vec<MatrixColumn>) {
    let rows = vec![
        MatrixRow {
            id: Uuid::now_v7(),
            label: "授课清晰".to_owned(),
        },
        MatrixRow {
            id: Uuid::now_v7(),
            label: "收获程度".to_owned(),
        },
    ];
    let cols = vec![
        MatrixColumn {
            id: Uuid::now_v7(),
            label: "不同意".to_owned(),
            score: 1,
        },
        MatrixColumn {
            id: Uuid::now_v7(),
            label: "同意".to_owned(),
            score: 5,
        },
    ];
    let q = 题目(
        "课程评教矩阵",
        QuestionKind::MatrixSingle {
            rows: rows.clone(),
            columns: cols.clone(),
        },
    );
    (q, rows, cols)
}

/// 矩阵子行交叉校验允许同矩阵不同子行交叉并拦截缺子行非法子行与同子行自交叉
#[tokio::test]
async fn matrix_single_cross_tab_validation_allows_distinct_subrows_and_rejects_invalid_combinations()
 {
    let single = 题目(
        "年级",
        QuestionKind::SingleChoice {
            options: vec![选项("大一"), 选项("大二")],
        },
    );
    let number = 题目(
        "绩点",
        QuestionKind::Number {
            integer: false,
            min: None,
            max: None,
        },
    );
    let (matrix, mrows, _) = 矩阵夹具();
    let questions = vec![single.clone(), number.clone(), matrix.clone()];

    // 合法组合
    CrossTabPlan::parse(&questions, single.id, None, matrix.id, Some(mrows[0].id))
        .expect("单选 × 矩阵子行合法");
    CrossTabPlan::parse(&questions, matrix.id, Some(mrows[0].id), single.id, None)
        .expect("矩阵子行 × 单选合法");
    CrossTabPlan::parse(&questions, matrix.id, Some(mrows[0].id), number.id, None)
        .expect("矩阵子行 × 数字题合法");
    CrossTabPlan::parse(
        &questions,
        matrix.id,
        Some(mrows[0].id),
        matrix.id,
        Some(mrows[1].id),
    )
    .expect("同一矩阵题的不同子行之间允许交叉分析");

    let unknown_sub = Uuid::now_v7();
    for (desc, r_id, r_sub, c_id, c_sub) in [
        ("行矩阵缺子行", matrix.id, None, single.id, None),
        ("列矩阵缺子行", single.id, None, matrix.id, None),
        (
            "行矩阵未知子行",
            matrix.id,
            Some(unknown_sub),
            single.id,
            None,
        ),
        (
            "列矩阵未知子行",
            single.id,
            None,
            matrix.id,
            Some(unknown_sub),
        ),
        (
            "同矩阵同子行自交叉",
            matrix.id,
            Some(mrows[0].id),
            matrix.id,
            Some(mrows[0].id),
        ),
        (
            "非矩阵行题误传子行",
            single.id,
            Some(mrows[0].id),
            matrix.id,
            Some(mrows[0].id),
        ),
        (
            "非矩阵列题误传子行",
            matrix.id,
            Some(mrows[0].id),
            single.id,
            Some(mrows[0].id),
        ),
    ] {
        let err = CrossTabPlan::parse(&questions, r_id, r_sub, c_id, c_sub)
            .err()
            .expect("非法矩阵交叉组合必须返回 422");
        let (status, _, body) = error_json(err).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{desc}");
        assert_eq!(body["error"]["code"], "validation_failed", "{desc}");
    }
}

/// 矩阵子行交叉分析同步计算列联卡方与李克特分值分组均值并正确处理部分作答与同矩阵双子行
#[test]
fn matrix_single_subrow_cross_tab_computes_contingency_chi_square_and_likert_score_summary() {
    let g1 = 选项("文科");
    let g2 = 选项("理工");
    let single = 题目(
        "学科",
        QuestionKind::SingleChoice {
            options: vec![g1.clone(), g2.clone()],
        },
    );
    let (matrix, mrows, mcols) = 矩阵夹具();

    let vg1 = json!(g1.id);
    let vg2 = json!(g2.id);
    // 文科：3 份选 col1(5 分)，1 份选 col0(1 分) -> mean = 4.0, median = 5.0
    // 理工：1 份选 col1(5 分)，3 份选 col0(1 分) -> mean = 2.0, median = 1.0
    let m_both_high = json!({
        mrows[0].id.to_string(): mcols[1].id.to_string(),
        mrows[1].id.to_string(): mcols[1].id.to_string(),
    });
    let m_both_low = json!({
        mrows[0].id.to_string(): mcols[0].id.to_string(),
        mrows[1].id.to_string(): mcols[0].id.to_string(),
    });
    let m_partial_only_r1 = json!({
        mrows[1].id.to_string(): mcols[1].id.to_string(),
    });

    let mut samples = Vec::new();
    for _ in 0..3 {
        samples.push(CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg1),
            col_state: AnswerState::Answered,
            col_answer: Some(&m_both_high),
        });
        samples.push(CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&vg2),
            col_state: AnswerState::Answered,
            col_answer: Some(&m_both_low),
        });
    }
    samples.push(CrossTabSample {
        row_state: AnswerState::Answered,
        row_answer: Some(&vg1),
        col_state: AnswerState::Answered,
        col_answer: Some(&m_both_low),
    });
    samples.push(CrossTabSample {
        row_state: AnswerState::Answered,
        row_answer: Some(&vg2),
        col_state: AnswerState::Answered,
        col_answer: Some(&m_both_high),
    });
    // 可选矩阵只答了 r1 未答 r0 -> 对 r0 交叉分析须计入 unanswered_either_count
    samples.push(CrossTabSample {
        row_state: AnswerState::Answered,
        row_answer: Some(&vg1),
        col_state: AnswerState::Answered,
        col_answer: Some(&m_partial_only_r1),
    });
    // 规则跳过 -> 计入 excluded_skipped_count
    samples.push(CrossTabSample {
        row_state: AnswerState::Answered,
        row_answer: Some(&vg2),
        col_state: AnswerState::Skipped,
        col_answer: None,
    });

    let res = 交叉计算(&single, None, &matrix, Some(mrows[0].id), &samples)
        .expect("单选 × 矩阵子行计算成功");
    assert_eq!(res.col_question.kind, "matrix_single");
    assert_eq!(res.col_question.title, "课程评教矩阵 · 授课清晰");
    assert!(!res.col_question.multiple);
    assert_eq!(res.sample_summary.complete_count, 10);
    assert_eq!(res.sample_summary.excluded_skipped_count, 1);
    assert_eq!(res.sample_summary.both_applicable_count, 9);
    assert_eq!(res.sample_summary.unanswered_either_count, 1);
    assert_eq!(res.sample_summary.joint_answered_count, 8);

    // 2×2 列联表 [[1, 3], [3, 1]] -> chi2 = 2.0, df = 1, Cramer's V = 0.5
    let chi = res
        .chi_square
        .as_ref()
        .expect("矩阵子行应计算 Pearson 卡方");
    assert!((chi.value - 2.0).abs() < 1e-12);
    assert_eq!(chi.degrees_of_freedom, 1);
    assert!((chi.cramers_v.expect("V") - 0.5).abs() < 1e-12);

    let num0 = res.rows[0].numeric_summary.as_ref().expect("文科均分摘要");
    assert_eq!(num0.count, 4);
    assert_eq!(num0.mean, Some(4.0));
    assert_eq!(num0.median, Some(5.0));
    let num1 = res.rows[1].numeric_summary.as_ref().expect("理工均分摘要");
    assert_eq!(num1.count, 4);
    assert_eq!(num1.mean, Some(2.0));
    assert_eq!(num1.median, Some(1.0));

    // 同矩阵不同子行之间交叉：r0 × r1
    let same_matrix_samples = vec![
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&m_both_high),
            col_state: AnswerState::Answered,
            col_answer: Some(&m_both_high),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&m_both_low),
            col_state: AnswerState::Answered,
            col_answer: Some(&m_both_low),
        },
        CrossTabSample {
            row_state: AnswerState::Answered,
            row_answer: Some(&m_partial_only_r1),
            col_state: AnswerState::Answered,
            col_answer: Some(&m_partial_only_r1),
        },
    ];
    let self_res = 交叉计算(
        &matrix,
        Some(mrows[0].id),
        &matrix,
        Some(mrows[1].id),
        &same_matrix_samples,
    )
    .expect("同矩阵不同子行交叉成功");
    assert_eq!(self_res.row_question.title, "课程评教矩阵 · 授课清晰");
    assert_eq!(self_res.col_question.title, "课程评教矩阵 · 收获程度");
    assert_eq!(self_res.sample_summary.joint_answered_count, 2);
    assert_eq!(self_res.sample_summary.unanswered_either_count, 1);
    assert_eq!(self_res.rows[0].cells[0].count, 1);
    assert_eq!(self_res.rows[1].cells[1].count, 1);
    assert_eq!(
        self_res.rows[0]
            .numeric_summary
            .as_ref()
            .expect("r1 均分")
            .mean,
        Some(1.0)
    );
    assert_eq!(
        self_res.rows[1]
            .numeric_summary
            .as_ref()
            .expect("r1 均分")
            .mean,
        Some(5.0)
    );
    assert!(self_res.chi_square.is_some());
}
