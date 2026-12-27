//! 表达式必须先通过类型与引用检查；求值不访问外部状态，也不把错误当作缺失值。

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domain::{
    MAX_CHOICES, MAX_MATRIX_COLUMNS, MAX_MATRIX_ROWS, MAX_MATRIX_SCORE, MAX_QUESTIONS,
    MAX_TEXT_LENGTH, Question, QuestionKind, canonical_zero, finite_number,
};

const MAX_NODES: usize = 256;
const MAX_DEPTH: usize = 16;
/// 数字字面量原文的字节上限，与共享规则包的预算一致。
const MAX_NUMBER_LITERAL_BYTES: usize = 64;
/// 正则原文的字符上限，避免单条规则消耗过多编译资源。
const MAX_PATTERN_CHARS: usize = 256;
/// 预编译正则的堆内存上限；超限按非法正则处理。
const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// 两端共享的稳定错误分类；文案不参与分支判断。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogicErrorCode {
    /// JSON 结构或字段不符合契约。
    InvalidSyntax,
    /// 不支持该 DSL 或执行语义版本。
    UnsupportedVersion,
    /// 表达式超出资源预算。
    LimitExceeded,
    /// 题目或选项引用不存在或不唯一。
    InvalidReference,
    /// 运算符与操作数类型不匹配。
    TypeMismatch,
    /// 数字常量无效或失真。
    InvalidNumber,
    /// 上下文不符合已经绑定的题型。
    InvalidAnswer,
    /// 算术结果不是有限数字或发生除零。
    ArithmeticError,
    /// 计算变量形成循环依赖。
    DependencyCycle,
    /// 题目规则依赖自身或后续题目。
    ForwardReference,
    /// 流程结构无效或存在回跳。
    InvalidFlow,
    /// 分支汇合后的依赖未明确处理缺失。
    UnavailableDependency,
    /// 当前状态不接受此事件。
    InvalidEvent,
    /// 必填答案缺失。
    RequiredAnswer,
    /// 自定义答案约束不满足。
    ConstraintFailed,
    /// 条件尚不能确定。
    UnknownCondition,
    /// 提交携带不适用题目的答案。
    InapplicableAnswer,
    /// 保留的筛选分类；筛选结束现已按 `outcome = screen_out` 正常返回。
    ScreenedOut,
}

/// 规则错误保留 AST 路径与相关题目，但不回显答案。
#[derive(Debug, thiserror::Error, Serialize)]
#[error("{message}（{path}）")]
pub struct LogicError {
    /// 稳定错误代码。
    pub code: LogicErrorCode,
    /// 从表达式包根节点开始的字段路径。
    pub path: String,
    /// 涉及的题目；纯表达式错误没有题目。
    pub question_id: Option<Uuid>,
    /// 中文诊断信息；题目校验细节复用领域规则文案，其余仍为静态文案。
    pub message: Cow<'static, str>,
}

impl LogicError {
    pub(crate) fn relocate(mut self, path: &str) -> Self {
        self.path = self.path.replacen("$.expression", path, 1);
        self
    }

    /// 用题目校验的具体说明替换稳定文案；不包含用户答案原文。
    pub(crate) fn with_message(mut self, message: String) -> Self {
        self.message = Cow::Owned(message);
        self
    }
}

pub(crate) fn error(code: LogicErrorCode, path: &str, question_id: Option<Uuid>) -> LogicError {
    let message = match code {
        LogicErrorCode::InvalidSyntax => "规则结构或字段无效",
        LogicErrorCode::UnsupportedVersion => "不支持此规则版本",
        LogicErrorCode::LimitExceeded => "规则超出容量限制",
        LogicErrorCode::InvalidReference => "规则引用的题目或选项无效",
        LogicErrorCode::TypeMismatch => "规则的操作数类型不匹配",
        LogicErrorCode::InvalidNumber => "规则数字无效或无法精确表示",
        LogicErrorCode::InvalidAnswer => "规则上下文包含无效答案",
        LogicErrorCode::ArithmeticError => "规则计算发生除零或数值溢出",
        LogicErrorCode::DependencyCycle => "计算变量存在循环依赖",
        LogicErrorCode::ForwardReference => "题目规则不能依赖自身或后续题目",
        LogicErrorCode::InvalidFlow => "流程结构无效、不可达或包含回跳",
        LogicErrorCode::UnavailableDependency => "此依赖可能被分支绕过，请明确处理缺失值",
        LogicErrorCode::InvalidEvent => "当前填写状态不接受此操作",
        LogicErrorCode::RequiredAnswer => "此题为必填项",
        LogicErrorCode::ConstraintFailed => "答案不符合自定义约束",
        LogicErrorCode::UnknownCondition => "条件尚不能确定，请补全相关答案",
        LogicErrorCode::InapplicableAnswer => "提交包含隐藏或未进入分支的题目，请核对当前路径",
        LogicErrorCode::ScreenedOut => "筛选结束已作为甄别记录落库，不计入各题统计",
    };
    LogicError {
        code,
        path: path.into(),
        question_id,
        message: Cow::Borrowed(message),
    }
}

/// 编译阶段确定的类型；缺失值保留原表达式的静态类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogicValueType {
    /// 布尔条件。
    Boolean,
    /// 有限 binary64 数字。
    Number,
    /// Unicode 文本。
    Text,
    /// 单选身份。
    Choice,
    /// 多选集合。
    Choices,
}

impl LogicValueType {
    /// 稳定的 `snake_case` 名称；序列化名与文本 DSL 共用这一处事实源。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Number => "number",
            Self::Text => "text",
            Self::Choice => "choice",
            Self::Choices => "choices",
        }
    }

    /// 从文本 DSL 类型名解析值类型。
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "boolean" => Some(Self::Boolean),
            "number" => Some(Self::Number),
            "text" => Some(Self::Text),
            "choice" => Some(Self::Choice),
            "choices" => Some(Self::Choices),
            _ => None,
        }
    }
}

/// 求值结果；布尔位置的 Missing 对应三值逻辑中的 unknown。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum LogicValue {
    /// 无适用答案。
    Missing,
    /// 布尔结果。
    Boolean(bool),
    /// 有限数字；零统一为正零。
    Number(f64),
    /// 不做隐式裁剪或归一化的文本。
    Text(String),
    /// 单选选项 ID。
    Choice(Uuid),
    /// 排序后的无重复选项集合。
    Choices(Vec<Uuid>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Program {
    dsl_version: Number,
    semantics_version: Number,
    expression: Expression,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Expression {
    Boolean {
        value: bool,
    },
    Number {
        value: String,
    },
    Text {
        value: String,
    },
    Answer {
        question_id: String,
    },
    Answered {
        question_id: String,
    },
    /// 选项字面量；值类型为单选身份，并记录选项所属题目。
    Option {
        option_id: String,
    },
    Variable {
        variable_id: String,
    },
    Selected {
        question_id: String,
        option_id: String,
    },
    ContainsAny {
        question_id: String,
        option_ids: Vec<String>,
    },
    ContainsAll {
        question_id: String,
        option_ids: Vec<String>,
    },
    /// 矩阵子行是否已作答；消除 Missing 并计入存在性守护。
    RowAnswered {
        question_id: String,
        row_id: String,
    },
    /// 矩阵子行所选列身份；携带所属矩阵题身份域，可与同题列常量安全比较。
    RowAnswer {
        question_id: String,
        row_id: String,
    },
    /// 矩阵子行是否选中指定量表列。
    RowSelected {
        question_id: String,
        row_id: String,
        option_id: String,
    },
    /// 矩阵子行所选列的李克特分值。
    RowScore {
        question_id: String,
        row_id: String,
    },
    /// 矩阵题全部已答子行的分值总和；0 行作答时返回 Missing。
    MatrixScore {
        question_id: String,
    },
    Not {
        expression: Box<Expression>,
    },
    All {
        expressions: Vec<Expression>,
    },
    Any {
        expressions: Vec<Expression>,
    },
    Compare {
        comparison: Comparison,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    Coalesce {
        value: Box<Expression>,
        fallback: Box<Expression>,
    },
    Length {
        value: Box<Expression>,
    },
    /// 三元条件：条件为真取 `then_branch`，为假取 `else_branch`，缺失时短路为缺失。
    If {
        condition: Box<Expression>,
        then_branch: Box<Expression>,
        else_branch: Box<Expression>,
    },
    /// 一元负号；仅允许数字操作数。
    Negate {
        value: Box<Expression>,
    },
    /// 文本子串判断。
    Contains {
        text: Box<Expression>,
        substring: Box<Expression>,
    },
    /// 文本前缀判断。
    StartsWith {
        text: Box<Expression>,
        prefix: Box<Expression>,
    },
    /// 整串正则匹配；模式必须在编译期预先验证。
    Matches {
        text: Box<Expression>,
        pattern: String,
    },
    /// 四舍五入到指定小数位；`digits` 必须是 0 到 6 的 JSON 整数。
    Round {
        value: Box<Expression>,
        digits: Number,
    },
    /// 向负无穷取整到指定小数位。
    Floor {
        value: Box<Expression>,
        digits: Number,
    },
    /// 向正无穷取整到指定小数位。
    Ceil {
        value: Box<Expression>,
        digits: Number,
    },
    Arithmetic {
        operator: Arithmetic,
        left: Box<Expression>,
        right: Box<Expression>,
    },
}

#[derive(Clone, Copy, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Copy, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
enum Arithmetic {
    Add,
    Subtract,
    Multiply,
    Divide,
}

#[derive(Clone, Copy, Debug)]
enum Rounding {
    Round,
    Floor,
    Ceil,
}

#[derive(Debug)]
pub(crate) enum BindingKind {
    /// 普通题目（单选、多选、文本、数字、评分）或计算变量。
    Scalar {
        value_type: LogicValueType,
        /// 选项身份；每题至多 [`MAX_CHOICES`] 个，线性查找即可。
        options: Vec<Uuid>,
        variable: bool,
    },
    /// 矩阵单选 / 李克特量表题。
    Matrix {
        /// 子问题行身份；每题至多 [`MAX_MATRIX_ROWS`] 行。
        rows: Vec<Uuid>,
        /// 量表列身份到分值的映射；每题至多 [`MAX_MATRIX_COLUMNS`] 列。
        columns: BTreeMap<Uuid, i32>,
    },
}

impl BindingKind {
    pub(crate) fn is_variable(&self) -> bool {
        matches!(self, Self::Scalar { variable: true, .. })
    }
}

#[derive(Debug)]
struct Node {
    kind: NodeKind,
    value_type: LogicValueType,
    /// 单选或矩阵列身份所属题目；仅用于比较两侧的选项域检查。
    domain: Option<Uuid>,
    path: String,
}

#[derive(Debug)]
enum NodeKind {
    Literal(LogicValue),
    Answer(Uuid),
    Answered(Uuid),
    Option(Uuid),
    Selected(Uuid, Vec<Uuid>, bool),
    RowAnswered(Uuid, Uuid),
    RowAnswer(Uuid, Uuid),
    RowSelected(Uuid, Uuid, Uuid),
    RowScore(Uuid, Uuid),
    MatrixScore(Uuid),
    Not(Box<Node>),
    Logical(Vec<Node>, bool),
    Compare(Comparison, Box<Node>, Box<Node>),
    Coalesce(Box<Node>, Box<Node>),
    Length(Box<Node>),
    If(Box<Node>, Box<Node>, Box<Node>),
    Negate(Box<Node>),
    Contains(Box<Node>, Box<Node>),
    StartsWith(Box<Node>, Box<Node>),
    Matches(Box<Node>, Regex),
    /// 取整方式、操作数与编译期确定的缩放因子 `10^digits`。
    Rounding(Rounding, Box<Node>, f64),
    Arithmetic(Arithmetic, Box<Node>, Box<Node>),
}

/// 只有编译入口能构造的规则；绑定与常量不会在执行期间被外部修改。
#[derive(Debug)]
pub struct CompiledExpression {
    root: Node,
    bindings: Arc<BTreeMap<Uuid, BindingKind>>,
    dependencies: BTreeSet<Uuid>,
    variable_dependencies: BTreeSet<Uuid>,
}

impl CompiledExpression {
    /// 返回结果的静态类型，供显示规则或计算字段检查。
    #[must_use]
    pub fn value_type(&self) -> LogicValueType {
        self.root.value_type
    }

    /// 返回按 UUID 排序的直接依赖，供后续文档编译器构建依赖图。
    pub fn dependencies(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.dependencies.iter().copied()
    }

    pub(crate) fn variable_dependencies(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.variable_dependencies.iter().copied()
    }

    /// 根节点是布尔字面量时返回其值；流程分支用它识别常量条件。
    pub(crate) fn literal_boolean(&self) -> Option<bool> {
        match &self.root.kind {
            NodeKind::Literal(LogicValue::Boolean(value)) => Some(*value),
            _ => None,
        }
    }

    /// 求值时必然读取的题目集合；计算变量引用展开为其依赖的题目。
    ///
    /// `variables` 由文档编译器按拓扑序完整提供：任何被引用的计算变量都必须已展开。
    /// 缺失即内部不变量违约，应当显式失败而不是静默当作“无依赖”掩盖依赖。
    pub(crate) fn required_reads(
        &self,
        variables: &BTreeMap<Uuid, BTreeSet<Uuid>>,
    ) -> BTreeSet<Uuid> {
        self.root.required_reads(&self.bindings, variables)
    }

    /// 对已按问卷规则规范化、且已排除不适用答案的上下文求值。
    ///
    /// 本入口防御性检查引用答案的类型、数字和选项身份，不代替问卷的必填、
    /// 长度、范围或路径校验。未引用的答案不会参与求值。
    ///
    /// # Errors
    /// 引用答案类型错误、除零或非有限结果时返回结构化错误。
    pub fn evaluate(&self, answers: &BTreeMap<Uuid, Value>) -> Result<LogicValue, LogicError> {
        self.evaluate_with_variables(answers, &BTreeMap::new())
    }

    pub(crate) fn evaluate_with_variables(
        &self,
        answers: &BTreeMap<Uuid, Value>,
        variables: &BTreeMap<Uuid, LogicValue>,
    ) -> Result<LogicValue, LogicError> {
        // 只在此处检查变量是否齐备；求值只在短路路径上按需解析变量。
        if self
            .variable_dependencies
            .iter()
            .any(|id| !variables.contains_key(id))
        {
            return Err(error(LogicErrorCode::InvalidReference, "$.variables", None));
        }
        self.evaluate_resolving(answers, &mut |id| Ok(variables[&id].clone()))
    }

    pub(crate) fn evaluate_resolving(
        &self,
        answers: &BTreeMap<Uuid, Value>,
        variable: &mut dyn FnMut(Uuid) -> Result<LogicValue, LogicError>,
    ) -> Result<LogicValue, LogicError> {
        let mut context = EvalContext {
            answers,
            bindings: &self.bindings,
            variable_dependencies: &self.variable_dependencies,
            variable,
        };
        self.root.evaluate(&mut context)
    }
}

/// 表达式求值上下文：统一分发标量答案、矩阵答案与惰性计算变量求值。
struct EvalContext<'a> {
    answers: &'a BTreeMap<Uuid, Value>,
    bindings: &'a BTreeMap<Uuid, BindingKind>,
    variable_dependencies: &'a BTreeSet<Uuid>,
    variable: &'a mut dyn FnMut(Uuid) -> Result<LogicValue, LogicError>,
}

impl EvalContext<'_> {
    fn read_scalar(&mut self, id: Uuid) -> Result<LogicValue, LogicError> {
        if self.variable_dependencies.contains(&id) {
            (self.variable)(id)
        } else {
            read_answer(self.answers.get(&id), &self.bindings[&id], id)
        }
    }

    fn is_answered(&mut self, id: Uuid) -> Result<bool, LogicError> {
        match &self.bindings[&id] {
            BindingKind::Matrix { .. } => Ok(self.read_matrix(id)?.is_some()),
            BindingKind::Scalar { .. } => Ok(!matches!(self.read_scalar(id)?, LogicValue::Missing)),
        }
    }

    fn read_matrix(&self, id: Uuid) -> Result<Option<BTreeMap<Uuid, Uuid>>, LogicError> {
        read_matrix_answer(self.answers.get(&id), &self.bindings[&id], id)
    }

    fn matrix_column_score(&self, question_id: Uuid, column_id: Uuid) -> i32 {
        match &self.bindings[&question_id] {
            BindingKind::Matrix { columns, .. } => columns[&column_id],
            BindingKind::Scalar { .. } => unreachable!("矩阵分值节点只指向矩阵题"),
        }
    }
}

/// 将 JSON 规则绑定到问卷题目，检查结构、版本、类型、引用和资源限制。
///
/// # Errors
/// 未知字段/版本、非法常量、无效引用、类型不匹配及超限均拒绝编译。
pub fn compile_expression(
    raw: &Value,
    questions: &[Question],
) -> Result<CompiledExpression, LogicError> {
    // 在递归反序列化前限制 AST 深度，避免无效规则构造深层递归类型。
    check_raw_budget(raw.get("expression"), 1, &mut 0)?;
    let program =
        Program::deserialize(raw).map_err(|_| error(LogicErrorCode::InvalidSyntax, "$", None))?;
    CompilationContext::new(
        &program.dsl_version,
        &program.semantics_version,
        questions,
        &BTreeMap::new(),
    )?
    .compile_parsed(program.expression)
}

/// 同一文档只构建一次绑定；表达式共享只读表，不复制题目与选项集合。
pub(crate) struct CompilationContext {
    bindings: Arc<BTreeMap<Uuid, BindingKind>>,
    /// 选项或矩阵列 → 所属题目；选项字面量据此确定身份域。
    option_owners: Arc<BTreeMap<Uuid, Uuid>>,
}

pub(crate) fn validate_versions(
    dsl_version: &Number,
    semantics_version: &Number,
) -> Result<(), LogicError> {
    for version in [dsl_version, semantics_version] {
        let Some(value) = version.as_u64() else {
            return Err(error(LogicErrorCode::InvalidSyntax, "$", None));
        };
        if value != 1 {
            return Err(error(LogicErrorCode::UnsupportedVersion, "$", None));
        }
    }
    Ok(())
}

impl CompilationContext {
    pub(crate) fn new(
        dsl_version: &Number,
        semantics_version: &Number,
        questions: &[Question],
        variables: &BTreeMap<Uuid, LogicValueType>,
    ) -> Result<Self, LogicError> {
        validate_versions(dsl_version, semantics_version)?;
        if questions.len() > MAX_QUESTIONS {
            return Err(error(LogicErrorCode::LimitExceeded, "$.questions", None));
        }
        let mut bindings = BTreeMap::new();
        let mut option_owners = BTreeMap::new();
        let mut occupied = BTreeSet::new();
        for question in questions {
            if question.id.is_nil() || !occupied.insert(question.id) {
                return Err(error(
                    LogicErrorCode::InvalidReference,
                    "$.questions",
                    Some(question.id),
                ));
            }
            match &question.kind {
                QuestionKind::MatrixSingle { rows, columns } => {
                    if rows.len() > MAX_MATRIX_ROWS || columns.len() > MAX_MATRIX_COLUMNS {
                        return Err(error(
                            LogicErrorCode::LimitExceeded,
                            "$.questions",
                            Some(question.id),
                        ));
                    }
                    let mut row_ids = Vec::with_capacity(rows.len());
                    for row in rows {
                        if row.id.is_nil() || !occupied.insert(row.id) {
                            return Err(error(
                                LogicErrorCode::InvalidReference,
                                "$.questions",
                                Some(question.id),
                            ));
                        }
                        row_ids.push(row.id);
                    }
                    let mut column_scores = BTreeMap::new();
                    for column in columns {
                        if column.id.is_nil() || !occupied.insert(column.id) {
                            return Err(error(
                                LogicErrorCode::InvalidReference,
                                "$.questions",
                                Some(question.id),
                            ));
                        }
                        if !(-MAX_MATRIX_SCORE..=MAX_MATRIX_SCORE).contains(&column.score) {
                            return Err(error(
                                LogicErrorCode::LimitExceeded,
                                "$.questions",
                                Some(question.id),
                            ));
                        }
                        option_owners.insert(column.id, question.id);
                        column_scores.insert(column.id, column.score);
                    }
                    bindings.insert(
                        question.id,
                        BindingKind::Matrix {
                            rows: row_ids,
                            columns: column_scores,
                        },
                    );
                }
                _ => {
                    let options = question.kind.options().unwrap_or(&[]);
                    let value_type = match &question.kind {
                        QuestionKind::SingleChoice { .. } => LogicValueType::Choice,
                        QuestionKind::MultipleChoice { .. } => LogicValueType::Choices,
                        QuestionKind::Text { .. } | QuestionKind::Textarea { .. } => {
                            LogicValueType::Text
                        }
                        QuestionKind::Number { .. } | QuestionKind::Rating { .. } => {
                            LogicValueType::Number
                        }
                        QuestionKind::MatrixSingle { .. } => unreachable!(),
                    };
                    if options.len() > MAX_CHOICES {
                        return Err(error(
                            LogicErrorCode::LimitExceeded,
                            "$.questions",
                            Some(question.id),
                        ));
                    }
                    // 选项身份在整份问卷内唯一（同题重复同样拒绝）；否则选项字面量无法确定所属题目。
                    for option in options {
                        if option.id.is_nil() || !occupied.insert(option.id) {
                            return Err(error(
                                LogicErrorCode::InvalidReference,
                                "$.questions",
                                Some(question.id),
                            ));
                        }
                        option_owners.insert(option.id, question.id);
                    }
                    bindings.insert(
                        question.id,
                        BindingKind::Scalar {
                            value_type,
                            options: options.iter().map(|option| option.id).collect(),
                            variable: false,
                        },
                    );
                }
            }
        }
        for (id, value_type) in variables {
            if id.is_nil() || !occupied.insert(*id) {
                return Err(error(LogicErrorCode::InvalidReference, "$.variables", None));
            }
            bindings.insert(
                *id,
                BindingKind::Scalar {
                    value_type: *value_type,
                    options: Vec::new(),
                    variable: true,
                },
            );
        }
        Ok(Self {
            bindings: Arc::new(bindings),
            option_owners: Arc::new(option_owners),
        })
    }

    pub(crate) fn compile(&self, raw: &Value) -> Result<CompiledExpression, LogicError> {
        // 预算由调用方在反序列化前统一执行：DocumentLogic::compile 覆盖变量、规则与分支，
        // compile_expression 覆盖单个表达式包。
        let expression = Expression::deserialize(raw)
            .map_err(|_| error(LogicErrorCode::InvalidSyntax, "$", None))?;
        self.compile_parsed(expression)
    }

    fn compile_parsed(&self, expression: Expression) -> Result<CompiledExpression, LogicError> {
        let mut dependencies = BTreeSet::new();
        let root = compile_node(
            expression,
            "$.expression".into(),
            &self.bindings,
            &self.option_owners,
            &mut dependencies,
        )?;
        let variable_dependencies = dependencies
            .iter()
            .copied()
            .filter(|id| self.bindings[id].is_variable())
            .collect();
        dependencies.retain(|id| !self.bindings[id].is_variable());
        Ok(CompiledExpression {
            root,
            bindings: Arc::clone(&self.bindings),
            dependencies,
            variable_dependencies,
        })
    }
}

/// 表达式的深度与节点预算共用同一事实源：文本解析器维护子树摘要时也调用这里。
pub(crate) fn check_budget(depth: usize, nodes: usize) -> Result<(), LogicError> {
    if depth > MAX_DEPTH || nodes > MAX_NODES {
        return Err(error(LogicErrorCode::LimitExceeded, "$.expression", None));
    }
    Ok(())
}

pub(crate) fn check_raw_budget(
    raw: Option<&Value>,
    depth: usize,
    count: &mut usize,
) -> Result<(), LogicError> {
    *count += 1;
    check_budget(depth, *count)?;
    if let Some(Value::Object(fields)) = raw {
        for key in [
            "expression",
            "left",
            "right",
            "fallback",
            "value",
            "condition",
            "then_branch",
            "else_branch",
            "text",
            "substring",
            "prefix",
        ] {
            if let Some(child @ Value::Object(_)) = fields.get(key) {
                check_raw_budget(Some(child), depth + 1, count)?;
            }
        }
        if let Some(Value::Array(children)) = fields.get("expressions") {
            for child in children {
                check_raw_budget(Some(child), depth + 1, count)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn reference(raw: &str, path: &str) -> Result<Uuid, LogicError> {
    crate::identity::parse(raw).ok_or_else(|| error(LogicErrorCode::InvalidReference, path, None))
}

pub(crate) fn numeric(raw: &str) -> Option<f64> {
    // 原文超过字节上限时直接拒绝，不再进入 JSON 解析。
    if raw.len() > MAX_NUMBER_LITERAL_BYTES {
        return None;
    }
    // 数字常量只能是无空白的 JSON 数字；借用既有精度规则，不改变答案契约。
    if raw.trim() != raw {
        return None;
    }
    let value: Value = serde_json::from_str(raw).ok()?;
    finite_number(&value, Uuid::nil()).ok().map(canonical_zero)
}

fn compile_node(
    expr: Expression,
    path: String,
    bindings: &BTreeMap<Uuid, BindingKind>,
    option_owners: &BTreeMap<Uuid, Uuid>,
    dependencies: &mut BTreeSet<Uuid>,
) -> Result<Node, LogicError> {
    use LogicValueType::{Boolean, Number, Text};
    let answered = matches!(&expr, Expression::Answered { .. });
    let variable = matches!(&expr, Expression::Variable { .. });
    let all = matches!(
        &expr,
        Expression::All { .. } | Expression::ContainsAll { .. }
    );
    let multiple = matches!(
        &expr,
        Expression::ContainsAny { .. } | Expression::ContainsAll { .. }
    );
    let rounding = match &expr {
        Expression::Floor { .. } => Rounding::Floor,
        Expression::Ceil { .. } => Rounding::Ceil,
        _ => Rounding::Round,
    };
    let mismatch = || error(LogicErrorCode::TypeMismatch, &path, None);
    let mut child = |expr, field| {
        compile_node(
            expr,
            format!("{path}.{field}"),
            bindings,
            option_owners,
            dependencies,
        )
        .map(Box::new)
    };
    let (kind, value_type, domain) = match expr {
        Expression::Boolean { value } => {
            (NodeKind::Literal(LogicValue::Boolean(value)), Boolean, None)
        }
        Expression::Number { value } => {
            let value =
                numeric(&value).ok_or_else(|| error(LogicErrorCode::InvalidNumber, &path, None))?;
            (NodeKind::Literal(LogicValue::Number(value)), Number, None)
        }
        Expression::Text { value } => {
            if value.contains('\0') {
                return Err(error(LogicErrorCode::InvalidSyntax, &path, None));
            }
            if value.chars().count() > MAX_TEXT_LENGTH {
                return Err(error(LogicErrorCode::LimitExceeded, &path, None));
            }
            (NodeKind::Literal(LogicValue::Text(value)), Text, None)
        }
        Expression::Answer { question_id }
        | Expression::Answered { question_id }
        | Expression::Variable {
            variable_id: question_id,
        } => {
            let id = reference(&question_id, &path)?;
            let binding = bindings
                .get(&id)
                .ok_or_else(|| error(LogicErrorCode::InvalidReference, &path, Some(id)))?;
            if binding.is_variable() != variable {
                return Err(error(
                    LogicErrorCode::InvalidReference,
                    &path,
                    if variable { None } else { Some(id) },
                ));
            }
            dependencies.insert(id);
            if answered {
                (NodeKind::Answered(id), Boolean, None)
            } else {
                match binding {
                    BindingKind::Scalar {
                        value_type,
                        variable,
                        ..
                    } => {
                        // 只有题目单选答案携带身份域；计算变量与其它类型的答案不参与选项域检查。
                        let domain =
                            (!*variable && *value_type == LogicValueType::Choice).then_some(id);
                        (NodeKind::Answer(id), *value_type, domain)
                    }
                    // 矩阵题答案是子行映射对象，不能通过 answer(q) 当作标量读取。
                    BindingKind::Matrix { .. } => {
                        return Err(error(LogicErrorCode::TypeMismatch, &path, Some(id)));
                    }
                }
            }
        }
        Expression::RowAnswered {
            question_id,
            row_id,
        } => {
            let (id, row) = matrix_row_ref(&question_id, &row_id, &path, bindings)?;
            dependencies.insert(id);
            (NodeKind::RowAnswered(id, row), Boolean, None)
        }
        Expression::RowAnswer {
            question_id,
            row_id,
        } => {
            let (id, row) = matrix_row_ref(&question_id, &row_id, &path, bindings)?;
            dependencies.insert(id);
            (
                NodeKind::RowAnswer(id, row),
                LogicValueType::Choice,
                Some(id),
            )
        }
        Expression::RowSelected {
            question_id,
            row_id,
            option_id,
        } => {
            let (id, row, col) =
                matrix_row_option_ref(&question_id, &row_id, &option_id, &path, bindings)?;
            dependencies.insert(id);
            (NodeKind::RowSelected(id, row, col), Boolean, None)
        }
        Expression::RowScore {
            question_id,
            row_id,
        } => {
            let (id, row) = matrix_row_ref(&question_id, &row_id, &path, bindings)?;
            dependencies.insert(id);
            (NodeKind::RowScore(id, row), Number, None)
        }
        Expression::MatrixScore { question_id } => {
            let id = matrix_question_ref(&question_id, &path, bindings)?;
            dependencies.insert(id);
            (NodeKind::MatrixScore(id), Number, None)
        }
        Expression::Option { option_id } => {
            let option = reference(&option_id, &path)?;
            // 选项索引由文档题目构建，查不到即引用无效。
            let owner = *option_owners
                .get(&option)
                .ok_or_else(|| error(LogicErrorCode::InvalidReference, &path, None))?;
            (
                NodeKind::Option(option),
                LogicValueType::Choice,
                Some(owner),
            )
        }
        Expression::Selected {
            question_id,
            option_id,
        } => {
            let (id, options) = selection(&question_id, vec![option_id], false, &path, bindings)?;
            dependencies.insert(id);
            (NodeKind::Selected(id, options, false), Boolean, None)
        }
        Expression::ContainsAny {
            question_id,
            option_ids,
        }
        | Expression::ContainsAll {
            question_id,
            option_ids,
        } => {
            let (id, options) = selection(&question_id, option_ids, multiple, &path, bindings)?;
            dependencies.insert(id);
            (NodeKind::Selected(id, options, all), Boolean, None)
        }
        Expression::Not { expression } => {
            let expression = child(*expression, "expression")?;
            if expression.value_type != Boolean {
                return Err(mismatch());
            }
            (NodeKind::Not(expression), Boolean, None)
        }
        Expression::All { expressions } | Expression::Any { expressions } => {
            if expressions.is_empty() {
                return Err(error(LogicErrorCode::InvalidSyntax, &path, None));
            }
            let mut nodes = Vec::with_capacity(expressions.len());
            for (index, expr) in expressions.into_iter().enumerate() {
                let node = compile_node(
                    expr,
                    format!("{path}.expressions[{index}]"),
                    bindings,
                    option_owners,
                    dependencies,
                )?;
                if node.value_type != Boolean {
                    return Err(mismatch());
                }
                nodes.push(node);
            }
            (NodeKind::Logical(nodes, all), Boolean, None)
        }
        Expression::Compare {
            comparison,
            left,
            right,
        } => {
            let left = child(*left, "left")?;
            let right = child(*right, "right")?;
            if left.value_type != right.value_type
                || !matches!(
                    left.value_type,
                    Boolean | Number | Text | LogicValueType::Choice
                )
                || (!matches!(comparison, Comparison::Eq | Comparison::Ne)
                    && left.value_type != Number)
            {
                return Err(mismatch());
            }
            // 两侧都来自已知但不同的单选题时拒绝，避免跨题选项身份被静默当作可比。
            if let (Some(left_owner), Some(right_owner)) = (left.domain, right.domain)
                && left_owner != right_owner
            {
                return Err(mismatch());
            }
            (NodeKind::Compare(comparison, left, right), Boolean, None)
        }
        Expression::Coalesce { value, fallback } => {
            let value = child(*value, "value")?;
            let fallback = child(*fallback, "fallback")?;
            if value.value_type != fallback.value_type {
                return Err(mismatch());
            }
            let value_type = value.value_type;
            let domain = match (value.domain, fallback.domain) {
                (Some(left), Some(right)) if left == right => Some(left),
                _ => None,
            };
            (NodeKind::Coalesce(value, fallback), value_type, domain)
        }
        Expression::Length { value } => {
            let value = child(*value, "value")?;
            if !matches!(value.value_type, Text | LogicValueType::Choices) {
                return Err(mismatch());
            }
            (NodeKind::Length(value), Number, None)
        }
        Expression::If {
            condition,
            then_branch,
            else_branch,
        } => {
            let condition = child(*condition, "condition")?;
            let then_branch = child(*then_branch, "then_branch")?;
            let else_branch = child(*else_branch, "else_branch")?;
            if condition.value_type != Boolean || then_branch.value_type != else_branch.value_type {
                return Err(mismatch());
            }
            let value_type = then_branch.value_type;
            let domain = match (then_branch.domain, else_branch.domain) {
                (Some(left), Some(right)) if left == right => Some(left),
                _ => None,
            };
            (
                NodeKind::If(condition, then_branch, else_branch),
                value_type,
                domain,
            )
        }
        Expression::Negate { value } => {
            let value = child(*value, "value")?;
            if value.value_type != Number {
                return Err(mismatch());
            }
            (NodeKind::Negate(value), Number, None)
        }
        Expression::Contains { text, substring } => {
            let text = child(*text, "text")?;
            let substring = child(*substring, "substring")?;
            if text.value_type != Text || substring.value_type != Text {
                return Err(mismatch());
            }
            (NodeKind::Contains(text, substring), Boolean, None)
        }
        Expression::StartsWith { text, prefix } => {
            let text = child(*text, "text")?;
            let prefix = child(*prefix, "prefix")?;
            if text.value_type != Text || prefix.value_type != Text {
                return Err(mismatch());
            }
            (NodeKind::StartsWith(text, prefix), Boolean, None)
        }
        Expression::Matches { text, pattern } => {
            let text = child(*text, "text")?;
            if text.value_type != Text {
                return Err(mismatch());
            }
            if pattern.chars().count() > MAX_PATTERN_CHARS {
                return Err(error(LogicErrorCode::LimitExceeded, &path, None));
            }
            // 先单独编译原文：锚定包裹会掩盖 `a)|(b` 这类不平衡模式并破坏整串语义。
            let compile = |pattern: &str| {
                RegexBuilder::new(pattern)
                    .size_limit(REGEX_SIZE_LIMIT)
                    .build()
                    .map_err(|_| error(LogicErrorCode::InvalidSyntax, &path, None))
            };
            compile(&pattern)?;
            let regex = compile(&format!("^(?:{pattern})$"))?;
            (NodeKind::Matches(text, regex), Boolean, None)
        }
        Expression::Round { value, digits }
        | Expression::Floor { value, digits }
        | Expression::Ceil { value, digits } => {
            let value = child(*value, "value")?;
            if value.value_type != Number {
                return Err(mismatch());
            }
            let factor = rounding_factor(&digits, &path)?;
            (NodeKind::Rounding(rounding, value, factor), Number, None)
        }
        Expression::Arithmetic {
            operator,
            left,
            right,
        } => {
            let left = child(*left, "left")?;
            let right = child(*right, "right")?;
            if left.value_type != Number || right.value_type != Number {
                return Err(mismatch());
            }
            (NodeKind::Arithmetic(operator, left, right), Number, None)
        }
    };
    Ok(Node {
        kind,
        value_type,
        domain,
        path,
    })
}

/// `digits` 必须是 0 到 6 的 JSON 整数；返回编译期确定的缩放因子 `10^digits`。
fn rounding_factor(digits: &Number, path: &str) -> Result<f64, LogicError> {
    const FACTORS: [f64; 7] = [1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6];
    digits
        .as_u64()
        .and_then(|digits| FACTORS.get(usize::try_from(digits).ok()?))
        .copied()
        .ok_or_else(|| error(LogicErrorCode::InvalidSyntax, path, None))
}

pub(crate) fn selection(
    question_id: &str,
    options: Vec<String>,
    multiple: bool,
    path: &str,
    bindings: &BTreeMap<Uuid, BindingKind>,
) -> Result<(Uuid, Vec<Uuid>), LogicError> {
    let id = reference(question_id, path)?;
    let invalid = || error(LogicErrorCode::InvalidReference, path, Some(id));
    let binding = bindings.get(&id).ok_or_else(invalid)?;
    let (value_type, allowed_options) = match binding {
        BindingKind::Scalar { variable: true, .. } => return Err(invalid()),
        BindingKind::Scalar {
            value_type,
            options,
            variable: false,
        } => (*value_type, options),
        BindingKind::Matrix { .. } => {
            return Err(error(LogicErrorCode::TypeMismatch, path, Some(id)));
        }
    };
    if value_type != LogicValueType::Choices && (multiple || value_type != LogicValueType::Choice) {
        return Err(error(LogicErrorCode::TypeMismatch, path, Some(id)));
    }
    if options.is_empty() || options.len() > MAX_CHOICES {
        return Err(error(LogicErrorCode::InvalidSyntax, path, Some(id)));
    }
    let mut ids = BTreeSet::new();
    for raw in options {
        let option = reference(&raw, path).map_err(|_| invalid())?;
        if !allowed_options.contains(&option) || !ids.insert(option) {
            return Err(invalid());
        }
    }
    Ok((id, ids.into_iter().collect()))
}

fn matrix_question_ref(
    question_id: &str,
    path: &str,
    bindings: &BTreeMap<Uuid, BindingKind>,
) -> Result<Uuid, LogicError> {
    let id = reference(question_id, path)?;
    let invalid = || error(LogicErrorCode::InvalidReference, path, Some(id));
    match bindings.get(&id).ok_or_else(invalid)? {
        BindingKind::Matrix { .. } => Ok(id),
        BindingKind::Scalar { variable: true, .. } => Err(invalid()),
        BindingKind::Scalar {
            variable: false, ..
        } => Err(error(LogicErrorCode::TypeMismatch, path, Some(id))),
    }
}

fn matrix_row_ref(
    question_id: &str,
    row_id: &str,
    path: &str,
    bindings: &BTreeMap<Uuid, BindingKind>,
) -> Result<(Uuid, Uuid), LogicError> {
    let id = matrix_question_ref(question_id, path, bindings)?;
    let invalid = || error(LogicErrorCode::InvalidReference, path, Some(id));
    let row = reference(row_id, path).map_err(|_| invalid())?;
    let BindingKind::Matrix { rows, .. } = &bindings[&id] else {
        unreachable!("已确认绑定为矩阵题")
    };
    if !rows.contains(&row) {
        return Err(invalid());
    }
    Ok((id, row))
}

fn matrix_row_option_ref(
    question_id: &str,
    row_id: &str,
    option_id: &str,
    path: &str,
    bindings: &BTreeMap<Uuid, BindingKind>,
) -> Result<(Uuid, Uuid, Uuid), LogicError> {
    let (id, row) = matrix_row_ref(question_id, row_id, path, bindings)?;
    let invalid = || error(LogicErrorCode::InvalidReference, path, Some(id));
    let option = reference(option_id, path).map_err(|_| invalid())?;
    let BindingKind::Matrix { columns, .. } = &bindings[&id] else {
        unreachable!("已确认绑定为矩阵题")
    };
    if !columns.contains_key(&option) {
        return Err(invalid());
    }
    Ok((id, row, option))
}

pub(crate) fn read_answer(
    raw: Option<&Value>,
    binding: &BindingKind,
    id: Uuid,
) -> Result<LogicValue, LogicError> {
    // 仅在答案不合法时才格式化错误路径，避免成功热路径每次分配 String。
    let invalid = || {
        error(
            LogicErrorCode::InvalidAnswer,
            &format!("$.answers.{id}"),
            Some(id),
        )
    };
    let Some(raw) = raw.filter(|value| !value.is_null()) else {
        return Ok(LogicValue::Missing);
    };
    let BindingKind::Scalar {
        value_type,
        options: allowed_options,
        ..
    } = binding
    else {
        return Err(invalid());
    };
    match value_type {
        LogicValueType::Boolean => Err(invalid()),
        LogicValueType::Number => finite_number(raw, id)
            .map(canonical_zero)
            .map(LogicValue::Number)
            .map_err(|_| invalid()),
        LogicValueType::Text => raw
            .as_str()
            .map(|text| LogicValue::Text(text.into()))
            .ok_or_else(invalid),
        LogicValueType::Choice => {
            let option = raw
                .as_str()
                .and_then(crate::identity::parse)
                .filter(|option| allowed_options.contains(option))
                .ok_or_else(invalid)?;
            Ok(LogicValue::Choice(option))
        }
        LogicValueType::Choices => {
            let values = raw
                .as_array()
                .filter(|values| values.len() <= MAX_CHOICES)
                .ok_or_else(invalid)?;
            let mut options = BTreeSet::new();
            for value in values {
                let option = value
                    .as_str()
                    .and_then(crate::identity::parse)
                    .filter(|option| allowed_options.contains(option))
                    .ok_or_else(invalid)?;
                if !options.insert(option) {
                    return Err(invalid());
                }
            }
            Ok(LogicValue::Choices(options.into_iter().collect()))
        }
    }
}

pub(crate) fn read_matrix_answer(
    raw: Option<&Value>,
    binding: &BindingKind,
    id: Uuid,
) -> Result<Option<BTreeMap<Uuid, Uuid>>, LogicError> {
    let invalid = || {
        error(
            LogicErrorCode::InvalidAnswer,
            &format!("$.answers.{id}"),
            Some(id),
        )
    };
    let Some(raw) = raw.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let BindingKind::Matrix { rows, columns } = binding else {
        return Err(invalid());
    };
    let entries = raw
        .as_object()
        .filter(|entries| entries.len() <= MAX_MATRIX_ROWS)
        .ok_or_else(invalid)?;
    if entries.is_empty() {
        return Ok(None);
    }
    let mut seen_rows = BTreeSet::new();
    let mut selected = BTreeMap::new();
    for (raw_row, raw_col) in entries {
        let row = crate::identity::parse(raw_row)
            .filter(|row| rows.contains(row))
            .ok_or_else(invalid)?;
        if !seen_rows.insert(row) {
            return Err(invalid());
        }
        if raw_col.is_null() {
            continue;
        }
        let col = raw_col
            .as_str()
            .and_then(crate::identity::parse)
            .filter(|col| columns.contains_key(col))
            .ok_or_else(invalid)?;
        selected.insert(row, col);
    }
    Ok((!selected.is_empty()).then_some(selected))
}

impl Node {
    /// 求值时必然读取的题目；`all`/`any` 的后续分支不再读取已被存在性保护覆盖的题目。
    fn required_reads(
        &self,
        bindings: &BTreeMap<Uuid, BindingKind>,
        variables: &BTreeMap<Uuid, BTreeSet<Uuid>>,
    ) -> BTreeSet<Uuid> {
        match &self.kind {
            // 常量、选项字面量、answered 与 row_answered 都不依赖答案存在即可求值。
            NodeKind::Literal(_)
            | NodeKind::Answered(_)
            | NodeKind::RowAnswered(_, _)
            | NodeKind::Option(_) => BTreeSet::new(),
            NodeKind::Answer(id) => {
                if bindings[id].is_variable() {
                    // 拓扑序保证依赖已展开；缺失说明编译器漏填，直接崩而不是掩盖。
                    variables[id].clone()
                } else {
                    [*id].into_iter().collect()
                }
            }
            NodeKind::Selected(id, ..)
            | NodeKind::RowAnswer(id, _)
            | NodeKind::RowSelected(id, _, _)
            | NodeKind::RowScore(id, _)
            | NodeKind::MatrixScore(id) => [*id].into_iter().collect(),
            NodeKind::Not(expression) => expression.required_reads(bindings, variables),
            NodeKind::Logical(expressions, all) => {
                let mut reads = BTreeSet::new();
                let mut guarded = BTreeSet::new();
                for expression in expressions {
                    reads.extend(
                        expression
                            .required_reads(bindings, variables)
                            .difference(&guarded),
                    );
                    guarded.extend(expression.presence_guards(*all));
                }
                reads
            }
            // coalesce 在首值缺失时才会读取回退值。
            NodeKind::Coalesce(_, fallback) => fallback.required_reads(bindings, variables),
            // 条件必然读取；两个分支都可能执行，保守取并集以保证依赖支配性检查不遗漏。
            NodeKind::If(condition, then_branch, else_branch) => {
                let mut reads = condition.required_reads(bindings, variables);
                reads.extend(then_branch.required_reads(bindings, variables));
                reads.extend(else_branch.required_reads(bindings, variables));
                reads
            }
            NodeKind::Negate(value) => value.required_reads(bindings, variables),
            NodeKind::Contains(text, substring) | NodeKind::StartsWith(text, substring) => {
                let mut reads = text.required_reads(bindings, variables);
                reads.extend(substring.required_reads(bindings, variables));
                reads
            }
            NodeKind::Compare(_, left, right) | NodeKind::Arithmetic(_, left, right) => {
                let mut reads = left.required_reads(bindings, variables);
                reads.extend(right.required_reads(bindings, variables));
                reads
            }
            NodeKind::Length(value) => value.required_reads(bindings, variables),
            NodeKind::Matches(text, _) => text.required_reads(bindings, variables),
            NodeKind::Rounding(_, value, _) => value.required_reads(bindings, variables),
        }
    }

    /// 在 `truth` 取该值时保证子表达式“有答案”的题目集合。
    fn presence_guards(&self, truth: bool) -> BTreeSet<Uuid> {
        match &self.kind {
            NodeKind::Answered(id) | NodeKind::RowAnswered(id, _) if truth => {
                [*id].into_iter().collect()
            }
            NodeKind::Not(expression) => expression.presence_guards(!truth),
            NodeKind::Logical(expressions, all) if *all == truth => expressions
                .iter()
                .flat_map(|expression| expression.presence_guards(truth))
                .collect(),
            _ => BTreeSet::new(),
        }
    }

    fn evaluate(&self, context: &mut EvalContext<'_>) -> Result<LogicValue, LogicError> {
        use LogicValue::{Boolean, Missing, Number};
        let mismatch = || error(LogicErrorCode::TypeMismatch, &self.path, None);
        match &self.kind {
            NodeKind::Literal(value) => Ok(value.clone()),
            NodeKind::Answer(id) => context.read_scalar(*id),
            NodeKind::Answered(id) => Ok(Boolean(context.is_answered(*id)?)),
            NodeKind::Option(id) => Ok(LogicValue::Choice(*id)),
            NodeKind::Selected(id, expected, all) => match context.read_scalar(*id)? {
                Missing => Ok(Missing),
                LogicValue::Choice(option) => Ok(Boolean(expected.contains(&option))),
                LogicValue::Choices(options) => Ok(Boolean(if *all {
                    expected.iter().all(|id| options.contains(id))
                } else {
                    expected.iter().any(|id| options.contains(id))
                })),
                _ => Err(mismatch()),
            },
            NodeKind::RowAnswered(id, row) => Ok(Boolean(
                context
                    .read_matrix(*id)?
                    .is_some_and(|map| map.contains_key(row)),
            )),
            NodeKind::RowAnswer(id, row) => Ok(context
                .read_matrix(*id)?
                .and_then(|map| map.get(row).copied())
                .map_or(Missing, LogicValue::Choice)),
            NodeKind::RowSelected(id, row, expected) => Ok(context
                .read_matrix(*id)?
                .and_then(|map| map.get(row).copied())
                .map_or(Missing, |actual| Boolean(actual == *expected))),
            NodeKind::RowScore(id, row) => Ok(context
                .read_matrix(*id)?
                .and_then(|map| map.get(row).copied())
                .map_or(Missing, |col| {
                    Number(canonical_zero(f64::from(
                        context.matrix_column_score(*id, col),
                    )))
                })),
            NodeKind::MatrixScore(id) => {
                let Some(map) = context.read_matrix(*id)? else {
                    return Ok(Missing);
                };
                let sum: i64 = map
                    .values()
                    .map(|col| i64::from(context.matrix_column_score(*id, *col)))
                    .sum();
                Ok(Number(canonical_zero(sum as f64)))
            }
            NodeKind::Not(expr) => match expr.evaluate(context)? {
                Boolean(value) => Ok(Boolean(!value)),
                Missing => Ok(Missing),
                _ => Err(mismatch()),
            },
            NodeKind::Logical(expressions, all) => {
                let mut missing = false;
                for expr in expressions {
                    match expr.evaluate(context)? {
                        Boolean(value) if value != *all => return Ok(Boolean(value)),
                        Boolean(_) => {}
                        Missing => missing = true,
                        _ => return Err(mismatch()),
                    }
                }
                Ok(if missing { Missing } else { Boolean(*all) })
            }
            NodeKind::Compare(comparison, left, right) => {
                let left = left.evaluate(context)?;
                let right = right.evaluate(context)?;
                let order = match (&left, &right) {
                    (Missing, _) | (_, Missing) => return Ok(Missing),
                    (Number(a), Number(b)) => a.total_cmp(b),
                    (Boolean(a), Boolean(b)) => a.cmp(b),
                    (LogicValue::Text(a), LogicValue::Text(b)) => a.cmp(b),
                    (LogicValue::Choice(a), LogicValue::Choice(b)) => a.cmp(b),
                    _ => return Err(mismatch()),
                };
                Ok(Boolean(match comparison {
                    Comparison::Eq => order.is_eq(),
                    Comparison::Ne => !order.is_eq(),
                    Comparison::Lt => order.is_lt(),
                    Comparison::Le => order != Ordering::Greater,
                    Comparison::Gt => order.is_gt(),
                    Comparison::Ge => order != Ordering::Less,
                }))
            }
            NodeKind::Coalesce(value, fallback) => match value.evaluate(context)? {
                Missing => fallback.evaluate(context),
                value => Ok(value),
            },
            NodeKind::Length(value) => {
                let count = match value.evaluate(context)? {
                    Missing => return Ok(Missing),
                    LogicValue::Text(text) => text.chars().count(),
                    LogicValue::Choices(options) => options.len(),
                    _ => return Err(mismatch()),
                };
                let count = u32::try_from(count)
                    .map_err(|_| error(LogicErrorCode::LimitExceeded, &self.path, None))?;
                Ok(Number(f64::from(count)))
            }
            NodeKind::If(condition, then_branch, else_branch) => {
                match condition.evaluate(context)? {
                    // 缺失条件直接短路，未命中分支不求值，也不读取其答案。
                    Missing => Ok(Missing),
                    Boolean(true) => then_branch.evaluate(context),
                    Boolean(false) => else_branch.evaluate(context),
                    _ => Err(mismatch()),
                }
            }
            NodeKind::Negate(value) => match value.evaluate(context)? {
                Missing => Ok(Missing),
                Number(value) => {
                    let value = -value;
                    if !value.is_finite() {
                        return Err(error(LogicErrorCode::ArithmeticError, &self.path, None));
                    }
                    Ok(Number(canonical_zero(value)))
                }
                _ => Err(mismatch()),
            },
            NodeKind::Contains(text, substring) => {
                match (text.evaluate(context)?, substring.evaluate(context)?) {
                    (Missing, _) | (_, Missing) => Ok(Missing),
                    (LogicValue::Text(text), LogicValue::Text(substring)) => {
                        Ok(Boolean(text.contains(&substring)))
                    }
                    _ => Err(mismatch()),
                }
            }
            NodeKind::StartsWith(text, prefix) => {
                match (text.evaluate(context)?, prefix.evaluate(context)?) {
                    (Missing, _) | (_, Missing) => Ok(Missing),
                    (LogicValue::Text(text), LogicValue::Text(prefix)) => {
                        Ok(Boolean(text.starts_with(&prefix)))
                    }
                    _ => Err(mismatch()),
                }
            }
            NodeKind::Matches(text, regex) => match text.evaluate(context)? {
                Missing => Ok(Missing),
                LogicValue::Text(text) => Ok(Boolean(regex.is_match(&text))),
                _ => Err(mismatch()),
            },
            NodeKind::Rounding(operator, value, factor) => match value.evaluate(context)? {
                Missing => Ok(Missing),
                Number(value) => {
                    // 缩放后取整再缩回；缩放溢出按算术错误拒绝，缩回不会再溢出。
                    let scaled = value * factor;
                    if !scaled.is_finite() {
                        return Err(error(LogicErrorCode::ArithmeticError, &self.path, None));
                    }
                    let nearest = scaled.round();
                    let rounded = match operator {
                        Rounding::Round => nearest,
                        // 已落在目标精度上的值（如 0.29）缩放后带有误差，直接保留，不能再向下/向上跳一格。
                        Rounding::Floor | Rounding::Ceil if nearest / factor == value => nearest,
                        Rounding::Floor => scaled.floor(),
                        Rounding::Ceil => scaled.ceil(),
                    };
                    Ok(Number(canonical_zero(rounded / factor)))
                }
                _ => Err(mismatch()),
            },
            NodeKind::Arithmetic(operator, left, right) => {
                let left = left.evaluate(context)?;
                let right = right.evaluate(context)?;
                let (a, b) = match (left, right) {
                    (Missing, _) | (_, Missing) => return Ok(Missing),
                    (Number(a), Number(b)) => (a, b),
                    _ => return Err(mismatch()),
                };
                let value = match operator {
                    Arithmetic::Add => a + b,
                    Arithmetic::Subtract => a - b,
                    Arithmetic::Multiply => a * b,
                    Arithmetic::Divide => a / b,
                };
                if !value.is_finite() {
                    return Err(error(LogicErrorCode::ArithmeticError, &self.path, None));
                }
                Ok(Number(canonical_zero(value)))
            }
        }
    }
}
