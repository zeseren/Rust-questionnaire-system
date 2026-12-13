//! 动态文本插值（Piping）编译器与纯文本求值器。
//!
//! 支持在题目标题、题目说明、结束节点自定义文案与问卷级 `thank_you` 中使用：
//! - `{{ alias }}`：读取前置题目答案或计算变量值并格式化为可读文本；
//! - `{{ alias | "默认文案" }}`：缺失值时回退到指定默认文案，并在流程合流处放行；
//! - `\{{`：字面量转义为 `{{`，不触发插值解析。
//!
//! 静态安全检查完全复用 `logic_text` 别名解析、`logic_document` 依赖展开与 `flow` 支配集。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::Value;
use uuid::Uuid;

use crate::domain::{Question, QuestionKind, canonical_zero};
use crate::flow::{FlowNode, FlowOutcome, FlowStructure};
use crate::logic::{LogicError, LogicErrorCode, LogicValue, error};
use crate::logic_document::{CompiledDocumentLogic, DocumentLogic};
use crate::logic_text::{ResolvedAlias, resolve_document_aliases};

/// 动态插值占位符指向的目标实体；仅允许引用题目或计算变量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PipingTarget {
    Question(Uuid),
    Variable(Uuid),
}

/// 已编译模板的单个片段。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Literal(String),
    Placeholder {
        target: PipingTarget,
        fallback: Option<String>,
    },
}

/// 完成语法、别名、前向顺序与合流支配性检查的单条模板。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompiledTemplate {
    segments: Box<[Segment]>,
}

/// 整份问卷文档的动态插值编译结果；无模板文档零分配。
#[derive(Debug, Default)]
pub(crate) struct CompiledPiping {
    /// 含模板的题目标题（稀疏：仅存含 `{{` 的题目）。
    titles: BTreeMap<Uuid, CompiledTemplate>,
    /// 含模板的题目说明（稀疏：仅存含 `{{` 的题目）。
    descriptions: BTreeMap<Uuid, CompiledTemplate>,
    /// 含模板的结束节点自定义文案（键为流程节点下标）。
    end_messages: BTreeMap<usize, CompiledTemplate>,
    /// 含模板的问卷级结束语 `Document.thank_you`。
    thank_you: Option<CompiledTemplate>,
    /// 选项显示顺序与可读标签索引，供单选/多选及选择型计算变量格式化复用。
    option_labels: BTreeMap<Uuid, (usize, String)>,
}

impl CompiledPiping {
    /// 文档是否不包含任何动态插值或转义模板。
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.titles.is_empty()
            && self.descriptions.is_empty()
            && self.end_messages.is_empty()
            && self.thank_you.is_none()
    }

    /// 渲染全部可见且带模板的题目标题与说明（无模板题目不写入，保持稀疏）。
    pub(crate) fn render_visible_questions(
        &self,
        questions: &[Question],
        question_indices: &BTreeMap<Uuid, usize>,
        logic: &CompiledDocumentLogic,
        visible: &[Uuid],
        answers: &BTreeMap<Uuid, Value>,
        variables: &mut BTreeMap<Uuid, LogicValue>,
    ) -> (BTreeMap<Uuid, String>, BTreeMap<Uuid, String>) {
        if self.titles.is_empty() && self.descriptions.is_empty() {
            return (BTreeMap::new(), BTreeMap::new());
        }
        let mut rendered_titles = BTreeMap::new();
        let mut rendered_descriptions = BTreeMap::new();
        for &question_id in visible {
            if let Some(template) = self.titles.get(&question_id) {
                rendered_titles.insert(
                    question_id,
                    self.render_template(
                        template,
                        questions,
                        question_indices,
                        logic,
                        answers,
                        variables,
                    ),
                );
            }
            if let Some(template) = self.descriptions.get(&question_id) {
                rendered_descriptions.insert(
                    question_id,
                    self.render_template(
                        template,
                        questions,
                        question_indices,
                        logic,
                        answers,
                        variables,
                    ),
                );
            }
        }
        (rendered_titles, rendered_descriptions)
    }

    /// 渲染指定结束节点的自定义文案模板；该节点无模板时返回 `None`。
    pub(crate) fn render_end_message(
        &self,
        node_index: usize,
        questions: &[Question],
        question_indices: &BTreeMap<Uuid, usize>,
        logic: &CompiledDocumentLogic,
        answers: &BTreeMap<Uuid, Value>,
        variables: &mut BTreeMap<Uuid, LogicValue>,
    ) -> Option<String> {
        let template = self.end_messages.get(&node_index)?;
        Some(self.render_template(
            template,
            questions,
            question_indices,
            logic,
            answers,
            variables,
        ))
    }

    /// 渲染问卷级 `Document.thank_you` 模板；未含模板时返回 `None`。
    pub(crate) fn render_thank_you(
        &self,
        questions: &[Question],
        question_indices: &BTreeMap<Uuid, usize>,
        logic: &CompiledDocumentLogic,
        answers: &BTreeMap<Uuid, Value>,
        variables: &mut BTreeMap<Uuid, LogicValue>,
    ) -> Option<String> {
        let template = self.thank_you.as_ref()?;
        Some(self.render_template(
            template,
            questions,
            question_indices,
            logic,
            answers,
            variables,
        ))
    }

    fn render_template(
        &self,
        template: &CompiledTemplate,
        questions: &[Question],
        question_indices: &BTreeMap<Uuid, usize>,
        logic: &CompiledDocumentLogic,
        answers: &BTreeMap<Uuid, Value>,
        variables: &mut BTreeMap<Uuid, LogicValue>,
    ) -> String {
        let mut output = String::new();
        for segment in &template.segments {
            match segment {
                Segment::Literal(text) => output.push_str(text),
                Segment::Placeholder { target, fallback } => {
                    let rendered = match *target {
                        PipingTarget::Question(question_id) => {
                            let question = &questions[question_indices[&question_id]];
                            self.format_question_answer(question, answers.get(&question_id))
                        }
                        PipingTarget::Variable(variable_id) => {
                            match logic.evaluate_variable(variable_id, answers, variables) {
                                Ok(value) => self.format_logic_value(&value),
                                Err(_) => None,
                            }
                        }
                    };
                    match rendered {
                        Some(text) => output.push_str(&text),
                        None => {
                            if let Some(default_text) = fallback {
                                output.push_str(default_text);
                            }
                        }
                    }
                }
            }
        }
        output
    }

    fn format_question_answer(&self, question: &Question, value: Option<&Value>) -> Option<String> {
        let value = value.filter(|v| !v.is_null())?;
        match &question.kind {
            QuestionKind::SingleChoice { .. } => {
                let option_id = value.as_str().and_then(crate::identity::parse)?;
                self.option_labels
                    .get(&option_id)
                    .map(|(_, label)| label.clone())
            }
            QuestionKind::MultipleChoice { .. } => {
                let items = value.as_array()?;
                let ids: Vec<Uuid> = items
                    .iter()
                    .filter_map(|item| item.as_str().and_then(crate::identity::parse))
                    .collect();
                if ids.is_empty() {
                    return None;
                }
                Some(self.join_choice_labels(&ids))
            }
            QuestionKind::Number { .. } | QuestionKind::Rating { .. } => value
                .as_f64()
                .filter(|number| number.is_finite())
                .map(format_number),
            QuestionKind::Text { .. } | QuestionKind::Textarea { .. } => {
                value.as_str().map(str::to_owned)
            }
        }
    }

    fn format_logic_value(&self, value: &LogicValue) -> Option<String> {
        match value {
            LogicValue::Missing => None,
            LogicValue::Boolean(flag) => Some(if *flag { "是" } else { "否" }.to_owned()),
            LogicValue::Number(number) => Some(format_number(*number)),
            LogicValue::Text(text) => Some(text.clone()),
            LogicValue::Choice(option_id) => self
                .option_labels
                .get(option_id)
                .map(|(_, label)| label.clone()),
            LogicValue::Choices(option_ids) => Some(self.join_choice_labels(option_ids)),
        }
    }

    /// 按问卷选项显示顺序以中文顿号拼接选中项显示文字。
    fn join_choice_labels(&self, option_ids: &[Uuid]) -> String {
        let mut labels: Vec<(usize, &str)> = option_ids
            .iter()
            .filter_map(|id| {
                self.option_labels
                    .get(id)
                    .map(|(order, label)| (*order, label.as_str()))
            })
            .collect();
        labels.sort_by_key(|(order, _)| *order);
        let mut joined = String::new();
        for (index, (_, label)) in labels.into_iter().enumerate() {
            if index > 0 {
                joined.push('、');
            }
            joined.push_str(label);
        }
        joined
    }
}

/// 规范化数字纯文本格式：统一负零，整数不带 `.0`，小数保持标准十进制表示。
fn format_number(number: f64) -> String {
    let number = canonical_zero(number);
    let mut text = String::new();
    write!(text, "{number}").expect("写入 String 不会失败");
    text
}

/// 编译文档内所有动态插值模板并执行静态安全校验。
///
/// 当 `logic` 为 `None` 时仍支持默认位置别名（`q1..qN`）与严格前向引用检查；
/// 当 `flow_structure` 存在时额外执行支配节点合流安全检查。
pub(crate) fn compile_piping(
    questions: &[Question],
    thank_you: Option<&str>,
    logic: Option<&DocumentLogic>,
    compiled_logic: Option<&CompiledDocumentLogic>,
    flow_structure: Option<&FlowStructure>,
) -> Result<CompiledPiping, LogicError> {
    let has_any_template = questions
        .iter()
        .any(|question| question.title.contains("{{") || question.description.contains("{{"))
        || thank_you.is_some_and(|text| text.contains("{{"))
        || logic
            .and_then(|item| item.flow.as_ref())
            .is_some_and(|flow| {
                flow.nodes.iter().any(|node| {
                matches!(node, FlowNode::End { message: Some(text), .. } if text.contains("{{"))
            })
            });
    if !has_any_template {
        return Ok(CompiledPiping::default());
    }

    let aliases = resolve_document_aliases(logic, questions)?;
    let positions: BTreeMap<Uuid, usize> = questions
        .iter()
        .enumerate()
        .map(|(index, question)| (question.id, index))
        .collect();
    let mut option_labels = BTreeMap::new();
    let mut order = 0_usize;
    for question in questions {
        if let Some(options) = question.kind.options() {
            for option in options {
                option_labels.insert(option.id, (order, option.label.clone()));
                order += 1;
            }
        }
    }

    let context = CompileContext {
        aliases: &aliases,
        positions: &positions,
        compiled_logic,
        flow_structure,
    };

    let mut titles = BTreeMap::new();
    let mut descriptions = BTreeMap::new();
    for (index, question) in questions.iter().enumerate() {
        let allowed_dominators = flow_structure.map(|structure| {
            let page = structure.pages[&question.id];
            &structure.dominators[page]
        });
        if question.title.contains("{{") {
            let path = format!("$.questions[{index}].title");
            let compiled = context.compile_template(
                &question.title,
                &path,
                Some(question.id),
                Some(index),
                allowed_dominators,
            )?;
            titles.insert(question.id, compiled);
        }
        if question.description.contains("{{") {
            let path = format!("$.questions[{index}].description");
            let compiled = context.compile_template(
                &question.description,
                &path,
                Some(question.id),
                Some(index),
                allowed_dominators,
            )?;
            descriptions.insert(question.id, compiled);
        }
    }

    let mut end_messages = BTreeMap::new();
    if let Some(flow) = logic.and_then(|item| item.flow.as_ref()) {
        for (node_index, node) in flow.nodes.iter().enumerate() {
            if let FlowNode::End {
                message: Some(text),
                ..
            } = node
                && text.contains("{{")
            {
                let path = format!("$.logic.flow.nodes[{node_index}].message");
                let allowed_dominators =
                    flow_structure.map(|structure| &structure.dominators[node_index]);
                let compiled =
                    context.compile_template(text, &path, None, None, allowed_dominators)?;
                end_messages.insert(node_index, compiled);
            }
        }
    }

    let compiled_thank_you = if let Some(text) = thank_you
        && text.contains("{{")
    {
        // `Document.thank_you` 对所有未配置专属非空文案的 Complete 终点生效，
        // 有效支配集取这些终点的支配集交集。
        let thank_you_dominators = logic
            .and_then(|item| item.flow.as_ref())
            .zip(flow_structure)
            .and_then(|(flow, structure)| {
                let mut iter = flow.nodes.iter().enumerate().filter_map(|(index, node)| {
                    matches!(
                        node,
                        FlowNode::End {
                            outcome: FlowOutcome::Complete,
                            message,
                            ..
                        } if message.as_deref().is_none_or(str::is_empty)
                    )
                    .then_some(&structure.dominators[index])
                });
                let mut common = iter.next()?.clone();
                for dominators in iter {
                    common.retain(|node| dominators.contains(node));
                }
                Some(common)
            });
        Some(context.compile_template(
            text,
            "$.thank_you",
            None,
            None,
            thank_you_dominators.as_ref(),
        )?)
    } else {
        None
    };

    Ok(CompiledPiping {
        titles,
        descriptions,
        end_messages,
        thank_you: compiled_thank_you,
        option_labels,
    })
}

/// 便捷入口：为未配置 `logic` 的文档编译动态插值模板。
pub(crate) fn compile_plain_document(
    questions: &[Question],
    thank_you: &str,
) -> Result<CompiledPiping, LogicError> {
    compile_piping(questions, Some(thank_you), None, None, None)
}

struct CompileContext<'a> {
    aliases: &'a BTreeMap<String, ResolvedAlias>,
    positions: &'a BTreeMap<Uuid, usize>,
    compiled_logic: Option<&'a CompiledDocumentLogic>,
    flow_structure: Option<&'a FlowStructure>,
}

impl CompileContext<'_> {
    fn compile_template(
        &self,
        template: &str,
        path: &str,
        question_id: Option<Uuid>,
        max_question_pos: Option<usize>,
        allowed_dominators: Option<&BTreeSet<usize>>,
    ) -> Result<CompiledTemplate, LogicError> {
        let raw_segments = parse_raw_segments(template, path, question_id)?;
        let mut segments = Vec::with_capacity(raw_segments.len());
        for raw in raw_segments {
            match raw {
                RawSegment::Literal(text) => segments.push(Segment::Literal(text)),
                RawSegment::Placeholder { alias, fallback } => {
                    let target = match self.aliases.get(alias).copied() {
                        Some(ResolvedAlias::Question(id)) => PipingTarget::Question(id),
                        Some(ResolvedAlias::Variable(id)) => PipingTarget::Variable(id),
                        Some(ResolvedAlias::Option(_) | ResolvedAlias::Node(_)) | None => {
                            return Err(error(LogicErrorCode::InvalidReference, path, question_id));
                        }
                    };
                    if let Some(current_pos) = max_question_pos {
                        self.check_forward_reference(target, current_pos, path, question_id)?;
                    }
                    if fallback.is_none()
                        && let (Some(allowed), Some(structure)) =
                            (allowed_dominators, self.flow_structure)
                    {
                        self.check_dominance(target, allowed, structure, path, question_id)?;
                    }
                    segments.push(Segment::Placeholder { target, fallback });
                }
            }
        }
        Ok(CompiledTemplate {
            segments: segments.into_boxed_slice(),
        })
    }

    fn check_forward_reference(
        &self,
        target: PipingTarget,
        current_pos: usize,
        path: &str,
        question_id: Option<Uuid>,
    ) -> Result<(), LogicError> {
        let violates = match target {
            PipingTarget::Question(id) => self.positions[&id] >= current_pos,
            PipingTarget::Variable(id) => self
                .compiled_logic
                .expect("存在计算变量别名时必然已完成文档规则编译")
                .variable_question_dependencies(id)
                .iter()
                .any(|dep| self.positions[dep] >= current_pos),
        };
        if violates {
            return Err(error(LogicErrorCode::ForwardReference, path, question_id));
        }
        Ok(())
    }

    fn check_dominance(
        &self,
        target: PipingTarget,
        allowed_dominators: &BTreeSet<usize>,
        structure: &FlowStructure,
        path: &str,
        question_id: Option<Uuid>,
    ) -> Result<(), LogicError> {
        let unavailable = match target {
            PipingTarget::Question(id) => !allowed_dominators.contains(&structure.pages[&id]),
            PipingTarget::Variable(id) => structure.variable_reads[&id]
                .iter()
                .any(|dep| !allowed_dominators.contains(&structure.pages[dep])),
        };
        if unavailable {
            return Err(error(
                LogicErrorCode::UnavailableDependency,
                path,
                question_id,
            ));
        }
        Ok(())
    }
}

enum RawSegment<'a> {
    Literal(String),
    Placeholder {
        alias: &'a str,
        fallback: Option<String>,
    },
}

/// 线性单遍切分字面量、`\{{` 转义与 `{{ alias [| "fallback"] }}` 占位符。
fn parse_raw_segments<'a>(
    template: &'a str,
    path: &str,
    question_id: Option<Uuid>,
) -> Result<Vec<RawSegment<'a>>, LogicError> {
    let mut segments = Vec::new();
    let mut literal = String::new();
    let mut index = 0;

    while index < template.len() {
        let rest = &template[index..];
        if rest.starts_with(r"\{{") {
            literal.push_str("{{");
            index += 3;
            continue;
        }
        if rest.starts_with("{{") {
            if !literal.is_empty() {
                segments.push(RawSegment::Literal(std::mem::take(&mut literal)));
            }
            let (alias, fallback, next_index) =
                parse_placeholder(template, index + 2, path, question_id)?;
            segments.push(RawSegment::Placeholder { alias, fallback });
            index = next_index;
            continue;
        }
        let first_len = rest
            .chars()
            .next()
            .expect("循环条件保证剩余片段非空")
            .len_utf8();
        let advance = rest[first_len..]
            .find(['\\', '{'])
            .map_or(rest.len(), |offset| first_len + offset);
        literal.push_str(&rest[..advance]);
        index += advance;
    }
    if !literal.is_empty() {
        segments.push(RawSegment::Literal(literal));
    }
    Ok(segments)
}

fn parse_placeholder<'a>(
    template: &'a str,
    start: usize,
    path: &str,
    question_id: Option<Uuid>,
) -> Result<(&'a str, Option<String>, usize), LogicError> {
    let syntax_error = || error(LogicErrorCode::InvalidSyntax, path, question_id);
    let mut cursor = skip_whitespace(template, start);
    let (alias, after_alias) = read_identifier(template, cursor).ok_or_else(syntax_error)?;
    cursor = skip_whitespace(template, after_alias);
    if template[cursor..].starts_with("}}") {
        return Ok((alias, None, cursor + 2));
    }
    if !template[cursor..].starts_with('|') {
        return Err(syntax_error());
    }
    cursor = skip_whitespace(template, cursor + 1);
    let (raw_string, after_string) = read_json_string(template, cursor).ok_or_else(syntax_error)?;
    let fallback: String = serde_json::from_str(raw_string).map_err(|_| syntax_error())?;
    if fallback.contains('\0') {
        return Err(syntax_error());
    }
    cursor = skip_whitespace(template, after_string);
    if !template[cursor..].starts_with("}}") {
        return Err(syntax_error());
    }
    Ok((alias, Some(fallback), cursor + 2))
}

fn skip_whitespace(source: &str, mut index: usize) -> usize {
    while let Some(character) = source.get(index..).and_then(|rest| rest.chars().next()) {
        if character.is_whitespace() {
            index += character.len_utf8();
        } else {
            break;
        }
    }
    index
}

fn read_identifier(source: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = source.as_bytes();
    let first = *bytes.get(start)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut end = start + 1;
    while bytes
        .get(end)
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        end += 1;
    }
    Some((&source[start..end], end))
}

fn read_json_string(source: &str, start: usize) -> Option<(&str, usize)> {
    let rest = source.get(start..)?;
    if !rest.starts_with('"') {
        return None;
    }
    let mut escaped = false;
    for (offset, character) in rest.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            let end = start + offset + 1;
            return Some((&source[start..end], end));
        }
    }
    None
}
