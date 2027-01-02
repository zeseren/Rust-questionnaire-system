# 流程与动态文本

本模块由 `logic-core` 中的流程引擎与动态文本插值（Piping）组成：发布者用其定义问卷页面、自动分支与结束节点；前端填写会话由外部事件驱动；服务端提交与报表重建从答案出发重新计算路径；题目标题、题目说明、结束节点文案与问卷结束语中的占位符在编译期做静态安全检查，在运行期求值为纯文本。实现不依赖 HTTP、数据库或文件系统，可编译到 `wasm32-unknown-unknown`，由 `logic-wasm` 暴露给前端。

## 文件与职责

| 文件 | 内容 |
| --- | --- |
| [`logic-core/src/flow.rs`](../logic-core/src/flow.rs) | 流程定义 DTO、编译与结构检查、支配集分析、`FlowEvent` / `FlowSession` 状态机、`FlowEvaluator` 与提交重建、答案三态与快照 |
| [`logic-core/src/piping.rs`](../logic-core/src/piping.rs) | 动态插值模板解析、别名与前向引用检查、支配性安全检查、运行时纯文本渲染、`piping_can_be_empty` 与 `rewrite_piping_aliases` |
| [`logic-core/src/domain.rs`](../logic-core/src/domain.rs) | 再导出流程类型与插值工具；`Document::compile_logic`、`pub(crate)` 的 `compile_logic_and_piping`、`PreparedDocument` 封装编译计划 |
| [`logic-core/src/logic_document.rs`](../logic-core/src/logic_document.rs) | 编译顺序：先编译规则与计算变量，再编译流程得到 `FlowStructure`，最后编译动态插值与 `thank_you` |
| [`logic-core/src/logic.rs`](../logic-core/src/logic.rs) | 表达式求值、错误代码与信息、`required_reads` 守卫感知读取集合、计算变量缓存淘汰 |
| [`logic-core/src/logic_text.rs`](../logic-core/src/logic_text.rs) | 别名绑定与解析（自定义别名优先，默认位置名 `q1`、`q1_r1` 等），供插值复用 |
| [`logic-wasm/src/lib.rs`](../logic-wasm/src/lib.rs) | wasm 边界：`FlowSession` 构造/`dispatch`/`snapshot` 与插值辅助函数的 JSON 信封导出 |

## 流程定义与编译

### 定义结构

[`FlowDefinition`](../logic-core/src/flow.rs) 由入口页面身份 `entry` 与节点数组 `nodes` 组成，字段封闭校验（`deny_unknown_fields`）。节点按拓扑顺序排列，入口必须是第一个页面节点。节点为带 `type` 标签的封闭枚举：

| 节点 | 字段 | 语义 |
| --- | --- | --- |
| `page` | `id`、`question_ids`、`next` | 一页有序题目，点击下一步后离开 |
| `branch` | `id`、`branches`（每项为布尔表达式 `when` 与目标 `target`）、`otherwise` | 自动条件分支，按声明顺序匹配，必须有默认出口 |
| `end` | `id`、`outcome`、可选 `message` | 终点节点；`outcome` 为 `complete` 或 `screen_out`，`message` 为节点级结束语，最多 1000 个 Unicode 标量值 |

`FlowNode::targets` 汇总所有出边；`FlowDefinition::expressions` 暴露全部分支条件，供表达式预算检查；`renew_ids` 为每个节点生成新的 UUIDv7，重写 `entry`、页面 `next`、分支目标、`otherwise`、页面题目身份（按传入映射）及分支表达式内部引用（通过 `logic_document::rewrite`），并返回旧节点身份到新身份的映射；结束节点文案原样保留。

### 结构校验与支配分析

`compile_flow` 先由 `FlowStructure::build` 执行结构检查，失败统一返回 `LogicErrorCode::InvalidFlow`、路径 `$.logic.flow`（节点总数超限为 `LimitExceeded`）：

- 节点总数不超过 `MAX_FLOW_NODES = 256`。
- 首节点必须是页面且 `id == entry`。
- 节点身份非 `nil` 且不与题目、选项、矩阵子行、量表列、计算变量及先前节点冲突。
- 每个页面至少包含一道题目；全流程展开的题目序列必须与文档 `questions` 顺序逐项一致，即每道题恰好归属一个页面。
- 每个分支节点条件数为 `1..=16`（`MAX_BRANCHES`）。
- 每条边目标必须存在且下标严格大于当前节点下标（只能向前，拒绝回边）；除首节点外每个节点必须有前驱，否则不可达。
- 按拓扑顺序求支配集：首节点支配集为 `{0}`，其余节点为全部前驱支配集交集再加自身。

结构校验同时构造题目到页面下标的映射 `pages`、支配集 `dominators`，并按计算变量拓扑顺序逐个展开 `variable_reads`（表达式守卫感知的必然读取集合）。随后检查题目规则：`visible_if`、`required_if`、`validate` 的必然读取题目所在页面必须全部被规则所属页面的支配集包含，否则返回 `UnavailableDependency`，路径为规则字段路径。

### 分支编译与规则可用性

分支条件在 `compile_guards` 中逐条编译，诊断路径为 `$.logic.flow.nodes[i].branches[j].when`：

- 表达式静态类型必须为布尔，否则 `TypeMismatch`。
- 布尔字面量 `false` 被拒绝；字面量 `true` 只允许出现在最后一条分支，否则 `InvalidFlow`（避免遮蔽后续分支）。
- 条件直接或经由计算变量引用的题目，其页面下标若大于等于分支节点下标，返回 `ForwardReference`。
- 随后执行与题目规则相同的支配可用性检查（`required_reads` 之后），不满足返回 `UnavailableDependency`。

结束节点文案在编译时校验：含 U+0000 返回 `InvalidSyntax`，超过 1000 个 Unicode 标量值返回 `LimitExceeded`，路径为 `$.logic.flow.nodes[i].message`。

### 隐式单页流程

未配置 `logic.flow` 时，`CompiledFlow::implicit` 在内存中构造两节点流程：虚拟入口页面身份为 `Uuid::nil()`，包含文档全部题目，`next` 指向虚拟结束节点（身份为 `Uuid::from_u128(1)`，`outcome = complete`，无文案）。虚拟身份不写入文档，也不参与文档身份集合与版本指纹。

## 运行状态机

### 事件与投影

[`FlowEvent`](../logic-core/src/flow.rs) 使用 `type` 标签与 `deny_unknown_fields`，题目身份采用严格 UUID 反序列化：

| 事件 | 字段 | 语义 |
| --- | --- | --- |
| `change` | `question_id`、`value` | 修改当前页面上的可见题目；`value` 为原始 JSON，`null` 表示清空 |
| `next` | 无 | 校验当前页面后前进 |
| `previous` | 无 | 回到当前有效历史的上一页 |

> 说明：领域层 `FlowEvent` 只有上述三种事件；前端 [`FlowInputs.commit`](../frontend/src/flow-inputs.ts) 是失焦时结算数字过渡前缀的本地方法，内部仍映射为 `change` 事件派发。

一次求值的结果保存在内部 `Projection`：文档下标路径 `path`（只含页面与结束节点）、各分支节点已选出口下标 `branch_exits`（默认出口等于条件数）、题面渲染结果、`piping_error`、当前路径可见题目 `visible`、当前可见且必填题目 `required`、已校验答案 `answers`、可见题目错误码 `errors` 与具体说明 `error_messages`、路径末端未决错误 `route_error`。同一题多次失败按“先到先得”保留首个错误码；错误转成 `LogicError` 时路径固定为 `$.answers`，并附带 `question_id` 与已有的具体说明。

`Projection` 从入口节点开始单遍推进：页面节点记录路径并按题目顺序投影；分支节点按声明顺序求值条件，取首个 `true` 分支，全部为 `false` 走 `otherwise`，遇到非布尔结果记录 `UnknownCondition` 并停止，遇到求值错误记录该错误码并停止；结束节点记录路径后结束。投影过程中共享一份按需求值的计算变量缓存；某题因校验失败被撤销答案时，仅淘汰传递依赖该题的计算变量缓存。路径结束后对当前可见题目执行动态文本渲染，渲染失败记录为 `piping_error`。

### 题目投影与错误记录

单题投影（`project_question`）按以下顺序处理：

1. `visible_if`：缺省为 `true`；为 `true` 时进入可见集合；为非布尔值或缺失值时不进入可见集合；求值报错时题目仍加入可见集合并记录该错误码，不再继续规范化与校验。
2. `required_if`：静态 `required = true` 直接必填；否则求值 `required_if`。结果为 `true` 时加入 `required`；结果为 `false` 或缺失值时不要求；求值报错时记录错误码并停止本题后续处理。未知的动态必填按不必填处理，不阻断填写。
3. 答案规范化：使用题目自身的 `normalize_answer`。规范化失败直接记录 `invalid_answer` 并保存具体说明后返回（前两步出错已提前返回）；说明只含格式与限制，不回显答案原文。
4. 必填检查：必填且答案缺失记录 `required_answer`；必填矩阵题只填写部分子行记录 `required_answer` 与固定说明“请完成矩阵中的所有子项”，且不写入答案；选填矩阵允许部分作答。
5. 自定义 `validate`：在答案写入上下文后求值；`true` 通过，缺失记录 `unknown_condition`，其他布尔值记录 `constraint_failed`，求值错误记录其错误码。若本题已有任意错误，则撤销已写入的答案。
6. 隐藏或不可见题目不会保留错误与答案；矩阵整题 `null` 等缺失值不写入答案。

### 会话事件语义

[`FlowSession`](../logic-core/src/flow.rs) 持有求值器、原始输入表、访问历史下标、当前投影、渲染后的结束语与本轮清除题目列表；不能从客户端反序列化历史。创建空会话时从空输入执行一次投影，历史为 `[0]`。

- `change`：当前节点必须是页面，且题目属于当前页面并在投影 `visible` 中，否则返回 `InvalidEvent`（路径 `$.event`）且不修改状态。写入原始输入后重新投影；投影 `visible` 之外的既有输入被裁剪，题目标识写入 `cleared`；历史保留仍存在于新计算路径上的节点；更新投影。答案值本身不合法不会让 `change` 失败，而是体现在快照的 `errors` / `error_messages` 中，供用户修正。
- `next`：当前节点必须是页面；先按当前页面题目逐题检查投影错误，任一错误直接以该错误返回。随后在当前计算路径中查找下一个满足条件的节点：包含至少一道可见题目的页面，或结束节点；分支节点与所有题目均不可见的页面被跳过。若不存在后续节点，投影不变量保证此时必有 `route_error`，直接以 `route_error` 返回（路径 `$.route`）。存在题面插值错误时：若下一节点是页面，且失败题目属于当前页面或下一页面则阻止前进；若下一节点是结束节点则阻止前进。抵达结束节点时先渲染最终结束语（失败则事件返回错误且不推进历史），成功后压入历史并清空 `cleared`。
- `previous`：历史长度不足 2 返回 `InvalidEvent`；否则弹出最后一页，清空 `rendered_end_message` 与 `cleared`。回退不恢复已被清除的答案。
- 到达结束节点后 `next` 与 `change` 均被拒绝，`previous` 可退回上一页面；失败事件不修改任何会话状态。

### 快照

`FlowSnapshot` 以借用方式暴露会话状态，避免复制答案与题目集合：

| 字段 | 含义 |
| --- | --- |
| `current_node` | 当前页面或结束节点身份 |
| `outcome` | 仅真正抵达结束节点后为 `Some(complete / screen_out)` |
| `end_message` | 抵达结束节点时的节点原始自定义结束语；未抵达或未配置为 `None` |
| `history` | 实际访问且仍在有效计算路径上的页面与结束节点身份 |
| `path` | 根据当前答案推导出的完整节点身份路径（页面与结束节点） |
| `branch_exits` | 路径上各分支节点实际选中的出口下标（默认出口等于条件数） |
| `piping_error` | 当前题面插值失败的位置与说明 |
| `visible` / `required` | 当前路径可见题目、可见且必填题目 |
| `answers` | 通过规范化与校验的答案 |
| `errors` / `error_messages` | 可见题目的错误码与规范化失败说明（隐藏题目不留错误） |
| `route_error` | 路径末端的未决分支或计算错误码 |
| `cleared` | 最近一次 `change` 因不可见而清除的题目身份 |
| `rendered_titles` / `rendered_descriptions` | 仅含插值模板的可见题目渲染结果（稀疏映射） |
| `rendered_end_message` | 抵达终点时动态插值后的最终结束语（含回退到 `thank_you`） |

## 提交重建

### 接口与输入

[`FlowEvaluator`](../logic-core/src/flow.rs) 持有 `Arc<Document>` 与一次性编译的 `CompiledPlan`（题目索引、规则、流程、插值）。`new` 复制文档，`from_document` 接管文档并先执行 `validate_draft_fields`（失败映射为 `InvalidFlow`，路径 `$`），再编译规则与插值；同一发布版本可复用一个实例重建多份答卷。对外提供：

- `evaluate_answers(Vec<Answer>) -> EvaluatedResponse`：完整重建（默认答案、三态、路径、结果、结束语）。
- `validate_answers_only(Vec<Answer>) -> BTreeMap<Uuid, Value>`：只校验并返回规范化答案，不构建三态、路径与结束语。
- `evaluate_stored_states(&BTreeMap<Uuid, Value>) -> StoredStates`：从已存储答案重算规范化答案与题目三态，不构建路径，也不返回 `outcome`；筛选结束正常返回。

输入收集阶段拒绝未知题目（`InvalidReference`，路径 `$.answers`）与重复题目（`InvalidAnswer`，路径 `$.answers`）。重建从入口开始，不接受客户端历史或预先计算的可见题目。

### 校验顺序与结果

校验（`check_projection`）按固定顺序报告错误：

1. 按文档题目顺序检查各题投影错误，返回首个 `answer_error`（路径 `$.answers`，含题目身份与具体说明）。
2. 题面插值错误 `piping_error`，保留模板路径与题目身份。
3. 路线错误 `route_error`，路径 `$.route`。
4. 输入中任何不在可见集合内的题目（包括 `null`）返回 `InapplicableAnswer`，路径 `$.answers`。

通过上述检查后，内部不变量保证投影路径末端必为结束节点（`route_error` 为空时不可能未抵达终点）。

题目三态覆盖全部文档题目：不在可见集合为 `skipped`，可见且存在规范化答案为 `answered`，否则 `unanswered`。`EvaluatedResponse` 返回规范化答案、三态、按最终答案重建的节点身份路径、`outcome` 与渲染后的 `end_message`（节点文案优先，仅 `complete` 且节点文案为空或展开为空时回退问卷 `thank_you`；两者均为空时为 `None`，由回执使用系统默认文案）。`screen_out` 同样正常返回并可由调用方按 `outcome` 持久化。

`PreparedDocument`（[`domain.rs`](../logic-core/src/domain.rs)）复用同一 `CompiledPlan`，对外提供 `validate_answers`、`evaluate_stored_states` 与 `evaluate_submission`；`Document::validate_answers` 走 `validate_answers_only` 路径，仅返回规范化答案与 `ValidationError`。

## 动态文本插值

### 语法与解析

[`piping.rs`](../logic-core/src/piping.rs) 支持三类模板构造，可出现在题目标题、题目说明、结束节点自定义文案与问卷级 `thank_you`：

- `{{ alias }}`：读取前置题目答案或计算变量并格式化。
- `{{ alias | "默认文案" }}`：别名后允许空白、`|` 与 JSON 字符串字面量；缺失值时使用默认文案，并在编译期免除支配性约束。
- `\{{`：转义为字面量 `{{`，不触发占位符解析。

别名限定为 ASCII 字母或下划线开头、后跟 ASCII 字母数字或下划线的标识符，两侧允许空白。兜底文案必须是合法 JSON 字符串且不得包含 U+0000。解析为线性单遍扫描，语法错误返回 `InvalidSyntax` 并定位到 `$.questions[i].title` / `.description`、`$.logic.flow.nodes[i].message` 或 `$.thank_you`（题面错误附带 `question_id`）。文档中不存在任何含 `{{` 的模板时返回空编译结果，不分配模板存储。

### 别名、前向引用与支配性

别名解析复用 `logic_text::resolve_document_aliases`：配置了 `logic` 时使用自定义别名与默认位置名的完整映射（自定义别名优先，默认名冲突时追加后缀）；未配置 `logic` 时按题目、选项、矩阵子行、矩阵列顺序生成 `q1..qN`、`q1_r1..`、`q1_o1..` 等默认名。

占位符目标仅允许三类：

| 目标 | 解析来源 | 说明 |
| --- | --- | --- |
| 普通题目 | `ResolvedAlias::Question` | 矩阵整题被拒绝（`InvalidReference`），必须引用子行别名或计算变量 |
| 矩阵子行 | `ResolvedAlias::Row { question_id, row_id }` | 引用该行所选量表列 |
| 计算变量 | `ResolvedAlias::Variable` | 求值后格式化 |

选项别名、流程节点别名与未知别名均返回 `InvalidReference`。

编译期检查两类约束：

- **前向引用**（仅题面模板，`max_question_pos = Some(文档下标)`）：题目或矩阵子行目标的文档下标大于等于当前题下标即 `ForwardReference`；计算变量按其传递依赖的全部题目判断。带兜底文案也不能绕过前向检查；结束节点文案与 `thank_you` 不属于题目位置，不做该项检查。
- **支配性**（无兜底文案时）：题目或矩阵子行目标所在页面必须属于模板位置的支配集；计算变量要求其全部必然读取题目所在页面都在支配集内，否则 `UnavailableDependency`。题面模板的支配集取题目所属页面的支配集；结束节点文案取该节点的支配集。`thank_you` 的支配集取所有可能回退到它且结果为 `complete` 的结束节点支配集交集——包括未配置文案、空文案，以及编译后模板仅由占位符组成（可能渲染为空）的结束节点；若不存在此类终点则不施加支配检查。带兜底的模板跳过支配检查。

### 运行时渲染与格式化

`Renderer` 按当前上下文（文档、题目下标、规则、答案与可变变量缓存）渲染；所有输出为纯文本，单遍拼接模板片段，用户答案中的 `{{ ... }}` 不会被再次展开。值缺失时使用兜底文案，否则输出空串；计算错误不会降级为缺失值，而是以错误向上传播。格式化规则：

| 来源 | 输出 |
| --- | --- |
| 单选题 | 所选选项显示标签 |
| 多选题 | 按问卷选项显示顺序以中文顿号 `、` 拼接已选标签；无有效选择视为缺失 |
| 数字题 / 量表题 | 有限数字经 `canonical_zero` 统一负零后按十进制文本输出（整数不带 `.0`） |
| 单行 / 多行文本 | 原样字符串 |
| 矩阵子行 | 按行 UUID 小写带连字符键从答案对象取值，再映射为所选量表列标签 |
| 布尔计算变量 | `是` / `否` |
| 数值计算变量 | 同数字格式 |
| 文本计算变量 | 原样字符串 |
| Choice 计算变量 | 选项标签 |
| Choices 计算变量 | 按显示顺序以 `、` 拼接选项标签 |
| Missing 计算变量 | 缺失，可走兜底 |

变量按实际读取按需求值并缓存，短路分支不触发计算；求值错误保留变量自身路径。

### 结束语选择与预算

`render_end` 的优先级：节点 `message` 非空时先渲染（模板或原文），结果非空则返回；否则当 `outcome = complete` 且 `Document.thank_you` 非空时渲染 `thank_you`，非空则返回；都不满足返回 `None`。`screen_out` 不回退问卷 `thank_you`。运行时绝不返回未展开的模板源码。

渲染字节预算按 UTF-8 字节计：

- 单个字段（题目标题、说明、节点文案、`thank_you`）上限 `FIELD_BYTES = 128 KiB`。
- 一次会话或提交中全部可见题目标题与说明累计上限 `QUESTIONS_BYTES = 1024 KiB - 128 KiB`（896 KiB）。

`render_questions` 在每次追加前检查预算；一旦某字段生成失败，记录带 `question_id` 的错误，并对失败位置及之后的模板写入空串以阻止暴露原始模板；错误最终进入 `piping_error` 或提交求值错误。`render_end` 对节点文案与 `thank_you` 各自使用单字段预算。

### 编辑器辅助函数

- `piping_can_be_empty(source)`：当 `source` 为空，或包含 `{{` 且解析结果全部为占位符片段（无字面量片段）时返回 `true`，否则（含解析失败）返回 `false`。编辑器用它判断结束节点文案是否可能展开为空从而让问卷结束语生效。
- `rewrite_piping_aliases(source, changes)`：仅替换占位符内的别名，保留空白、转义字面量、兜底 JSON 原文、未闭合占位符与其他文本；前缀带 `\` 的 `{{` 不参与替换（`source[..open].ends_with('\\')`），解析失败的占位符被跳过并继续处理后续独立引用。

两个函数通过 `domain` 再导出，并由 [`logic-wasm/src/lib.rs`](../logic-wasm/src/lib.rs) 作为 JSON 信封导出。

## 错误分类

流程与插值相关错误均通过 `LogicError { code, path, question_id, message }` 返回，稳定错误分类包括：

| 错误码 | 触发场景 |
| --- | --- |
| `invalid_flow` | 流程结构非法、节点身份冲突、回边、不可达、题目重复/遗漏、常量分支配置非法 |
| `limit_exceeded` | 流程节点超过 256、结束文案超过 1000 字符、表达式超预算、插值展开超过字节限额 |
| `type_mismatch` | 分支条件不是布尔表达式 |
| `forward_reference` | 规则或分支条件、题目插值引用当前或后续题目（含经由变量的间接依赖） |
| `unavailable_dependency` | 合流页规则、分支条件、插值无兜底地引用非支配题目，或引用了未保护的变量 |
| `invalid_syntax` | 插值占位符语法错误、兜底字符串非法或含 U+0000、结束节点文案含 U+0000 |
| `invalid_reference` | 插值别名未知、指向选项/节点、直接引用矩阵整题；提交中出现未知题目 |
| `invalid_answer` | 答案类型/范围/格式不符合题型；提交出现重复题目 |
| `invalid_event` | 会话当前状态不接受该事件（非页面时 `next`/`change`、改非当前页或隐藏题目、首页 `previous`、结束节点继续操作） |
| `required_answer` | 必填题目缺失，或必填矩阵存在未完成子行 |
| `constraint_failed` | 自定义 `validate` 返回 `false` |
| `unknown_condition` | 分支或插值条件无法确定；路径未抵达结束节点；`validate` 结果为缺失值 |
| `inapplicable_answer` | 提交携带隐藏题目或未进入分支题目的答案（含 `null`） |
| `arithmetic_error` 等表达式错误 | 规则、分支或插值变量计算中的除零、溢出或类型错误，保留原表达式路径 |

## 夹具与测试

共享夹具位于 [`fixtures/survey-logic/`](../fixtures/survey-logic/)：

- [`flows.json`](../fixtures/survey-logic/flows.json)：
  - `fragments`：可复用题目、变量片段；[`logic-core/tests/support/mod.rs`](../logic-core/tests/support/mod.rs) 按名称展开 `questions` / `variables` / `rules` 数组中的字符串引用。
  - `documents`：`diamond`（分支、合流、动态必填、变量校验）、`priority`（高优先级未知条件与 `complete` / `screen_out` 多终点）、`cascade`（同页级联可见性、动态必填与约束失败）、`lazy`（变量按实际读取与运行错误）、`plain`（六题型无规则隐式单页）、`dynamic`（未知 `required_if` 视为不必填）、`rollback`（动态必填回滚与依赖变量隐藏）、`multi_end`（三终点自定义结束语）、`piping`（题目/说明/结束语插值与计算变量别名）、`matrix`（矩阵必填漏行、部分作答、子行插值）。
  - `compilation`：在文档上应用字段编辑，断言编译错误码（含拓扑、不可达、常量条件、前向引用、支配保护、插值语法等）。
  - `sessions`：事件序列逐步断言快照字段与错误码，并校验失败事件不改变整个快照。
- [`submissions.json`](../fixtures/survey-logic/submissions.json)：最终提交样例只给文档与答案列表，断言 `evaluate_answers` 返回的 `outcome`、`end_message`、规范化 `answers`、`question_states`、`path`，或错误码与 `question_id`；覆盖路径外答案拒绝、动态必填、筛选结束、重复/外来题目、矩阵部分作答等。

对应测试：

- [`logic-core/src/tests/flow.rs`](../logic-core/src/tests/flow.rs)（单元测试）：流程结构边界、分支数与常量条件、仅允许改当前可见题、未知动态必填、身份重写、结束文案校验与传播、矩阵必填漏行。
- [`logic-core/src/tests/piping.rs`](../logic-core/src/tests/piping.rs)（单元测试）：语法路径定位、别名解析、前向引用、支配集合流、字节预算、运行时错误与缺失值区分、题面插值失败阻止导航、六题型格式化与防二次插值、矩阵子行插值、身份重写后的模板有效性。
- [`logic-core/tests/flow.rs`](../logic-core/tests/flow.rs)（集成测试）：UUID 输入契约、共享编译样例、流程节点上限边界、共享会话事件序列、最终提交样例、已存储答案错误路径、会话隔离性、校验说明在快照/`next`/提交间一致并随修正清除、结束语与动态插值在会话和求值器间一致。
- [`frontend/tests/contract/flows.test.mjs`](../frontend/tests/contract/flows.test.mjs)：通过 wasm `compileDocument` 与 `FlowSession` 重放 `flows.json` 的 `compilation` 与 `sessions`，逐字段比较快照。

## 与周边模块的接口

- **文档编译**：`Document::compile_logic_and_piping`（`pub(crate)`）在配置 `logic` 时调用 `DocumentLogic::compile_with_thank_you`，先完成变量拓扑、规则、流程编译并保留 `FlowStructure` 供插值使用；未配置 `logic` 时调用 `compile_plain_document`，仅用默认别名校验题面与 `thank_you` 模板。
- **发布与提交**：`PreparedDocument` 包装共享 `Arc<Document>` 与 `CompiledPlan`；服务端提交入口使用 `evaluate_submission` 得到规范化答案、三态、`outcome` 与结束语。
- **填写前端**：`logic-wasm` 的 `FlowSession` 构造时接管 `Document`，`dispatch` 接收事件 JSON，`snapshot` 输出 `FlowSnapshot` JSON 信封；前端据此渲染题目、错误、动态题干与结束语。
- **报表**：`evaluate_stored_states` 按已存答案重算规范化答案与 `AnswerState`，跳过路径分配，供统计与导出按三态归类。