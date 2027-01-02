# 问卷模型与规范化

问卷内容与答案的纯领域模型位于 `logic-core` crate 的 `domain` 与 `identity` 两个公开模块（[logic-core/src/lib.rs](../logic-core/src/lib.rs)、[logic-core/src/domain.rs](../logic-core/src/domain.rs)、[logic-core/src/identity.rs](../logic-core/src/identity.rs)）。该 crate 不含 HTTP、数据库、文件系统或当前登录用户状态，可编译到 `wasm32-unknown-unknown` 供前后端共用同一套领域约束。所有文本长度均按 Unicode 标量值（`chars()`）计数，不使用 UTF-8 字节数；所有题面文本与文本答案都拒绝 U+0000 空字符。

`domain` 同时作为聚合入口，再导出流程（`flow`）、表达式（`logic`）、文档规则（`logic_document`）、动态文本（`logic_text`）与插值（`piping`）模块中的公共类型和函数（[logic-core/src/domain.rs:16-32](../logic-core/src/domain.rs#L16-L32)）。

## 身份规范

所有配置身份、题目与选项身份、矩阵行列身份、答案所属题目身份及以身份为键的对象键，统一使用 `uuid::Uuid`，并由 `identity` 模块校验（[logic-core/src/identity.rs](../logic-core/src/identity.rs)）：

- `parse(raw: &str) -> Option<Uuid>`：仅接受长度恰好为 36 字符、仅由 ASCII 十六进制数字与 `-` 组成的标准连字符 UUID，并拒绝 Nil UUID（全零）。十六进制大小写等价，解析与序列化输出统一为小写标准格式。花括号、URN、无连字符、下划线、首尾空白、非法十六进制字符均被拒绝。
- `deserialize`：用于单个身份字段的 `serde` 反序列化；非字符串输入报出“非零的标准连字符 UUID 字符串”，非法取值报出统一文案 `身份 ID 必须是非零的标准连字符 UUID`（`identity::INVALID_ID`）。
- `deserialize_vec`：逐元素校验身份数组，保留数组元素顺序及重复项（重复语义交给下游领域校验处理）；非数组输入报错“非零的标准连字符 UUID 数组”。
- `deserialize_map`：校验以身份字符串为键的对象，解析为 `BTreeMap<Uuid, V>`，从而按身份排序；非对象输入报错“以题目 UUID 为键的答案对象”（同样被 `DocumentLogic.aliases` 复用）。
- 模块同时再导出 `uuid::Uuid`，下游无需另行声明同一依赖版本。

该严格身份规则被 `domain`、`flow`、`logic`、`logic_document`、`logic_text`、`piping` 各模块复用；`domain` 内部解析矩阵答案键和选项答案值、`logic_document` 重写引用、`logic` 解析规则引用时均调用 `identity::parse`。

## 文档与题型模型

### Document

`Document`（[logic-core/src/domain.rs:70-130](../logic-core/src/domain.rs#L70-L130)）表示草稿或发布版本中的完整问卷内容，字段包括：

| 字段 | 类型 | 含义 |
| --- | --- | --- |
| `logic` | `Option<DocumentLogic>` | 可选的版本化规则；未配置时序列化不输出该字段 |
| `title` | `String` | 问卷标题，最多 200 个 Unicode 标量值；发布时不能为空白 |
| `description` | `String` | 调查说明，最多 5000 个 Unicode 标量值 |
| `purpose` | `String` | 收集目的，最多 5000 个 Unicode 标量值；发布时不能为空白 |
| `thank_you` | `String` | 提交后的结束语，最多 1000 个 Unicode 标量值 |
| `questions` | `Vec<Question>` | 按显示顺序排列的题目，最多 100 题 |

`Document` 派生 `Default`，自定义 `Deserialize` 只接受 JSON 对象（拒绝按字段顺序排列的顶层数组），顶层未知字段由内部 `Wire` 的 `deny_unknown_fields` 拒绝；`Serialize` 与 `ToSchema` 按同名结构输出，其中空的 `logic` 不输出。

### Question 与 QuestionKind

`Question`（[logic-core/src/domain.rs:132-176](../logic-core/src/domain.rs#L132-L176)）包含：

- `id: Uuid`：问卷内唯一且非空的稳定题目 ID，修改内容或排序不变，复制时重建。
- `title: String`：题目标题，最多 500 个 Unicode 标量值；发布时不能为空白。
- `description: String`：题目补充说明，最多 1000 个 Unicode 标量值；空字符串在 JSON 序列化时省略字段，反序列化默认空串。
- `required: bool`：是否必须作答；空答案不会自动转换为零分或默认选项。
- `kind: QuestionKind`：通过 `#[serde(flatten)]` 与公共字段位于同一 JSON 层。

`Question` 的自定义反序列化使用内部 `Wire` 直接读取公共字段，其余字段交给严格题型枚举，避免先将整道题物化为 `serde_json::Value`；公共层级与题型层级的未知字段都会被拒绝，缺失公共字段同样报错。

`QuestionKind`（[logic-core/src/domain.rs:178-233](../logic-core/src/domain.rs#L178-L233)）使用 `#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]` 定义七种题型，JSON 中只允许所选题型自己的配置项：

| `type` | 字段 | 说明 |
| --- | --- | --- |
| `single_choice` | `options: Vec<Choice>` | 单选题，答案是一个合法选项的 UUID 字符串 |
| `multiple_choice` | `options`, `min_choices: usize`, `max_choices: usize` | 多选题，答案是无重复选项 UUID 数组，顺序不改变含义 |
| `text` | `max_length: usize` | 单行文本，不允许 Unicode 换行字符 |
| `textarea` | `max_length: usize` | 多行文本，允许换行 |
| `number` | `integer: bool`, `min: Option<f64>`, `max: Option<f64>` | 数字题，只接受有限 JSON 数字；闭区间边界 |
| `rating` | `min: i32`, `max: i32`, `min_label: String`, `max_label: String` | 评分题，答案为闭区间内整数；端点说明最多 100 字符 |
| `matrix_single` | `rows: Vec<MatrixRow>`, `columns: Vec<MatrixColumn>` | 矩阵单选/李克特量表，答案为以行 ID 为键、列 ID 为值的对象 |

`QuestionKind::options()` 与 `options_mut()` 仅为两类选择题返回选项切片或可变选项列表，其他题型返回 `None`（[logic-core/src/domain.rs:236-259](../logic-core/src/domain.rs#L236-L259)）。

`Choice`（[logic-core/src/domain.rs:261-271](../logic-core/src/domain.rs#L261-L271)）、`MatrixRow`（[logic-core/src/domain.rs:273-283](../logic-core/src/domain.rs#L273-L283)）、`MatrixColumn`（[logic-core/src/domain.rs:285-297](../logic-core/src/domain.rs#L285-L297)）均使用 `deny_unknown_fields`：

- `Choice { id, label }`：选项 ID 在整份问卷内全局唯一且非空；选项文字可重复，最多 500 字符。
- `MatrixRow { id, label }`：子行 ID 在整份问卷内全局唯一且非空；子问题题干最多 500 字符。
- `MatrixColumn { id, label, score }`：量表列 ID 在整份问卷内全局唯一且非空；列标题最多 200 字符；`score` 为闭区间 `-10_000..=10_000` 的李克特分值，用于统计与 DSL 算分。

### Answer 与 ValidationError

- `Answer`（[logic-core/src/domain.rs:299-309](../logic-core/src/domain.rs#L299-L309)）为单题答案，`question_id` 经严格身份反序列化，`value` 为任意 JSON 值，`null` 表示未回答；启用 `deny_unknown_fields`。一次提交以 `Vec<Answer>` 传入，重复题目由领域校验识别而非在反序列化阶段被对象键覆盖。
- `ValidationError`（[logic-core/src/domain.rs:311-321](../logic-core/src/domain.rs#L311-L321)）包含 `question_id: Option<Uuid>` 与面向用户的中文 `message`，错误显示即为 `message`。问卷整体错误的 `question_id` 为 `None`；涉及题目的错误保留题目 ID（包括未知或重复提交的 ID）以便定位。

## 容量与长度上限

公开容量常量（[logic-core/src/domain.rs:35-51](../logic-core/src/domain.rs#L35-L51)）：

| 常量 | 值 | 约束对象 |
| --- | --- | --- |
| `MAX_QUESTIONS` | 100 | 每份问卷题目数 |
| `MAX_CHOICES` | 50 | 每道选择题选项数，同时是多选题 `min_choices`/`max_choices` 配置上限 |
| `MAX_MATRIX_ROWS` | 20 | 每道矩阵题子行数 |
| `MAX_MATRIX_COLUMNS` | 10 | 每道矩阵题量表列数 |
| `MAX_MATRIX_SCORE` | 10_000 | 矩阵列分值绝对值上限（`-10_000..=10_000`） |
| `MAX_TEXT_LENGTH` | 5000 | 调查说明与收集目的 |
| `MAX_TEXT_ANSWER_LENGTH` | 200 | 单行文本题的 `max_length` 配置上限及草稿/发布答案上限 |
| `MAX_TEXTAREA_ANSWER_LENGTH` | 1000 | 多行文本题的 `max_length` 配置上限及草稿/发布答案上限 |
| `MAX_SUBMISSION_BYTES` | 1 MiB | 单次提交请求体字节上限（HTTP 层使用） |

模块内部长度常量：

| 对象 | 上限 |
| --- | --- |
| 问卷标题 `title` | 200 |
| 题目标题 `title` | 500 |
| 题目说明 `description` | 1000（复用 `MAX_THANK_YOU_LENGTH`） |
| 选项文字 `label` | 500 |
| 矩阵子行标题 `label` | 500 |
| 矩阵列标题 `label` | 200 |
| 评分最低/最高分说明 `min_label`/`max_label` | 100 |
| 结束语 `thank_you` | 1000 |
| 结束节点自定义文案 `FlowNode::End.message` | 1000 |

所有长度检查在一个循环内同时检测字符数与 U+0000，超限即提前返回（[logic-core/src/domain.rs:1117-1141](../logic-core/src/domain.rs#L1117-L1141)）。

## 草稿校验与发布校验

`domain` 通过同一套字段校验同时产出草稿错误与编译诊断：内部 `check_draft_inputs` 返回带 `LogicErrorCode`、字段路径与 `question_id` 的 `LocatedInputError`，可无损映射为 `ValidationError` 或带路径的 `LogicError`（[logic-core/src/domain.rs:329-372](../logic-core/src/domain.rs#L329-L372)、[logic-core/src/domain.rs:402-639](../logic-core/src/domain.rs#L402-L639)）。成功路径不分配字段路径字符串；失败路径保留形如 `$.questions[0].description` 的 JSON 路径，规则编译错误则由规则模块附带 `$.logic.rules[i]...` 路径。

### `validate_draft`

`Document::validate_draft`（[logic-core/src/domain.rs:374-400](../logic-core/src/domain.rs#L374-L400)）仅执行字段与容量校验，不修改内容、不自动生成或修复重复 ID，并允许以下未完成状态：

- 空题目列表、空白标题、空白收集目的、暂缺选项或矩阵行。
- 尚未写完或暂不能编译的规则与流程（`logic`/`flow` 不参与草稿编译）。
- 文本题的 `max_length` 为 0、选择题选项少于 2 个、多选区间暂未配好等中间配置。
- 数值题上下界暂未满足大小关系。

草稿阶段仍强制拦截：

1. 上述所有文本长度上限与 U+0000 空字符（含 `FlowNode::End.message`）。
2. 题目数超过 100。
3. 整卷身份全局唯一且非 Nil：题目、选择题选项、矩阵子行、矩阵列共享同一个 `HashSet`，任一重复或 Nil 立即报错，并定位到所属题目 ID（整卷级错误 `question_id` 为 `None`）。按问卷结构预先计算身份容量，避免校验期间反复扩容。
4. 选择题选项数超过 50。
5. `multiple_choice` 的 `min_choices`、`max_choices` 超过 50（此时不检查二者大小顺序）。
6. `text` 的 `max_length` 超过 200、`textarea` 的 `max_length` 超过 1000。
7. `number` 的 `min`/`max` 非有限数值（`NaN`、正负无穷）。
8. 评分题两个端点说明超过 100 字符。
9. 矩阵题子行超过 20、量表列超过 10、列分值越出 `-10_000..=10_000`、行列标题超长或含空字符。

### `validate_publish`

`validate_publish`（[logic-core/src/domain.rs:666-755](../logic-core/src/domain.rs#L666-L755)）先执行字段校验并编译规则与插值模板，再补充完整性检查：

- 问卷标题与收集目的经 `trim()` 后非空。
- 至少一道题目；每道题目标题经 `trim()` 后非空。
- 选择题（单选与多选）至少 2 个选项，且所有选项文字非空白。
- 多选题满足 `max_choices != 0`、`min_choices <= max_choices`、`max_choices <= options.len()`。
- 文本题（单行与多行）`max_length >= 1`（草稿允许 0）。
- 数字题若同时给出 `min` 与 `max`，要求 `min <= max`；当 `integer == true` 时还要求 `min.ceil() <= max.floor()`，即闭区间内至少存在一个数学整数。
- 评分题 `min <= max`。
- 矩阵题至少 1 个子行、至少 2 个量表列，且所有行列标题非空白。

选项文字和题目标题允许彼此相同，通过稳定 ID 区分。流程中包含筛选结束（`FlowOutcome::ScreenOut`）不阻止发布，落库分类由提交求值结果决定。

### 规则与插值编译

- `Document::compile_logic`（[logic-core/src/domain.rs:640-652](../logic-core/src/domain.rs#L640-L652)）：公开入口，先复用 `check_draft_inputs`（把错误映射为带路径的 `LogicError`），再调用内部 `compile_logic_and_piping`（[logic-core/src/domain.rs:654-664](../logic-core/src/domain.rs#L654-L664)）并只返回 `Option<CompiledDocumentLogic>`。
- `compile_logic_and_piping`（`pub(crate)`）：配置了 `logic` 时调用 `DocumentLogic::compile_with_thank_you(&self.questions, Some(&self.thank_you))`，返回 `(Some(compiled), CompiledPiping::default())`（流程与插值编译产物已挂在 `CompiledDocumentLogic` 内）；未配置 `logic` 时调用 `compile_plain_document` 校验题目题面与结束语的普通插值模板，返回 `(None, piping)`，因此无规则文档也无法带着错误插值发布。
- 内部 `validate_compiled`（[logic-core/src/domain.rs:385-395](../logic-core/src/domain.rs#L385-L395)）将上述编译失败折叠为 `ValidationError`，供发布校验与 `PreparedDocument::new` 共用。

## 答案规范化与校验

`Document::validate_answers(answers: Vec<Answer>) -> Result<BTreeMap<Uuid, Value>, ValidationError>`（[logic-core/src/domain.rs:799-827](../logic-core/src/domain.rs#L799-L827)）先执行草稿字段校验并编译逻辑与插值，再构造 `CompiledPlan` 执行答案校验；不校验发布态文案（标题、说明等由发布流程保证）。返回值是按题目 UUID 排序的规范化答案映射，用于持久化与幂等比较。

### 缺失语义

- `null`、空白文本（`str::is_whitespace()` 全部为真，包括 Unicode 空白）、空多选数组、空矩阵对象或所有值均为 `null` 的矩阵对象都归一为“未回答”。
- 可选题的缺失项不写入结果映射；必填题缺失时返回带题目 ID 的错误，错误消息包含“必填”。
- 非空白文本保留原文，不修剪、不截断。
- 数值 `0` 仍是有效答案，不会被当作缺失。

### 各题型规范化规则

`Question::normalize_answer`（[logic-core/src/domain.rs:942-1115](../logic-core/src/domain.rs#L942-L1115)）与 `validate_answers` 共享同一套规则：

| 题型 | 接受的输入 | 规范化输出与拒绝条件 |
| --- | --- | --- |
| `single_choice` | 选项 UUID 字符串（大小写十六进制均可） | 输出小写标准 UUID 字符串；非字符串、非标准格式或 Nil 报“选项 ID 必须是合法的 UUID 字符串”；不在本题选项内报“选项不属于此版本的当前题目” |
| `multiple_choice` | 选项 UUID 数组 | 空数组视为未回答；非数组报“多选答案必须是选项 ID 数组”；数量不在 `min_choices..=max_choices` 报“请选择 X 到 Y 个选项”；拒绝非法 ID、重复选项、不属于本题的选项；输出按选项 UUID 升序、无重复的小写 UUID 数组 |
| `text` / `textarea` | 字符串 | 长度按 Unicode 标量计数超限报“文本答案最多允许 N 个 Unicode 字符”；拒绝 U+0000；单行题拒绝七个换行码点（`\n`、`\r`、U+000B、U+000C、U+0085、U+2028、U+2029）报“单行文本不能包含换行字符”；非字符串报“文本答案必须是字符串”；纯空白归一为未回答 |
| `number` | 有限 JSON 数字（不接受字符串、布尔值、非有限值） | 非有限或非数字报“答案必须是有限的 JSON 数字（例如 3 或 -1.5）”；`integer: true` 时要求 `fract() == 0.0`（`2` 与 `2.0` 等价），否则报“此题只接受整数”；超出闭区间按实际存在的一侧报“数值必须在 X 到 Y 之间”“数值不能小于 X”或“数值不能大于 Y”；结果统一为有限 `f64` JSON 数字，`-0.0` 归一为 `0.0` |
| `rating` | 有限 JSON 数字 | 必须为 `min..=max` 之间的整数，否则报“评分必须是 X 到 Y 之间的整数”；结果统一为有限 `f64` JSON 数字并归一负零 |
| `matrix_single` | JSON 对象，键为子行 UUID，值为列 UUID 或 `null` | 非对象报“矩阵答案必须是 JSON 对象”；键非法报“矩阵子行 ID 必须是合法的 UUID 字符串”；未知子行报“矩阵子行不属于此版本的当前题目”；重复子行报“矩阵答案不能包含重复子行”；值非空时必须是本题合法列 ID（同理校验非法 ID 与归属）；输出仅保留非 `null` 行，按行 UUID 升序构造键值均为小写标准 UUID 的对象；若所有值为 `null` 则归一为未回答 |

文本单遍扫描的错误优先级为长度 → 空字符 → 换行 → 空白视为缺失。答案顺序、多选选项顺序、矩阵对象键顺序、数字写法（`1` 与 `1.0`）、正负零均不影响最终规范化结果的逐字节序列化。

### PreparedDocument 与复用编译计划

`PreparedDocument`（[logic-core/src/domain.rs:835-940](../logic-core/src/domain.rs#L835-L940)）是已完成字段/发布校验、规则编译、流程构建与题目索引的不可变文档，内部持有 `Arc<Document>` 与只构建一次的 `CompiledPlan`：

- `PreparedDocument::new(document)`：执行 `validate_compiled`（草稿字段 + 规则/插值编译），不要求发布态文案完整。
- `PreparedDocument::publish(document)` / `Document::prepare_publish(self)`：执行完整发布校验后构建。
- `document()`、`document_arc()`、`into_document()`：借用、克隆共享句柄（不复制题面）或解包文档（仅在其他共享句柄存在时复制一次）。
- `validate_answers(answers)`：复用编译计划校验并规范化答案。
- `evaluate_stored_states(answers: &BTreeMap<Uuid, Value>)`：从已存规范化答案重算三态与适用性，跳过路径分配；路径未到达结束节点属于领域错误，筛选结束不再视为错误。
- `evaluate_submission(answers)`：一次返回规范化答案、三态与终点结果（`EvaluatedResponse` / `FlowOutcome`）。

`PreparedDocument::new` 在加载已存问卷时被后端仓储层使用（[backend/src/repository.rs:192](../backend/src/repository.rs#L192)）；发布草稿在 [backend/src/surveys.rs:1015](../backend/src/surveys.rs#L1015) 经 `prepare_publish()` 校验并生成发布版本。

## 复制与身份重写

`Document::renew_ids(&mut self)`（[logic-core/src/domain.rs:757-797](../logic-core/src/domain.rs#L757-L797)）用于复制问卷，为所有实体生成新的 UUIDv7 并重写规则引用；除身份外，内容、规则与显示顺序保持不变。普通保存和题目排序不得调用该方法。具体行为：

1. 为每道题目、每个选择题选项、每个矩阵子行、每个矩阵列分别生成 `Uuid::now_v7()`，同时记录旧身份到新身份的映射；矩阵列与选择题选项共用同一张 `option_ids` 映射（二者都作为“选项值”被表达式引用）。
2. 若存在 `DocumentLogic`，调用 `renew_references(&question_ids, &option_ids, &row_ids)`（实现位于 [logic-core/src/logic_document.rs:530-582](../logic-core/src/logic_document.rs#L530-L582)）：
   - 为每个计算变量生成新的 UUIDv7，并重写变量表达式中的 `question_id`、`option_id`、`row_id`、`variable_id` 与 `option_ids` 数组引用。
   - 重写每条规则的 `question_id` 以及 `visible_if`、`required_if`、`validate` 表达式中的身份引用。
   - 通过 `FlowDefinition::renew_ids` 重写流程的入口、页面题目列表、分支条件与跳转目标、结束节点身份，保持节点拓扑顺序和索引对应关系，结束节点的自定义文案保持不变。
   - 别名映射（`aliases`）的键随实体身份一起改写；找不到新身份的旧条目（对应已删除实体）被直接丢弃。

`logic-core/tests/domain.rs` 验证了普通文档、带规则与流程的文档、带矩阵题及多终点文案的文档在 `renew_ids` 后不残留任何旧题目/选项/行列/变量/节点身份，且仍可通过发布校验与编译求值。

## 夹具与测试

### 共享夹具

`fixtures/survey-logic/` 下的 JSON 文件由 Rust 领域测试与前端契约测试共同读取：

- [fixtures/survey-logic/input-contracts.json](../fixtures/survey-logic/input-contracts.json)：
  - `document: "diamond"` 与 `canonical_id`（`aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa`），以及 `configuration_paths`（题目 ID、选项 ID、变量 ID、流程条件中的 `option_id` 四个配置位置）。
  - `uuid_cases`：小写连字符、大写连字符、无连字符、零 UUID 四组身份样本，分别带 `configuration_valid` 与 `option_valid` 预期。
  - `text_cases`：空串、普通与 Unicode 空白、单独下一行字符（均视为未回答），字节序标记字符、空白包围字节序标记、空白包围正文（均视为已回答）共六组文本样本。
- [fixtures/survey-logic/flows.json](../fixtures/survey-logic/flows.json)：包含 `diamond`、`matrix`、`priority`、`multi_end` 等流程文档，供 `Document::renew_ids`、发布校验和子结构测试按名称取用。
- `fixtures/survey-logic/documents.json`、`texts.json`、`expressions.json`、`submissions.json` 分别覆盖文档级编译、动态文本、表达式与提交契约。

`logic-core/tests/support/mod.rs` 负责读取上述夹具，并对 `questions`、`variables`、`rules` 数组中的字符串按 `fragments` 命名片段展开。

`input-contracts.json` 中 `uuid_cases` 与 `text_cases` 的消费方：

- 领域测试 `logic-core/tests/domain.rs` 用 `text_cases` 验证必填/可选文本题的缺失与保留语义。
- `logic-core/tests/flow.rs` 用 `configuration_paths` 与 `uuid_cases` 逐一扰动配置字段和选项答案值，验证严格 UUID 规则在文档反序列化、规则编译、答案校验、流程求值与事件解码中一致生效。
- 前端契约测试 `frontend/tests/contract/input-contracts.test.mjs` 读取同一份夹具校验前端侧的 UUID 与文本语义。

### 领域测试

- [logic-core/tests/domain.rs](../logic-core/tests/domain.rs)：集成回归，覆盖共享空白夹具、草稿容量与长度成对生效、规则编译失败映射为可定位校验错误、发布校验逐项拦截、筛选流程可发布、答案顺序/数值写法不影响规范化、重复与外来身份不可覆盖绕过、可选空答案省略与零值保留、Unicode 标量计数与单行换行拒绝、文本配置与答案各自上限、标题/说明/目的容量、数值整数校验与写法规范化、U+0000 拒绝、题目未知/缺失字段拒绝、`renew_ids` 在普通/规则流程/矩阵/多终点文案场景下的引用迁移一致性、空题目说明跳过序列化且发布校验拦截无规则文档的错误插值。
- [logic-core/src/tests/domain.rs](../logic-core/src/tests/domain.rs)：模块内单测，覆盖 Unicode 字符长度与题目定位、非有限数值边界、七类题型 `normalize_answer` 的逐项规范化与错误消息、矩阵容量/分值/全局身份唯一性及发布期非空约束。
- [logic-core/src/tests/identity.rs](../logic-core/src/tests/identity.rs)：身份解析与单值/数组/映射反序列化的格式、大小写、Nil 拒绝及排序行为。

## 代码索引

| 文件 | 内容 |
| --- | --- |
| [logic-core/src/lib.rs](../logic-core/src/lib.rs) | crate 入口，仅公开 `domain` 与 `identity` 模块 |
| [logic-core/src/domain.rs](../logic-core/src/domain.rs) | 常量、`Document`/`Question`/`QuestionKind`/`Choice`/`MatrixRow`/`MatrixColumn`/`Answer`、`ValidationError`、草稿/发布/答案校验、`PreparedDocument`、`renew_ids`、答案规范化辅助函数与跨模块再导出 |
| [logic-core/src/identity.rs](../logic-core/src/identity.rs) | 严格 UUID 解析 `parse` 及 `serde` 反序列化函数 `deserialize`/`deserialize_vec`/`deserialize_map` |
| [logic-core/src/flow.rs](../logic-core/src/flow.rs) | 被 `Document` 引用的流程定义、节点与 `renew_ids` 身份重写、`CompiledPlan` 与提交求值 |
| [logic-core/src/logic_document.rs](../logic-core/src/logic_document.rs) | `DocumentLogic` 结构、规则编译与 `renew_references` 表达式身份重写 |
| [logic-core/src/piping.rs](../logic-core/src/piping.rs) | 无规则文档与有规则文档共用的插值模板编译与重写辅助 |
| [logic-core/tests/domain.rs](../logic-core/tests/domain.rs) | 领域集成测试与夹具驱动回归 |
| [logic-core/src/tests/domain.rs](../logic-core/src/tests/domain.rs) | 领域模块内单测 |
| [logic-core/src/tests/identity.rs](../logic-core/src/tests/identity.rs) | 身份模块内单测 |
| [logic-core/tests/support/mod.rs](../logic-core/tests/support/mod.rs) | 夹具读取与命名片段展开 |
| [fixtures/survey-logic/input-contracts.json](../fixtures/survey-logic/input-contracts.json) | 跨端 UUID 与文本输入契约夹具 |
| [frontend/tests/contract/input-contracts.test.mjs](../frontend/tests/contract/input-contracts.test.mjs) | 消费共享夹具的前端契约测试 |