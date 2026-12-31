//! 双题交叉列联分析与 Pearson 卡方独立性检验纯数学引擎（零外部统计依赖）。
//!
//! 严格遵守三态样本恒等式：`complete_count == joint_answered_count + unanswered_either_count + excluded_skipped_count`，
//! 任何一题为 `Skipped` 的完成答卷一律剔除，绝不混入未答计数或占比/卡方分母。

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    domain::{AnswerState, Choice, MatrixColumn, MatrixRow, Question, QuestionKind},
    error::{AppError, AppResult},
};

/// 评分题作为交叉分析分类轴时允许的最大分值跨度（`max - min <= 20`）。
pub(crate) const MAX_RATING_CROSS_TAB_SPAN: i64 = 20;

/// 交叉分析样本三态汇总；严格满足 `complete_count == excluded_skipped_count + both_applicable_count`
/// 与 `both_applicable_count == unanswered_either_count + joint_answered_count`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub(crate) struct CrossTabSampleSummary {
    pub(crate) complete_count: u64,
    pub(crate) excluded_skipped_count: u64,
    pub(crate) both_applicable_count: u64,
    pub(crate) unanswered_either_count: u64,
    pub(crate) joint_answered_count: u64,
}

/// 参与交叉分析的题目元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub(crate) struct CrossTabQuestionMeta {
    pub(crate) question_id: Uuid,
    pub(crate) title: String,
    #[serde(rename = "type")]
    pub(crate) kind: &'static str,
    pub(crate) multiple: bool,
}

/// 列联表的列定义（选项或评分分值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub(crate) struct CrossTabColumn {
    pub(crate) key: String,
    pub(crate) label: String,
}

/// 列联表单个单元格的频次、三类占比与期望频数。
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub(crate) struct CrossTabCell {
    pub(crate) col_key: String,
    pub(crate) count: u64,
    pub(crate) row_proportion: Option<f64>,
    pub(crate) col_proportion: Option<f64>,
    pub(crate) total_proportion: Option<f64>,
    pub(crate) expected_count: Option<f64>,
}

/// 数值题或评分题按行分组后的描述性统计（标准差为样本标准差，分母 `n - 1`）。
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub(crate) struct CrossTabNumericSummary {
    pub(crate) count: u64,
    pub(crate) mean: Option<f64>,
    pub(crate) std_dev: Option<f64>,
    pub(crate) median: Option<f64>,
    pub(crate) min: Option<f64>,
    pub(crate) max: Option<f64>,
}

/// 列联表的单行结果。
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub(crate) struct CrossTabRow {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) row_answered_count: u64,
    pub(crate) cells: Vec<CrossTabCell>,
    pub(crate) numeric_summary: Option<CrossTabNumericSummary>,
}

/// 列联表的列边缘合计。
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub(crate) struct CrossTabColumnTotal {
    pub(crate) col_key: String,
    pub(crate) count: u64,
    pub(crate) proportion: Option<f64>,
}

/// Pearson 卡方独立性检验结果与 Cochran 低期望频数预警。
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub(crate) struct CrossTabChiSquare {
    pub(crate) value: f64,
    pub(crate) degrees_of_freedom: u64,
    pub(crate) p_value: f64,
    pub(crate) cramers_v: Option<f64>,
    pub(crate) min_expected: f64,
    pub(crate) low_expected_ratio: f64,
    pub(crate) warning: Option<String>,
}

/// 纯数学引擎输出的双题交叉分析核心结果（不含版本/时间选择包装）。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CrossTabResult {
    pub(crate) sample_summary: CrossTabSampleSummary,
    pub(crate) row_question: CrossTabQuestionMeta,
    pub(crate) col_question: CrossTabQuestionMeta,
    pub(crate) columns: Vec<CrossTabColumn>,
    pub(crate) rows: Vec<CrossTabRow>,
    pub(crate) column_totals: Vec<CrossTabColumnTotal>,
    pub(crate) chi_square: Option<CrossTabChiSquare>,
    pub(crate) chi_square_note: Option<String>,
}

/// 一条有效完成答卷在行题与列题上的观测值。
#[derive(Clone, Copy, Debug)]
pub(crate) struct CrossTabSample<'a> {
    pub(crate) row_state: AnswerState,
    pub(crate) row_answer: Option<&'a Value>,
    pub(crate) col_state: AnswerState,
    pub(crate) col_answer: Option<&'a Value>,
}

#[derive(Clone, Copy)]
enum AxisRole {
    Row,
    Col,
}

/// 已通过边界校验并预建索引的双题交叉分析执行计划。
///
/// 查库前通过 [`Self::parse`] 一次性校验行/列题归属、题型、评分跨度、矩阵子行与自交叉限制，
/// 并产出可直接移入阻塞线程执行计算的轴索引与元信息，避免查库前后重复校验。
pub(crate) struct CrossTabPlan {
    row_key: String,
    col_key: String,
    row_question: CrossTabQuestionMeta,
    col_question: CrossTabQuestionMeta,
    row_axis: AxisSpec,
    col_axis: AxisSpec,
}

impl CrossTabPlan {
    /// 校验行题与列题是否属于发布版本、满足题型与矩阵子行边界，并构建交叉分析执行计划。
    pub(crate) fn parse(
        questions: &[Question],
        row_question_id: Uuid,
        row_sub_id: Option<Uuid>,
        col_question_id: Uuid,
        col_sub_id: Option<Uuid>,
    ) -> AppResult<Self> {
        let row = questions
            .iter()
            .find(|q| q.id == row_question_id)
            .ok_or_else(AppError::not_found)?;
        let col = questions
            .iter()
            .find(|q| q.id == col_question_id)
            .ok_or_else(AppError::not_found)?;
        let (row_axis, row_question) = parse_axis(row, row_sub_id, AxisRole::Row)?;
        let (col_axis, col_question) = parse_axis(col, col_sub_id, AxisRole::Col)?;
        if row_question_id == col_question_id {
            if matches!(&row.kind, QuestionKind::MatrixSingle { .. }) {
                if row_sub_id == col_sub_id {
                    return Err(AppError::validation(
                        "同一矩阵题不能对同一个子行自身进行交叉分析",
                    ));
                }
            } else {
                return Err(AppError::validation("行题与列题不能为同一道题"));
            }
        }
        Ok(Self {
            row_key: row_question_id.to_string(),
            col_key: col_question_id.to_string(),
            row_question,
            col_question,
            row_axis,
            col_axis,
        })
    }

    pub(crate) fn row_key(&self) -> &str {
        &self.row_key
    }

    pub(crate) fn col_key(&self) -> &str {
        &self.col_key
    }

    /// 对有效完成样本执行双题交叉列联聚合、分组数值统计与 Pearson 卡方独立性检验。
    pub(crate) fn compute(&self, samples: &[CrossTabSample<'_>]) -> AppResult<CrossTabResult> {
        let num_rows = self.row_axis.buckets().len();
        let num_cols = self.col_axis.buckets().len();
        let track_numeric = self.col_axis.is_numeric_capable();
        let track_cells = num_cols > 0;

        let mut row_totals = vec![0u64; num_rows];
        let mut col_totals = vec![0u64; num_cols];
        let mut matrix = if track_cells {
            vec![vec![0u64; num_cols]; num_rows]
        } else {
            Vec::new()
        };
        let mut row_numbers: Vec<Vec<f64>> = if track_numeric {
            vec![Vec::new(); num_rows]
        } else {
            Vec::new()
        };

        let complete_count = samples.len() as u64;
        let mut excluded_skipped_count = 0u64;
        let mut unanswered_either_count = 0u64;
        let mut joint_answered_count = 0u64;

        let mut row_indices = Vec::with_capacity(4);
        let mut col_indices = Vec::with_capacity(4);

        for sample in samples {
            // 严格校验持久化三态与答案存在性的一致性，杜绝静默吞错。
            let row_obs = check_sample_axis(sample.row_state, sample.row_answer)?;
            let col_obs = check_sample_axis(sample.col_state, sample.col_answer)?;
            // 严格三态口径：任一题被规则跳过则直接剔除，不进入未答计数或任何分母。
            let (row_val, col_val) = match (row_obs, col_obs) {
                (AxisObservation::Skipped, _) | (_, AxisObservation::Skipped) => {
                    excluded_skipped_count += 1;
                    continue;
                }
                (AxisObservation::Unanswered, _) | (_, AxisObservation::Unanswered) => {
                    unanswered_either_count += 1;
                    continue;
                }
                (AxisObservation::Answered(row_val), AxisObservation::Answered(col_val)) => {
                    (row_val, col_val)
                }
            };

            let row_ext = self.row_axis.extract(row_val, &mut row_indices)?;
            let col_ext = self.col_axis.extract(col_val, &mut col_indices)?;
            let (AxisExtract::Answered(_), AxisExtract::Answered(col_num)) = (row_ext, col_ext)
            else {
                // 矩阵题整体已答但当前子行未作答（合法可选子行场景）。
                unanswered_either_count += 1;
                continue;
            };

            joint_answered_count += 1;
            for &r in &row_indices {
                row_totals[r] += 1;
                if let Some(num) = col_num {
                    row_numbers[r].push(num);
                }
            }
            if track_cells {
                for &c in &col_indices {
                    col_totals[c] += 1;
                }
                for &r in &row_indices {
                    for &c in &col_indices {
                        matrix[r][c] += 1;
                    }
                }
            }
        }

        let both_applicable_count = complete_count - excluded_skipped_count;
        debug_assert_eq!(
            both_applicable_count,
            unanswered_either_count + joint_answered_count
        );

        let mutually_exclusive =
            track_cells && !self.row_axis.is_multiple() && !self.col_axis.is_multiple();

        let (chi_square, chi_square_note) = if self.row_axis.is_multiple()
            || self.col_axis.is_multiple()
        {
            (
                None,
                Some("包含多选题（选项不互斥），不适用 Pearson 卡方独立性检验".to_owned()),
            )
        } else if !track_cells {
            (
                None,
                Some(
                    "列题为数字题，不适用 Pearson 卡方独立性检验；已按行分组计算均值、样本标准差与中位数"
                        .to_owned(),
                ),
            )
        } else if joint_answered_count == 0 {
            (
                None,
                Some("当前筛选条件下无同时作答两题的有效样本，无法计算卡方检验".to_owned()),
            )
        } else {
            match pearson_chi_square_from_counts(&matrix) {
                Ok(chi) => (Some(chi), None),
                Err(note) => (None, Some(note)),
            }
        };

        let col_buckets = self.col_axis.buckets();
        let rows = self
            .row_axis
            .buckets()
            .iter()
            .enumerate()
            .map(|(r, bucket)| {
                let row_count = row_totals[r];
                let cells = if track_cells {
                    col_buckets
                        .iter()
                        .enumerate()
                        .map(|(c, col_bucket)| {
                            let count = matrix[r][c];
                            let col_count = col_totals[c];
                            let expected_count = if mutually_exclusive && joint_answered_count > 0 {
                                Some(
                                    (row_count as f64 * col_count as f64)
                                        / joint_answered_count as f64,
                                )
                            } else {
                                None
                            };
                            CrossTabCell {
                                col_key: col_bucket.key.clone(),
                                count,
                                row_proportion: (row_count > 0)
                                    .then_some(count as f64 / row_count as f64),
                                col_proportion: (col_count > 0)
                                    .then_some(count as f64 / col_count as f64),
                                total_proportion: (joint_answered_count > 0)
                                    .then_some(count as f64 / joint_answered_count as f64),
                                expected_count,
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let summary = if track_numeric {
                    Some(numeric_summary(&mut row_numbers[r]))
                } else {
                    None
                };
                CrossTabRow {
                    key: bucket.key.clone(),
                    label: bucket.label.clone(),
                    row_answered_count: row_count,
                    cells,
                    numeric_summary: summary,
                }
            })
            .collect();

        let column_totals = col_buckets
            .iter()
            .enumerate()
            .map(|(c, col_bucket)| {
                let count = col_totals[c];
                CrossTabColumnTotal {
                    col_key: col_bucket.key.clone(),
                    count,
                    proportion: (joint_answered_count > 0)
                        .then_some(count as f64 / joint_answered_count as f64),
                }
            })
            .collect();

        Ok(CrossTabResult {
            sample_summary: CrossTabSampleSummary {
                complete_count,
                excluded_skipped_count,
                both_applicable_count,
                unanswered_either_count,
                joint_answered_count,
            },
            row_question: self.row_question.clone(),
            col_question: self.col_question.clone(),
            columns: col_buckets.to_vec(),
            rows,
            column_totals,
            chi_square,
            chi_square_note,
        })
    }
}

fn parse_axis(
    question: &Question,
    sub_id: Option<Uuid>,
    role: AxisRole,
) -> AppResult<(AxisSpec, CrossTabQuestionMeta)> {
    match &question.kind {
        QuestionKind::SingleChoice { options } => {
            if sub_id.is_some() {
                return Err(AppError::validation("非矩阵题不能指定子行 ID"));
            }
            Ok((
                AxisSpec::from_choices(options, false),
                CrossTabQuestionMeta {
                    question_id: question.id,
                    title: question.title.clone(),
                    kind: "single_choice",
                    multiple: false,
                },
            ))
        }
        QuestionKind::MultipleChoice { options, .. } => {
            if sub_id.is_some() {
                return Err(AppError::validation("非矩阵题不能指定子行 ID"));
            }
            Ok((
                AxisSpec::from_choices(options, true),
                CrossTabQuestionMeta {
                    question_id: question.id,
                    title: question.title.clone(),
                    kind: "multiple_choice",
                    multiple: true,
                },
            ))
        }
        QuestionKind::Rating { min, max, .. } => {
            if sub_id.is_some() {
                return Err(AppError::validation("非矩阵题不能指定子行 ID"));
            }
            let span = i64::from(*max) - i64::from(*min);
            if !(0..=MAX_RATING_CROSS_TAB_SPAN).contains(&span) {
                let message = match role {
                    AxisRole::Row => "分组行题的评分跨度不能超过 20",
                    AxisRole::Col => "统计列题的评分跨度不能超过 20",
                };
                return Err(AppError::validation(message));
            }
            let buckets = (*min..=*max)
                .map(|score| CrossTabColumn {
                    key: score.to_string(),
                    label: format!("{score} 分"),
                })
                .collect();
            Ok((
                AxisSpec::Rating {
                    buckets,
                    min: *min,
                    max: *max,
                },
                CrossTabQuestionMeta {
                    question_id: question.id,
                    title: question.title.clone(),
                    kind: "rating",
                    multiple: false,
                },
            ))
        }
        QuestionKind::MatrixSingle { rows, columns } => {
            let sub_id = sub_id.ok_or_else(|| {
                AppError::validation(match role {
                    AxisRole::Row => "分组行题为矩阵题时必须指定具体子行",
                    AxisRole::Col => "统计列题为矩阵题时必须指定具体子行",
                })
            })?;
            let sub_row = rows.iter().find(|row| row.id == sub_id).ok_or_else(|| {
                AppError::validation(match role {
                    AxisRole::Row => "指定的分组行题矩阵子行不存在",
                    AxisRole::Col => "指定的统计列题矩阵子行不存在",
                })
            })?;
            Ok((
                AxisSpec::from_matrix_row(sub_row, columns),
                CrossTabQuestionMeta {
                    question_id: question.id,
                    title: format!("{} · {}", question.title, sub_row.label),
                    kind: "matrix_single",
                    multiple: false,
                },
            ))
        }
        QuestionKind::Number { .. } => match role {
            AxisRole::Row => Err(AppError::validation(
                "分组行题仅支持单选题、多选题、矩阵量表子行或跨度不超过 20 的评分题",
            )),
            AxisRole::Col => {
                if sub_id.is_some() {
                    return Err(AppError::validation("非矩阵题不能指定子行 ID"));
                }
                Ok((
                    AxisSpec::NumericOnly,
                    CrossTabQuestionMeta {
                        question_id: question.id,
                        title: question.title.clone(),
                        kind: "number",
                        multiple: false,
                    },
                ))
            }
        },
        QuestionKind::Text { .. } | QuestionKind::Textarea { .. } => match role {
            AxisRole::Row => Err(AppError::validation(
                "分组行题仅支持单选题、多选题、矩阵量表子行或跨度不超过 20 的评分题",
            )),
            AxisRole::Col => Err(AppError::validation(
                "统计列题仅支持单选题、多选题、矩阵量表子行、跨度不超过 20 的评分题或数字题",
            )),
        },
    }
}

enum AxisObservation<'a> {
    Skipped,
    Unanswered,
    Answered(&'a Value),
}

/// 校验单题持久化三态与答案存在性的一致性：仅允许 `(Skipped, None)`、`(Unanswered, None)`、`(Answered, Some(_))`。
fn check_sample_axis<'a>(
    state: AnswerState,
    answer: Option<&'a Value>,
) -> AppResult<AxisObservation<'a>> {
    match (state, answer) {
        (AnswerState::Skipped, None) => Ok(AxisObservation::Skipped),
        (AnswerState::Unanswered, None) => Ok(AxisObservation::Unanswered),
        (AnswerState::Answered, Some(value)) => Ok(AxisObservation::Answered(value)),
        _ => Err(invalid_stored_answer()),
    }
}

/// 样本在单个交叉轴上的提取结果：区分正常命中与矩阵题当前子行未作答。
enum AxisExtract {
    Answered(Option<f64>),
    UnansweredSubRow,
}

/// 离散分类轴索引：把选项 UUID、矩阵量表列或评分分值映射到连续的桶下标 `0..buckets.len()`。
enum AxisSpec {
    Choice {
        buckets: Vec<CrossTabColumn>,
        index: HashMap<String, usize>,
        multiple: bool,
    },
    MatrixRow {
        row_key: String,
        buckets: Vec<CrossTabColumn>,
        index: HashMap<String, usize>,
        scores: Vec<i32>,
    },
    Rating {
        buckets: Vec<CrossTabColumn>,
        min: i32,
        max: i32,
    },
    NumericOnly,
}

impl AxisSpec {
    fn from_choices(options: &[Choice], multiple: bool) -> Self {
        let mut buckets = Vec::with_capacity(options.len());
        let mut index = HashMap::with_capacity(options.len());
        for (i, opt) in options.iter().enumerate() {
            let key = opt.id.to_string();
            index.insert(key.clone(), i);
            buckets.push(CrossTabColumn {
                key,
                label: opt.label.clone(),
            });
        }
        Self::Choice {
            buckets,
            index,
            multiple,
        }
    }

    fn from_matrix_row(sub_row: &MatrixRow, columns: &[MatrixColumn]) -> Self {
        let mut buckets = Vec::with_capacity(columns.len());
        let mut index = HashMap::with_capacity(columns.len());
        let mut scores = Vec::with_capacity(columns.len());
        for (i, col) in columns.iter().enumerate() {
            let key = col.id.to_string();
            index.insert(key.clone(), i);
            buckets.push(CrossTabColumn {
                key,
                label: col.label.clone(),
            });
            scores.push(col.score);
        }
        Self::MatrixRow {
            row_key: sub_row.id.to_string(),
            buckets,
            index,
            scores,
        }
    }

    fn buckets(&self) -> &[CrossTabColumn] {
        match self {
            Self::Choice { buckets, .. }
            | Self::MatrixRow { buckets, .. }
            | Self::Rating { buckets, .. } => buckets,
            Self::NumericOnly => &[],
        }
    }

    fn is_multiple(&self) -> bool {
        matches!(self, Self::Choice { multiple: true, .. })
    }

    fn is_numeric_capable(&self) -> bool {
        matches!(
            self,
            Self::MatrixRow { .. } | Self::Rating { .. } | Self::NumericOnly
        )
    }

    /// 提取样本在该轴上命中的离散桶下标与可选数值（数字/评分/矩阵量表列题同时返回数值）。
    fn extract(&self, value: &Value, indices_out: &mut Vec<usize>) -> AppResult<AxisExtract> {
        indices_out.clear();
        match self {
            Self::Choice {
                index,
                multiple: false,
                ..
            } => {
                let id = value.as_str().ok_or_else(invalid_stored_answer)?;
                let &bucket = index.get(id).ok_or_else(invalid_stored_answer)?;
                indices_out.push(bucket);
                Ok(AxisExtract::Answered(None))
            }
            Self::Choice {
                index,
                multiple: true,
                ..
            } => {
                let arr = value.as_array().ok_or_else(invalid_stored_answer)?;
                if arr.is_empty() {
                    return Err(invalid_stored_answer());
                }
                for item in arr {
                    let id = item.as_str().ok_or_else(invalid_stored_answer)?;
                    let &bucket = index.get(id).ok_or_else(invalid_stored_answer)?;
                    if indices_out.contains(&bucket) {
                        return Err(invalid_stored_answer());
                    }
                    indices_out.push(bucket);
                }
                Ok(AxisExtract::Answered(None))
            }
            Self::MatrixRow {
                row_key,
                index,
                scores,
                ..
            } => {
                let map = value.as_object().ok_or_else(invalid_stored_answer)?;
                let Some(selected) = map.get(row_key) else {
                    return Ok(AxisExtract::UnansweredSubRow);
                };
                let col_id = selected.as_str().ok_or_else(invalid_stored_answer)?;
                let &bucket = index.get(col_id).ok_or_else(invalid_stored_answer)?;
                indices_out.push(bucket);
                Ok(AxisExtract::Answered(Some(f64::from(scores[bucket]))))
            }
            Self::Rating { min, max, .. } => {
                let raw = value.as_f64().ok_or_else(invalid_stored_answer)?;
                if !raw.is_finite() || raw.fract() != 0.0 {
                    return Err(invalid_stored_answer());
                }
                let score = raw as i64;
                if score < i64::from(*min) || score > i64::from(*max) {
                    return Err(invalid_stored_answer());
                }
                indices_out.push((score - i64::from(*min)) as usize);
                Ok(AxisExtract::Answered(Some(raw)))
            }
            Self::NumericOnly => {
                let raw = value.as_f64().ok_or_else(invalid_stored_answer)?;
                if !raw.is_finite() {
                    return Err(invalid_stored_answer());
                }
                Ok(AxisExtract::Answered(Some(raw)))
            }
        }
    }
}

fn invalid_stored_answer() -> AppError {
    AppError::internal("已保存答案与发布题型不一致")
}

/// 计算单组有限浮点样本的均值、样本标准差（分母 `n - 1`）、中位数与最值。
///
/// 先排序并用 `f64::midpoint` 计算中位数；以已有中位样本为中心（偏差溢出时退回安全中心 `0`），
/// 按最大绝对偏差归一化后两遍计算均值与方差，避免大偏置与极端量级下的溢出/下溢和灾难性抵消。
/// 真实标准差超出 `f64` 可表示范围时以 `None` 表示不可用。
pub(crate) fn numeric_summary(values: &mut [f64]) -> CrossTabNumericSummary {
    let n = values.len();
    if n == 0 {
        return CrossTabNumericSummary {
            count: 0,
            mean: None,
            std_dev: None,
            median: None,
            min: None,
            max: None,
        };
    }
    values.sort_by(f64::total_cmp);
    let min = values[0];
    let max = values[n - 1];
    let median = if n % 2 == 1 {
        values[n / 2]
    } else {
        f64::midpoint(values[n / 2 - 1], values[n / 2])
    };

    let mut center = values[n / 2];
    if values.iter().any(|&value| !(value - center).is_finite()) {
        center = 0.0;
    }
    let scale = values
        .iter()
        .map(|&value| (value - center).abs())
        .fold(0.0_f64, f64::max);

    let (mean, std_dev) = if scale == 0.0 {
        (center, (n >= 2).then_some(0.0))
    } else {
        let mut deviation_sum = 0.0_f64;
        for &value in values.iter() {
            deviation_sum += (value - center) / scale;
        }
        let normalized_mean = deviation_sum / n as f64;
        let mean = center + normalized_mean * scale;
        let std_dev = if n >= 2 {
            let mut sum_squared_deviations = 0.0_f64;
            for &value in values.iter() {
                let deviation = (value - center) / scale - normalized_mean;
                sum_squared_deviations += deviation * deviation;
            }
            let normalized_std_dev = (sum_squared_deviations / (n - 1) as f64).max(0.0).sqrt();
            let std_dev = normalized_std_dev * scale;
            std_dev.is_finite().then_some(std_dev)
        } else {
            None
        };
        (mean, std_dev)
    };

    CrossTabNumericSummary {
        count: n as u64,
        mean: Some(mean),
        std_dev,
        median: Some(median),
        min: Some(min),
        max: Some(max),
    }
}

/// 基于互斥列联频次矩阵计算 Pearson 卡方检验、Cramér's V 与 Cochran 警告。
///
/// 自动剔除边缘合计为 0 的空行与空列；有效非零行列少于 2×2 时返回中文说明。
pub(crate) fn pearson_chi_square_from_counts(
    counts: &[Vec<u64>],
) -> Result<CrossTabChiSquare, String> {
    let num_rows = counts.len();
    let num_cols = counts.first().map_or(0, Vec::len);
    let mut row_totals = vec![0u64; num_rows];
    let mut col_totals = vec![0u64; num_cols];
    let mut total = 0u64;

    for (r, row) in counts.iter().enumerate() {
        for (c, &v) in row.iter().enumerate() {
            row_totals[r] += v;
            col_totals[c] += v;
            total += v;
        }
    }

    if total == 0 {
        return Err("当前筛选条件下无同时作答两题的有效样本，无法计算卡方检验".to_owned());
    }

    let eff_rows: Vec<usize> = (0..num_rows).filter(|&r| row_totals[r] > 0).collect();
    let eff_cols: Vec<usize> = (0..num_cols).filter(|&c| col_totals[c] > 0).collect();
    let r_eff = eff_rows.len();
    let c_eff = eff_cols.len();
    if r_eff < 2 || c_eff < 2 {
        return Err(format!(
            "有效非零行列不足（当前为 {r_eff}×{c_eff}），Pearson 卡方检验至少需要 2×2 的有效列联表"
        ));
    }

    let n = total as f64;
    let mut chi2 = 0.0_f64;
    let mut min_expected = f64::INFINITY;
    let mut low_expected_cells = 0usize;
    let total_eff_cells = r_eff * c_eff;

    for &r in &eff_rows {
        let rt = row_totals[r] as f64;
        for &c in &eff_cols {
            let expected = (rt * col_totals[c] as f64) / n;
            let diff = counts[r][c] as f64 - expected;
            chi2 += (diff * diff) / expected;
            if expected < min_expected {
                min_expected = expected;
            }
            if expected < 5.0 {
                low_expected_cells += 1;
            }
        }
    }

    let df = ((r_eff - 1) * (c_eff - 1)) as u64;
    let p_value = chi_square_p_value(chi2, df);
    let min_dim = (r_eff - 1).min(c_eff - 1) as f64;
    let cramers_v = Some((chi2 / (n * min_dim)).max(0.0).sqrt().min(1.0));
    let low_expected_ratio = low_expected_cells as f64 / total_eff_cells as f64;
    // 用整数不等式判断严格超过 20%（low / total > 1/5），避免 0.2 的浮点边界误差。
    let too_many_low = low_expected_cells * 5 > total_eff_cells;
    let has_below_one = min_expected < 1.0;

    let warning = match (has_below_one, too_many_low) {
        (true, true) => Some(
            "存在期望频数小于 1 的单元格，且超过 20% 的单元格期望频数小于 5，Pearson 卡方近似可能不可靠（建议合并稀疏分类或扩大样本量）"
                .to_owned(),
        ),
        (true, false) => Some(
            "存在期望频数小于 1 的单元格，Pearson 卡方近似可能不可靠（建议合并稀疏分类或扩大样本量）"
                .to_owned(),
        ),
        (false, true) => Some(
            "超过 20% 的单元格期望频数小于 5，Pearson 卡方近似可能不可靠（建议合并稀疏分类或扩大样本量）"
                .to_owned(),
        ),
        (false, false) => None,
    };

    Ok(CrossTabChiSquare {
        value: chi2,
        degrees_of_freedom: df,
        p_value,
        cramers_v,
        min_expected,
        low_expected_ratio,
        warning,
    })
}

/// 计算 Pearson 卡方分布上尾概率 `p = P(X >= chi_square) = Q(df / 2, chi_square / 2)`。
pub(crate) fn chi_square_p_value(chi_square: f64, degrees_of_freedom: u64) -> f64 {
    if degrees_of_freedom == 0 || !chi_square.is_finite() {
        return 0.0;
    }
    if chi_square <= 0.0 {
        return 1.0;
    }
    regularized_gamma_q(degrees_of_freedom as f64 * 0.5, chi_square * 0.5)
}

/// Lanczos 近似计算 `ln(Gamma(z))`（`g = 7`, `n = 9`，正实轴精度优于 `1e-14`）。
pub(crate) fn ln_gamma(z: f64) -> f64 {
    const COEFFS: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if z < 0.5 {
        std::f64::consts::PI.ln() - (std::f64::consts::PI * z).sin().ln() - ln_gamma(1.0 - z)
    } else {
        let z = z - 1.0;
        let mut x = COEFFS[0];
        for (i, &c) in COEFFS.iter().enumerate().skip(1) {
            x += c / (z + i as f64);
        }
        let t = z + 7.5;
        0.5 * (2.0 * std::f64::consts::PI).ln() + (z + 0.5) * t.ln() - t + x.ln()
    }
}

/// 正则化上不完全伽马函数 `Q(a, x) = Gamma(a, x) / Gamma(a)`（`a > 0, x >= 0`）。
///
/// - 当 `x < a + 1` 时，用幂级数求下不完全伽马 `P(a, x)` 再取 `1 - P(a, x)`；
/// - 当 `x >= a + 1` 时，用改进 Lentz 连分式直接求 `Q(a, x)`，避免 `1 - P` 尾端精度损失。
pub(crate) fn regularized_gamma_q(a: f64, x: f64) -> f64 {
    const MAX_ITER: usize = 1_000;
    const EPS: f64 = 1e-15;
    const FPMIN: f64 = 1e-300;

    if a <= 0.0 || !x.is_finite() {
        return 0.0;
    }
    if x <= 0.0 {
        return 1.0;
    }

    let log_prefactor = -x + a * x.ln() - ln_gamma(a);

    if x < a + 1.0 {
        // 幂级数计算 P(a, x)
        let mut ap = a;
        let mut term = 1.0 / a;
        let mut sum = term;
        for _ in 0..MAX_ITER {
            ap += 1.0;
            term *= x / ap;
            sum += term;
            if term.abs() < sum.abs() * EPS {
                break;
            }
        }
        let p = if log_prefactor < -745.0 {
            0.0
        } else {
            sum * log_prefactor.exp()
        };
        (1.0 - p).clamp(0.0, 1.0)
    } else {
        // 改进 Lentz 连分式直接计算 Q(a, x)
        let mut b = x + 1.0 - a;
        let mut c = 1.0 / FPMIN;
        let mut d = 1.0 / b;
        let mut h = d;
        for i in 1..=MAX_ITER {
            let an = -(i as f64) * (i as f64 - a);
            b += 2.0;
            d = an * d + b;
            if d.abs() < FPMIN {
                d = FPMIN;
            }
            c = b + an / c;
            if c.abs() < FPMIN {
                c = FPMIN;
            }
            d = 1.0 / d;
            let del = d * c;
            h *= del;
            if (del - 1.0).abs() < EPS {
                break;
            }
        }
        let q = if log_prefactor < -745.0 {
            0.0
        } else {
            log_prefactor.exp() * h
        };
        q.clamp(0.0, 1.0)
    }
}
