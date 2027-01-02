# 规则引擎与文本 DSL

`logic-core` 是纯领域 crate，不依赖 HTTP、数据库或文件系统，并可编译到 `wasm32-unknown-unknown`。规则表达式、文档级规则包与文本 DSL 均位于该 crate；`logic.rs`、`logic_document.rs`、`logic_text.rs` 是私有模块，通过 `domain` 模块统一再导出，外部调用方通常从 `questionnaire_logic::domain` 使用这些类型和入口。

相关模块导航：

- [问卷模型与规范化](domain.md)：`Document`、`Question`、`QuestionKind`、各类 ID 与领域边界。
- [流程与动态文本](flow.md)：流程节点编译、分支可达性、流程会话、动态插值 `piping`。
- [WASM 引擎边界](wasm.md)：领域类型跨越 WASM 的 JSON 信封以及前端封装。

## 1. 模块与公开入口

| 入口 | 位置 | 作用 |
| --- | --- | --- |
| `compile_expression(raw, questions)` | `../logic-core/src/logic.rs` | 编译单个表达式包，返回 `CompiledExpression` |
| `CompiledExpression::evaluate` | `../logic-core/src/logic.rs` | 在答案映射上求值，返回 `LogicValue` 或 `LogicError` |
| `DocumentLogic::compile(questions)` | `../logic-core/src/logic_document.rs` | 编译整份规则包：变量、题目规则、流程与动态插值 |
| `CompiledDocumentLogic::evaluate(answers)` | `../logic-core/src/logic_document.rs` | 计算全部变量与题目规则结果 |
| `parse_logic_text(source, questions)` | `../logic-core/src/logic_text.rs` | 解析并完整校验文本 DSL，返回 `DocumentLogic` |
| `inspect_logic_text(source, questions)` | `../logic-core/src/logic_text.rs` | 容错扫描绑定，返回 `LogicTextInspection` 与可选诊断 |
| `format_logic_text(logic, questions)` | `../logic-core/src/logic_text.rs` | 将规则包格式化为确定性文本 DSL |

这些公开名称在 `../logic-core/src/domain.rs` 中统一再导出，包括 `CompiledExpression`、`DocumentLogic`、`CompiledDocumentLogic`、`DocumentLogicValues`、`RuleValues`、`LogicError`、`LogicErrorCode`、`LogicValue`、`LogicValueType`、`LogicTextError`、`LogicTextBinding`、`LogicTextInspection` 等。`../logic-core/src/lib.rs` 只公开 `domain` 与 `identity`，其余规则模块作为内部实现。

---

## 2. 表达式编译与求值

### 2.1 表达式包与版本

单个表达式包顶层结构见 `../logic-core/src/logic.rs`：

```json
{
  "dsl_version": 1,
  "semantics_version": 1,
  "expression": { "op": "boolean", "value": true }
}
```

- 顶层对象使用 `deny_unknown_fields`，`dsl_version` 与 `semantics_version` 必须是 JSON 整数且都等于 `1`。
- 非整数版本在反序列化/版本检查阶段返回 `invalid_syntax`；整数但不等于 `1` 返回 `unsupported_version`，错误路径为 `$`。
- 表达式节点使用 `op` 字段区分，所有节点均拒绝未知字段。
- 节点反序列化前先经过原始预算检查 `check_raw_budget`：最多 `256` 个节点、深度最多 `16`；超限返回 `limit_exceeded`，路径 `$.expression`。
- 数字字面量以字符串保存，原始文本最多 `64` 字节；必须是首尾无空白的合法 JSON 数字，接受有限 `binary64` 数值，`-0` 归一为正零。`1e400`、`+1`、`01`、带换行或超长原文均被拒绝。
- 文本字面量拒绝 U+0000，最多 `MAX_TEXT_LENGTH`（5000）个 Unicode 标量。
- 正则模式最多 `256` 个 Unicode 标量；先在编译期以 `1 MiB` 的 regex 大小上限单独验证，再用 `^(?:pattern)$` 编译为整串匹配。

### 2.2 表达式节点

`Expression` 枚举定义于 `../logic-core/src/logic.rs`，JSON 形态对应如下：

| `op` | 字段 | 静态结果类型 |
| --- | --- | --- |
| `boolean` | `value: bool` | `boolean` |
| `number` | `value: string` | `number` |
| `text` | `value: string` | `text` |
| `option` | `option_id` | `choice` |
| `answer` | `question_id` | 题目标量类型 |
| `answered` | `question_id` | `boolean` |
| `variable` | `variable_id` | 声明的值类型 |
| `selected` | `question_id`, `option_id` | `boolean` |
| `contains_any` / `contains_all` | `question_id`, `option_ids: string[]` | `boolean` |
| `row_answered` | `question_id`, `row_id` | `boolean` |
| `row_answer` | `question_id`, `row_id` | `choice` |
| `row_selected` | `question_id`, `row_id`, `option_id` | `boolean` |
| `row_score` | `question_id`, `row_id` | `number` |
| `matrix_score` | `question_id` | `number` |
| `not` | `expression` | `boolean` |
| `all` / `any` | `expressions: []`，非空 | `boolean` |
| `compare` | `comparison`, `left`, `right` | `boolean` |
| `coalesce` | `value`, `fallback` | 两侧相同类型 |
| `length` | `value` | `number` |
| `if` | `condition`, `then_branch`, `else_branch` | 两分支相同类型 |
| `negate` | `value` | `number` |
| `contains` | `text`, `substring` | `boolean` |
| `starts_with` | `text`, `prefix` | `boolean` |
| `matches` | `text`, `pattern` | `boolean` |
| `round` / `floor` / `ceil` | `value`, `digits` | `number` |
| `arithmetic` | `operator`, `left`, `right` | `number` |

`comparison` 取值为 `eq`、`ne`、`lt`、`le`、`gt`、`ge`；`operator` 取值为 `add`、`subtract`、`multiply`、`divide`。

值类型为 `LogicValueType` 的五种名称：`boolean`、`number`、`text`、`choice`、`choices`。它们同时用于 JSON 字段、文本 DSL 类型名与序列化输出，名称解析和文本输出由同一组 `as_str` / `from_name` 方法实现。

题目标量类型映射如下：

- `SingleChoice` → `choice`
- `MultipleChoice` → `choices`
- `Text` / `Textarea` → `text`
- `Number` / `Rating` → `number`
- `MatrixSingle` 不通过 `answer` 直接读取，只能使用矩阵相关节点；对矩阵题调用 `answer` 会在编译期返回 `type_mismatch`。

### 2.3 绑定与身份检查

`CompilationContext` 在编译表达式前为题目、矩阵行、选项、矩阵列和计算变量建立绑定表：

- 所有题目 ID、选项 ID、矩阵行 ID、矩阵列 ID、变量 ID 必须非 Nil，且在整份文档内唯一。
- 题目数量最多 `100`；每道选择题最多 `50` 个选项；矩阵最多 `20` 行、`10` 列；矩阵列分值必须在 `-10000..=10000`。
- 选项和矩阵列记录所属题目，供 `option` 字面量与 `answer` / `row_answer` 的身份域比较使用。
- 计算变量使用自己的 ID 和声明类型参与绑定，`answer` 与 `question_id` 不能指向变量，`variable` 节点不能指向题目。
- 表达式编译过程收集两类依赖：直接题目依赖 `dependencies` 与变量依赖 `variable_dependencies`；两者以 `BTreeSet` 存储，对外提供按 UUID 排序的直接题目依赖。
- `option` 字面量要求选项存在，并把结果类型标为 `choice`，同时记录该选项所属题目作为比较域。
- 对矩阵题的 `row_answered`、`row_answer`、`row_selected`、`row_score`，要求题目标识指向矩阵题且行/列属于该题；非法行或列返回 `invalid_reference`。

### 2.4 静态类型与比较约束

编译阶段执行完整类型检查，短路分支也必须通过：

- `not`、`all`、`any`、`if` 的条件必须是 `boolean`；`all` / `any` 的空列表返回 `invalid_syntax`。
- `compare` 两侧类型必须相同，且只能是 `boolean`、`number`、`text`、`choice`；非 `eq`/`ne` 的大小比较仅允许 `number`。
- 两侧都带单选身份域且来自不同题目时拒绝比较，返回 `type_mismatch`；只有标量单选题的 `answer` 与矩阵题的 `row_answer` 携带所属题目身份域（`option` 字面量携带所属选项/矩阵列所在题目身份域），计算变量（即使类型为 `choice`）不携带身份域；`row_answer` 与同题矩阵列 `option` 字面量共享矩阵题身份域，可安全比较。
- `coalesce` 两侧类型必须相同；若两侧均带相同身份域则结果保留该域，否则域为空。
- `if` 条件固定为布尔，两分支类型必须相同；结果域仅在两分支域相同且非空时保留。
- `length` 只接受 `text` 或 `choices`，返回 `number`。
- `negate` 与 `arithmetic` 只接受 `number` 操作数。
- `contains`、`starts_with` 的两侧必须是 `text`；`matches` 要求文本为 `text`，模式必须为编译期字符串。
- `round`、`floor`、`ceil` 的 `digits` 必须是 `0..=6` 的 JSON 整数，缺省或非法结构返回 `invalid_syntax`。
- `Compare` 不支持 `choices` 集合的直接比较；多选条件应通过 `contains_any`、`contains_all` 或 `length` 表达。

### 2.5 求值与三值语义

求值结果为 `LogicValue`：

- `Missing`：无适用答案，布尔位置的缺失对应三值逻辑中的 unknown；
- `Boolean(bool)`；
- `Number(f64)`，零统一规范化成正零；
- `Text(String)`，不裁剪、不归一化；
- `Choice(Uuid)`；
- `Choices(Vec<Uuid>)`，按排序后的无重复集合表示。

序列化形式为 `{"type":"missing"}`，或带 `value` 的 `{"type":"boolean","value":...}` 等结构。

主要求值规则：

- 答案映射中不存在该题或答案为 `null` 时读出 `Missing`；数字答案必须是有限 JSON 数字，文本答案必须是字符串，单选答案必须属于该题选项，多选答案必须是无重复且数量不超过限制的选项数组，否则返回 `invalid_answer`。
- 矩阵答案必须按行映射到合法列；空对象或没有已选行时视为无答案；未作答的行读取 `row_answer`、`row_selected`、`row_score` 返回 `Missing`。
- `answered(q)` 判断标量答案是否存在；对矩阵题判断是否至少有一行作答。`row_answered(q, r)` 判断指定矩阵子行是否存在，两者都不会产生 `Missing`。
- `selected`、`contains_any`、`contains_all` 在缺少选择题答案时返回 `Missing`；否则返回布尔结果。
- `all` 按顺序短路：任一为假立即返回假，后面的表达式不求值；`any` 任一为真立即返回真。没有支配结果且出现 `Missing` 时返回 `Missing`。因此 `未知 && false = false`，`未知 || true = true`。
- `not` 对 `Missing` 仍返回 `Missing`。
- `compare` 任一操作数为 `Missing` 时返回 `Missing`；数字使用 `f64` 总序比较，文本按字符串顺序比较，选项身份按 UUID 比较，布尔按真值比较。
- `coalesce` 仅在首值为 `Missing` 时求值回退值；不会吞掉计算错误。
- `if` 条件为 `Missing` 时直接返回 `Missing`；条件为真/假时只求值对应分支。
- `negate`、`length`、`contains`、`starts_with`、`matches`、`round`/`floor`/`ceil`、`arithmetic` 在操作数为 `Missing` 时返回 `Missing`。
- 算术除零、有限操作数运算上溢产生非有限结果、舍入缩放溢出均返回 `arithmetic_error`。
- 数组长度按元素个数，文本 `length` 按 Unicode 标量个数计数，不按字节数。
- `matches` 使用整串锚定匹配；编译期先单独校验原文正则（防止 `a)|(b` 类不平衡模式被包裹掩盖），再编译为 `^(?:pattern)$`，两次均受 `1 MiB` 内存上限约束，运行期不重新编译。
- `round` 按十进制缩放后取整再缩回；`floor`/`ceil` 对已经位于目标精度的值（如 `0.29`）保留原值，避免二进制缩放误差造成额外跳位。负数 `round` 按远离零方向舍入。
- 矩阵 `matrix_score` 对全部已作答行按列分值的 `i64` 求和；没有任何已作答行时返回 `Missing`。

### 2.6 错误模型

`LogicError` 使用稳定字段结构，不暴露答案原文：

- `code: LogicErrorCode`
- `path: String`：从表达式包根节点或规则包字段开始的 AST 路径
- `question_id: Option<Uuid>`：涉及的题目
- `message: Cow<'static, str>`：中文诊断信息

错误分类在 `../logic-core/src/logic.rs` 定义。表达式与规则包直接使用的分类包括：

| 分类 | 典型来源 |
| --- | --- |
| `invalid_syntax` | JSON 结构不符合契约、未知字段、空逻辑列表、非法舍入位数、非法文本或正则语法 |
| `unsupported_version` | DSL 或执行语义版本不是整数 `1` |
| `limit_exceeded` | 表达式节点/深度、题目数量、正则长度、文本大小等超出预算 |
| `invalid_reference` | 题目、选项、矩阵行/列、变量不存在、跨题选项引用、重复变量/规则、别名不合法等 |
| `type_mismatch` | 操作数类型不匹配、规则表达式不是布尔、矩阵题误用 `answer` 等 |
| `invalid_number` | 数字常量超出有限浮点数范围或原文不符合要求 |
| `invalid_answer` | 上下文答案格式、选项归属、重复多选值等不符合绑定题型 |
| `arithmetic_error` | 除零、非有限结果、舍入缩放溢出 |
| `dependency_cycle` | 计算变量形成循环依赖 |
| `forward_reference` | 题目规则依赖自身（显示/必填规则）或后续题目 |

共享枚举还包含流程和答案校验使用的 `invalid_flow`、`unavailable_dependency`、`invalid_event`、`required_answer`、`constraint_failed`、`unknown_condition`、`inapplicable_answer` 与保留的 `screened_out`。

表达式错误路径在文档编译中会通过 `relocate` 从 `$.expression` 替换到具体位置，例如 `$.logic.rules[0].visible_if`。

### 2.7 存在性守护与依赖分析

`CompiledExpression::required_reads` 计算求值必然需要读取的题目集合，供流程和动态插值检查分支汇合后的依赖可用性：

- 字面量、`answered`、`row_answered`、`option` 本身不要求读取答案内容。
- `all` / `any` 中前置表达式通过 `presence_guards(truth)` 保护后续对同一题的读取：`answered(q)` 与 `row_answered(q, r)` 在 `truth == true`（如 `all`）下提供保护；`not(expr)` 翻转 `truth`（因此 `any(!answered(q), answer(q) > 0)` 或 `any(!row_answered(q, r), ...)` 在 `truth == false` 下同样保护后续分支对该题的读取）；同向逻辑组（`*all == truth`）递归传递保护。
- `coalesce` 只把回退分支视为必然读取；`if` 将条件与两个分支保守合并；其他复合节点合并子表达式读取。
- `variable` 节点展开为对应变量依赖的题目集合（由文档编译器按拓扑序完整提供，缺失视为内部不变量违约）。
- `CompiledExpression::literal_boolean` 供流程识别根节点为布尔常量的条件。

---

## 3. 文档级规则包

### 3.1 `DocumentLogic` 结构

`DocumentLogic` 定义于 `../logic-core/src/logic_document.rs`，是可持久化的规则包：

| 字段 | 说明 |
| --- | --- |
| `flow` | 可选 `FlowDefinition`；缺省时由编译结果构造隐式单页流程 |
| `dsl_version` | 格式版本，只接受整数 `1` |
| `semantics_version` | 执行语义版本，只接受整数 `1` |
| `variables` | 计算变量数组，声明顺序不决定执行顺序 |
| `rules` | 每道题最多一条 `QuestionRule` |
| `aliases` | 可选的实体 ID → 展示别名映射，键为题目、选项、矩阵子行/列、变量或流程节点 ID；为空时不序列化 |

`ComputedVariable` 包含：

- `id`：稳定变量 ID
- `value_type`：期望结果类型
- `expression`：原始 JSON 表达式

`QuestionRule` 包含：

- `question_id`：规则所属题目
- `visible_if`：可选显示条件
- `required_if`：可选动态必填条件，与题目静态 `required` 取或
- `validate`：可选自定义约束

规则对象至少需要配置一个表达式；三个表达式都必须编译为布尔类型。

### 3.2 文档编译流程

`DocumentLogic::compile(questions)` 委托内部 `compile_with_thank_you(questions, None)`，按以下顺序检查并产出 `CompiledDocumentLogic`（文档级调用方 `Document::compile_logic_and_piping` 会传入 `Some(&self.thank_you)`）：

1. 校验 `aliases` 的值：必须是 ASCII 标识符 `[A-Za-z_][A-Za-z0-9_]*`，不能是保留字，且各值互不重复。别名键可以指向已删除实体而不影响编译。
2. 限制变量数与规则数均不超过 `MAX_QUESTIONS`（100）。
3. 若变量、规则和流程均为空，仍会建立 `CompilationContext` 检查版本和题目绑定，并编译文档级插值；返回空规则编译结果。
4. 对每个变量表达式、规则表达式和流程分支表达式逐条执行原始预算检查。
5. 收集题目、选项、矩阵行列和变量身份，拒绝 Nil、重复或跨类别冲突。
6. 建立 `CompilationContext`，编译全部变量表达式并核对声明的 `value_type`。
7. 根据变量之间的依赖执行拓扑排序；同层可执行变量按 UUID 升序取出，生成确定性的 `variable_order`。存在环时返回 `dependency_cycle`，路径 `$.logic.variables`。
8. 编译题目规则：目标题目必须存在且只能出现一条规则；规则不能为空；每个字段按布尔类型编译；显示/必填规则不能引用当前题或后续题，`validate` 可以引用当前题但不能引用后续题；通过变量间接形成的题目依赖也会展开检查。前向引用返回 `forward_reference`。
9. 若配置了流程，使用同一身份集合与规则编译结果调用流程编译器；随后编译动态插值模板。未配置流程时，`into_flow_and_piping` 会在需要时构建隐式单页流程。
10. 规则保持文档声明顺序；变量错误路径定位到 `$.logic.variables[i].expression`，规则错误路径定位到 `$.logic.rules[i].{visible_if|required_if|validate}`。

### 3.3 变量依赖与求值

- 公开接口：
  - `CompiledDocumentLogic::variable_order()` 返回拓扑顺序的变量 ID。
  - `evaluate(answers)` 按拓扑顺序计算所有变量，再计算全部题目规则，返回 `DocumentLogicValues`（含 `variables: BTreeMap<Uuid, LogicValue>` 与 `rules: BTreeMap<Uuid, RuleValues>`，其中 `visible_if`、`required_if`、`validate` 均为 `Option<LogicValue>`）。
- 内部接口（`pub(crate)`，供流程与插值引擎复用）：
  - `variable_question_dependencies(id)` 返回该变量传递依赖的全部题目身份，包括它引用的其他变量所依赖的题目。
  - `evict_dependent_variables` 在某题校验失败并回滚答案时，移除传递依赖该题的变量缓存。
  - `evaluate_expression` 与 `evaluate_variable` 通过可变缓存按需解析变量依赖，短路分支不会触发未使用变量的计算。
- 求值入口假设答案已经按问卷规则规范化并排除了不适用答案；它不代替题目必填、长度、范围和路径校验。

### 3.4 身份重写

`DocumentLogic::renew_references(questions, options, rows)` 用于复制或重签文档身份：

- 为每个变量重新生成 UUID，并递归改写变量表达式中的 `question_id`、`option_id`、`row_id`、`variable_id` 与 `option_ids`。
- 改写规则目标题目、规则表达式及流程节点/分支引用。
- 流程节点身份也同步更新，并返回新节点映射。
- `aliases` 的键随实体一起改写；找不到新身份的已删除实体别名被丢弃。

---

## 4. 文本 DSL

文本 DSL 由 `../logic-core/src/logic_text.pest` 定义文法，`../logic-core/src/logic_text.rs` 实现解析、绑定、格式化与巡检。文法和预算常量均位于同一 crate，不依赖外部状态。

### 4.1 词法与整体结构

源码限制：

- 输入源码和格式化输出上限均为 `1,048,576` 字节（`MAX_LOGIC_TEXT_BYTES`）。
- 解析前先用无递归的 `lexicon` 词法入口限制容量与嵌套：初始 `statement` 层计入 depth `1`，括号、`if`、前缀 `!` 与前缀一元 `-` 都会增加深度；深度超过 `64` 返回 `limit_exceeded`。`;` 结束一条语句并重置该语句的嵌套累计。
- 解析为 AST 后仍由共享 `check_budget` 检查表达式深度不超过 `16`、节点数不超过 `256`。
- 空白字符包括空格、制表符、回车和换行；`//` 到行尾是注释，不支持块注释。
- 标识符只允许 ASCII 字母或 `_` 开头，后续为 ASCII 字母数字或 `_`；保留字不能用作别名或标识符。
- 预检会同时对每条字符串字面量执行 JSON 字符串解码（拒绝非法转义与孤立代理项）。
- 存在未闭合的 `if` 层时 `end` 关闭该 `if` 层，否则作为流程结束节点关键字并置位 `ends_primary`；`true`/`false` 视为操作数（置位 `ends_primary`），紧接完整操作数后的 `-` 视为二元减号而非一元负号。
- 保留字集合共 48 个，在 `logic_text.pest` 的 `reserved` 规则与 Rust 侧 `RESERVED_WORDS` 中各维护一份，单元测试会核对两者集合完全一致。保留字覆盖版本头、`bind`、`let`、规则关键字、流程关键字、类型名、函数名以及 `true`/`false` 等。
- 字符串字面量是双引号包裹的 JSON 风格字符串，反斜杠转义由 `serde_json::from_str` 解析；孤立代理项等无效 Unicode 转义会被拒绝。

程序结构：

```text
dsl <version> semantics <version>;
bind <category> <alias> = "<uuid>";
...
<statement>...
```

- 所有 `bind` 必须位于语句之前。
- 版本号在文法上只接受数字，版本语义在 `DocumentLogic::compile` 中统一检查，当前只支持 `1`。
- `bind` 类别只能是 `question`、`option`、`row`、`variable`、`node`；别名必须是合法标识符且不是保留字；ID 必须是标准 36 字符连字符 UUID 且非 Nil；重复别名或重复绑定身份会被拒绝。
- 绑定校验在源码顺序上检查：题目/选项/行必须对应文档中真实存在的实体；选项包括矩阵列，行对应矩阵子行；变量和流程节点必须在本文件中已有 `let` 或流程节点定义。未知或过期绑定返回 `invalid_reference`，并定位到该 `bind` 行。

### 4.2 语句与流程声明

`statement` 包含以下语句：

| 语法 | 说明 |
| --- | --- |
| `let <variable> : <type> = <expr>;` | 定义计算变量，变量别名必须绑定为 `variable` 类别；类型为 `boolean`、`number`、`text`、`choice`、`choices`；同一变量不能重复定义 |
| `visible <question> = <expr>;` | 设置题目显示规则 |
| `required <question> = <expr>;` | 设置题目动态必填规则 |
| `validate <question> = <expr>;` | 设置题目自定义约束 |
| `entry <node>;` | 设置流程入口节点；流程中出现节点时必须有且仅有一条 `entry` |
| `page <node> [<question>, ...] -> <node>;` | 页面节点，题目列表可以为空 |
| `branch <node> { when <expr> -> <node>; ... else -> <node>; }` | 分支节点，必须有 `else`，可没有 `when` |
| `end <node> = complete\|screen_out ["..."];` | 结束节点；可选 JSON 字符串为节点级结束文案，省略与显式空串在模型中严格区分 |

同一题目的 `visible`、`required`、`validate` 分别最多配置一次；文本解析会把针对同一题目的多条规则合并为一个 `QuestionRule`，同一字段重复配置会返回 `invalid_syntax`。

### 4.3 表达式文本语法

表达式中的原子与函数：

- 数字字面量符合文法：`0` 或以 `1`..`9` 开头的十进制整数，可选小数与指数部分；解析为 `{"op":"number","value":"原文"}`。
- 字符串字面量解析为 `text` 节点。
- `true` / `false` 解析为布尔常量。
- `if <cond> then <then> else <else> end` 解析为 `if` 节点，必须显式以 `end` 结束。`if` 作为二元操作数时需要显式闭合，格式化器会在二元表达式外增加括号以保持分组。
- 括号 `(...)` 仅改变分组，不生成额外 AST 节点。
- 表达式位置裸写绑定别名时：
  - `variable` 别名生成 `{"op":"variable","variable_id":...}`；
  - `option` 别名生成 `{"op":"option","option_id":...}`；
  - `question`、`row`、`node` 别名不能裸写作为值，否则返回 `invalid_reference`。
- 题目读取必须使用 `answer(q)`、`answered(q)` 等函数；矩阵行使用 `row_...` 系列函数。

内置函数与签名：

| 函数 | 参数数量与参数形态 | 说明 |
| --- | --- | --- |
| `answer(q)` | 1 个题目别名 | 读取题目答案 |
| `answered(q)` | 1 个题目别名 | 判断题目是否有答案 |
| `matrix_score(q)` | 1 个题目别名 | 矩阵题已答行分值总和 |
| `number("...")` | 1 个字符串字面量 | 编译期校验数字原文 |
| `length(expr)` | 1 个表达式 | 文本 Unicode 标量数或选项集合长度 |
| `selected(q, o)` | 题目别名、选项别名 | 单选题是否选中选项 |
| `contains_any(q, [o...])` | 题目别名、选项别名列表 | 多选题是否包含任意指定选项 |
| `contains_all(q, [o...])` | 题目别名、选项别名列表 | 多选题是否包含全部指定选项 |
| `coalesce(expr, expr)` | 2 个表达式 | 首值为缺失时使用回退值 |
| `contains(expr, expr)` | 2 个表达式 | 文本子串判断 |
| `starts_with(expr, expr)` | 2 个表达式 | 文本前缀判断 |
| `matches(expr, "...")` | 表达式、字符串字面量 | 整串正则匹配，模式必须是字面量 |
| `row_answered(q, r)` | 题目别名、行别名 | 矩阵子行是否已答 |
| `row_answer(q, r)` | 题目别名、行别名 | 矩阵子行所选列身份 |
| `row_selected(q, r, o)` | 题目、行、选项别名 | 矩阵子行是否选中指定列 |
| `row_score(q, r)` | 题目别名、行别名 | 矩阵子行所选列分值 |
| `round(expr[, digits])` | 表达式、可选非负整数 | 四舍五入 |
| `floor(expr[, digits])` | 表达式、可选非负整数 | 向负无穷取整 |
| `ceil(expr[, digits])` | 表达式、可选非负整数 | 向正无穷取整 |
| `all(expr, ...)` / `any(expr, ...)` | 至少一个表达式 | 合取/析取，空参数被拒绝 |

`round`、`floor`、`ceil` 省略位数时默认为 `0`；位数参数在文法上只接受纯 ASCII 数字字面量，并在编译期检查 `0..=6`。参数数量或引用类别错误按 `invalid_syntax` 拒绝。

运算符与优先级（从低到高）：

1. `||`（左结合，生成 `any`）
2. `&&`（左结合，生成 `all`）
3. `==`、`!=`、`<`、`<=`、`>`、`>=`（左结合，生成 `compare`）
4. `+`、`-`（左结合，生成 `arithmetic`）
5. `*`、`/`（左结合，生成 `arithmetic`）
6. 前缀 `!`（生成 `not`）与一元 `-`（生成 `negate`）

同运算符的 `&&` / `||` 链会被解析器扁平化为单个 `all` / `any` 节点，遇到混合运算符则保留优先级分组。一元 `-` 与二元减号由 Pratt 解析上下文区分；文法用 `- ~ !">"` 避免把流程箭头 `->` 当作减号。前缀一元负号与 `!`、括号和 `if` 共享词法嵌套预算。

### 4.4 文本诊断与巡检

- `LogicTextError` 由扁平化的 `LogicError`（`code`、`path`、`question_id`、`message`）和 `line`、`column` 组成。`line` 从 1 开始；`column` 从 1 开始并按 Unicode 标量计数，不是字节数。
- 词法/语法错误统一返回 `invalid_syntax`，错误路径为 `$`；完整解析后进行语义编译，语义错误保留对应的 `$.logic...` AST 路径。
- 语义编译失败时，解析器根据已记录的各语句源码位置，选择与错误路径匹配的最长前缀，将错误定位回具体的变量、规则字段、流程节点、分支条件或结束文案起始位置。
- 文本预检失败同样带有精确行列，例如超长源码定位到首行首列，嵌套深度超出 64（达到 65）定位到对应符号位置。
- `inspect_logic_text` 先做独立的 `bind` 容错扫描，再进行完整解析：
  - 扫描时跳过空白、`//` 注释和顶层字符串内容，只识别合法的 `bind <category> <alias> = "<uuid>";`（类别限于五种且 UUID 通过 `identity::parse`），不依赖完整程序是否能解析；
  - 返回 `LogicTextInspection`：成功时含 `logic: Some(...)`，失败时含 `error`、`error_offset`（由 `offset_of` 按行列换算的字节偏移）、`line`、`column`，但仍尽量保留已经扫描出的 `bindings`；
  - 扫描器本身不校验保留字、绑定实体是否存在或重复，这些由完整 `parse_logic_text` 校验。

### 4.5 格式化与别名

`format_logic_text(logic, questions)` 的唯一 Rust 实现位于 `../logic-core/src/logic_text.rs`：

- 格式化前先调用 `logic.compile(questions)`，非法规则包不会被输出。
- 绑定目标按固定顺序枚举：每题及其选项/矩阵行/矩阵列，随后变量，最后流程节点。
- 默认别名按位置生成：
  - 题目：`q{n}`
  - 选择题选项、矩阵列：`q{n}_o{m}`
  - 矩阵行：`q{n}_r{m}`
  - 变量：`v{n}`
  - 流程节点：`n{n}`
- 已配置在 `logic.aliases` 中的别名优先；默认名与占用别名冲突时追加 `_2`、`_3` 等后缀，直到不冲突。
- 输出顺序为：版本头、全部 `bind`、空行、变量声明、题目规则、流程声明与末尾换行；规则字段按 `visible`、`required`、`validate` 顺序写出，流程节点按节点数组顺序写出。
- 表达式先经 `Expression::deserialize` 还原为类型化 AST，再按固定文本形式输出：
  - 数字 AST 统一写成 `number("原文")`；
  - 文本写成 JSON 字符串；
  - `not` 写成 `!(...)`，`negate` 写成 `-(...)`；
  - `all` / `any` 写成 `all(...)` / `any(...)`；
  - 二元 `compare` / `arithmetic` 统一加括号并还原为对应运算符；
  - `if` 写成 `if ... then ... else ... end`（自身不额外包括号）；
  - `round`/`floor`/`ceil` 在 `digits == 0` 时省略第二个参数（如 `round(x)`），`digits > 0` 时输出 `round(x, {digits})`；
  - 矩阵与文本函数按固定参数格式输出，正则与结束文案使用 JSON 字符串转义。
- 格式化结果再次解析应得到相同的 `DocumentLogic`，且二次格式化保持逐字一致；只有偏离默认名且不是冲突后缀的别名会保存到 `logic.aliases`，冲突自动追加的后缀不会固化为自定义别名。
- 格式化结果字节数超过 `MAX_LOGIC_TEXT_BYTES` 时返回 `limit_exceeded`。

---

## 5. 共享夹具与测试覆盖

规则表达式、文档逻辑与文本 DSL 的共享样例位于 `../fixtures/survey-logic/`，Rust 测试通过 `../logic-core/tests/support/mod.rs` 读取并展开 `fragments` 引用。

| 夹具 | 内容 |
| --- | --- |
| `../fixtures/survey-logic/expressions.json` | 五种题型（单选、多选、文字、数字、矩阵量表）的题目，以及含 `program`、`answers_json`、`expected` 的表达式编译求值样例；覆盖三值缺失、短路、算术错误、选项域、正则整串匹配、舍入和矩阵表达式 |
| `../fixtures/survey-logic/documents.json` | 复用的 `base_logic`、`fragments` 变量/规则片段、`cases` 文档级编译求值样例（含顺序、缺失传播、循环依赖、类型不符、间接前向引用、重复规则、矩阵总分、自定义约束）以及 `piping_cases` 插值引用检查样例 |
| `../fixtures/survey-logic/texts.json` | `source_lines` 文本程序、替换生成语义/语法/定位错误或编辑期望的 `cases`、`format_base_logic` 与 `format_cases` 格式化期望文本；覆盖别名解析、优先级、数字/字符串保留、Unicode 列、保留字、函数参数、三元与一元负号、流程末尾文案、转义与错误定位 |
| `../fixtures/survey-logic/flows.json` | 文本测试通过 `support::flow_document` 获取 `diamond`、`priority`、`dynamic`、`plain`、`multi_end`、`matrix` 等命名流程文档，用于文本解析、规则与格式化往返 |

相关测试文件：

| 文件 | 覆盖方向 |
| --- | --- |
| `../logic-core/src/tests/logic.rs` | 值类型名称、错误路径定位、数字常量、选择题选择器、答案读取、存在性守护、选项域、正则、舍入与矩阵表达式 |
| `../logic-core/src/tests/logic_document.rs` | 空规则包、变量同层 UUID 排序、表达式引用重写、数量上限、重复变量、规则目标与空规则、别名合法性、身份重签后别名迁移 |
| `../logic-core/src/tests/logic_text.rs` | 字节偏移到行列换算、保留字集合一致性、文本预算与嵌套、三元嵌套、巡检绑定扫描、结束文案空串与转义、矩阵行绑定往返 |
| `../logic-core/tests/logic.rs` | 表达式与文档共享夹具、原始预算、版本门禁、编译结果类型/依赖/求值契约、文档插值用例 |
| `../logic-core/tests/logic_text.rs` | 文本共享夹具、文法负例、内置函数参数与引用类别、文本与表达式预算、一元负号与三元、保留字、巡检、格式化逐字节期望与幂等、三元作操作数、绑定定位、数字原文上限、身份碰撞、长逻辑链扁平化、未闭合三元、别名保存、选项节点、正则/舍入往返、多终点文案与转义 |

`../logic-core/src/tests/support.rs` 负责构造最小题目、选项和版本号；`../logic-core/tests/support/mod.rs` 负责展开夹具片段并提供 `texts()`、`expressions()`、`documents()`、`flows()` 等读取入口。测试代码中的 `format_cases` 期望是格式化输出的逐字节快照，Rust 与前端契约测试共用 `../fixtures/survey-logic/texts.json` 中的同一组数据。