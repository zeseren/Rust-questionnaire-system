//! 文本文法交给 pest；先限制解析资源，再绑定身份并复用统一 AST 与语义编译。

use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    fmt::Write as _,
    sync::LazyLock,
};

use pest::{
    Parser,
    error::InputLocation,
    iterators::{Pair, Pairs},
    pratt_parser::{Assoc, Op, PrattParser},
};
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value, json};
use uuid::Uuid;

use crate::domain::{Question, QuestionKind};
use crate::flow::{FlowBranch, FlowDefinition, FlowNode, FlowOutcome};
use crate::logic::{
    Arithmetic, Comparison, Expression, LogicError, LogicErrorCode, LogicValueType, check_budget,
    error,
};
use crate::logic_document::{ComputedVariable, DocumentLogic, QuestionRule};

#[derive(pest_derive::Parser)]
#[grammar = "src/logic_text.pest"]
struct Grammar;

static PRECEDENCE: LazyLock<PrattParser<Rule>> = LazyLock::new(|| {
    use Rule::{
        add, divide, equal, greater, greater_equal, less, less_equal, logical_and, logical_or,
        multiply, negation, not_equal, subtract, unary_minus,
    };
    PrattParser::new()
        .op(Op::infix(logical_or, Assoc::Left))
        .op(Op::infix(logical_and, Assoc::Left))
        .op(Op::infix(equal, Assoc::Left)
            | Op::infix(not_equal, Assoc::Left)
            | Op::infix(less, Assoc::Left)
            | Op::infix(less_equal, Assoc::Left)
            | Op::infix(greater, Assoc::Left)
            | Op::infix(greater_equal, Assoc::Left))
        .op(Op::infix(add, Assoc::Left) | Op::infix(subtract, Assoc::Left))
        .op(Op::infix(multiply, Assoc::Left) | Op::infix(divide, Assoc::Left))
        .op(Op::prefix(negation) | Op::prefix(unary_minus))
});

/// 文本源码与格式化输出的字节上限；格式化结果必须仍能通过同一预检。
const MAX_LOGIC_TEXT_BYTES: usize = 1_048_576;

/// 不能充当别名或标识符的保留字；与文法的 `reserved` 规则逐项保持一致。
pub(crate) const RESERVED_WORDS: &[&str] = &[
    "all",
    "answered",
    "any",
    "answer",
    "bind",
    "boolean",
    "branch",
    "ceil",
    "choice",
    "choices",
    "coalesce",
    "complete",
    "contains",
    "contains_all",
    "contains_any",
    "dsl",
    "else",
    "end",
    "entry",
    "false",
    "floor",
    "if",
    "length",
    "let",
    "matches",
    "matrix_score",
    "node",
    "number",
    "option",
    "page",
    "question",
    "required",
    "round",
    "row",
    "row_answer",
    "row_answered",
    "row_score",
    "row_selected",
    "screen_out",
    "selected",
    "semantics",
    "starts_with",
    "text",
    "then",
    "true",
    "validate",
    "variable",
    "visible",
    "when",
];

/// 标识符只允许 ASCII 字母或 `_` 开头，后续为字母数字或 `_`。
pub(crate) fn is_identifier(value: &str) -> bool {
    let mut characters = value.chars();
    matches!(characters.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// 合法别名必须同时满足标识符语法且不是保留字。
pub(crate) fn is_valid_alias(value: &str) -> bool {
    is_identifier(value) && !RESERVED_WORDS.contains(&value)
}

/// 文本错误携带源位置，语义错误同时保留原 AST 路径。
#[derive(Debug, thiserror::Error, Serialize)]
#[error("{error}（第 {line} 行，第 {column} 列）")]
pub struct LogicTextError {
    /// 稳定分类、题目身份和 AST 路径。
    #[serde(flatten)]
    #[source]
    pub error: LogicError,
    /// 从 1 开始的行号。
    pub line: usize,
    /// 从 1 开始的 Unicode 标量列号。
    pub column: usize,
}

pub(crate) fn located(source: &str, offset: usize, error: LogicError) -> LogicTextError {
    // 偏移来自 pest 的字节位置；越界或非字符边界时退化为整段源码，避免切片 panic。
    let prefix = source.get(..offset).unwrap_or(source);
    LogicTextError {
        line: prefix.bytes().filter(|byte| *byte == b'\n').count() + 1,
        column: prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
        error,
    }
}

fn failure(source: &str, offset: usize, code: LogicErrorCode) -> LogicTextError {
    located(source, offset, error(code, "$", None))
}

fn parse(source: &str, rule: Rule) -> Result<Pairs<'_, Rule>, LogicTextError> {
    Grammar::parse(rule, source).map_err(|error| {
        let offset = match error.location {
            InputLocation::Pos(offset) | InputLocation::Span((offset, _)) => offset,
        };
        // pest 的原始诊断包含输入片段；对外只保留位置与统一分类。
        failure(source, offset, LogicErrorCode::InvalidSyntax)
    })
}

fn next<'a>(pairs: &mut Pairs<'a, Rule>) -> Pair<'a, Rule> {
    pairs.next().expect("匹配成功的文法必须包含此字段")
}

fn string(source: &str, pair: &Pair<'_, Rule>) -> Result<String, LogicTextError> {
    let fail = || {
        failure(
            source,
            pair.as_span().start(),
            LogicErrorCode::InvalidSyntax,
        )
    };
    serde_json::from_str(pair.as_str()).map_err(|_| fail())
}

pub(crate) fn check_text_budget(source: &str) -> Result<(), LogicTextError> {
    if source.len() > MAX_LOGIC_TEXT_BYTES {
        return Err(failure(source, 0, LogicErrorCode::LimitExceeded));
    }
    let lexicon = next(&mut parse(source, Rule::lexicon)?);
    // 每层记录尚未结束的前缀运算；括号、if 与 ! / 一元 - 共用递归深度预算。
    let mut frames = vec![Frame {
        kind: Layer::Statement,
        prefixes: 0,
    }];
    let mut depth = 1_usize;
    // 区分二元与一元 `-`：只有紧接完整操作数之后的减号才是中缀运算符。
    let mut ends_primary = false;
    for token in lexicon.into_inner() {
        if token.as_rule() == Rule::EOI {
            break;
        }
        let offset = token.as_span().start();
        if token.as_rule() == Rule::string {
            string(source, &token)?;
            ends_primary = true;
            continue;
        }
        if matches!(token.as_rule(), Rule::identifier | Rule::keyword) {
            match token.as_str() {
                // `if` 显式开启新层，由配对的 `end` 关闭；`then` / `else` 重新开始表达式。
                "if" => {
                    frames.push(Frame {
                        kind: Layer::If,
                        prefixes: 0,
                    });
                    depth += 1;
                    ends_primary = false;
                }
                "then" | "else" => {
                    depth -= std::mem::take(
                        &mut frames.last_mut().expect("始终保留表达式外层").prefixes,
                    );
                    ends_primary = false;
                }
                // 存在未闭合的 if 层时 `end` 是闭层符号；否则是结束节点的语句关键字。
                "end" if frames.last().is_some_and(|frame| frame.kind == Layer::If) => {
                    let frame = frames.pop().expect("已确认存在 if 层");
                    depth -= 1 + frame.prefixes;
                    ends_primary = true;
                }
                // `true` / `false` 是操作数，与被保留的别名关键字区分处理。
                _ => ends_primary = true,
            }
        } else if token.as_rule() == Rule::number {
            ends_primary = true;
        }
        if token.as_rule() == Rule::symbol {
            match token.as_str() {
                "!" => {
                    frames.last_mut().expect("始终保留表达式外层").prefixes += 1;
                    depth += 1;
                }
                "-" if !ends_primary => {
                    frames.last_mut().expect("始终保留表达式外层").prefixes += 1;
                    depth += 1;
                }
                "(" | "[" => {
                    frames.push(Frame {
                        kind: Layer::Bracket,
                        prefixes: 0,
                    });
                    depth += 1;
                }
                ")" | "]" => {
                    // 关闭最近的括号层；括号内未闭合的 if 随括号一起丢弃（完整文法会拒绝）。
                    if let Some(position) = frames
                        .iter()
                        .rposition(|frame| frame.kind == Layer::Bracket)
                    {
                        while frames.len() > position {
                            let frame = frames.pop().expect("已确认存在内层");
                            depth -= 1 + frame.prefixes;
                        }
                    }
                }
                "&&" | "||" | "==" | "!=" | "<" | "<=" | ">" | ">=" | "+" | "-" | "*" | "/"
                | "," | "->" | "}" => {
                    depth -= std::mem::take(
                        &mut frames.last_mut().expect("始终保留表达式外层").prefixes,
                    );
                }
                // 分号结束整条语句：未闭合的 if 或括号交给完整文法报错，不累积到后续语句。
                ";" => {
                    frames.truncate(1);
                    frames[0].prefixes = 0;
                    depth = 1;
                }
                _ => {}
            }
            ends_primary = matches!(token.as_str(), ")" | "]");
        }
        if depth > 64 {
            return Err(failure(source, offset, LogicErrorCode::LimitExceeded));
        }
    }
    Ok(())
}

/// 预检层的种类；括号与 if 都占用一层解析递归。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    Statement,
    Bracket,
    If,
}

struct Frame {
    kind: Layer,
    prefixes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Question,
    Option,
    Row,
    Variable,
    Node,
}

#[derive(Clone, Copy)]
struct Binding {
    category: Category,
    id: Uuid,
    /// `bind` 声明在源码中的字节偏移，绑定校验据此定位到具体语句。
    offset: usize,
}

/// 规则包中需要回映射源位置的路径片段；仅在编译失败时格式化为字符串。
#[derive(Clone, Copy)]
enum Location {
    Variable(usize),
    Rule {
        index: usize,
        field: RuleField,
    },
    Flow,
    Node(usize),
    /// 分支节点的单个条件；路径到 `branches[{case}]`，用于精确指向出错的 `when` 行。
    BranchCase {
        node: usize,
        case: usize,
    },
    /// 分支节点的默认出口；路径到 `otherwise`。
    BranchOtherwise(usize),
    /// 结束节点的自定义文案；路径到 `message`，用于精确指向超长或含空字符的字符串字面量。
    EndMessage(usize),
}

impl Location {
    /// 生成与 AST 错误路径匹配的前缀；成功路径不分配这些字符串。
    fn path(self) -> String {
        match self {
            Self::Variable(index) => format!("$.logic.variables[{index}]"),
            Self::Rule { index, field } => format!("$.logic.rules[{index}].{}", field.as_str()),
            Self::Flow => "$.logic.flow".into(),
            Self::Node(index) => format!("$.logic.flow.nodes[{index}]"),
            Self::BranchCase { node, case } => {
                format!("$.logic.flow.nodes[{node}].branches[{case}]")
            }
            Self::BranchOtherwise(node) => format!("$.logic.flow.nodes[{node}].otherwise"),
            Self::EndMessage(node) => format!("$.logic.flow.nodes[{node}].message"),
        }
    }
}

#[derive(Clone, Copy)]
enum RuleField {
    Visible,
    Required,
    Validate,
}

impl RuleField {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Visible => "visible_if",
            Self::Required => "required_if",
            Self::Validate => "validate",
        }
    }
}

/// 已构建子树的预算摘要：对象层数与对象节点数。
#[derive(Clone, Copy)]
struct Budget {
    depth: usize,
    nodes: usize,
}

impl Budget {
    /// 单个不含子表达式的对象。
    const LEAF: Self = Self { depth: 1, nodes: 1 };

    /// 由子节点汇总父对象：深度加一，节点数为父节点与子节点之和。
    fn parent(children: impl IntoIterator<Item = Self>) -> Self {
        let mut depth = 0;
        let mut nodes = 1;
        for child in children {
            depth = depth.max(child.depth);
            nodes += child.nodes;
        }
        Self {
            depth: depth + 1,
            nodes,
        }
    }

    /// 越界时与 `check_raw_budget` 返回同一分类，并在构造位置报告。
    fn checked(self, source: &str, offset: usize) -> Result<Self, LogicTextError> {
        check_budget(self.depth, self.nodes).map_err(|error| located(source, offset, error))?;
        Ok(self)
    }
}

struct Compiler<'a> {
    source: &'a str,
    bindings: BTreeMap<&'a str, Binding>,
    /// 按源码顺序记录别名；绑定校验不受别名排序影响。
    binding_order: Vec<&'a str>,
    rule_indices: BTreeMap<Uuid, usize>,
    locations: Vec<(Location, usize)>,
}

impl<'a> Compiler<'a> {
    fn failure(&self, pair: &Pair<'_, Rule>, code: LogicErrorCode) -> LogicTextError {
        failure(self.source, pair.as_span().start(), code)
    }

    fn atom(&self, pair: Pair<'a, Rule>) -> Result<Pair<'a, Rule>, LogicTextError> {
        if pair.as_rule() != Rule::expression {
            return Err(self.failure(&pair, LogicErrorCode::InvalidSyntax));
        }
        let mut parts = pair.into_inner();
        let atom = next(&mut parts);
        if let Some(extra) = parts.next() {
            return Err(self.failure(&extra, LogicErrorCode::InvalidSyntax));
        }
        Ok(atom)
    }

    fn reference(&self, pair: Pair<'a, Rule>, category: Category) -> Result<Uuid, LogicTextError> {
        let pair = if pair.as_rule() == Rule::expression {
            self.atom(pair)?
        } else {
            pair
        };
        // 引用函数只接受显式别名；true / false 在表达式位置是布尔常量。
        if pair.as_rule() != Rule::identifier {
            return Err(self.failure(&pair, LogicErrorCode::InvalidSyntax));
        }
        self.bindings
            .get(pair.as_str())
            .filter(|binding| binding.category == category)
            .map(|binding| binding.id)
            .ok_or_else(|| self.failure(&pair, LogicErrorCode::InvalidReference))
    }

    fn references(
        &self,
        pair: Pair<'a, Rule>,
        category: Category,
    ) -> Result<Vec<Uuid>, LogicTextError> {
        if pair.as_rule() != Rule::references {
            return Err(self.failure(&pair, LogicErrorCode::InvalidSyntax));
        }
        pair.into_inner()
            .map(|pair| self.reference(pair, category))
            .collect()
    }

    fn expression(&self, pair: Pair<'a, Rule>) -> Result<Value, LogicTextError> {
        self.build(pair).map(|(value, _)| value)
    }

    /// Pratt 解析同时维护每个子树的 `(depth, nodes)`，
    /// 避免每次构造二元节点都重新遍历整棵左子树。
    fn build(&self, pair: Pair<'a, Rule>) -> Result<(Value, Budget), LogicTextError> {
        if pair.as_rule() == Rule::if_expression {
            return self.build_if(pair);
        }
        if pair.as_rule() != Rule::expression {
            return Err(self.failure(&pair, LogicErrorCode::InvalidSyntax));
        }
        PRECEDENCE
            .map_primary(|pair| self.primary(pair))
            .map_prefix(|op, value| {
                let (value, budget) = value?;
                let budget = Budget::parent([budget]).checked(self.source, op.as_span().start())?;
                match op.as_rule() {
                    Rule::negation => Ok((json!({"op":"not", "expression":value}), budget)),
                    Rule::unary_minus => Ok((json!({"op":"negate", "value":value}), budget)),
                    _ => Err(self.failure(&op, LogicErrorCode::InvalidSyntax)),
                }
            })
            .map_infix(|left, op, right| {
                let (mut left, left_budget) = left?;
                let (right, right_budget) = right?;
                let value = match op.as_rule() {
                    Rule::logical_or | Rule::logical_and => {
                        let name = if op.as_rule() == Rule::logical_or {
                            "any"
                        } else {
                            "all"
                        };
                        // 同运算符链扁平化为单个节点；预算按追加右操作数逐次检查。
                        if left.get("op").and_then(Value::as_str) == Some(name)
                            && let Some(expressions) =
                                left.get_mut("expressions").and_then(Value::as_array_mut)
                        {
                            expressions.push(right);
                            let budget = Budget {
                                depth: left_budget.depth.max(right_budget.depth + 1),
                                nodes: left_budget.nodes + right_budget.nodes,
                            }
                            .checked(self.source, op.as_span().start())?;
                            return Ok((left, budget));
                        }
                        json!({"op":name, "expressions":[left,right]})
                    }
                    Rule::equal
                    | Rule::not_equal
                    | Rule::less
                    | Rule::less_equal
                    | Rule::greater
                    | Rule::greater_equal => {
                        let comparison = match op.as_rule() {
                            Rule::equal => "eq",
                            Rule::not_equal => "ne",
                            Rule::less => "lt",
                            Rule::less_equal => "le",
                            Rule::greater => "gt",
                            _ => "ge",
                        };
                        json!({"op":"compare", "comparison":comparison, "left":left, "right":right})
                    }
                    _ => {
                        let operator = match op.as_rule() {
                            Rule::add => "add",
                            Rule::subtract => "subtract",
                            Rule::multiply => "multiply",
                            _ => "divide",
                        };
                        json!({"op":"arithmetic", "operator":operator, "left":left, "right":right})
                    }
                };
                let budget = Budget::parent([left_budget, right_budget])
                    .checked(self.source, op.as_span().start())?;
                Ok((value, budget))
            })
            .parse(pair.into_inner())
    }

    /// 三元条件：三个子表达式各占一个对象层级；分支未命中时求值不读取其答案。
    fn build_if(&self, pair: Pair<'a, Rule>) -> Result<(Value, Budget), LogicTextError> {
        let offset = pair.as_span().start();
        let mut parts = pair.into_inner();
        next(&mut parts); // if
        let (condition, condition_budget) = self.build(next(&mut parts))?;
        next(&mut parts); // then
        let (then_branch, then_budget) = self.build(next(&mut parts))?;
        next(&mut parts); // else
        let (else_branch, else_budget) = self.build(next(&mut parts))?;
        next(&mut parts); // end
        let budget = Budget::parent([condition_budget, then_budget, else_budget])
            .checked(self.source, offset)?;
        Ok((
            json!({
                "op": "if",
                "condition": condition,
                "then_branch": then_branch,
                "else_branch": else_branch,
            }),
            budget,
        ))
    }

    fn primary(&self, pair: Pair<'a, Rule>) -> Result<(Value, Budget), LogicTextError> {
        let value = match pair.as_rule() {
            Rule::number => json!({"op":"number", "value":pair.as_str()}),
            Rule::string => json!({"op":"text", "value":string(self.source, &pair)?}),
            Rule::boolean => json!({"op":"boolean", "value":pair.as_str() == "true"}),
            Rule::identifier => {
                // 表达式位置的裸别名按绑定类别生成节点；题目与节点别名不能直接充当值。
                let binding = self
                    .bindings
                    .get(pair.as_str())
                    .ok_or_else(|| self.failure(&pair, LogicErrorCode::InvalidReference))?;
                match binding.category {
                    Category::Variable => {
                        json!({"op":"variable", "variable_id":binding.id})
                    }
                    Category::Option => json!({"op":"option", "option_id":binding.id}),
                    Category::Question | Category::Row | Category::Node => {
                        return Err(self.failure(&pair, LogicErrorCode::InvalidReference));
                    }
                }
            }
            Rule::group => return self.build(next(&mut pair.into_inner())),
            Rule::if_expression => return self.build_if(pair),
            Rule::call => return self.call(pair),
            _ => return Err(self.failure(&pair, LogicErrorCode::InvalidSyntax)),
        };
        Ok((value, Budget::LEAF))
    }

    fn call(&self, pair: Pair<'a, Rule>) -> Result<(Value, Budget), LogicTextError> {
        let offset = pair.as_span().start();
        let end = pair.as_span().end() - 1;
        let mut parts = pair.into_inner();
        let name = next(&mut parts);
        let op = name.as_str();
        let arguments: Vec<_> = parts.collect();
        let arity = match op {
            "answer" | "answered" | "matrix_score" | "number" | "length" => Some(1),
            "selected" | "contains_any" | "contains_all" | "coalesce" | "contains"
            | "starts_with" | "matches" | "row_answered" | "row_answer" | "row_score" => Some(2),
            "row_selected" => Some(3),
            // 取整函数允许省略位数；位数范围由编译期统一核对。
            "round" | "floor" | "ceil" => {
                if !(1..=2).contains(&arguments.len()) {
                    return Err(failure(self.source, end, LogicErrorCode::InvalidSyntax));
                }
                None
            }
            // 空的 all() / any() 不是合法条件；`&&` 扁平化也不能借此绕过。
            "all" | "any" if arguments.is_empty() => {
                return Err(failure(self.source, end, LogicErrorCode::InvalidSyntax));
            }
            "all" | "any" => None,
            _ => unreachable!("function_name 文法只匹配内置函数"),
        };
        if arity.is_some_and(|arity| arguments.len() != arity) {
            return Err(failure(self.source, end, LogicErrorCode::InvalidSyntax));
        }
        let argument = |index: usize| arguments[index].clone();
        let (value, budget) = match op {
            "answer" | "answered" | "matrix_score" => (
                json!({"op":op,"question_id":self.reference(argument(0), Category::Question)?}),
                Budget::LEAF,
            ),
            "row_answered" | "row_answer" | "row_score" => (
                json!({
                    "op":op,
                    "question_id":self.reference(argument(0), Category::Question)?,
                    "row_id":self.reference(argument(1), Category::Row)?
                }),
                Budget::LEAF,
            ),
            "row_selected" => (
                json!({
                    "op":op,
                    "question_id":self.reference(argument(0), Category::Question)?,
                    "row_id":self.reference(argument(1), Category::Row)?,
                    "option_id":self.reference(argument(2), Category::Option)?
                }),
                Budget::LEAF,
            ),
            "number" => {
                let text = self.atom(argument(0))?;
                if text.as_rule() != Rule::string {
                    return Err(self.failure(&text, LogicErrorCode::InvalidSyntax));
                }
                (
                    json!({"op":op,"value":string(self.source, &text)?}),
                    Budget::LEAF,
                )
            }
            "selected" => (
                json!({
                    "op":op,
                    "question_id":self.reference(argument(0), Category::Question)?,
                    "option_id":self.reference(argument(1), Category::Option)?
                }),
                Budget::LEAF,
            ),
            "contains_any" | "contains_all" => (
                json!({
                    "op":op,
                    "question_id":self.reference(argument(0), Category::Question)?,
                    "option_ids":self.references(argument(1), Category::Option)?
                }),
                Budget::LEAF,
            ),
            "all" | "any" => {
                let mut expressions = Vec::with_capacity(arguments.len());
                let mut depth = 0;
                let mut nodes = 1;
                // 每加入一个参数就检查合计预算，与逐参数累计的原有极限行为一致。
                for argument in arguments {
                    let (value, child) = self.build(argument)?;
                    depth = depth.max(child.depth);
                    nodes += child.nodes;
                    let total = Budget {
                        depth: depth + 1,
                        nodes,
                    };
                    total.checked(self.source, offset)?;
                    expressions.push(value);
                }
                (
                    json!({"op":op,"expressions":expressions}),
                    Budget {
                        depth: depth + 1,
                        nodes,
                    },
                )
            }
            "coalesce" => {
                let (value, value_budget) = self.build(argument(0))?;
                let (fallback, fallback_budget) = self.build(argument(1))?;
                (
                    json!({"op":op,"value":value,"fallback":fallback}),
                    Budget::parent([value_budget, fallback_budget]),
                )
            }
            "contains" => {
                let (text, text_budget) = self.build(argument(0))?;
                let (substring, substring_budget) = self.build(argument(1))?;
                (
                    json!({"op":op,"text":text,"substring":substring}),
                    Budget::parent([text_budget, substring_budget]),
                )
            }
            "starts_with" => {
                let (text, text_budget) = self.build(argument(0))?;
                let (prefix, prefix_budget) = self.build(argument(1))?;
                (
                    json!({"op":op,"text":text,"prefix":prefix}),
                    Budget::parent([text_budget, prefix_budget]),
                )
            }
            "matches" => {
                // 正则原文必须是字符串字面量，不能由表达式在运行时拼装。
                let pattern = self.atom(argument(1))?;
                if pattern.as_rule() != Rule::string {
                    return Err(self.failure(&pattern, LogicErrorCode::InvalidSyntax));
                }
                let pattern = string(self.source, &pattern)?;
                let (text, text_budget) = self.build(argument(0))?;
                (
                    json!({"op":op,"text":text,"pattern":pattern}),
                    Budget::parent([text_budget]),
                )
            }
            "round" | "floor" | "ceil" => {
                let (value, child) = self.build(argument(0))?;
                let digits = if arguments.len() == 2 {
                    // 位数只接受非负整数字面量；小数点与指数形式在词法上就是数字，需显式拒绝。
                    let digits = self.atom(argument(1))?;
                    if digits.as_rule() != Rule::number
                        || !digits.as_str().bytes().all(|byte| byte.is_ascii_digit())
                    {
                        return Err(self.failure(&digits, LogicErrorCode::InvalidSyntax));
                    }
                    digits
                        .as_str()
                        .parse::<u8>()
                        .map_err(|_| self.failure(&digits, LogicErrorCode::InvalidSyntax))?
                } else {
                    0
                };
                (
                    json!({"op":op,"value":value,"digits":digits}),
                    Budget::parent([child]),
                )
            }
            _ => {
                let (value, child) = self.build(argument(0))?;
                (json!({"op":op,"value":value}), Budget::parent([child]))
            }
        };
        let budget = budget.checked(self.source, offset)?;
        Ok((value, budget))
    }

    fn compile(
        mut self,
        program: Pair<'a, Rule>,
        questions: &[Question],
    ) -> Result<DocumentLogic, LogicTextError> {
        let (declarations, mut logic) = self.header(program)?;
        let mut bound_ids = BTreeSet::new();
        let mut definitions = BTreeSet::new();
        let mut nodes = Vec::new();
        let mut entry = None;
        for declaration in declarations {
            let kind = declaration.as_rule();
            let offset = declaration.as_span().start();
            let mut fields = declaration.into_inner();
            match kind {
                Rule::binding => {
                    next(&mut fields);
                    let category = next(&mut fields);
                    let location = category.as_span().start();
                    let category = match category.as_str() {
                        "question" => Category::Question,
                        "option" => Category::Option,
                        "row" => Category::Row,
                        "variable" => Category::Variable,
                        _ => Category::Node,
                    };
                    let alias = next(&mut fields);
                    let raw = string(self.source, &next(&mut fields))?;
                    let source = self.source;
                    let id = crate::identity::parse(&raw).ok_or_else(|| {
                        failure(source, location, LogicErrorCode::InvalidReference)
                    })?;
                    match self.bindings.entry(alias.as_str()) {
                        Entry::Occupied(_) => {
                            return Err(failure(
                                source,
                                location,
                                LogicErrorCode::InvalidReference,
                            ));
                        }
                        Entry::Vacant(entry) => {
                            if !bound_ids.insert(id) {
                                return Err(failure(
                                    source,
                                    location,
                                    LogicErrorCode::InvalidReference,
                                ));
                            }
                            entry.insert(Binding {
                                category,
                                id,
                                offset,
                            });
                            self.binding_order.push(alias.as_str());
                        }
                    }
                }
                Rule::variable_definition => {
                    next(&mut fields);
                    let id = self.reference(next(&mut fields), Category::Variable)?;
                    if !definitions.insert(id) {
                        return Err(failure(
                            self.source,
                            offset,
                            LogicErrorCode::InvalidReference,
                        ));
                    }
                    let value_type = LogicValueType::from_name(next(&mut fields).as_str())
                        .ok_or_else(|| {
                            failure(self.source, offset, LogicErrorCode::InvalidSyntax)
                        })?;
                    self.locations
                        .push((Location::Variable(logic.variables.len()), offset));
                    logic.variables.push(ComputedVariable {
                        id,
                        value_type,
                        expression: self.expression(next(&mut fields))?,
                    });
                }
                Rule::question_rule => {
                    let rule_kind = next(&mut fields);
                    let question_id = self.reference(next(&mut fields), Category::Question)?;
                    let index = *self.rule_indices.entry(question_id).or_insert_with(|| {
                        logic.rules.push(QuestionRule {
                            question_id,
                            visible_if: None,
                            required_if: None,
                            validate: None,
                        });
                        logic.rules.len() - 1
                    });
                    let (slot, field) = match rule_kind.as_str() {
                        "visible" => (&mut logic.rules[index].visible_if, RuleField::Visible),
                        "required" => (&mut logic.rules[index].required_if, RuleField::Required),
                        _ => (&mut logic.rules[index].validate, RuleField::Validate),
                    };
                    if slot.is_some() {
                        return Err(failure(self.source, offset, LogicErrorCode::InvalidSyntax));
                    }
                    self.locations
                        .push((Location::Rule { index, field }, offset));
                    *slot = Some(self.expression(next(&mut fields))?);
                }
                Rule::entry => {
                    if entry.is_some() {
                        return Err(failure(self.source, offset, LogicErrorCode::InvalidSyntax));
                    }
                    next(&mut fields);
                    entry = Some(self.reference(next(&mut fields), Category::Node)?);
                    self.locations.push((Location::Flow, offset));
                }
                Rule::page | Rule::branch | Rule::end => {
                    next(&mut fields);
                    let id = self.reference(next(&mut fields), Category::Node)?;
                    if !definitions.insert(id) {
                        return Err(failure(
                            self.source,
                            offset,
                            LogicErrorCode::InvalidReference,
                        ));
                    }
                    self.locations.push((Location::Node(nodes.len()), offset));
                    let node = match kind {
                        Rule::page => FlowNode::Page {
                            id,
                            question_ids: self.references(next(&mut fields), Category::Question)?,
                            next: self.reference(next(&mut fields), Category::Node)?,
                        },
                        Rule::end => {
                            let outcome = if next(&mut fields).as_str() == "complete" {
                                FlowOutcome::Complete
                            } else {
                                FlowOutcome::ScreenOut
                            };
                            let message = match fields.next() {
                                Some(pair) => {
                                    self.locations.push((
                                        Location::EndMessage(nodes.len()),
                                        pair.as_span().start(),
                                    ));
                                    Some(string(self.source, &pair)?)
                                }
                                None => None,
                            };
                            FlowNode::End {
                                id,
                                outcome,
                                message,
                            }
                        }
                        _ => {
                            let mut branches = Vec::new();
                            let node_index = nodes.len();
                            let otherwise = loop {
                                let clause = next(&mut fields);
                                let kind = clause.as_rule();
                                let offset = clause.as_span().start();
                                let mut clause = clause.into_inner();
                                next(&mut clause);
                                if kind == Rule::otherwise {
                                    self.locations
                                        .push((Location::BranchOtherwise(node_index), offset));
                                    break self.reference(next(&mut clause), Category::Node)?;
                                }
                                let case = branches.len();
                                self.locations.push((
                                    Location::BranchCase {
                                        node: node_index,
                                        case,
                                    },
                                    offset,
                                ));
                                branches.push(FlowBranch {
                                    when: self.expression(next(&mut clause))?,
                                    target: self.reference(next(&mut clause), Category::Node)?,
                                });
                            };
                            FlowNode::Branch {
                                id,
                                branches,
                                otherwise,
                            }
                        }
                    };
                    nodes.push(node);
                }
                Rule::EOI => {}
                _ => unreachable!("声明必须来自已匹配的文法"),
            }
        }
        if !nodes.is_empty() || entry.is_some() {
            let entry = entry.ok_or_else(|| {
                failure(self.source, self.source.len(), LogicErrorCode::InvalidFlow)
            })?;
            logic.flow = Some(FlowDefinition { entry, nodes });
        }
        self.validate_bindings(questions, &definitions)?;
        self.finish(logic, questions)
    }

    /// 读取版本头，返回剩余声明和初始规则包。
    fn header(
        &self,
        program: Pair<'a, Rule>,
    ) -> Result<(Pairs<'a, Rule>, DocumentLogic), LogicTextError> {
        let mut declarations = program.into_inner();
        let header = next(&mut declarations);
        let mut header = header.into_inner();
        next(&mut header);
        let dsl = next(&mut header);
        next(&mut header);
        let semantics = next(&mut header);
        let logic = DocumentLogic {
            dsl_version: dsl
                .as_str()
                .parse()
                .map_err(|_| self.failure(&dsl, LogicErrorCode::InvalidSyntax))?,
            semantics_version: semantics
                .as_str()
                .parse()
                .map_err(|_| self.failure(&semantics, LogicErrorCode::InvalidSyntax))?,
            variables: Vec::new(),
            rules: Vec::new(),
            flow: None,
            aliases: BTreeMap::new(),
        };
        Ok((declarations, logic))
    }

    /// 按源码顺序校验每个别名都绑定到文档中真实存在的题目、选项、矩阵子行、变量或流程节点。
    fn validate_bindings(
        &self,
        questions: &[Question],
        definitions: &BTreeSet<Uuid>,
    ) -> Result<(), LogicTextError> {
        // 预先索引题目、选项（含矩阵列）与矩阵子行身份，绑定校验从逐项扫描降为集合查找。
        let mut question_ids = BTreeSet::new();
        let mut option_ids = BTreeSet::new();
        let mut row_ids = BTreeSet::new();
        for question in questions {
            question_ids.insert(question.id);
            match &question.kind {
                QuestionKind::SingleChoice { options }
                | QuestionKind::MultipleChoice { options, .. } => {
                    option_ids.extend(options.iter().map(|option| option.id));
                }
                QuestionKind::MatrixSingle { rows, columns } => {
                    row_ids.extend(rows.iter().map(|row| row.id));
                    option_ids.extend(columns.iter().map(|column| column.id));
                }
                _ => {}
            }
        }
        // 源码顺序与别名排序无关；第一条非法绑定决定诊断位置。
        for alias in &self.binding_order {
            let binding = self.bindings.get(*alias).expect("顺序表只记录已插入的别名");
            let valid = match binding.category {
                Category::Question => question_ids.contains(&binding.id),
                Category::Option => option_ids.contains(&binding.id),
                Category::Row => row_ids.contains(&binding.id),
                _ => definitions.contains(&binding.id),
            };
            if !valid {
                return Err(failure(
                    self.source,
                    binding.offset,
                    LogicErrorCode::InvalidReference,
                ));
            }
        }
        Ok(())
    }

    /// 编译规则包，失败时把错误路径映射回最具体的声明位置。
    fn finish(
        self,
        mut logic: DocumentLogic,
        questions: &[Question],
    ) -> Result<DocumentLogic, LogicTextError> {
        // 只保存格式化器无法自行还原的绑定别名：既不是默认名，也不是默认名让位于
        // 其它自定义别名后追加的后缀名，保证 parse(format(parse(t))) == parse(t)。
        let defaults: BTreeMap<_, _> = binding_targets(&logic, questions)
            .into_iter()
            .map(|target| (target.id, target.default))
            .collect();
        let custom: Vec<(Uuid, &str)> = self
            .binding_order
            .iter()
            .filter_map(|alias| {
                let binding = self.bindings.get(*alias).expect("顺序表只记录已插入的别名");
                let default = defaults.get(&binding.id)?.name();
                (default != *alias).then_some((binding.id, *alias))
            })
            .collect();
        let taken: BTreeSet<&str> = custom.iter().map(|(_, alias)| *alias).collect();
        logic.aliases = custom
            .iter()
            .filter(|(id, alias)| {
                unique_alias(defaults[id].name(), |name| {
                    name != *alias && taken.contains(name)
                }) != *alias
            })
            .map(|(id, alias)| (*id, (*alias).to_owned()))
            .collect();
        logic.compile(questions).map_err(|error| {
            // 成功路径只保留轻量位置枚举；仅在报错时格式化路径并选最长前缀。
            let offset = self
                .locations
                .iter()
                .filter_map(|(location, offset)| {
                    let path = location.path();
                    error
                        .path
                        .starts_with(path.as_str())
                        .then_some((path, *offset))
                })
                .max_by_key(|(path, _)| path.len())
                .map_or(0, |(_, offset)| offset);
            located(self.source, offset, error)
        })?;
        Ok(logic)
    }
}

/// 通过 pest 文法生成统一规则包，再执行身份绑定、类型与流程编译。
///
/// # Errors
/// 语法、引用、资源或语义无效时返回带行列及 AST 路径的诊断。
pub fn parse_logic_text(
    source: &str,
    questions: &[Question],
) -> Result<DocumentLogic, LogicTextError> {
    check_text_budget(source)?;
    let program = next(&mut parse(source, Rule::program)?);
    Compiler {
        source,
        bindings: BTreeMap::new(),
        binding_order: Vec::new(),
        rule_indices: BTreeMap::new(),
        locations: Vec::new(),
    }
    .compile(program, questions)
}

/// 文本文档中的一条别名绑定，供右侧速查栏展示。
#[derive(Debug, Serialize)]
pub struct LogicTextBinding {
    /// 绑定类别：`question` / `option` / `row` / `variable` / `node`。
    pub category: &'static str,
    /// 源码中的别名。
    pub alias: String,
    /// 解析后的非零身份。
    pub id: Uuid,
}

/// 文本工作台的诊断巡检结果。
///
/// 即使后续语句编译失败，也尽量返回已经扫描到的绑定，避免前端在报错时清空速查栏。
#[derive(Debug, Serialize)]
pub struct LogicTextInspection {
    /// 成功时复用本次编译的规则包，供拓扑预览与应用。
    pub logic: Option<DocumentLogic>,
    /// 已扫描到的合法绑定，按源码出现顺序。
    pub bindings: Vec<LogicTextBinding>,
    /// 完整编译失败时的领域错误；成功时为 `None`。
    pub error: Option<LogicTextError>,
    /// 错误在源码中的字节偏移。
    pub error_offset: Option<usize>,
    /// 从 1 开始的行号。
    pub line: Option<usize>,
    /// 从 1 开始的 Unicode 标量列号。
    pub column: Option<usize>,
}

/// 巡检文本 DSL：返回绑定速查表与可选诊断。
///
/// 绑定扫描独立于完整文法；多分支节点或后续语句报错时仍保留已识别的 `bind` 行。
#[must_use]
pub fn inspect_logic_text(source: &str, questions: &[Question]) -> LogicTextInspection {
    let bindings = scan_bindings(source);
    match parse_logic_text(source, questions) {
        Ok(logic) => LogicTextInspection {
            logic: Some(logic),
            bindings,
            error: None,
            error_offset: None,
            line: None,
            column: None,
        },
        Err(error) => LogicTextInspection {
            logic: None,
            bindings,
            error_offset: Some(offset_of(source, error.line, error.column)),
            line: Some(error.line),
            column: Some(error.column),
            error: Some(error),
        },
    }
}

/// 把从 1 开始的行列号换算回字节偏移；越界时退化为源码末尾。
fn offset_of(source: &str, line: usize, column: usize) -> usize {
    let mut current_line = 1;
    let mut current_column = 1;
    for (offset, character) in source.char_indices() {
        if current_line == line && current_column == column {
            return offset;
        }
        if character == '\n' {
            current_line += 1;
            current_column = 1;
        } else {
            current_column += 1;
        }
    }
    source.len()
}

/// 容错扫描 `bind` 语句；跳过注释与字符串，不依赖完整程序能否解析。
fn scan_bindings(source: &str) -> Vec<LogicTextBinding> {
    let mut bindings = Vec::new();
    let mut index = 0;
    while index < source.len() {
        index = skip_trivia(source, index);
        if source[index..].starts_with('"') {
            // 顶层字符串整体跳过，避免把字符串内容里的 bind 误认成声明。
            match read_string(source, index) {
                Some((_, after)) => {
                    index = after;
                    continue;
                }
                None => break,
            }
        }
        let Some((word, after)) = read_ident(source, index) else {
            index = next_char_boundary(source, index);
            continue;
        };
        index = after;
        if word != "bind" {
            continue;
        }
        let Some((category, after)) = read_ident(source, skip_trivia(source, after)) else {
            continue;
        };
        let Some((alias, after)) = read_ident(source, skip_trivia(source, after)) else {
            continue;
        };
        let cursor = skip_trivia(source, after);
        if !source[cursor..].starts_with('=') {
            continue;
        }
        let Some((raw, after)) = read_string(source, skip_trivia(source, cursor + 1)) else {
            continue;
        };
        let cursor = skip_trivia(source, after);
        if !source[cursor..].starts_with(';') {
            continue;
        }
        index = cursor + 1;
        let category = match category {
            "question" => "question",
            "option" => "option",
            "row" => "row",
            "variable" => "variable",
            "node" => "node",
            _ => continue,
        };
        let Ok(value) = serde_json::from_str::<String>(raw) else {
            continue;
        };
        if let Some(id) = crate::identity::parse(&value) {
            bindings.push(LogicTextBinding {
                category,
                alias: alias.to_owned(),
                id,
            });
        }
    }
    bindings
}

fn skip_trivia(source: &str, mut index: usize) -> usize {
    loop {
        let Some(rest) = source.get(index..) else {
            return source.len();
        };
        let Some(character) = rest.chars().next() else {
            return index;
        };
        if character.is_whitespace() {
            index += character.len_utf8();
        } else if rest.starts_with("//") {
            index = rest
                .find('\n')
                .map_or(source.len(), |position| index + position + 1);
        } else {
            return index;
        }
    }
}

fn next_char_boundary(source: &str, index: usize) -> usize {
    source
        .get(index..)
        .and_then(|rest| rest.chars().next())
        .map_or(source.len(), |character| index + character.len_utf8())
}

fn read_ident(source: &str, index: usize) -> Option<(&str, usize)> {
    let bytes = source.as_bytes();
    let first = *bytes.get(index)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut end = index + 1;
    while bytes
        .get(end)
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        end += 1;
    }
    Some((&source[index..end], end))
}

fn read_string(source: &str, index: usize) -> Option<(&str, usize)> {
    if !source.get(index..)?.starts_with('"') {
        return None;
    }
    let mut escaped = false;
    for (offset, character) in source[index..].char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            let end = index + offset + 1;
            return Some((&source[index..end], end));
        }
    }
    None
}

/// 默认别名的位置编号；只在真正需要名称时才格式化成字符串。
#[derive(Clone, Copy)]
enum DefaultAlias {
    Question(usize),
    Option(usize, usize),
    Row(usize, usize),
    Variable(usize),
    Node(usize),
}

impl DefaultAlias {
    fn name(self) -> String {
        match self {
            Self::Question(index) => format!("q{index}"),
            Self::Option(index, order) => format!("q{index}_o{order}"),
            Self::Row(index, order) => format!("q{index}_r{order}"),
            Self::Variable(index) => format!("v{index}"),
            Self::Node(index) => format!("n{index}"),
        }
    }
}

/// 绑定目标的实体类别；矩阵子行额外携带所属题目身份供插值使用。
#[derive(Clone, Copy)]
enum TargetKind {
    Question,
    Option,
    Row { question_id: Uuid },
    Variable,
    Node,
}

impl TargetKind {
    const fn category(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::Option => "option",
            Self::Row { .. } => "row",
            Self::Variable => "variable",
            Self::Node => "node",
        }
    }
}

/// 文本绑定目标：类别、身份与默认别名位置。
struct BindingTarget {
    kind: TargetKind,
    id: Uuid,
    default: DefaultAlias,
}

/// 按格式化器的绑定顺序枚举题目、选项、矩阵子行、矩阵列、变量与流程节点。
///
/// 解析端据此判断 `bind` 别名是否偏离默认名；两端共用同一顺序与命名规则。
fn binding_targets(logic: &DocumentLogic, questions: &[Question]) -> Vec<BindingTarget> {
    let mut targets = Vec::new();
    for (index, question) in questions.iter().enumerate() {
        targets.push(BindingTarget {
            kind: TargetKind::Question,
            id: question.id,
            default: DefaultAlias::Question(index + 1),
        });
        match &question.kind {
            QuestionKind::SingleChoice { options }
            | QuestionKind::MultipleChoice { options, .. } => {
                for (order, option) in options.iter().enumerate() {
                    targets.push(BindingTarget {
                        kind: TargetKind::Option,
                        id: option.id,
                        default: DefaultAlias::Option(index + 1, order + 1),
                    });
                }
            }
            QuestionKind::MatrixSingle { rows, columns } => {
                for (order, row) in rows.iter().enumerate() {
                    targets.push(BindingTarget {
                        kind: TargetKind::Row {
                            question_id: question.id,
                        },
                        id: row.id,
                        default: DefaultAlias::Row(index + 1, order + 1),
                    });
                }
                for (order, column) in columns.iter().enumerate() {
                    targets.push(BindingTarget {
                        kind: TargetKind::Option,
                        id: column.id,
                        default: DefaultAlias::Option(index + 1, order + 1),
                    });
                }
            }
            _ => {}
        }
    }
    for (index, variable) in logic.variables.iter().enumerate() {
        targets.push(BindingTarget {
            kind: TargetKind::Variable,
            id: variable.id,
            default: DefaultAlias::Variable(index + 1),
        });
    }
    if let Some(flow) = &logic.flow {
        for (index, node) in flow.nodes.iter().enumerate() {
            targets.push(BindingTarget {
                kind: TargetKind::Node,
                id: node.id(),
                default: DefaultAlias::Node(index + 1),
            });
        }
    }
    targets
}

/// 默认名被自定义别名占用时追加 `_2`、`_3`…，直到得到未占用的别名。
///
/// 默认名形如 `q1`、`q1_o1`、`q1_r1`、`v1`、`n1`，加后缀后不会与其它默认名相撞，
/// 因此只需避开自定义别名。
fn unique_alias(base: String, taken: impl Fn(&str) -> bool) -> String {
    if !taken(&base) {
        return base;
    }
    (2_u32..)
        .map(|suffix| format!("{base}_{suffix}"))
        .find(|candidate| !taken(candidate))
        .expect("后缀序列无限，必然找到未占用的别名")
}

/// 别名解析结果：区分实体类别，供动态文本插值等下游校验复用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResolvedAlias {
    Question(Uuid),
    Row { question_id: Uuid, row_id: Uuid },
    Variable(Uuid),
    Option(Uuid),
    Node(Uuid),
}

/// 解析文档内全部生效别名（别名字符串 → 实体类别与稳定身份）。
///
/// 若文档配置了 `logic`，沿用 `assign_aliases` 的完整映射（自定义别名优先，默认名冲突追加后缀）；
/// 若未配置 `logic`，按题目、选项、矩阵子行与矩阵列顺序生成默认位置名（`q1..qN`、`q1_r1..`、`q1_o1..`）。
pub(crate) fn resolve_document_aliases(
    logic: Option<&DocumentLogic>,
    questions: &[Question],
) -> BTreeMap<String, ResolvedAlias> {
    let mut resolved = BTreeMap::new();
    match logic {
        Some(logic) => {
            let targets = binding_targets(logic, questions);
            let mut aliases = assign_aliases(logic, &targets);
            for target in &targets {
                let name = aliases.remove(&target.id).expect("目标身份已分配别名");
                let entry = match target.kind {
                    TargetKind::Question => ResolvedAlias::Question(target.id),
                    TargetKind::Option => ResolvedAlias::Option(target.id),
                    TargetKind::Row { question_id } => ResolvedAlias::Row {
                        question_id,
                        row_id: target.id,
                    },
                    TargetKind::Variable => ResolvedAlias::Variable(target.id),
                    TargetKind::Node => ResolvedAlias::Node(target.id),
                };
                resolved.insert(name, entry);
            }
        }
        None => {
            for (index, question) in questions.iter().enumerate() {
                resolved.insert(
                    DefaultAlias::Question(index + 1).name(),
                    ResolvedAlias::Question(question.id),
                );
                match &question.kind {
                    QuestionKind::SingleChoice { options }
                    | QuestionKind::MultipleChoice { options, .. } => {
                        for (order, option) in options.iter().enumerate() {
                            resolved.insert(
                                DefaultAlias::Option(index + 1, order + 1).name(),
                                ResolvedAlias::Option(option.id),
                            );
                        }
                    }
                    QuestionKind::MatrixSingle { rows, columns } => {
                        for (order, row) in rows.iter().enumerate() {
                            resolved.insert(
                                DefaultAlias::Row(index + 1, order + 1).name(),
                                ResolvedAlias::Row {
                                    question_id: question.id,
                                    row_id: row.id,
                                },
                            );
                        }
                        for (order, column) in columns.iter().enumerate() {
                            resolved.insert(
                                DefaultAlias::Option(index + 1, order + 1).name(),
                                ResolvedAlias::Option(column.id),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    resolved
}

/// 分派最终别名：自定义别名优先，默认名与自定义别名冲突时追加后缀。
///
/// 调用方均已完成 `DocumentLogic::compile` 或 `CompilationContext::new` 全卷身份去重，
/// 目标身份必互不重复。
fn assign_aliases(logic: &DocumentLogic, targets: &[BindingTarget]) -> BTreeMap<Uuid, String> {
    // 只预占仍存在实体的自定义别名；已删除实体的别名不参与。
    let custom: BTreeSet<&str> = targets
        .iter()
        .filter_map(|target| logic.aliases.get(&target.id).map(String::as_str))
        .collect();
    let mut aliases = BTreeMap::new();
    for target in targets {
        let alias = match logic.aliases.get(&target.id) {
            Some(alias) => alias.clone(),
            None => unique_alias(target.default.name(), |name| custom.contains(name)),
        };
        assert!(
            aliases.insert(target.id, alias).is_none(),
            "编译期已保证全卷实体身份唯一"
        );
    }
    aliases
}

/// 文本序列化器：别名与单缓冲区按既定格式顺序填充，依赖 `DocumentLogic::compile` 已确立的不变量。
struct Formatter {
    aliases: BTreeMap<Uuid, String>,
    output: String,
}

impl Formatter {
    fn new(
        dsl_version: &Number,
        semantics_version: &Number,
        aliases: BTreeMap<Uuid, String>,
    ) -> Self {
        let mut output = String::with_capacity(256);
        write!(output, "dsl {dsl_version} semantics {semantics_version};")
            .expect("写入 String 不会失败");
        Self { aliases, output }
    }

    fn bind(&mut self, category: &str, id: Uuid) {
        let alias = &self.aliases[&id];
        self.output.push('\n');
        write!(self.output, "bind {category} {alias} = \"{id}\";").expect("写入 String 不会失败");
    }

    fn write_variable(&mut self, variable: &ComputedVariable) {
        let alias = &self.aliases[&variable.id];
        self.output.push('\n');
        write!(
            self.output,
            "let {alias}: {} = ",
            variable.value_type.as_str()
        )
        .expect("写入 String 不会失败");
        write_expression(&self.aliases, &mut self.output, &variable.expression);
        self.output.push(';');
    }

    fn write_rule(&mut self, keyword: &str, question_id: Uuid, raw: &Value) {
        let alias = &self.aliases[&question_id];
        self.output.push('\n');
        write!(self.output, "{keyword} {alias} = ").expect("写入 String 不会失败");
        write_expression(&self.aliases, &mut self.output, raw);
        self.output.push(';');
    }

    fn write_flow(&mut self, flow: &FlowDefinition) {
        let entry = &self.aliases[&flow.entry];
        self.output.push('\n');
        write!(self.output, "entry {entry};").expect("写入 String 不会失败");
        for node in &flow.nodes {
            self.output.push('\n');
            match node {
                FlowNode::Page {
                    id,
                    question_ids,
                    next,
                } => {
                    let node = &self.aliases[id];
                    let next = &self.aliases[next];
                    write!(self.output, "page {node} [").expect("写入 String 不会失败");
                    for (index, question_id) in question_ids.iter().enumerate() {
                        if index > 0 {
                            self.output.push_str(", ");
                        }
                        self.output.push_str(&self.aliases[question_id]);
                    }
                    write!(self.output, "] -> {next};").expect("写入 String 不会失败");
                }
                FlowNode::End {
                    id,
                    outcome,
                    message,
                } => {
                    let node = &self.aliases[id];
                    let outcome = match outcome {
                        FlowOutcome::Complete => "complete",
                        FlowOutcome::ScreenOut => "screen_out",
                    };
                    match message {
                        Some(text) => {
                            let quoted =
                                serde_json::to_string(text).expect("字符串 JSON 转义不会失败");
                            write!(self.output, "end {node} = {outcome} {quoted};")
                                .expect("写入 String 不会失败");
                        }
                        None => {
                            write!(self.output, "end {node} = {outcome};")
                                .expect("写入 String 不会失败");
                        }
                    }
                }
                FlowNode::Branch {
                    id,
                    branches,
                    otherwise,
                } => {
                    let node = &self.aliases[id];
                    write!(self.output, "branch {node} {{").expect("写入 String 不会失败");
                    for branch in branches {
                        self.output.push_str("\n  when ");
                        write_expression(&self.aliases, &mut self.output, &branch.when);
                        self.output.push_str(" -> ");
                        self.output.push_str(&self.aliases[&branch.target]);
                        self.output.push(';');
                    }
                    self.output.push_str("\n  else -> ");
                    self.output.push_str(&self.aliases[otherwise]);
                    self.output.push_str(";\n}");
                }
            }
        }
    }
}

/// 将已通过编译校验的身份字符串解析为对应别名。
fn ref_alias<'a>(aliases: &'a BTreeMap<Uuid, String>, raw: &str) -> &'a str {
    let id = crate::identity::parse(raw).expect("已通过 compile 校验的身份引用必须是合法 UUID");
    &aliases[&id]
}

/// 按类型化 AST 递归写出表达式；调用前已通过 `DocumentLogic::compile` 完整校验。
fn write_expression(aliases: &BTreeMap<Uuid, String>, output: &mut String, raw: &Value) {
    let expression =
        Expression::deserialize(raw).expect("表达式已通过 DocumentLogic::compile 校验");
    write_typed_expression(aliases, output, &expression);
}

fn write_typed_expression(
    aliases: &BTreeMap<Uuid, String>,
    output: &mut String,
    expression: &Expression,
) {
    match expression {
        Expression::Boolean { value } => {
            output.push_str(if *value { "true" } else { "false" });
        }
        Expression::Number { value } => {
            let quoted = serde_json::to_string(value).expect("字符串 JSON 转义不会失败");
            write!(output, "number({quoted})").expect("写入 String 不会失败");
        }
        Expression::Text { value } => {
            let quoted = serde_json::to_string(value).expect("字符串 JSON 转义不会失败");
            output.push_str(&quoted);
        }
        Expression::Answer { question_id } => {
            write!(output, "answer({})", ref_alias(aliases, question_id))
                .expect("写入 String 不会失败");
        }
        Expression::Answered { question_id } => {
            write!(output, "answered({})", ref_alias(aliases, question_id))
                .expect("写入 String 不会失败");
        }
        Expression::MatrixScore { question_id } => {
            write!(output, "matrix_score({})", ref_alias(aliases, question_id))
                .expect("写入 String 不会失败");
        }
        Expression::RowAnswered {
            question_id,
            row_id,
        } => {
            write!(
                output,
                "row_answered({}, {})",
                ref_alias(aliases, question_id),
                ref_alias(aliases, row_id)
            )
            .expect("写入 String 不会失败");
        }
        Expression::RowAnswer {
            question_id,
            row_id,
        } => {
            write!(
                output,
                "row_answer({}, {})",
                ref_alias(aliases, question_id),
                ref_alias(aliases, row_id)
            )
            .expect("写入 String 不会失败");
        }
        Expression::RowScore {
            question_id,
            row_id,
        } => {
            write!(
                output,
                "row_score({}, {})",
                ref_alias(aliases, question_id),
                ref_alias(aliases, row_id)
            )
            .expect("写入 String 不会失败");
        }
        Expression::RowSelected {
            question_id,
            row_id,
            option_id,
        } => {
            write!(
                output,
                "row_selected({}, {}, {})",
                ref_alias(aliases, question_id),
                ref_alias(aliases, row_id),
                ref_alias(aliases, option_id)
            )
            .expect("写入 String 不会失败");
        }
        Expression::Variable { variable_id } => {
            output.push_str(ref_alias(aliases, variable_id));
        }
        Expression::Option { option_id } => {
            output.push_str(ref_alias(aliases, option_id));
        }
        Expression::Selected {
            question_id,
            option_id,
        } => {
            write!(
                output,
                "selected({}, {})",
                ref_alias(aliases, question_id),
                ref_alias(aliases, option_id)
            )
            .expect("写入 String 不会失败");
        }
        Expression::ContainsAny {
            question_id,
            option_ids,
        } => write_option_set(aliases, output, "contains_any", question_id, option_ids),
        Expression::ContainsAll {
            question_id,
            option_ids,
        } => write_option_set(aliases, output, "contains_all", question_id, option_ids),
        Expression::Not { expression } => {
            output.push_str("!(");
            write_typed_expression(aliases, output, expression);
            output.push(')');
        }
        Expression::All { expressions } => {
            write_logical_group(aliases, output, "all", expressions);
        }
        Expression::Any { expressions } => {
            write_logical_group(aliases, output, "any", expressions);
        }
        Expression::Coalesce { value, fallback } => {
            output.push_str("coalesce(");
            write_typed_expression(aliases, output, value);
            output.push_str(", ");
            write_typed_expression(aliases, output, fallback);
            output.push(')');
        }
        Expression::Length { value } => {
            output.push_str("length(");
            write_typed_expression(aliases, output, value);
            output.push(')');
        }
        Expression::If {
            condition,
            then_branch,
            else_branch,
        } => {
            output.push_str("if ");
            write_typed_expression(aliases, output, condition);
            output.push_str(" then ");
            write_typed_expression(aliases, output, then_branch);
            output.push_str(" else ");
            write_typed_expression(aliases, output, else_branch);
            output.push_str(" end");
        }
        Expression::Negate { value } => {
            output.push_str("-(");
            write_typed_expression(aliases, output, value);
            output.push(')');
        }
        Expression::Contains { text, substring } => {
            output.push_str("contains(");
            write_typed_expression(aliases, output, text);
            output.push_str(", ");
            write_typed_expression(aliases, output, substring);
            output.push(')');
        }
        Expression::StartsWith { text, prefix } => {
            output.push_str("starts_with(");
            write_typed_expression(aliases, output, text);
            output.push_str(", ");
            write_typed_expression(aliases, output, prefix);
            output.push(')');
        }
        Expression::Matches { text, pattern } => {
            let quoted = serde_json::to_string(pattern).expect("字符串 JSON 转义不会失败");
            output.push_str("matches(");
            write_typed_expression(aliases, output, text);
            write!(output, ", {quoted})").expect("写入 String 不会失败");
        }
        Expression::Round { value, digits } => {
            write_rounding(aliases, output, "round", value, digits);
        }
        Expression::Floor { value, digits } => {
            write_rounding(aliases, output, "floor", value, digits);
        }
        Expression::Ceil { value, digits } => {
            write_rounding(aliases, output, "ceil", value, digits);
        }
        Expression::Compare {
            comparison,
            left,
            right,
        } => {
            let operator = match comparison {
                Comparison::Eq => "==",
                Comparison::Ne => "!=",
                Comparison::Lt => "<",
                Comparison::Le => "<=",
                Comparison::Gt => ">",
                Comparison::Ge => ">=",
            };
            output.push('(');
            write_typed_expression(aliases, output, left);
            write!(output, " {operator} ").expect("写入 String 不会失败");
            write_typed_expression(aliases, output, right);
            output.push(')');
        }
        Expression::Arithmetic {
            operator,
            left,
            right,
        } => {
            let symbol = match operator {
                Arithmetic::Add => "+",
                Arithmetic::Subtract => "-",
                Arithmetic::Multiply => "*",
                Arithmetic::Divide => "/",
            };
            output.push('(');
            write_typed_expression(aliases, output, left);
            write!(output, " {symbol} ").expect("写入 String 不会失败");
            write_typed_expression(aliases, output, right);
            output.push(')');
        }
    }
}

fn write_option_set(
    aliases: &BTreeMap<Uuid, String>,
    output: &mut String,
    op: &str,
    question_id: &str,
    option_ids: &[String],
) {
    write!(output, "{op}({}, [", ref_alias(aliases, question_id)).expect("写入 String 不会失败");
    for (index, option_id) in option_ids.iter().enumerate() {
        if index > 0 {
            output.push_str(", ");
        }
        output.push_str(ref_alias(aliases, option_id));
    }
    output.push_str("])");
}

fn write_logical_group(
    aliases: &BTreeMap<Uuid, String>,
    output: &mut String,
    op: &str,
    expressions: &[Expression],
) {
    output.push_str(op);
    output.push('(');
    for (index, child) in expressions.iter().enumerate() {
        if index > 0 {
            output.push_str(", ");
        }
        write_typed_expression(aliases, output, child);
    }
    output.push(')');
}

fn write_rounding(
    aliases: &BTreeMap<Uuid, String>,
    output: &mut String,
    op: &str,
    value: &Expression,
    digits: &Number,
) {
    let digits = digits
        .as_u64()
        .expect("已通过 compile 校验的取整位数必为非负整数");
    write!(output, "{op}(").expect("写入 String 不会失败");
    write_typed_expression(aliases, output, value);
    if digits > 0 {
        write!(output, ", {digits}").expect("写入 String 不会失败");
    }
    output.push(')');
}

/// 生成确定性的可读别名，绑定仍由 UUID 定义；常量原文与表达式分组保持不变。
///
/// # Errors
/// 编译预检失败或格式化结果超过文本字节上限时返回领域错误。
pub fn format_logic_text(
    logic: &DocumentLogic,
    questions: &[Question],
) -> Result<String, LogicError> {
    logic.compile(questions)?;
    let targets = binding_targets(logic, questions);
    let aliases = assign_aliases(logic, &targets);
    let mut formatter = Formatter::new(&logic.dsl_version, &logic.semantics_version, aliases);
    for target in &targets {
        formatter.bind(target.kind.category(), target.id);
    }
    // 绑定与定义之间、以及输出末尾各保留一个空行，对应原实现的 `lines.join("\n")`。
    formatter.output.push('\n');
    for variable in &logic.variables {
        formatter.write_variable(variable);
    }
    for rule in &logic.rules {
        for (raw, keyword) in [
            (&rule.visible_if, "visible"),
            (&rule.required_if, "required"),
            (&rule.validate, "validate"),
        ] {
            if let Some(raw) = raw {
                formatter.write_rule(keyword, rule.question_id, raw);
            }
        }
    }
    if let Some(flow) = &logic.flow {
        formatter.write_flow(flow);
    }
    formatter.output.push('\n');
    // 解析预检与格式化共用同一上限，保证生成的文本一定能被解析。
    if formatter.output.len() > MAX_LOGIC_TEXT_BYTES {
        return Err(error(LogicErrorCode::LimitExceeded, "$", None));
    }
    Ok(formatter.output)
}
