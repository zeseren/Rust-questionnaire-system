//! 流程只能向前转换；改答按前置有效答案重算路径，回退不恢复已清除的答案。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domain::{Answer, Document, MAX_THANK_YOU_LENGTH, Question};
use crate::logic::{
    CompilationContext, CompiledExpression, LogicError, LogicErrorCode, LogicValue, LogicValueType,
    error,
};
use crate::logic_document::{CompiledDocumentLogic, rewrite};
use crate::piping::CompiledPiping;

/// 流程节点总数上限。
const MAX_FLOW_NODES: usize = 256;
/// 单个分支节点的条件数上限。
pub(crate) const MAX_BRANCHES: usize = 16;
/// 未配置流程时虚拟入口页面的身份。
const IMPLICIT_PAGE_ID: Uuid = Uuid::nil();
/// 未配置流程时虚拟结束节点的身份。
const IMPLICIT_END_ID: Uuid = Uuid::from_u128(1);

/// 节点数组采用拓扑顺序，入口必须是第一个页面。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowDefinition {
    /// 入口页面的稳定身份。
    #[serde(deserialize_with = "crate::identity::deserialize")]
    pub entry: Uuid,
    /// 页面、自动分支和结束节点。
    pub nodes: Vec<FlowNode>,
}

/// 按声明顺序匹配；未知条件阻止选择更低优先级的分支。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowBranch {
    /// 布尔表达式。
    pub when: Value,
    /// 后续节点身份。
    #[serde(deserialize_with = "crate::identity::deserialize")]
    pub target: Uuid,
}

/// 结束仅代表流程结果，不自动保存；调用方按 `outcome` 决定落库分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlowOutcome {
    /// 正常完成，计入有效完成样本。
    Complete,
    /// 筛选结束；按 `screen_out` 持久化，不计入有效完成样本分母。
    ScreenOut,
}

/// 流程节点使用封闭枚举，避免页面与结束状态同时成立。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FlowNode {
    /// 一页有序题目，点击下一步后才离开。
    Page {
        /// 页面身份。
        #[serde(deserialize_with = "crate::identity::deserialize")]
        id: Uuid,
        /// 题目身份；全流程恰好覆盖文档题目一次。
        #[serde(deserialize_with = "crate::identity::deserialize_vec")]
        question_ids: Vec<Uuid>,
        /// 下一节点。
        #[serde(deserialize_with = "crate::identity::deserialize")]
        next: Uuid,
    },
    /// 自动条件分支，必须有默认出口。
    Branch {
        /// 分支节点身份。
        #[serde(deserialize_with = "crate::identity::deserialize")]
        id: Uuid,
        /// 有优先级的条件列表。
        branches: Vec<FlowBranch>,
        /// 所有条件均为 false 时的出口。
        #[serde(deserialize_with = "crate::identity::deserialize")]
        otherwise: Uuid,
    },
    /// 终点节点：支持区分完成或甄别淘汰的自定义结束语。
    End {
        /// 终点身份。
        #[serde(deserialize_with = "crate::identity::deserialize")]
        id: Uuid,
        /// 结果种类。
        outcome: FlowOutcome,
        /// 可选节点级结束语，最多 1000 个 Unicode 标量值；缺省时回退到问卷级结束语或默认提示。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
}

impl FlowNode {
    pub(crate) fn id(&self) -> Uuid {
        match self {
            Self::Page { id, .. } | Self::Branch { id, .. } | Self::End { id, .. } => *id,
        }
    }
    fn targets(&self) -> Vec<Uuid> {
        match self {
            Self::Page { next, .. } => vec![*next],
            Self::Branch {
                branches,
                otherwise,
                ..
            } => branches
                .iter()
                .map(|branch| branch.target)
                .chain([*otherwise])
                .collect(),
            Self::End { .. } => Vec::new(),
        }
    }
}

impl FlowDefinition {
    pub(crate) fn expressions(&self) -> impl Iterator<Item = &Value> {
        self.nodes
            .iter()
            .flat_map(|node| match node {
                FlowNode::Branch { branches, .. } => branches.as_slice(),
                _ => &[],
            })
            .map(|branch| &branch.when)
    }

    /// 改写流程引用的身份，并返回旧节点身份到新身份的映射。
    pub fn renew_ids(
        &mut self,
        questions: &BTreeMap<Uuid, Uuid>,
        options: &BTreeMap<Uuid, Uuid>,
        variables: &BTreeMap<Uuid, Uuid>,
    ) -> BTreeMap<Uuid, Uuid> {
        let nodes: BTreeMap<_, _> = self
            .nodes
            .iter()
            .map(|node| (node.id(), Uuid::now_v7()))
            .collect();
        let remap = |id: &mut Uuid| {
            if let Some(next) = nodes.get(id) {
                *id = *next;
            }
        };
        remap(&mut self.entry);
        for node in &mut self.nodes {
            match node {
                FlowNode::Page {
                    id,
                    question_ids,
                    next,
                } => {
                    remap(id);
                    remap(next);
                    for id in question_ids {
                        if let Some(next) = questions.get(id) {
                            *id = *next;
                        }
                    }
                }
                FlowNode::Branch {
                    id,
                    branches,
                    otherwise,
                } => {
                    remap(id);
                    remap(otherwise);
                    for branch in branches {
                        remap(&mut branch.target);
                        rewrite(&mut branch.when, questions, options, variables);
                    }
                }
                FlowNode::End { id, .. } => remap(id),
            }
        }
        nodes
    }
}

#[derive(Debug)]
pub(crate) enum Node {
    Page {
        id: Uuid,
        questions: Vec<Uuid>,
        next: usize,
    },
    Branch {
        guards: Vec<(CompiledExpression, usize)>,
        otherwise: usize,
    },
    End {
        id: Uuid,
        outcome: FlowOutcome,
        message: Option<String>,
    },
}

/// 编译后的流程；节点数组按拓扑顺序紧凑存储。
#[derive(Debug)]
pub(crate) struct CompiledFlow {
    pub(crate) nodes: Box<[Node]>,
}

impl CompiledFlow {
    /// 未配置流程时的隐式单页流程。
    pub(crate) fn implicit(questions: &[Question]) -> Self {
        // 虚拟身份只存在于运行状态，不写入未配置 `logic` 的文档，也不改变版本指纹。
        Self {
            nodes: vec![
                Node::Page {
                    id: IMPLICIT_PAGE_ID,
                    questions: questions.iter().map(|question| question.id).collect(),
                    next: 1,
                },
                Node::End {
                    id: IMPLICIT_END_ID,
                    outcome: FlowOutcome::Complete,
                    message: None,
                },
            ]
            .into(),
        }
    }
    fn id(&self, index: usize) -> Uuid {
        match &self.nodes[index] {
            Node::Page { id, .. } | Node::End { id, .. } => *id,
            // 编译器不会把分支节点写入访问路径，路径身份只来自页面与结束节点。
            Node::Branch { .. } => unreachable!("分支节点不进入访问路径"),
        }
    }

    /// 把节点下标路径映射为稳定身份；提交重建与会话快照共用。
    fn ids(&self, path: &[usize]) -> Vec<Uuid> {
        path.iter().map(|index| self.id(*index)).collect()
    }
}

/// 流程结构错误共用同一路径与分类。
fn invalid_flow() -> LogicError {
    error(LogicErrorCode::InvalidFlow, "$.logic.flow", None)
}

/// 校验后的流程索引与依赖事实：页面归属、支配关系和变量必然读取集合。
pub(crate) struct FlowStructure {
    indices: BTreeMap<Uuid, usize>,
    pub(crate) pages: BTreeMap<Uuid, usize>,
    pub(crate) dominators: Vec<BTreeSet<usize>>,
    pub(crate) variable_reads: BTreeMap<Uuid, BTreeSet<Uuid>>,
}

impl FlowStructure {
    /// 按原有顺序完成结构校验与规则可用性检查，再交给节点编译。
    fn build(
        flow: &FlowDefinition,
        mut occupied: BTreeSet<Uuid>,
        logic: &CompiledDocumentLogic,
        questions: &[Question],
    ) -> Result<Self, LogicError> {
        if flow.nodes.len() > MAX_FLOW_NODES {
            return Err(error(LogicErrorCode::LimitExceeded, "$.logic.flow", None));
        }
        if !matches!(flow.nodes.first(), Some(FlowNode::Page { id, .. }) if *id == flow.entry) {
            return Err(invalid_flow());
        }
        let mut indices = BTreeMap::new();
        for (index, node) in flow.nodes.iter().enumerate() {
            if node.id().is_nil() || !occupied.insert(node.id()) {
                return Err(invalid_flow());
            }
            indices.insert(node.id(), index);
        }
        let mut flattened = Vec::new();
        let mut pages = BTreeMap::new();
        let mut predecessors = vec![Vec::new(); flow.nodes.len()];
        for (index, node) in flow.nodes.iter().enumerate() {
            if let FlowNode::Page { question_ids, .. } = node {
                if question_ids.is_empty() {
                    return Err(invalid_flow());
                }
                for id in question_ids {
                    flattened.push(*id);
                    pages.insert(*id, index);
                }
            }
            if let FlowNode::Branch { branches, .. } = node
                && (branches.is_empty() || branches.len() > MAX_BRANCHES)
            {
                return Err(invalid_flow());
            }
            for target in node.targets() {
                let next = indices.get(&target).ok_or_else(invalid_flow)?;
                if *next <= index {
                    return Err(invalid_flow());
                }
                predecessors[*next].push(index);
            }
        }
        if flattened
            != questions
                .iter()
                .map(|question| question.id)
                .collect::<Vec<_>>()
        {
            return Err(invalid_flow());
        }
        let dominators = dominators(&predecessors)?;
        // 变量按拓扑顺序展开：每个变量只依赖更早的变量，因此读取集合可逐层复用。
        let mut variable_reads = BTreeMap::new();
        for id in logic.variable_order() {
            variable_reads.insert(
                *id,
                logic
                    .variable_expression(*id)
                    .required_reads(&variable_reads),
            );
        }
        let structure = Self {
            indices,
            pages,
            dominators,
            variable_reads,
        };
        structure.check_rule_availability(logic)?;
        Ok(structure)
    }

    fn check_available(
        &self,
        expression: &CompiledExpression,
        node: usize,
        path: &str,
    ) -> Result<(), LogicError> {
        if expression
            .required_reads(&self.variable_reads)
            .iter()
            .any(|id| !self.dominators[node].contains(&self.pages[id]))
        {
            return Err(error(LogicErrorCode::UnavailableDependency, path, None));
        }
        Ok(())
    }

    /// 题目规则与流程分支共用同一可用性判定。
    fn check_rule_availability(&self, logic: &CompiledDocumentLogic) -> Result<(), LogicError> {
        for rule in logic.rules() {
            for (field, expression) in [
                ("visible_if", &rule.visible_if),
                ("required_if", &rule.required_if),
                ("validate", &rule.validate),
            ] {
                if let Some(expression) = expression {
                    self.check_available(
                        expression,
                        self.pages[&rule.question_id],
                        &format!("{}.{field}", rule.path),
                    )?;
                }
            }
        }
        Ok(())
    }
}

/// 按拓扑顺序求支配集合；非首节点必须有前驱，否则流程不可达。
fn dominators(predecessors: &[Vec<usize>]) -> Result<Vec<BTreeSet<usize>>, LogicError> {
    let mut dominators: Vec<BTreeSet<usize>> = Vec::with_capacity(predecessors.len());
    for (index, parents) in predecessors.iter().enumerate() {
        let mut common = if index == 0 {
            BTreeSet::new()
        } else {
            let Some(first) = parents.first() else {
                return Err(invalid_flow());
            };
            dominators[*first].clone()
        };
        for parent in parents {
            common.retain(|node| dominators[*parent].contains(node));
        }
        common.insert(index);
        dominators.push(common);
    }
    Ok(dominators)
}

/// 分支条件按声明顺序编译；首个失败诊断即停止，保持原有错误优先级。
fn compile_guards(
    branches: &[FlowBranch],
    index: usize,
    logic: &CompiledDocumentLogic,
    context: &CompilationContext,
    structure: &FlowStructure,
) -> Result<Vec<(CompiledExpression, usize)>, LogicError> {
    let mut guards = Vec::with_capacity(branches.len());
    for (branch_index, branch) in branches.iter().enumerate() {
        let path = format!("$.logic.flow.nodes[{index}].branches[{branch_index}].when");
        let expression = context
            .compile(&branch.when)
            .map_err(|failure| failure.relocate(&path))?;
        if expression.value_type() != LogicValueType::Boolean {
            return Err(error(LogicErrorCode::TypeMismatch, &path, None));
        }
        // 常量条件只能是不遮蔽后续分支的最后一条 true 分支。
        if let Some(literal) = expression.literal_boolean()
            && (!literal || branch_index + 1 < branches.len())
        {
            return Err(error(LogicErrorCode::InvalidFlow, &path, None));
        }
        if logic
            .dependencies(&expression)
            .iter()
            .any(|id| structure.pages[id] >= index)
        {
            return Err(error(LogicErrorCode::ForwardReference, &path, None));
        }
        structure.check_available(&expression, index, &path)?;
        guards.push((expression, structure.indices[&branch.target]));
    }
    Ok(guards)
}

pub(crate) fn compile_flow(
    flow: &FlowDefinition,
    occupied: BTreeSet<Uuid>,
    logic: &CompiledDocumentLogic,
    questions: &[Question],
    context: &CompilationContext,
) -> Result<(CompiledFlow, FlowStructure), LogicError> {
    let structure = FlowStructure::build(flow, occupied, logic, questions)?;
    let mut nodes = Vec::with_capacity(flow.nodes.len());
    for (index, node) in flow.nodes.iter().enumerate() {
        nodes.push(match node {
            FlowNode::Page {
                id,
                question_ids,
                next,
            } => Node::Page {
                id: *id,
                questions: question_ids.clone(),
                next: structure.indices[next],
            },
            FlowNode::End {
                id,
                outcome,
                message,
            } => {
                if let Some(text) = message {
                    validate_end_message(text, index)?;
                }
                Node::End {
                    id: *id,
                    outcome: *outcome,
                    message: message.clone(),
                }
            }
            FlowNode::Branch {
                branches,
                otherwise,
                ..
            } => Node::Branch {
                guards: compile_guards(branches, index, logic, context, &structure)?,
                otherwise: structure.indices[otherwise],
            },
        });
    }
    Ok((
        CompiledFlow {
            nodes: nodes.into(),
        },
        structure,
    ))
}

/// 校验结束节点自定义文案：拒绝空字符与超过 1000 个 Unicode 标量值的文本。
fn validate_end_message(text: &str, index: usize) -> Result<(), LogicError> {
    let path = || format!("$.logic.flow.nodes[{index}].message");
    for (count, character) in text.chars().enumerate() {
        if count == MAX_THANK_YOU_LENGTH {
            return Err(error(LogicErrorCode::LimitExceeded, &path(), None));
        }
        if character == '\0' {
            return Err(error(LogicErrorCode::InvalidSyntax, &path(), None));
        }
    }
    Ok(())
}

/// 题目身份到文档下标的一次性索引；流程编译保证页面题目都来自本文档。
pub(crate) fn index_questions(questions: &[Question]) -> BTreeMap<Uuid, usize> {
    questions
        .iter()
        .enumerate()
        .map(|(index, question)| (question.id, index))
        .collect()
}

/// 一个外部事件完整处理后才更新状态；答案使用与提交相同的 JSON 类型。
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FlowEvent {
    /// 修改当前页面上的可见题目。
    Change {
        /// 题目身份。
        #[serde(deserialize_with = "crate::identity::deserialize")]
        question_id: Uuid,
        /// 原始 JSON 答案，null 表示清空。
        value: Value,
    },
    /// 校验当前页面后前进。
    Next,
    /// 回到当前有效历史的上一页。
    Previous,
}

#[derive(Debug, Default)]
struct Projection {
    path: Vec<usize>,
    visible: Vec<Uuid>,
    required: Vec<Uuid>,
    answers: BTreeMap<Uuid, Value>,
    errors: BTreeMap<Uuid, LogicErrorCode>,
    error_messages: BTreeMap<Uuid, String>,
    route_error: Option<LogicErrorCode>,
}

impl Projection {
    /// 记录题目错误；同一题只看首个失败，后续失败不覆盖既有分类。
    fn fail(&mut self, id: Uuid, code: LogicErrorCode) {
        self.errors.entry(id).or_insert(code);
    }

    /// 取题目错误码并附上规范化说明，提交校验与会话前进共用同一拼装。
    fn answer_error(&self, id: Uuid) -> Option<LogicError> {
        let failure = error(*self.errors.get(&id)?, "$.answers", Some(id));
        Some(match self.error_messages.get(&id) {
            Some(message) => failure.with_message(message.clone()),
            None => failure,
        })
    }
}

/// 借用会话状态的只读快照。
///
/// 大字段直接借用会话内部集合，避免每次按键或翻页复制全部答案与错误；
/// 只有历史与路径需要按下标映射为节点身份。
#[derive(Debug, Serialize)]
pub struct FlowSnapshot<'a> {
    /// 当前页面或结束节点。
    pub current_node: Uuid,
    /// 只有真正前进到结束节点后才有结果。
    pub outcome: Option<FlowOutcome>,
    /// 抵达结束节点时的自定义结束语；未配置或尚未抵达结束节点时为 `None`。
    pub end_message: Option<&'a str>,
    /// 实际访问且仍有效的历史。
    pub history: Vec<Uuid>,
    /// 根据当前答案推导出的页面及结束节点路径。
    pub path: Vec<Uuid>,
    /// 当前路径上的可见题目。
    pub visible: &'a [Uuid],
    /// 当前可见且必填的题目，包含动态必填。
    pub required: &'a [Uuid],
    /// 已校验的有效答案。
    pub answers: &'a BTreeMap<Uuid, Value>,
    /// 可见题目的错误；隐藏题目不留错误。
    pub errors: &'a BTreeMap<Uuid, LogicErrorCode>,
    /// 答案规范化失败的具体说明；只含限制与格式，不含答案原文。
    pub error_messages: &'a BTreeMap<Uuid, String>,
    /// 路径末端的未决分支或计算错误。
    pub route_error: Option<LogicErrorCode>,
    /// 最近一次改答清除的题目身份。
    pub cleared: &'a [Uuid],
    /// 含动态插值模板的可见题目渲染后标题；无模板题目不写入。
    pub rendered_titles: BTreeMap<Uuid, String>,
    /// 含动态插值模板的可见题目渲染后说明；无模板题目不写入。
    pub rendered_descriptions: BTreeMap<Uuid, String>,
    /// 抵达终点时经动态插值后的最终结束语（含回退到 `Document.thank_you` 的结果）；未抵达终点时为 `None`。
    pub rendered_end_message: Option<String>,
}

/// 某题在最终有效路径上的适用性；跳过与可选未答不可混用。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnswerState {
    /// 适用且已有有效答案。
    Answered,
    /// 适用但未回答。
    Unanswered,
    /// 被显示规则或流程分支跳过。
    Skipped,
}

/// 最终答案的重建结果，不表示数据库已经保存答卷。
#[derive(Debug, Serialize)]
pub struct EvaluatedResponse {
    /// 用于存储与幂等比较的规范化答案。
    pub answers: BTreeMap<Uuid, Value>,
    /// 覆盖全部题目的适用性。
    pub question_states: BTreeMap<Uuid, AnswerState>,
    /// 从最终答案重建的路径，不是实际访问轨迹。
    pub path: Vec<Uuid>,
    /// 路径终点：正常完成或筛选结束；筛选结束同样可以持久化为正式记录。
    pub outcome: FlowOutcome,
    /// 抵达结束节点时的自定义结束语；未配置时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_message: Option<String>,
}

/// 已存储答案的重建结果：规范化答案与题目适用性（跳过路径分配）。
pub type StoredStates = (BTreeMap<Uuid, Value>, BTreeMap<Uuid, AnswerState>);

/// 一次性编译后的文档计划：题目下标、规则与流程都在此定型。
///
/// 计划不持有文档本身；求值时由调用方传入不可变文档，避免复制或自引用。
#[derive(Debug)]
pub(crate) struct CompiledPlan {
    questions: BTreeMap<Uuid, usize>,
    logic: CompiledDocumentLogic,
    flow: CompiledFlow,
    piping: CompiledPiping,
}

/// 持有共享文档句柄与编译计划；交互会话和服务端重建共用同一段顺序求值。
#[derive(Debug)]
pub struct FlowEvaluator {
    document: Arc<Document>,
    plan: CompiledPlan,
}

impl FlowEvaluator {
    /// 复制文档后编译；同一发布版本可复用此实例重建多份答卷。
    ///
    /// # Errors
    /// 草稿结构、规则或流程不合法时返回定位错误。
    pub fn new(document: &Document) -> Result<Self, LogicError> {
        Self::from_document(document.clone())
    }

    /// 取得文档所有权后编译，避免复制题面。
    ///
    /// # Errors
    /// 与 [`Self::new`] 相同。
    pub fn from_document(document: Document) -> Result<Self, LogicError> {
        document
            .validate_draft_fields()
            .map_err(|failure| error(LogicErrorCode::InvalidFlow, "$", failure.question_id))?;
        let (logic, piping) = document.compile_logic_and_piping()?;
        let plan = CompiledPlan::from_compiled(&document, logic, piping);
        Ok(Self {
            document: Arc::new(document),
            plan,
        })
    }

    /// 从入口重建最终答卷，不接受客户端历史或预先计算的可见题目。
    ///
    /// # Errors
    /// 重复/未知题目、不适用答案、校验失败或未决条件均拒绝；
    /// 到达筛选结束时返回 `Ok`，由调用方按 `outcome` 落库。
    pub fn evaluate_answers(&self, answers: Vec<Answer>) -> Result<EvaluatedResponse, LogicError> {
        self.plan.evaluate_answers(&self.document, answers)
    }

    /// 校验答案并返回规范化结果，跳过 `question_states` 与 `path` 的构建分配。
    ///
    /// # Errors
    /// 与 [`Self::evaluate_answers`] 相同。
    pub fn validate_answers_only(
        &self,
        answers: Vec<Answer>,
    ) -> Result<BTreeMap<Uuid, Value>, LogicError> {
        self.plan.validate_answers_only(&self.document, answers)
    }

    /// 从已存储答案重算规则并返回规范化答案与题目适用性，跳过路径构建。
    ///
    /// # Errors
    /// 与 [`Self::evaluate_answers`] 相同。
    pub fn evaluate_stored_states(
        &self,
        answers: &BTreeMap<Uuid, Value>,
    ) -> Result<StoredStates, LogicError> {
        self.plan.evaluate_stored_states(&self.document, answers)
    }
}

/// 通过校验的投影结果：可见题目集合、终点节点下标、终点结果与可选终点文案。
struct CheckedProjection<'a> {
    visible: BTreeSet<Uuid>,
    end_index: usize,
    outcome: FlowOutcome,
    end_message: Option<&'a str>,
}

impl CompiledPlan {
    /// 调用方保证文档已通过草稿字段校验（发布版本在发布边界已完成校验），
    /// 并传入该文档的编译结果与动态插值产物；未配置规则时 `logic` 为 `None`。
    pub(crate) fn from_compiled(
        document: &Document,
        logic: Option<CompiledDocumentLogic>,
        plain_piping: CompiledPiping,
    ) -> Self {
        let (logic, flow, piping) = match logic {
            Some(compiled) => compiled.into_flow_and_piping(&document.questions),
            None => (
                CompiledDocumentLogic::empty(),
                CompiledFlow::implicit(&document.questions),
                plain_piping,
            ),
        };
        Self {
            questions: index_questions(&document.questions),
            logic,
            flow,
            piping,
        }
    }

    /// 从入口重建最终答卷，不接受客户端历史或预先计算的可见题目。
    pub(crate) fn evaluate_answers(
        &self,
        document: &Document,
        answers: Vec<Answer>,
    ) -> Result<EvaluatedResponse, LogicError> {
        let inputs = self.collect_inputs(answers)?;
        self.finish(document, &inputs)
    }

    /// 校验答案并返回规范化结果，跳过 `question_states` 与 `path` 的构建分配。
    pub(crate) fn validate_answers_only(
        &self,
        document: &Document,
        answers: Vec<Answer>,
    ) -> Result<BTreeMap<Uuid, Value>, LogicError> {
        let inputs = self.collect_inputs(answers)?;
        let projection = self.project(document, &inputs);
        self.check_projection(document, &projection, &inputs)?;
        Ok(projection.answers)
    }

    /// 从已存储答案重算规则并返回规范化答案与题目适用性，跳过路径构建。
    ///
    /// 报告重建只消费答案与三态，不区分正常完成与筛选结束；`outcome` 由
    /// 提交入口 [`Self::evaluate_answers`] 单独返回，避免破坏只读报表的元组契约。
    pub(crate) fn evaluate_stored_states(
        &self,
        document: &Document,
        answers: &BTreeMap<Uuid, Value>,
    ) -> Result<StoredStates, LogicError> {
        let projection = self.project(document, answers);
        let checked = self.check_projection(document, &projection, answers)?;
        let states = Self::question_states(&document.questions, &projection, &checked.visible);
        Ok((projection.answers, states))
    }

    fn collect_inputs(&self, answers: Vec<Answer>) -> Result<BTreeMap<Uuid, Value>, LogicError> {
        let mut inputs = BTreeMap::new();
        for answer in answers {
            if !self.questions.contains_key(&answer.question_id) {
                return Err(error(
                    LogicErrorCode::InvalidReference,
                    "$.answers",
                    Some(answer.question_id),
                ));
            }
            if inputs.insert(answer.question_id, answer.value).is_some() {
                return Err(error(
                    LogicErrorCode::InvalidAnswer,
                    "$.answers",
                    Some(answer.question_id),
                ));
            }
        }
        Ok(inputs)
    }

    fn finish(
        &self,
        document: &Document,
        inputs: &BTreeMap<Uuid, Value>,
    ) -> Result<EvaluatedResponse, LogicError> {
        let projection = self.project(document, inputs);
        let checked = self.check_projection(document, &projection, inputs)?;
        let question_states =
            Self::question_states(&document.questions, &projection, &checked.visible);
        let end_message = self.render_evaluated_end_message(
            document,
            checked.end_index,
            checked.outcome,
            checked.end_message,
            &projection.answers,
        );
        Ok(EvaluatedResponse {
            answers: projection.answers,
            question_states,
            path: self.flow.ids(&projection.path),
            outcome: checked.outcome,
            end_message,
        })
    }

    /// 校验投影，错误顺序与提交路径完全一致；返回可见题目集合、终点节点下标、终点结果与可选终点文案。
    fn check_projection(
        &self,
        document: &Document,
        projection: &Projection,
        inputs: &BTreeMap<Uuid, Value>,
    ) -> Result<CheckedProjection<'_>, LogicError> {
        for question in &document.questions {
            if let Some(failure) = projection.answer_error(question.id) {
                return Err(failure);
            }
        }
        if let Some(code) = projection.route_error {
            return Err(error(code, "$.route", None));
        }
        let visible: BTreeSet<Uuid> = projection.visible.iter().copied().collect();
        for id in inputs.keys() {
            if !visible.contains(id) {
                return Err(error(
                    LogicErrorCode::InapplicableAnswer,
                    "$.answers",
                    Some(*id),
                ));
            }
        }
        let (end_index, outcome, end_message) = match projection
            .path
            .last()
            .copied()
            .map(|index| (index, &self.flow.nodes[index]))
        {
            Some((
                index,
                Node::End {
                    outcome, message, ..
                },
            )) => (index, *outcome, message.as_deref()),
            _ => return Err(error(LogicErrorCode::UnknownCondition, "$.route", None)),
        };
        Ok(CheckedProjection {
            visible,
            end_index,
            outcome,
            end_message,
        })
    }

    /// 渲染提交求值结果的最终结束语。
    ///
    /// - 节点配置了非空 `message` 时优先渲染节点模板（无模板时原样返回）；
    /// - 否则在 `Complete` 终点下，若问卷级 `Document.thank_you` 含插值模板，返回插值结果供回执展示；
    /// - 若无节点文案且 `thank_you` 不含模板，保持 `None` 以与无模板提交契约及服务端回退逻辑一致。
    fn render_evaluated_end_message(
        &self,
        document: &Document,
        end_index: usize,
        outcome: FlowOutcome,
        raw_end_message: Option<&str>,
        answers: &BTreeMap<Uuid, Value>,
    ) -> Option<String> {
        let mut variables = BTreeMap::new();
        if let Some(raw) = raw_end_message.filter(|text| !text.is_empty()) {
            return Some(
                self.piping
                    .render_end_message(
                        end_index,
                        &document.questions,
                        &self.questions,
                        &self.logic,
                        answers,
                        &mut variables,
                    )
                    .unwrap_or_else(|| raw.to_owned()),
            );
        }
        if outcome == FlowOutcome::Complete {
            return self.piping.render_thank_you(
                &document.questions,
                &self.questions,
                &self.logic,
                answers,
                &mut variables,
            );
        }
        None
    }

    /// 渲染会话快照的稀疏动态题干、说明与抵达终点时的最终结束语。
    fn render_snapshot_piping(
        &self,
        document: &Document,
        current: usize,
        visible: &[Uuid],
        answers: &BTreeMap<Uuid, Value>,
    ) -> (
        BTreeMap<Uuid, String>,
        BTreeMap<Uuid, String>,
        Option<String>,
    ) {
        let mut variables = BTreeMap::new();
        let (rendered_titles, rendered_descriptions) = if self.piping.is_empty() {
            (BTreeMap::new(), BTreeMap::new())
        } else {
            self.piping.render_visible_questions(
                &document.questions,
                &self.questions,
                &self.logic,
                visible,
                answers,
                &mut variables,
            )
        };
        let rendered_end_message = match &self.flow.nodes[current] {
            Node::End {
                outcome, message, ..
            } => {
                if let Some(raw) = message.as_deref().filter(|text| !text.is_empty()) {
                    Some(
                        self.piping
                            .render_end_message(
                                current,
                                &document.questions,
                                &self.questions,
                                &self.logic,
                                answers,
                                &mut variables,
                            )
                            .unwrap_or_else(|| raw.to_owned()),
                    )
                } else if *outcome == FlowOutcome::Complete && !document.thank_you.is_empty() {
                    Some(
                        self.piping
                            .render_thank_you(
                                &document.questions,
                                &self.questions,
                                &self.logic,
                                answers,
                                &mut variables,
                            )
                            .unwrap_or_else(|| document.thank_you.clone()),
                    )
                } else {
                    None
                }
            }
            _ => None,
        };
        (rendered_titles, rendered_descriptions, rendered_end_message)
    }

    fn question_states(
        questions: &[Question],
        projection: &Projection,
        visible: &BTreeSet<Uuid>,
    ) -> BTreeMap<Uuid, AnswerState> {
        questions
            .iter()
            .map(|question| {
                let state = if !visible.contains(&question.id) {
                    AnswerState::Skipped
                } else if projection.answers.contains_key(&question.id) {
                    AnswerState::Answered
                } else {
                    AnswerState::Unanswered
                };
                (question.id, state)
            })
            .collect()
    }

    fn project(&self, document: &Document, inputs: &BTreeMap<Uuid, Value>) -> Projection {
        // 路径最多覆盖全部流程节点，可见与必填题目最多覆盖全部题目；一次预分配避免扩容。
        let mut result = Projection {
            path: Vec::with_capacity(self.flow.nodes.len()),
            visible: Vec::with_capacity(document.questions.len()),
            required: Vec::with_capacity(document.questions.len()),
            ..Projection::default()
        };
        // 前置依赖规则保证：被当前表达式引用的变量所依赖的题目均已在前面求值定型，
        // 因此同一投影过程可安全复用计算变量缓存。
        let mut variables = BTreeMap::new();
        let mut current = 0;
        loop {
            match &self.flow.nodes[current] {
                Node::Page {
                    questions, next, ..
                } => {
                    result.path.push(current);
                    for id in questions {
                        self.project_question(document, inputs, *id, &mut result, &mut variables);
                    }
                    current = *next;
                }
                Node::Branch { guards, otherwise } => {
                    let Some(target) =
                        self.project_branch(guards, *otherwise, &mut result, &mut variables)
                    else {
                        return result;
                    };
                    current = target;
                }
                Node::End { .. } => {
                    result.path.push(current);
                    return result;
                }
            }
        }
    }

    /// 处理单题：可见性、动态必填、答案规范化与自定义校验。
    ///
    /// 同一题的错误按先到先得记录：`required_if` 求值失败时规则不可信，直接记录
    /// 该错误码并跳过规范化与校验；求值为未知时按“不必填”处理，不阻断填写。
    /// 其余失败只撤销本题答案并失效依赖变量，保留既有错误供修正。
    fn project_question(
        &self,
        document: &Document,
        inputs: &BTreeMap<Uuid, Value>,
        id: Uuid,
        result: &mut Projection,
        variables: &mut BTreeMap<Uuid, LogicValue>,
    ) {
        // 流程编译保证页面题目都来自本文档，索引不会缺失。
        let question = &document.questions[self.questions[&id]];
        let rule = self.logic.rule(id);
        match rule.and_then(|rule| rule.visible_if.as_ref()).map_or(
            Ok(LogicValue::Boolean(true)),
            |expression| {
                self.logic
                    .evaluate_expression(expression, &result.answers, variables)
            },
        ) {
            Ok(LogicValue::Boolean(true)) => {}
            Ok(_) => return,
            Err(failure) => {
                result.visible.push(id);
                result.errors.insert(id, failure.code);
                return;
            }
        }
        result.visible.push(id);
        let required = if question.required {
            Ok(LogicValue::Boolean(true))
        } else {
            rule.and_then(|rule| rule.required_if.as_ref()).map_or(
                Ok(LogicValue::Boolean(false)),
                |expression| {
                    self.logic
                        .evaluate_expression(expression, &result.answers, variables)
                },
            )
        };
        let required = match required {
            Ok(value) => value,
            Err(failure) => {
                // required_if 本身不可信：直接记录错误，跳过本题的规范化与自定义校验。
                result.errors.insert(id, failure.code);
                return;
            }
        };
        if matches!(&required, LogicValue::Boolean(true)) {
            result.required.push(id);
        }
        let value = match question.normalize_answer(inputs.get(&id)) {
            Ok(value) => value,
            Err(failure) => {
                let code = result
                    .errors
                    .entry(id)
                    .or_insert(LogicErrorCode::InvalidAnswer);
                if *code == LogicErrorCode::InvalidAnswer {
                    result.error_messages.insert(id, failure.message);
                }
                return;
            }
        };
        match required {
            LogicValue::Boolean(true) if value.is_none() => {
                result.fail(id, LogicErrorCode::RequiredAnswer);
            }
            // 未知的 required_if 视为不必填，不阻断填写。
            _ => {}
        }
        let Some(value) = value else {
            return;
        };
        result.answers.insert(id, value);
        if let Some(validate) = rule.and_then(|rule| rule.validate.as_ref()) {
            match self
                .logic
                .evaluate_expression(validate, &result.answers, variables)
            {
                Ok(LogicValue::Boolean(true)) => {}
                Ok(LogicValue::Missing) => result.fail(id, LogicErrorCode::UnknownCondition),
                Ok(_) => result.fail(id, LogicErrorCode::ConstraintFailed),
                Err(failure) => result.fail(id, failure.code),
            }
        }
        if result.errors.contains_key(&id) {
            result.answers.remove(&id);
            self.logic.evict_dependent_variables(variables, id);
        }
    }

    /// 按声明顺序求值分支条件；未决或错误时记录路径错误并停止。
    fn project_branch(
        &self,
        guards: &[(CompiledExpression, usize)],
        otherwise: usize,
        result: &mut Projection,
        variables: &mut BTreeMap<Uuid, LogicValue>,
    ) -> Option<usize> {
        for (guard, next) in guards {
            match self
                .logic
                .evaluate_expression(guard, &result.answers, variables)
            {
                Ok(LogicValue::Boolean(true)) => return Some(*next),
                Ok(LogicValue::Boolean(false)) => {}
                Ok(_) => {
                    result.route_error = Some(LogicErrorCode::UnknownCondition);
                    return None;
                }
                Err(failure) => {
                    result.route_error = Some(failure.code);
                    return None;
                }
            }
        }
        Some(otherwise)
    }
}

/// 状态只能通过事件修改，不能从客户端反序列化可信运行历史。
#[derive(Debug)]
pub struct FlowSession {
    evaluator: FlowEvaluator,
    inputs: BTreeMap<Uuid, Value>,
    history: Vec<usize>,
    projection: Projection,
    cleared: Vec<Uuid>,
}

impl FlowSession {
    /// 复制文档后创建空填写会话；未配置 `logic` 的问卷使用内存中的单页流程。
    ///
    /// # Errors
    /// 草稿、规则或流程不合法时拒绝启动。
    pub fn new(document: &Document) -> Result<Self, LogicError> {
        Self::from_document(document.clone())
    }

    /// 取得文档所有权后创建空填写会话，避免复制题面。
    ///
    /// # Errors
    /// 与 [`Self::new`] 相同。
    pub fn from_document(document: Document) -> Result<Self, LogicError> {
        let evaluator = FlowEvaluator::from_document(document)?;
        let projection = evaluator
            .plan
            .project(&evaluator.document, &BTreeMap::new());
        Ok(Self {
            evaluator,
            inputs: BTreeMap::new(),
            history: vec![0],
            projection,
            cleared: Vec::new(),
        })
    }

    /// 复用已绑定的求值器重建最终答卷，不读取或修改会话的输入与历史。
    ///
    /// # Errors
    /// 与独立求值器相同，拒绝无效答案、不适用答案与未决条件；筛选结束正常返回。
    pub fn evaluate_answers(&self, answers: Vec<Answer>) -> Result<EvaluatedResponse, LogicError> {
        self.evaluator.evaluate_answers(answers)
    }

    /// 返回借用会话状态的只读快照，避免复制全部答案与可见题目。
    #[must_use]
    pub fn snapshot(&self) -> FlowSnapshot<'_> {
        let current = self.current();
        let (outcome, end_message) = match &self.evaluator.plan.flow.nodes[current] {
            Node::End {
                outcome, message, ..
            } => (Some(*outcome), message.as_deref()),
            _ => (None, None),
        };
        let (rendered_titles, rendered_descriptions, rendered_end_message) =
            self.evaluator.plan.render_snapshot_piping(
                &self.evaluator.document,
                current,
                &self.projection.visible,
                &self.projection.answers,
            );
        FlowSnapshot {
            current_node: self.evaluator.plan.flow.id(current),
            outcome,
            end_message,
            history: self.evaluator.plan.flow.ids(&self.history),
            path: self.evaluator.plan.flow.ids(&self.projection.path),
            visible: &self.projection.visible,
            required: &self.projection.required,
            answers: &self.projection.answers,
            errors: &self.projection.errors,
            error_messages: &self.projection.error_messages,
            route_error: self.projection.route_error,
            cleared: &self.cleared,
            rendered_titles,
            rendered_descriptions,
            rendered_end_message,
        }
    }

    fn current(&self) -> usize {
        self.history.last().copied().unwrap_or(0)
    }

    /// 应用事件；不合法事件不修改状态，改答会保留输入错误供修正。
    ///
    /// # Errors
    /// 页面校验失败、条件未决或越过当前页面改答时返回定位错误。
    pub fn dispatch(&mut self, event: FlowEvent) -> Result<(), LogicError> {
        let invalid = || error(LogicErrorCode::InvalidEvent, "$.event", None);
        match event {
            FlowEvent::Change { question_id, value } => {
                let Node::Page { questions, .. } = &self.evaluator.plan.flow.nodes[self.current()]
                else {
                    return Err(invalid());
                };
                if !questions.contains(&question_id)
                    || !self.projection.visible.contains(&question_id)
                {
                    return Err(invalid());
                }
                // 拒绝检查已结束；投影没有可恢复失败，不需要复制输入表来回滚。
                self.inputs.insert(question_id, value);
                let projection = self
                    .evaluator
                    .plan
                    .project(&self.evaluator.document, &self.inputs);
                // 单遍裁剪输入并同步收集被清除的题目；路径仍保持投影顺序。
                let cleared = &mut self.cleared;
                cleared.clear();
                self.inputs.retain(|id, _| {
                    if projection.visible.contains(id) {
                        true
                    } else {
                        cleared.push(*id);
                        false
                    }
                });
                self.history.retain(|index| projection.path.contains(index));
                self.projection = projection;
            }
            FlowEvent::Previous => {
                if self.history.len() <= 1 {
                    return Err(invalid());
                }
                self.history.pop();
                self.cleared.clear();
            }
            FlowEvent::Next => {
                let current = self.current();
                let Node::Page { questions, .. } = &self.evaluator.plan.flow.nodes[current] else {
                    return Err(invalid());
                };
                for id in questions {
                    if let Some(failure) = self.projection.answer_error(*id) {
                        return Err(failure);
                    }
                }
                let Some(position) = self
                    .projection
                    .path
                    .iter()
                    .position(|index| *index == current)
                else {
                    return Err(invalid());
                };
                let next = self
                    .projection
                    .path
                    .iter()
                    .skip(position + 1)
                    .find(|index| match &self.evaluator.plan.flow.nodes[**index] {
                        Node::Page { questions, .. } => questions
                            .iter()
                            .any(|id| self.projection.visible.contains(id)),
                        Node::End { .. } => true,
                        Node::Branch { .. } => false,
                    })
                    .copied();
                let Some(next) = next else {
                    return Err(error(
                        self.projection
                            .route_error
                            .unwrap_or(LogicErrorCode::UnknownCondition),
                        "$.route",
                        None,
                    ));
                };
                self.history.push(next);
                self.cleared.clear();
            }
        }
        Ok(())
    }
}
