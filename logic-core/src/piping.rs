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

use crate::domain::{Document, Question, QuestionKind, canonical_zero};
use crate::flow::{FlowNode, FlowOutcome, FlowStructure};
use crate::logic::{LogicError, LogicErrorCode, LogicValue, error};
use crate::logic_document::{CompiledDocumentLogic, DocumentLogic};
use crate::logic_text::{ResolvedAlias, resolve_document_aliases};

/// 动态插值占位符指向的目标实体；仅允许引用普通题目、矩阵子行或计算变量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PipingTarget {
    Question(Uuid),
    MatrixRow { question_id: Uuid, row_id: Uuid },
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
    path: String,
    question_id: Option<Uuid>,
}

/// 展开后的 UTF-8 字节限额。单字段可容纳一次最大多选答案，整卷为结束语预留一份额度。
const FIELD_BYTES: usize = 128 * 1024;
const QUESTIONS_BYTES: usize = 1024 * 1024 - FIELD_BYTES;

#[derive(Debug, Default)]
pub(crate) struct RenderedQuestions {
    pub titles: BTreeMap<Uuid, String>,
    pub descriptions: BTreeMap<Uuid, String>,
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
    option_labels: BTreeMap<Uuid, (usize, usize)>,
}

pub(crate) struct Renderer<'a> {
    pub piping: &'a CompiledPiping,
    pub document: &'a Document,
    pub indices: &'a BTreeMap<Uuid, usize>,
    pub logic: &'a CompiledDocumentLogic,
    pub answers: &'a BTreeMap<Uuid, Value>,
    pub variables: &'a mut BTreeMap<Uuid, LogicValue>,
}

impl Renderer<'_> {
    /// 先检查下一段的字节数，再扩容。失败时保留已生成的题面供用户改答。
    pub fn render_questions(
        &mut self,
        visible: &[Uuid],
        output: &mut RenderedQuestions,
    ) -> Result<(), LogicError> {
        if self.piping.titles.is_empty() && self.piping.descriptions.is_empty() {
            return Ok(());
        }
        let mut remaining = QUESTIONS_BYTES;
        let mut failure = None;
        for &id in visible {
            for (templates, fields) in [
                (&self.piping.titles, &mut output.titles),
                (&self.piping.descriptions, &mut output.descriptions),
            ] {
                if let Some(template) = templates.get(&id) {
                    // 已知渲染失败时阻止页面退回未展开的模板，超限后不再继续扩容。
                    let text = if failure.is_some() {
                        String::new()
                    } else {
                        match self.render_template(template, remaining.min(FIELD_BYTES)) {
                            Ok(text) => text,
                            Err(mut err) => {
                                err.question_id = Some(id);
                                failure = Some(err);
                                String::new()
                            }
                        }
                    };
                    remaining -= text.len();
                    fields.insert(id, text);
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }

    /// 先渲染节点文案，再按完成状态决定是否采用问卷结束语。绝不返回原始模板。
    pub fn render_end(
        &mut self,
        index: usize,
        outcome: FlowOutcome,
        message: Option<&str>,
    ) -> Result<Option<String>, LogicError> {
        if let Some(raw) = message.filter(|s| !s.is_empty()) {
            let text = self.render_text(self.piping.end_messages.get(&index), raw)?;
            if !text.is_empty() {
                return Ok(Some(text));
            }
        }
        if outcome == FlowOutcome::Complete && !self.document.thank_you.is_empty() {
            let text =
                self.render_text(self.piping.thank_you.as_ref(), &self.document.thank_you)?;
            if !text.is_empty() {
                return Ok(Some(text));
            }
        }
        Ok(None)
    }

    fn render_text(
        &mut self,
        template: Option<&CompiledTemplate>,
        raw: &str,
    ) -> Result<String, LogicError> {
        match template {
            Some(template) => self.render_template(template, FIELD_BYTES),
            None => Ok(raw.to_owned()),
        }
    }

    fn render_template(
        &mut self,
        template: &CompiledTemplate,
        limit: usize,
    ) -> Result<String, LogicError> {
        let mut output = String::new();
        for segment in &template.segments {
            let rendered;
            let text = match segment {
                Segment::Literal(text) => text.as_str(),
                Segment::Placeholder { target, fallback } => {
                    rendered = match *target {
                        PipingTarget::Question(id) => {
                            let question = &self.document.questions[self.indices[&id]];
                            self.format_question_answer(question, self.answers.get(&id))
                        }
                        PipingTarget::MatrixRow {
                            question_id,
                            row_id,
                        } => self.format_matrix_row_answer(self.answers.get(&question_id), row_id),
                        PipingTarget::Variable(id) => {
                            let value =
                                self.logic
                                    .evaluate_variable(id, self.answers, self.variables)?;
                            self.format_logic_value(&value)
                        }
                    };
                    rendered.as_deref().or(fallback.as_deref()).unwrap_or("")
                }
            };
            if text.len() > limit - output.len() {
                return Err(error(
                    LogicErrorCode::LimitExceeded,
                    &template.path,
                    template.question_id,
                ));
            }
            output.push_str(text);
        }
        Ok(output)
    }

    fn label(&self, id: Uuid) -> &str {
        let (question, index) = self.piping.option_labels[&id];
        match &self.document.questions[question].kind {
            QuestionKind::SingleChoice { options }
            | QuestionKind::MultipleChoice { options, .. } => &options[index].label,
            QuestionKind::MatrixSingle { columns, .. } => &columns[index].label,
            _ => unreachable!("选项索引只指向选择题或矩阵量表列"),
        }
    }

    fn format_matrix_row_answer(&self, value: Option<&Value>, row_id: Uuid) -> Option<String> {
        let map = value?
            .as_object()
            .expect("projection.answers 已由 normalize_answer 规范化，矩阵答案必为 JSON 对象");
        let mut buf = Uuid::encode_buffer();
        let row_key = row_id.hyphenated().encode_lower(&mut buf);
        let column_id = map
            .get(row_key)?
            .as_str()
            .and_then(crate::identity::parse)
            .expect("projection.answers 已由 normalize_answer 规范化，矩阵列值必为合法 UUID");
        Some(self.label(column_id).to_owned())
    }

    fn format_question_answer(&self, question: &Question, value: Option<&Value>) -> Option<String> {
        let value = value?;
        match &question.kind {
            QuestionKind::SingleChoice { .. } => {
                let option_id = value.as_str().and_then(crate::identity::parse).expect(
                    "projection.answers 已由 normalize_answer 规范化，单选答案必为合法 UUID",
                );
                Some(self.label(option_id).to_owned())
            }
            QuestionKind::MultipleChoice { .. } => {
                let items = value
                    .as_array()
                    .expect("projection.answers 已由 normalize_answer 规范化，多选答案必为数组");
                assert!(
                    !items.is_empty(),
                    "projection.answers 已由 normalize_answer 规范化，多选答案必非空"
                );
                let ids: Vec<Uuid> = items
                    .iter()
                    .map(|item| {
                        item.as_str().and_then(crate::identity::parse).expect(
                            "projection.answers 已由 normalize_answer 规范化，多选项必为合法 UUID",
                        )
                    })
                    .collect();
                Some(self.join_choice_labels(&ids))
            }
            QuestionKind::Number { .. } | QuestionKind::Rating { .. } => {
                let number = value.as_f64().filter(|number| number.is_finite()).expect(
                    "projection.answers 已由 normalize_answer 规范化，数值答案必为有限数字",
                );
                Some(format_number(number))
            }
            QuestionKind::Text { .. } | QuestionKind::Textarea { .. } => Some(
                value
                    .as_str()
                    .expect("projection.answers 已由 normalize_answer 规范化，文本答案必为字符串")
                    .to_owned(),
            ),
            QuestionKind::MatrixSingle { .. } => {
                unreachable!("编译期已禁止直接对矩阵整题插值，只允许插值矩阵子行")
            }
        }
    }

    fn format_logic_value(&self, value: &LogicValue) -> Option<String> {
        match value {
            LogicValue::Missing => None,
            LogicValue::Boolean(flag) => Some(if *flag { "是" } else { "否" }.to_owned()),
            LogicValue::Number(number) => Some(format_number(*number)),
            LogicValue::Text(text) => Some(text.clone()),
            LogicValue::Choice(option_id) => Some(self.label(*option_id).to_owned()),
            LogicValue::Choices(option_ids) => Some(self.join_choice_labels(option_ids)),
        }
    }

    /// 按问卷选项显示顺序以中文顿号拼接选中项显示文字。
    fn join_choice_labels(&self, option_ids: &[Uuid]) -> String {
        let mut ordered = option_ids.to_vec();
        ordered.sort_unstable_by_key(|id| self.piping.option_labels[id]);
        let mut joined = String::new();
        for (index, id) in ordered.into_iter().enumerate() {
            let label = self.label(id);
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

    let aliases = resolve_document_aliases(logic, questions);
    let positions: BTreeMap<Uuid, usize> = questions
        .iter()
        .enumerate()
        .map(|(index, question)| (question.id, index))
        .collect();
    let mut option_labels = BTreeMap::new();
    for (question_index, question) in questions.iter().enumerate() {
        match &question.kind {
            QuestionKind::SingleChoice { options }
            | QuestionKind::MultipleChoice { options, .. } => {
                for (option_index, option) in options.iter().enumerate() {
                    option_labels.insert(option.id, (question_index, option_index));
                }
            }
            QuestionKind::MatrixSingle { columns, .. } => {
                for (column_index, column) in columns.iter().enumerate() {
                    option_labels.insert(column.id, (question_index, column_index));
                }
            }
            _ => {}
        }
    }

    let context = CompileContext {
        questions,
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
        // 动态节点文案也可能渲染为空，此时同样会使用问卷结束语，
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
                            || end_messages.get(&index).is_some_and(|template| {
                                !template.segments.iter().any(|part| matches!(part, Segment::Literal(_)))
                            })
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
    questions: &'a [Question],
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
                        Some(ResolvedAlias::Question(id)) => {
                            // 矩阵整题不能直接插值，需引用具体子行别名（如 `q1_r1`）或计算变量。
                            if matches!(
                                self.questions[self.positions[&id]].kind,
                                QuestionKind::MatrixSingle { .. }
                            ) {
                                return Err(error(
                                    LogicErrorCode::InvalidReference,
                                    path,
                                    question_id,
                                ));
                            }
                            PipingTarget::Question(id)
                        }
                        Some(ResolvedAlias::Row {
                            question_id: matrix_question_id,
                            row_id,
                        }) => PipingTarget::MatrixRow {
                            question_id: matrix_question_id,
                            row_id,
                        },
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
            path: path.to_owned(),
            question_id,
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
            PipingTarget::Question(id)
            | PipingTarget::MatrixRow {
                question_id: id, ..
            } => self.positions[&id] >= current_pos,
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
            PipingTarget::Question(id)
            | PipingTarget::MatrixRow {
                question_id: id, ..
            } => !allowed_dominators.contains(&structure.pages[&id]),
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

/// 编辑器计算问卷结束语候选时，使用与编译期相同的字面量判定。
#[must_use]
pub fn piping_can_be_empty(source: &str) -> bool {
    source.is_empty()
        || (source.contains("{{")
            && parse_raw_segments(source, "$", None).is_ok_and(|parts| {
                parts
                    .iter()
                    .all(|part| matches!(part, RawSegment::Placeholder { .. }))
            }))
}

/// 结构编辑只改写占位符内的别名，保留作者输入的空白、转义和 JSON 兜底原文。
#[must_use]
pub fn rewrite_piping_aliases(source: &str, changes: &BTreeMap<String, String>) -> String {
    let mut start = 0;
    let mut cursor = 0;
    let mut result = String::new();
    while let Some(offset) = source[cursor..].find("{{") {
        let open = cursor + offset;
        cursor = open + 2;
        if source[..open].ends_with('\\') {
            continue;
        }
        let Ok((alias, _, end)) = parse_placeholder(source, cursor, "$", None) else {
            // 草稿可以包含尚未写完的占位符，继续处理后面的独立引用。
            continue;
        };
        if let Some(replacement) = changes.get(alias) {
            let name = skip_whitespace(source, cursor);
            result.push_str(&source[start..name]);
            result.push_str(replacement);
            start = name + alias.len();
        }
        cursor = end;
    }
    result.push_str(&source[start..]);
    result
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
