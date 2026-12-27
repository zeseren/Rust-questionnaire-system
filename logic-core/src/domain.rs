//! 问卷内容与答案的领域规则，不依赖 HTTP、数据库或当前登录用户。
//!
//! 草稿可以暂时没有标题、题目或完整配置，但始终受容量和身份唯一性限制。
//! 所有文字长度均按 Unicode 标量值（`chars()`）计数，而不是 UTF-8 字节数。
//! 所有题面和文本答案都拒绝 U+0000 空字符，避免文本无法持久化。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::flow::CompiledPlan;
pub use crate::flow::{
    AnswerState, EvaluatedResponse, FlowBranch, FlowDefinition, FlowEvaluator, FlowEvent, FlowNode,
    FlowOutcome, FlowSession, FlowSnapshot, StoredStates,
};
pub use crate::logic::{
    CompiledExpression, LogicError, LogicErrorCode, LogicValue, LogicValueType, compile_expression,
};
pub use crate::logic_document::{
    CompiledDocumentLogic, ComputedVariable, DocumentLogic, DocumentLogicValues, QuestionRule,
    RuleValues,
};
pub use crate::logic_text::{
    LogicTextBinding, LogicTextError, LogicTextInspection, format_logic_text, inspect_logic_text,
    parse_logic_text,
};

pub use crate::piping::{piping_can_be_empty, rewrite_piping_aliases};

/// 每份问卷最多允许的题目数。
pub const MAX_QUESTIONS: usize = 100;
/// 每道选择题最多允许的选项数。
pub const MAX_CHOICES: usize = 50;
/// 每道矩阵题最多允许的子问题行数。
pub const MAX_MATRIX_ROWS: usize = 20;
/// 每道矩阵题最多允许的量表等级列数。
pub const MAX_MATRIX_COLUMNS: usize = 10;
/// 矩阵量表列分值的绝对值上限（闭区间 -10_000..=10_000）。
pub const MAX_MATRIX_SCORE: i32 = 10_000;
/// 调查说明与收集目的最多允许的 Unicode 标量值数。
pub const MAX_TEXT_LENGTH: usize = 5000;
/// 草稿与发布版本的单行文本答案最多允许的 Unicode 标量值数。
pub const MAX_TEXT_ANSWER_LENGTH: usize = 200;
/// 草稿与发布版本的多行文本答案最多允许的 Unicode 标量值数。
pub const MAX_TEXTAREA_ANSWER_LENGTH: usize = 1000;
/// 单次提交请求体的字节上限（HTTP body limit）。
pub const MAX_SUBMISSION_BYTES: usize = 1024 * 1024;

/// 问卷标题的 Unicode 标量值上限。
const MAX_DOCUMENT_TITLE_LENGTH: usize = 200;
/// 单道题目标题的 Unicode 标量值上限。
const MAX_QUESTION_TITLE_LENGTH: usize = 500;
/// 单个选项显示文字的 Unicode 标量值上限。
const MAX_CHOICE_LABEL_LENGTH: usize = 500;
/// 矩阵子问题行标题的 Unicode 标量值上限。
const MAX_MATRIX_ROW_LABEL_LENGTH: usize = 500;
/// 矩阵量表列标题的 Unicode 标量值上限。
const MAX_MATRIX_COLUMN_LABEL_LENGTH: usize = 200;
/// 提交结束语与结束节点自定义文案的 Unicode 标量值上限。
pub(crate) const MAX_THANK_YOU_LENGTH: usize = 1000;
/// 评分端点说明的 Unicode 标量值上限。
const MAX_RATING_LABEL_LENGTH: usize = 100;

/// 草稿或发布版本中的完整问卷内容；数组顺序就是题目显示顺序。
#[derive(Clone, Debug, Default, PartialEq, Serialize, ToSchema)]
pub struct Document {
    /// 可选的版本化规则；未配置 `logic` 的文档序列化时不增加字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logic: Option<DocumentLogic>,
    /// 问卷标题，最多 200 个 Unicode 标量值；发布时不能为空白。
    pub title: String,
    /// 调查说明，最多 5000 个 Unicode 标量值。
    pub description: String,
    /// 收集目的，最多 5000 个 Unicode 标量值；发布时不能为空白。
    pub purpose: String,
    /// 提交后的结束语，最多 1000 个 Unicode 标量值。
    pub thank_you: String,
    /// 按显示顺序排列的题目，最多 100 题。
    pub questions: Vec<Question>,
}

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // 文档契约是对象；Serde 派生默认还会接受按字段顺序排列的顶层位置数组，
        // 这里显式只接受 map，避免数组被静默解读成文档字段。
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default)]
            logic: Option<DocumentLogic>,
            title: String,
            description: String,
            purpose: String,
            thank_you: String,
            questions: Vec<Question>,
        }

        struct DocumentVisitor;

        impl<'de> serde::de::Visitor<'de> for DocumentVisitor {
            type Value = Document;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("问卷文档 JSON 对象")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let wire = Wire::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(Document {
                    logic: wire.logic,
                    title: wire.title,
                    description: wire.description,
                    purpose: wire.purpose,
                    thank_you: wire.thank_you,
                    questions: wire.questions,
                })
            }
        }

        deserializer.deserialize_map(DocumentVisitor)
    }
}

/// 一道题目；修改内容或排序不能更改其 ID，复制时才生成新 ID。
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct Question {
    /// 在问卷内唯一且非空的稳定题目 ID。
    pub id: Uuid,
    /// 题目标题，最多 500 个 Unicode 标量值；发布时不能为空白。
    pub title: String,
    /// 题目补充说明（最多 1000 个 Unicode 标量值；为空时不输出到 JSON，保持既有文档逐字节兼容）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// 是否必须作答；空答案不会自动转换成零分或默认选项。
    pub required: bool,
    /// 题型配置在 JSON 中与 `id`、`title`、`description`、`required` 位于同一层。
    #[serde(flatten)]
    pub kind: QuestionKind,
}

impl<'de> Deserialize<'de> for Question {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // 公共字段按目标类型直接读取，剩余字段原样交给严格的题型枚举。
        // 不用 `Value::Object`：那会把每道题的选项数组先整体物化成 `serde_json::Value`，
        // 再二次反序列化为强类型，产生一次多余的全量堆分配。
        #[derive(Deserialize)]
        struct Wire {
            #[serde(deserialize_with = "crate::identity::deserialize")]
            id: Uuid,
            title: String,
            #[serde(default)]
            description: String,
            required: bool,
            // 题型枚举自带 `deny_unknown_fields`，拼错的配置项仍会被拒绝而不是丢弃；
            // 这里不能用 `deny_unknown_fields`，Serde 不允许它与 `flatten` 同时出现。
            #[serde(flatten)]
            kind: QuestionKind,
        }

        let wire = Wire::deserialize(deserializer)?;
        Ok(Self {
            id: wire.id,
            title: wire.title,
            description: wire.description,
            required: wire.required,
            kind: wire.kind,
        })
    }
}

/// 七种题型的配置；JSON 使用 `type` 字段和 `snake_case` 题型名区分。
/// 除 `type` 外只接受所选题型自己的配置项，未知字段直接拒绝。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuestionKind {
    /// 单选题，答案是一个合法选项的 UUID 字符串。
    SingleChoice {
        /// 按显示顺序排列的选项；发布时至少 2 个，最多 50 个。
        options: Vec<Choice>,
    },
    /// 多选题，答案是无重复的选项 UUID 数组，排列顺序不改变含义。
    MultipleChoice {
        /// 按显示顺序排列的选项；发布时至少 2 个，最多 50 个。
        options: Vec<Choice>,
        /// 作答时最少选择数；可选题完全不回答时不受此下限限制。
        min_choices: usize,
        /// 作答时最多选择数；发布时必须介于 1 和选项总数之间。
        max_choices: usize,
    },
    /// 单行文本题，不允许 Unicode 换行字符。
    Text {
        /// 最多允许的 Unicode 标量值数；须介于 1 和 200 之间。
        max_length: usize,
    },
    /// 多行文本题，允许换行。
    Textarea {
        /// 最多允许的 Unicode 标量值数；须介于 1 和 1000 之间。
        max_length: usize,
    },
    /// 数字题，只接受有限的 JSON 数字，不接受字符串、布尔值或非有限数值。
    Number {
        /// 为 true 时只接受数学意义上的整数，`1` 与 `1.0` 等价。
        integer: bool,
        /// 可选的闭区间下界，必须是有限数值。
        min: Option<f64>,
        /// 可选的闭区间上界，必须是有限数值。
        max: Option<f64>,
    },
    /// 评分题，答案必须是指定闭区间内的整数。
    Rating {
        /// 最低分，允许负数和零。
        min: i32,
        /// 最高分，发布时不得小于最低分。
        max: i32,
        /// 最低分说明，最多 100 个 Unicode 标量值，可以留空。
        min_label: String,
        /// 最高分说明，最多 100 个 Unicode 标量值，可以留空。
        max_label: String,
    },
    /// 矩阵单选 / 李克特量表题：答案是以 `row.id` 为键、`column.id` 为值的 JSON 对象。
    MatrixSingle {
        /// 按显示顺序排列的子问题行；发布时至少 1 行，最多 20 行。
        rows: Vec<MatrixRow>,
        /// 按显示顺序排列的量表等级列；发布时至少 2 列，最多 10 列。
        columns: Vec<MatrixColumn>,
    },
}

impl QuestionKind {
    /// 选择题的选项；非选择题返回 `None`。
    #[must_use]
    pub fn options(&self) -> Option<&[Choice]> {
        match self {
            Self::SingleChoice { options } | Self::MultipleChoice { options, .. } => Some(options),
            Self::Text { .. }
            | Self::Textarea { .. }
            | Self::Number { .. }
            | Self::Rating { .. }
            | Self::MatrixSingle { .. } => None,
        }
    }

    /// 选择题的可变选项；非选择题返回 `None`。
    pub fn options_mut(&mut self) -> Option<&mut Vec<Choice>> {
        match self {
            Self::SingleChoice { options } | Self::MultipleChoice { options, .. } => Some(options),
            Self::Text { .. }
            | Self::Textarea { .. }
            | Self::Number { .. }
            | Self::Rating { .. }
            | Self::MatrixSingle { .. } => None,
        }
    }
}

/// 选择题的一个选项；文字可以重复，身份 ID 不能重复。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    /// 在整份问卷中唯一且非空的稳定选项 ID。
    #[serde(deserialize_with = "crate::identity::deserialize")]
    pub id: Uuid,
    /// 显示文字，最多 500 个 Unicode 标量值；发布时不能为空白。
    pub label: String,
}

/// 矩阵题的一个子问题行；身份在整份问卷内全局唯一。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MatrixRow {
    /// 在整份问卷中唯一且非空的稳定子行 ID。
    #[serde(deserialize_with = "crate::identity::deserialize")]
    pub id: Uuid,
    /// 子问题题干，最多 500 个 Unicode 标量值；发布时不能为空白。
    pub label: String,
}

/// 矩阵题的一个量表列（含李克特整数分值）；身份在整份问卷内全局唯一。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MatrixColumn {
    /// 在整份问卷中唯一且非空的稳定量表列 ID。
    #[serde(deserialize_with = "crate::identity::deserialize")]
    pub id: Uuid,
    /// 列标题（如“非常同意”），最多 200 个 Unicode 标量值；发布时不能为空白。
    pub label: String,
    /// 李克特量表权重分值（闭区间 -10_000..=10_000），用于统计均值对比与 DSL 算分。
    pub score: i32,
}

/// 提交的单题答案；使用数组接收，避免 JSON 对象提前覆盖重复题目。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// 此答案所属的稳定题目 ID。
    #[serde(deserialize_with = "crate::identity::deserialize")]
    pub question_id: Uuid,
    /// 随题型而定的 JSON 值；`null` 表示未回答。
    pub value: Value,
}

/// 可定位到题目的校验错误；问卷整体错误的 `question_id` 为 `None`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema, thiserror::Error)]
#[error("{message}")]
pub struct ValidationError {
    /// 错误涉及的题目 ID，保留未知或重复提交的 ID 以便前端定位。
    pub question_id: Option<Uuid>,
    /// 可以展示给用户的中文错误说明，不包含答案正文。
    pub message: String,
}

impl ValidationError {
    fn new(question_id: Option<Uuid>, message: impl Into<String>) -> Self {
        Self {
            question_id,
            message: message.into(),
        }
    }
}

/// 单字段校验错误：草稿校验只保留文案与题目，编译预检还需要稳定错误码。
pub(crate) struct InputError {
    code: LogicErrorCode,
    pub(crate) question_id: Option<Uuid>,
    pub(crate) message: String,
}

impl InputError {
    fn new(code: LogicErrorCode, question_id: Option<Uuid>, message: impl Into<String>) -> Self {
        Self {
            code,
            question_id,
            message: message.into(),
        }
    }

    /// 仅在失败分支补齐字段路径，成功校验不分配路径字符串。
    fn at(self, path: impl Into<String>) -> LocatedInputError {
        LocatedInputError {
            code: self.code,
            path: path.into(),
            question_id: self.question_id,
            message: self.message,
        }
    }
}

/// 带字段路径的输入错误：同一份校验实现可无损映射为草稿或编译诊断。
struct LocatedInputError {
    code: LogicErrorCode,
    path: String,
    question_id: Option<Uuid>,
    message: String,
}

impl LocatedInputError {
    fn into_validation(self) -> ValidationError {
        ValidationError::new(self.question_id, self.message)
    }

    fn into_logic_error(self) -> LogicError {
        crate::logic::error(self.code, &self.path, self.question_id).with_message(self.message)
    }
}

impl Document {
    /// 校验草稿的容量、字段长度、稳定 ID 和数值有限性。
    ///
    /// 允许空问卷、空白标题、暂缺选项及暂时矛盾的配置范围；规则与流程可以
    /// 处于未写完的中间状态，发布或提交时才要求编译通过。
    /// 此函数不修改内容，也不会自动生成或修复重复 ID。
    ///
    /// # Errors
    /// 超过容量、文本含空字符、出现空或重复 ID、数值边界非有限时返回可定位的错误。
    pub fn validate_draft(&self) -> Result<(), ValidationError> {
        self.validate_draft_fields()
    }

    /// 草稿字段校验通过后编译规则与动态插值模板，供发布校验与发布态文档使用。
    fn validate_compiled(
        &self,
    ) -> Result<(Option<CompiledDocumentLogic>, crate::piping::CompiledPiping), ValidationError>
    {
        self.validate_draft_fields()?;
        self.compile_logic_and_piping()
            .map_err(|error| ValidationError::new(error.question_id, error.to_string()))
    }

    pub(crate) fn validate_draft_fields(&self) -> Result<(), ValidationError> {
        self.check_draft_inputs()
            .map_err(LocatedInputError::into_validation)
    }

    /// 草稿字段校验的唯一实现：错误同时保留编译诊断所需的错误码与字段路径。
    fn check_draft_inputs(&self) -> Result<(), LocatedInputError> {
        check_input_length(&self.title, MAX_DOCUMENT_TITLE_LENGTH, None, "问卷标题")
            .map_err(|error| error.at("$.title"))?;
        check_input_length(&self.description, MAX_TEXT_LENGTH, None, "调查说明")
            .map_err(|error| error.at("$.description"))?;
        check_input_length(&self.purpose, MAX_TEXT_LENGTH, None, "收集目的")
            .map_err(|error| error.at("$.purpose"))?;
        check_input_length(&self.thank_you, MAX_THANK_YOU_LENGTH, None, "结束语")
            .map_err(|error| error.at("$.thank_you"))?;
        if let Some(flow) = self.logic.as_ref().and_then(|logic| logic.flow.as_ref()) {
            for (index, node) in flow.nodes.iter().enumerate() {
                if let FlowNode::End {
                    message: Some(text),
                    ..
                } = node
                {
                    check_input_length(text, MAX_THANK_YOU_LENGTH, None, "结束节点文案").map_err(
                        |error| error.at(format!("$.logic.flow.nodes[{index}].message")),
                    )?;
                }
            }
        }
        if self.questions.len() > MAX_QUESTIONS {
            return Err(InputError::new(
                LogicErrorCode::LimitExceeded,
                None,
                format!("每份问卷最多允许 {MAX_QUESTIONS} 道题目"),
            )
            .at("$.questions"));
        }

        // 整卷身份总数（题目 + 选项 + 矩阵行 + 矩阵列）可一次性算出，避免校验期间反复扩容。
        let identity_capacity: usize = self
            .questions
            .iter()
            .map(|question| match &question.kind {
                QuestionKind::SingleChoice { options }
                | QuestionKind::MultipleChoice { options, .. } => 1 + options.len(),
                QuestionKind::MatrixSingle { rows, columns } => 1 + rows.len() + columns.len(),
                _ => 1,
            })
            .sum();
        let mut identities = HashSet::with_capacity(identity_capacity);
        for (question_index, question) in self.questions.iter().enumerate() {
            let id = Some(question.id);
            if question.id.is_nil() || !identities.insert(question.id) {
                return Err(InputError::new(
                    LogicErrorCode::InvalidReference,
                    id,
                    "题目 ID 不能为空或重复",
                )
                .at("$.questions"));
            }
            check_input_length(&question.title, MAX_QUESTION_TITLE_LENGTH, id, "题目标题")
                .map_err(|error| error.at(format!("$.questions[{question_index}].title")))?;
            check_input_length(&question.description, MAX_THANK_YOU_LENGTH, id, "题目说明")
                .map_err(|error| error.at(format!("$.questions[{question_index}].description")))?;
            if let Some(options) = question.kind.options() {
                if options.len() > MAX_CHOICES {
                    return Err(InputError::new(
                        LogicErrorCode::LimitExceeded,
                        id,
                        format!("每道选择题最多允许 {MAX_CHOICES} 个选项"),
                    )
                    .at("$.questions"));
                }
                for (option_index, option) in options.iter().enumerate() {
                    if option.id.is_nil() || !identities.insert(option.id) {
                        return Err(InputError::new(
                            LogicErrorCode::InvalidReference,
                            id,
                            "选项 ID 不能为空或在问卷中重复",
                        )
                        .at("$.questions"));
                    }
                    check_input_length(&option.label, MAX_CHOICE_LABEL_LENGTH, id, "选项文字")
                        .map_err(|error| {
                            error.at(format!(
                                "$.questions[{question_index}].options[{option_index}].label"
                            ))
                        })?;
                }
            }
            match &question.kind {
                QuestionKind::MultipleChoice {
                    min_choices,
                    max_choices,
                    ..
                } => {
                    if *min_choices > MAX_CHOICES {
                        return Err(InputError::new(
                            LogicErrorCode::LimitExceeded,
                            id,
                            format!("选择数量配置不能超过 {MAX_CHOICES}"),
                        )
                        .at(format!("$.questions[{question_index}].min_choices")));
                    }
                    if *max_choices > MAX_CHOICES {
                        return Err(InputError::new(
                            LogicErrorCode::LimitExceeded,
                            id,
                            format!("选择数量配置不能超过 {MAX_CHOICES}"),
                        )
                        .at(format!("$.questions[{question_index}].max_choices")));
                    }
                }
                QuestionKind::Text { max_length } => {
                    if *max_length > MAX_TEXT_ANSWER_LENGTH {
                        return Err(InputError::new(
                            LogicErrorCode::LimitExceeded,
                            id,
                            format!("单行文本长度配置不能超过 {MAX_TEXT_ANSWER_LENGTH}"),
                        )
                        .at(format!("$.questions[{question_index}].max_length")));
                    }
                }
                QuestionKind::Textarea { max_length } => {
                    if *max_length > MAX_TEXTAREA_ANSWER_LENGTH {
                        return Err(InputError::new(
                            LogicErrorCode::LimitExceeded,
                            id,
                            format!("多行文本长度配置不能超过 {MAX_TEXTAREA_ANSWER_LENGTH}"),
                        )
                        .at(format!("$.questions[{question_index}].max_length")));
                    }
                }
                QuestionKind::Number { min, max, .. } => {
                    if min.is_some_and(|value| !value.is_finite()) {
                        return Err(InputError::new(
                            LogicErrorCode::InvalidSyntax,
                            id,
                            "数值上下界必须是有限数值",
                        )
                        .at(format!("$.questions[{question_index}].min")));
                    }
                    if max.is_some_and(|value| !value.is_finite()) {
                        return Err(InputError::new(
                            LogicErrorCode::InvalidSyntax,
                            id,
                            "数值上下界必须是有限数值",
                        )
                        .at(format!("$.questions[{question_index}].max")));
                    }
                }
                QuestionKind::Rating {
                    min_label,
                    max_label,
                    ..
                } => {
                    check_input_length(min_label, MAX_RATING_LABEL_LENGTH, id, "最低分说明")
                        .map_err(|error| {
                            error.at(format!("$.questions[{question_index}].min_label"))
                        })?;
                    check_input_length(max_label, MAX_RATING_LABEL_LENGTH, id, "最高分说明")
                        .map_err(|error| {
                            error.at(format!("$.questions[{question_index}].max_label"))
                        })?;
                }
                QuestionKind::MatrixSingle { rows, columns } => {
                    if rows.len() > MAX_MATRIX_ROWS {
                        return Err(InputError::new(
                            LogicErrorCode::LimitExceeded,
                            id,
                            format!("每道矩阵题最多允许 {MAX_MATRIX_ROWS} 个子行"),
                        )
                        .at(format!("$.questions[{question_index}].rows")));
                    }
                    if columns.len() > MAX_MATRIX_COLUMNS {
                        return Err(InputError::new(
                            LogicErrorCode::LimitExceeded,
                            id,
                            format!("每道矩阵题最多允许 {MAX_MATRIX_COLUMNS} 个量表列"),
                        )
                        .at(format!("$.questions[{question_index}].columns")));
                    }
                    for (row_index, row) in rows.iter().enumerate() {
                        if row.id.is_nil() || !identities.insert(row.id) {
                            return Err(InputError::new(
                                LogicErrorCode::InvalidReference,
                                id,
                                "矩阵子行 ID 不能为空或在问卷中重复",
                            )
                            .at(format!(
                                "$.questions[{question_index}].rows[{row_index}].id"
                            )));
                        }
                        check_input_length(
                            &row.label,
                            MAX_MATRIX_ROW_LABEL_LENGTH,
                            id,
                            "矩阵子行标题",
                        )
                        .map_err(|error| {
                            error.at(format!(
                                "$.questions[{question_index}].rows[{row_index}].label"
                            ))
                        })?;
                    }
                    for (column_index, column) in columns.iter().enumerate() {
                        if column.id.is_nil() || !identities.insert(column.id) {
                            return Err(InputError::new(
                                LogicErrorCode::InvalidReference,
                                id,
                                "矩阵列 ID 不能为空或在问卷中重复",
                            )
                            .at(format!(
                                "$.questions[{question_index}].columns[{column_index}].id"
                            )));
                        }
                        check_input_length(
                            &column.label,
                            MAX_MATRIX_COLUMN_LABEL_LENGTH,
                            id,
                            "矩阵列标题",
                        )
                        .map_err(|error| {
                            error.at(format!(
                                "$.questions[{question_index}].columns[{column_index}].label"
                            ))
                        })?;
                        if !(-MAX_MATRIX_SCORE..=MAX_MATRIX_SCORE).contains(&column.score) {
                            return Err(InputError::new(
                                LogicErrorCode::LimitExceeded,
                                id,
                                format!(
                                    "矩阵列分值必须在 -{MAX_MATRIX_SCORE} 到 {MAX_MATRIX_SCORE} 之间"
                                ),
                            )
                            .at(format!(
                                "$.questions[{question_index}].columns[{column_index}].score"
                            )));
                        }
                    }
                }
                QuestionKind::SingleChoice { .. } => {}
            }
        }
        Ok(())
    }

    /// 编译文档规则与动态文本插值；未配置 `logic` 的文档仍会校验题面与结束语插值模板并返回 `None`。
    ///
    /// # Errors
    /// 规则类型、引用、容量、依赖关系或动态插值模板不合法时返回定位信息。
    pub fn compile_logic(&self) -> Result<Option<CompiledDocumentLogic>, LogicError> {
        // 复用草稿的容量与字段校验，避免无规则普通问卷绕过长度/题量上限；
        // 通过后再编译规则、流程与模板，保留原有规则与插值的精确诊断。
        self.check_draft_inputs()
            .map_err(LocatedInputError::into_logic_error)?;
        self.compile_logic_and_piping().map(|(logic, _)| logic)
    }

    pub(crate) fn compile_logic_and_piping(
        &self,
    ) -> Result<(Option<CompiledDocumentLogic>, crate::piping::CompiledPiping), LogicError> {
        match &self.logic {
            Some(logic) => logic
                .compile_with_thank_you(&self.questions, Some(&self.thank_you))
                .map(|compiled| (Some(compiled), crate::piping::CompiledPiping::default())),
            None => crate::piping::compile_plain_document(&self.questions, &self.thank_you)
                .map(|piping| (None, piping)),
        }
    }

    /// 在草稿基本校验之上检查问卷是否已完整到可以发布。
    ///
    /// 要求标题、收集目的、题目和选项文字完整，并检查六种题型的配置。
    /// 选项文字和题目标题可以相同，它们通过稳定 ID 区分。
    ///
    /// # Errors
    /// 草稿不合法、内容未补全、范围矛盾或题型没有合法答案时返回错误。
    pub fn validate_publish(&self) -> Result<(), ValidationError> {
        self.validate_publish_compiled().map(|_| ())
    }

    fn validate_publish_compiled(
        &self,
    ) -> Result<(Option<CompiledDocumentLogic>, crate::piping::CompiledPiping), ValidationError>
    {
        let compiled = self.validate_compiled()?;
        if self.title.trim().is_empty() {
            return Err(ValidationError::new(None, "发布前请填写问卷标题"));
        }
        if self.purpose.trim().is_empty() {
            return Err(ValidationError::new(None, "发布前请说明数据收集目的"));
        }
        if self.questions.is_empty() {
            return Err(ValidationError::new(None, "发布前至少需要一道题目"));
        }

        for question in &self.questions {
            let id = Some(question.id);
            if question.title.trim().is_empty() {
                return Err(ValidationError::new(id, "发布前请填写题目标题"));
            }
            if let Some(options) = question.kind.options() {
                if options.len() < 2 {
                    return Err(ValidationError::new(id, "选择题至少需要两个选项"));
                }
                if options.iter().any(|option| option.label.trim().is_empty()) {
                    return Err(ValidationError::new(id, "发布前请填写所有选项文字"));
                }
                if let QuestionKind::MultipleChoice {
                    min_choices,
                    max_choices,
                    ..
                } = &question.kind
                    && (*max_choices == 0
                        || min_choices > max_choices
                        || *max_choices > options.len())
                {
                    return Err(ValidationError::new(
                        id,
                        "选择数量上下界必须有序，且最大值介于 1 和选项总数之间",
                    ));
                }
            }
            match &question.kind {
                QuestionKind::SingleChoice { .. } | QuestionKind::MultipleChoice { .. } => {}
                QuestionKind::Text { max_length } | QuestionKind::Textarea { max_length } => {
                    if *max_length == 0 {
                        return Err(ValidationError::new(id, "文本最大长度至少为 1"));
                    }
                }
                QuestionKind::Number { integer, min, max } => {
                    if let (Some(min), Some(max)) = (min, max)
                        && (min > max || (*integer && min.ceil() > max.floor()))
                    {
                        return Err(ValidationError::new(
                            id,
                            "数值上下界矛盾或区间内没有合法整数",
                        ));
                    }
                }
                QuestionKind::Rating { min, max, .. } => {
                    if min > max {
                        return Err(ValidationError::new(id, "最高分不能小于最低分"));
                    }
                }
                QuestionKind::MatrixSingle { rows, columns } => {
                    if rows.is_empty() {
                        return Err(ValidationError::new(id, "矩阵题至少需要一个子行"));
                    }
                    if columns.len() < 2 {
                        return Err(ValidationError::new(id, "矩阵题至少需要两个量表列"));
                    }
                    if rows.iter().any(|row| row.label.trim().is_empty()) {
                        return Err(ValidationError::new(id, "发布前请填写所有矩阵子行标题"));
                    }
                    if columns.iter().any(|column| column.label.trim().is_empty()) {
                        return Err(ValidationError::new(id, "发布前请填写所有矩阵列标题"));
                    }
                }
            }
        }
        Ok(compiled)
    }

    /// 为复制出的问卷重新生成所有题目、选项、矩阵子行与量表列的 UUIDv7，并按映射重写规则引用。
    ///
    /// 除身份外，内容、规则和显示顺序均保持不变；普通保存和排序不要调用。
    pub fn renew_ids(&mut self) {
        let mut question_ids = BTreeMap::new();
        let mut option_ids = BTreeMap::new();
        let mut row_ids = BTreeMap::new();
        for question in &mut self.questions {
            let new_id = Uuid::now_v7();
            question_ids.insert(question.id, new_id);
            question.id = new_id;
            match &mut question.kind {
                QuestionKind::SingleChoice { options }
                | QuestionKind::MultipleChoice { options, .. } => {
                    for option in options {
                        let new_id = Uuid::now_v7();
                        option_ids.insert(option.id, new_id);
                        option.id = new_id;
                    }
                }
                QuestionKind::MatrixSingle { rows, columns } => {
                    for row in rows {
                        let new_id = Uuid::now_v7();
                        row_ids.insert(row.id, new_id);
                        row.id = new_id;
                    }
                    for column in columns {
                        let new_id = Uuid::now_v7();
                        option_ids.insert(column.id, new_id);
                        column.id = new_id;
                    }
                }
                _ => {}
            }
        }
        if let Some(logic) = &mut self.logic {
            logic.renew_references(&question_ids, &option_ids, &row_ids);
        }
    }

    /// 校验答案并生成可以稳定序列化、用于存储和幂等比较的规范化结果。
    ///
    /// 只校验答案与题目规则、流程路径的相容性；标题和说明等发布态文案已由
    /// 发布流程保证，不在每次提交时重复扫描。答案长度按版本内每题保存的
    /// `max_length` 检查。题目按 UUID 排序，多选按选项 UUID 排序，
    /// 数字统一为有限 `f64` JSON 数字，`1` 与 `1.0`、正零与负零分别等价。
    /// `null`、空白文本、空多选视为缺失；可选题不存储缺失项，必填题拒绝缺失。
    /// 非空白文本保留原文，不修剪、不截断。
    ///
    /// # Errors
    /// 文档结构不合法，或答案存在未知/重复题目、重复/非法选项、类型和范围错误、
    /// 超长文本、空字符、单行换行、缺失必填项时，返回包含相关题目 ID 的错误。
    pub fn validate_answers(
        &self,
        answers: Vec<Answer>,
    ) -> Result<BTreeMap<Uuid, Value>, ValidationError> {
        // 提交先校验草稿结构与容量，再复用规则的编译结果与同一段流程求值；
        // 发布态文案校验只发生在发布时。
        self.validate_draft_fields()?;
        let (logic, piping) = self
            .compile_logic_and_piping()
            .map_err(|error| ValidationError::new(error.question_id, error.to_string()))?;
        CompiledPlan::from_compiled(self, logic, piping)
            .validate_answers_only(self, answers)
            .map_err(|error| ValidationError::new(error.question_id, error.to_string()))
    }

    /// 执行完整发布校验并一次性编译规则、流程与题目索引。
    ///
    /// # Errors
    /// 草稿不合法、内容未补全、范围矛盾或题型没有合法答案时返回错误。
    pub fn prepare_publish(self) -> Result<PreparedDocument, ValidationError> {
        PreparedDocument::publish(self)
    }
}

/// 已完成草稿字段校验、规则编译、流程构建与题目索引的不可变发布态文档。
///
/// 编译计划只构建一次：提交校验与报告重建都复用同一份规则与流程，
/// 不再为每次请求重新编译 DSL。
#[derive(Debug)]
pub struct PreparedDocument {
    document: Arc<Document>,
    plan: CompiledPlan,
}

impl PreparedDocument {
    /// 校验草稿字段并一次性编译规则、流程与题目索引。
    ///
    /// # Errors
    /// 草稿字段、规则或流程不合法时返回可定位的校验错误。
    pub fn new(document: Document) -> Result<Self, ValidationError> {
        let (logic, piping) = document.validate_compiled()?;
        Ok(Self::from_compiled(document, logic, piping))
    }

    /// 执行完整发布校验并一次性编译规则、流程与题目索引。
    ///
    /// # Errors
    /// 草稿不合法、内容未补全、范围矛盾或题型没有合法答案时返回错误。
    pub fn publish(document: Document) -> Result<Self, ValidationError> {
        let (logic, piping) = document.validate_publish_compiled()?;
        Ok(Self::from_compiled(document, logic, piping))
    }

    fn from_compiled(
        document: Document,
        logic: Option<CompiledDocumentLogic>,
        piping: crate::piping::CompiledPiping,
    ) -> Self {
        let plan = CompiledPlan::from_compiled(&document, logic, piping);
        Self {
            document: Arc::new(document),
            plan,
        }
    }

    /// 借用底层文档。
    #[must_use]
    #[inline]
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// 克隆底层文档的共享句柄，不复制题面内容。
    #[must_use]
    #[inline]
    pub fn document_arc(&self) -> Arc<Document> {
        Arc::clone(&self.document)
    }

    /// 消费并返回底层文档；共享句柄已被其他调用方持有时才复制一次。
    #[must_use]
    #[inline]
    pub fn into_document(self) -> Document {
        Arc::unwrap_or_clone(self.document)
    }

    /// 复用已编译计划校验提交答案（不分配 `question_states` 与 `path`）。
    ///
    /// # Errors
    /// 答案存在未知/重复题目、不适用答案、类型或范围错误、缺失必填项时，
    /// 返回包含相关题目 ID 的校验错误。
    pub fn validate_answers(
        &self,
        answers: Vec<Answer>,
    ) -> Result<BTreeMap<Uuid, Value>, ValidationError> {
        self.plan
            .validate_answers_only(&self.document, answers)
            .map_err(|error| ValidationError::new(error.question_id, error.to_string()))
    }

    /// 从已存储答案重算规范化答案与题目适用性，跳过路径分配。
    ///
    /// # Errors
    /// 已存答案存在未知/重复题目、不适用答案、类型或范围错误、缺失必填项，
    /// 或路径未到达结束节点时返回领域错误；筛选结束不再是错误。
    pub fn evaluate_stored_states(
        &self,
        answers: &BTreeMap<Uuid, Value>,
    ) -> Result<StoredStates, LogicError> {
        self.plan.evaluate_stored_states(&self.document, answers)
    }

    /// 校验并重建一次提交：一次返回规范化答案、三态与终点结果。
    ///
    /// # Errors
    /// 未知/重复题目、不适用答案、类型或范围错误、缺失必填项，
    /// 或路径未到达任何结束节点时返回可定位的校验错误。
    pub fn evaluate_submission(
        &self,
        answers: Vec<Answer>,
    ) -> Result<EvaluatedResponse, ValidationError> {
        self.plan
            .evaluate_answers(&self.document, answers)
            .map_err(|error| ValidationError::new(error.question_id, error.to_string()))
    }
}

impl Question {
    pub(crate) fn normalize_answer(
        &self,
        value: Option<&Value>,
    ) -> Result<Option<Value>, ValidationError> {
        let id = Some(self.id);
        let Some(value) = value.filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        match &self.kind {
            QuestionKind::SingleChoice { options } => {
                let option_id = parse_option_id(value, self.id)?;
                if !options.iter().any(|option| option.id == option_id) {
                    return Err(ValidationError::new(id, "选项不属于此版本的当前题目"));
                }
                Ok(Some(Value::String(option_id.to_string())))
            }
            QuestionKind::MultipleChoice {
                options,
                min_choices,
                max_choices,
            } => self.normalize_multiple_choice(options, *min_choices, *max_choices, value),
            QuestionKind::Text { max_length } | QuestionKind::Textarea { max_length } => {
                let Value::String(text) = value else {
                    return Err(ValidationError::new(id, "文本答案必须是字符串"));
                };
                // 单遍同时完成长度、空字符、单行换行与全空白判断；
                // 错误优先级保持与原实现一致：长度 → 空字符 → 换行 → 空白视为缺失。
                let single_line = matches!(&self.kind, QuestionKind::Text { .. });
                let mut has_newline = false;
                let mut has_content = false;
                for (index, character) in text.chars().enumerate() {
                    if index == *max_length {
                        return Err(ValidationError::new(
                            id,
                            format!("文本答案最多允许 {max_length} 个 Unicode 字符"),
                        ));
                    }
                    if character == '\0' {
                        return Err(ValidationError::new(id, "文本答案不能包含 U+0000 空字符"));
                    }
                    if single_line
                        && matches!(
                            character,
                            '\n' | '\r'
                                | '\u{000b}'
                                | '\u{000c}'
                                | '\u{0085}'
                                | '\u{2028}'
                                | '\u{2029}'
                        )
                    {
                        has_newline = true;
                    }
                    if !has_content && !character.is_whitespace() {
                        has_content = true;
                    }
                }
                if has_newline {
                    return Err(ValidationError::new(id, "单行文本不能包含换行字符"));
                }
                if has_content {
                    Ok(Some(Value::String(text.clone())))
                } else {
                    Ok(None)
                }
            }
            QuestionKind::Number { integer, min, max } => {
                let number = finite_number(value, self.id)?;
                if *integer && number.fract() != 0.0 {
                    return Err(ValidationError::new(id, "此题只接受整数"));
                }
                if min.is_some_and(|min| number < min) || max.is_some_and(|max| number > max) {
                    // 单边限制只说明实际存在的一侧，避免暗示不存在的边界。
                    let message = match (min, max) {
                        (Some(min), Some(max)) => format!("数值必须在 {min} 到 {max} 之间"),
                        (Some(min), None) => format!("数值不能小于 {min}"),
                        (None, Some(max)) => format!("数值不能大于 {max}"),
                        (None, None) => unreachable!("没有上下界时不可能越界"),
                    };
                    return Err(ValidationError::new(id, message));
                }
                Ok(Some(canonical_number(number)))
            }
            QuestionKind::Rating { min, max, .. } => {
                let number = finite_number(value, self.id)?;
                if number.fract() != 0.0 || number < f64::from(*min) || number > f64::from(*max) {
                    return Err(ValidationError::new(
                        id,
                        format!("评分必须是 {min} 到 {max} 之间的整数"),
                    ));
                }
                Ok(Some(canonical_number(number)))
            }
            QuestionKind::MatrixSingle { rows, columns } => {
                self.normalize_matrix_single(rows, columns, value)
            }
        }
    }

    /// 校验矩阵单选答案的行与列归属，全空归一为 `None`，非空按子行身份排序返回。
    fn normalize_matrix_single(
        &self,
        rows: &[MatrixRow],
        columns: &[MatrixColumn],
        value: &Value,
    ) -> Result<Option<Value>, ValidationError> {
        let id = Some(self.id);
        let Value::Object(entries) = value else {
            return Err(ValidationError::new(id, "矩阵答案必须是 JSON 对象"));
        };
        if entries.is_empty() {
            return Ok(None);
        }
        let mut seen_rows = BTreeSet::new();
        let mut selected = BTreeMap::new();
        for (raw_row, raw_col) in entries {
            let row_id = crate::identity::parse(raw_row)
                .ok_or_else(|| ValidationError::new(id, "矩阵子行 ID 必须是合法的 UUID 字符串"))?;
            if !rows.iter().any(|row| row.id == row_id) {
                return Err(ValidationError::new(id, "矩阵子行不属于此版本的当前题目"));
            }
            if !seen_rows.insert(row_id) {
                return Err(ValidationError::new(id, "矩阵答案不能包含重复子行"));
            }
            if raw_col.is_null() {
                continue;
            }
            let column_id = parse_option_id(raw_col, self.id)?;
            if !columns.iter().any(|column| column.id == column_id) {
                return Err(ValidationError::new(id, "选项不属于此版本的当前题目"));
            }
            selected.insert(row_id, column_id);
        }
        if selected.is_empty() {
            return Ok(None);
        }
        let mut normalized = serde_json::Map::with_capacity(selected.len());
        for (row_id, column_id) in selected {
            normalized.insert(row_id.to_string(), Value::String(column_id.to_string()));
        }
        Ok(Some(Value::Object(normalized)))
    }

    /// 校验多选答案的数量、归属与重复，并按选项身份排序返回。
    fn normalize_multiple_choice(
        &self,
        options: &[Choice],
        min_choices: usize,
        max_choices: usize,
        value: &Value,
    ) -> Result<Option<Value>, ValidationError> {
        let id = Some(self.id);
        let Value::Array(values) = value else {
            return Err(ValidationError::new(id, "多选答案必须是选项 ID 数组"));
        };
        if values.is_empty() {
            return Ok(None);
        }
        if values.len() < min_choices || values.len() > max_choices {
            return Err(ValidationError::new(
                id,
                format!("请选择 {min_choices} 到 {max_choices} 个选项"),
            ));
        }
        let mut selected = BTreeSet::new();
        for value in values {
            let option_id = parse_option_id(value, self.id)?;
            if !options.iter().any(|option| option.id == option_id) {
                return Err(ValidationError::new(id, "选项不属于此版本的当前题目"));
            }
            if !selected.insert(option_id) {
                return Err(ValidationError::new(id, "多选答案不能包含重复选项"));
            }
        }
        Ok(Some(Value::Array(
            selected
                .into_iter()
                .map(|option_id| Value::String(option_id.to_string()))
                .collect(),
        )))
    }
}

pub(crate) fn check_input_length(
    text: &str,
    maximum: usize,
    question_id: Option<Uuid>,
    name: &str,
) -> Result<(), InputError> {
    // 同一遍检查字符数和空字符，越界即返回，不扫描超长输入的剩余内容。
    for (index, character) in text.chars().enumerate() {
        if index == maximum {
            return Err(InputError::new(
                LogicErrorCode::LimitExceeded,
                question_id,
                format!("{name}最多允许 {maximum} 个 Unicode 字符"),
            ));
        }
        if character == '\0' {
            return Err(InputError::new(
                LogicErrorCode::InvalidSyntax,
                question_id,
                format!("{name}不能包含 U+0000 空字符"),
            ));
        }
    }
    Ok(())
}

fn parse_option_id(value: &Value, question_id: Uuid) -> Result<Uuid, ValidationError> {
    value
        .as_str()
        .and_then(crate::identity::parse)
        .ok_or_else(|| ValidationError::new(Some(question_id), "选项 ID 必须是合法的 UUID 字符串"))
}

pub(crate) fn finite_number(value: &Value, question_id: Uuid) -> Result<f64, ValidationError> {
    value
        .as_f64()
        .filter(|number| number.is_finite())
        .ok_or_else(|| {
            ValidationError::new(
                Some(question_id),
                "答案必须是有限的 JSON 数字（例如 3 或 -1.5）",
            )
        })
}

/// 统一正零与负零；IEEE 754 保留负零的符号，但问卷中的两者是相同答案。
pub(crate) fn canonical_zero(number: f64) -> f64 {
    if number == 0.0 { 0.0 } else { number }
}

pub(crate) fn canonical_number(number: f64) -> Value {
    Value::Number(
        Number::from_f64(canonical_zero(number)).expect("BUG: 有限 f64 必然可转换为 JSON Number"),
    )
}
