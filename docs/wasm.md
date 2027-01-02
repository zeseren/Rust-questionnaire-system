# WASM 引擎边界

`logic-wasm/` 是 `logic-core/`（`questionnaire-logic`）面向浏览器的导出层。它把领域文档、表达式编译、DSL 文本解析/格式化、动态插值检查和有状态填写会话包装成 WebAssembly 导出函数，以 JSON 字符串信封与前端交换数据。后端直接依赖 `logic-core`，前端不经过后端实时调用规则引擎，而是加载随源码存放的 WASM 产物。仓库中不存在第二套 TypeScript 规则或流程实现；`frontend/src/wasm/index.ts` 只负责加载、编解码和错误还原。

## 1. Crate 与构建边界

### `logic-wasm` crate

[`logic-wasm/Cargo.toml`](../logic-wasm/Cargo.toml) 的配置如下：

- 包名 `logic-wasm`，版本 `0.1.0`，`edition = "2024"`，`rust-version = "1.94"`，`publish = false`。
- `crate-type = ["cdylib", "rlib"]`：`cdylib` 供 `wasm-pack` 生成 `.wasm`，`rlib` 让原生 `cargo test` 直接链接同一份边界函数。
- 依赖 `questionnaire-logic`（路径 `../logic-core`）、`serde`（启用 `derive`）、`serde_json`、`wasm-bindgen`。
- `[package.metadata.wasm-pack]` 中设置 `wasm-opt = false`。注释说明 `wasm-pack 0.15` 的 wasm-opt 调用未带 `--enable-bulk-memory-opt`（binaryen 133 默认关闭该特性，而 `wasm-bindgen` 产物包含 `memory.copy`），因此避免在 wasm-pack 阶段执行 wasm-opt（注释同时提到可配合显式 `wasm-opt`，而当前 `frontend/package.json` 的 `wasm:build` 实际仅执行 `--no-opt` 后直接同步产物）。

[`logic-core/Cargo.toml`](../logic-core/Cargo.toml) 为 `wasm32` 目标配置了 `getrandom`（`wasm_js` 特性）和 `uuid`（`js` 特性）。仓库根目录的 [`.cargo/config.toml`](../.cargo/config.toml) 为 `wasm32-unknown-unknown` 设置：

```toml
[target.wasm32-unknown-unknown]
rustflags = ["--cfg", "getrandom_backend=\"wasm_js\""]
```

### 构建与产物同步

[`frontend/package.json`](../frontend/package.json) 提供脚本：

```json
"wasm:build": "wasm-pack build ../logic-wasm --target bundler --release --no-opt && node scripts/copy-wasm.mjs"
```

构建流程分为两步：

1. `wasm-pack` 以 `bundler` 目标构建 `logic-wasm`，生成到 `logic-wasm/pkg/`。
2. [`frontend/scripts/copy-wasm.mjs`](../frontend/scripts/copy-wasm.mjs) 把产物同步到 `frontend/src/wasm/pkg/`。

前端实际导入的是 `frontend/src/wasm/pkg/` 中已存在的五个文件，而不是 `logic-wasm/pkg/`：

- `logic_wasm.js`：bundler 入口，静态导入 `./logic_wasm_bg.wasm`，调用 `__wbg_set_wasm` 和 `wasm.__wbindgen_start()`，并再导出全部 WASM 接口。
- `logic_wasm_bg.js`：`wasm-bindgen` 生成的胶水代码及导入表。
- `logic_wasm_bg.wasm`：WASM 二进制。
- `logic_wasm.d.ts`：公开接口类型声明。
- `logic_wasm_bg.wasm.d.ts`：底层 WASM 导出声明。

### 复制脚本的加工行为

[`frontend/scripts/copy-wasm.mjs`](../frontend/scripts/copy-wasm.mjs) 执行时：

- 从 `logic-wasm/pkg` 读取上述五个文件，写入 `frontend/src/wasm/pkg`（写入前会 `rm(..., { force: true })` 移除目标文件）；不复制 `wasm-pack` 同时生成的 `package.json` 与 `.gitignore`。
- `.wasm` 文件直接按字节复制。
- 其余文件按 UTF-8 读取，经 Prettier 格式化后写回，配置通过目标目录的 `resolveConfig` 解析。
- 对 `logic_wasm_bg.js` 额外执行一组文本改写，包括：
  - 把 `deferred{n}_{0,1}` 与 `ptr0/len0/ptr1/len1` 这类清理路径变量初始化为 `0`，避免未赋值变量向 WASM `i32` 传参时类型不确定。
  - 把 `FlowSession.prototype[Symbol.dispose] = ...` 改为 `Object.assign` 形式。
  - 把 `'encodeInto' in cachedTextEncoder` 改为 `Reflect.has(cachedTextEncoder, 'encodeInto')`。
  - 为内存视图、字符串转换、指针与长度参数、`FinalizationRegistry` 回调、`wasm` 变量和 `__wbg_set_wasm` 等生成代码补充 JSDoc 类型标注。

当前 `frontend/src/wasm/pkg/logic_wasm.js` 入口导出八个成员：`FlowSession`、`compile_document`、`compile_document_logic`、`format_logic_text`、`inspect_logic_text`、`parse_logic_text`、`piping_can_be_empty`、`rewrite_piping_aliases`。

## 2. Rust 导出边界

主要实现位于 [`logic-wasm/src/lib.rs`](../logic-wasm/src/lib.rs)。

### 信封格式

所有返回字符串的导出函数使用统一的 [`Envelope<T, E>`](../logic-wasm/src/lib.rs)：

```json
{ "ok": ... }
```

或

```json
{ "error": { ... } }
```

`Envelope<T, E>` 通过 `#[serde(rename_all = "snake_case")]` 序列化为 `ok` 或 `error` 两个互斥键之一，由 `envelope_generic` 调用一次 `serde_json::to_string` 生成。错误联合体 `WasmError`（`#[serde(untagged)]`）包含 `Boundary(BoundaryError)`、`Logic(LogicError)`、`Text(LogicTextError)` 三个分支，成功值与错误值均直接按原类型单遍序列化，不先转换成 `serde_json::Value`。

### 边界错误与领域错误

`logic-wasm` 自身产生的边界错误由 `boundary_error` 构造，形状固定为：

```json
{
  "code": "invalid_syntax",
  "path": "$",
  "question_id": null,
  "message": "..."
}
```

`decode<T>` 负责把函数入参字符串反序列化为 DTO。反序列化失败时：

- `serde_json::error::Category::Syntax`、`Eof`、`Io` 归类为“不是合法 JSON”；
- `Category::Data` 归类为“不符合数据契约”；
- 消息中会包含对应参数名（例如 `questions_json`、`logic_json`、`document_json`、`changes_json`）。

结构合法的入参若在领域层失败，错误对象直接来自 Rust 错误类型的 serde 序列化：

- `LogicError` 序列化为 `code`、`path`、`question_id`、`message`，错误代码由 [`logic-core/src/logic.rs`](../logic-core/src/logic.rs) 中的 `LogicErrorCode` 以 `snake_case` 输出。
- `LogicTextError` 通过 `#[serde(flatten)]` 携带 `LogicError` 字段，并附加 `line`、`column`；行列从 1 开始，列按 Unicode 标量计数。定义见 [`logic-core/src/logic_text.rs`](../logic-core/src/logic_text.rs)。

顶部注释同时规定：数字按标准有限 `f64` 语义穿透 JSON 信封，与 JavaScript `number` 对应；错误对象不手拼 JSON，字段与核心错误结构一一对应。

### 无状态导出

| Rust 导出 | 参数 | 成功 `ok` 值 | 行为 |
| --- | --- | --- | --- |
| `parse_logic_text` | `source: &str`, `questions_json: &str` | `DocumentLogic` | 解析文本 DSL，失败返回 `LogicTextError` 错误信封 |
| `inspect_logic_text` | `source: &str`, `questions_json: &str` | `{ logic, bindings, error, error_offset, line, column }` | 一次返回扫描到的绑定与诊断；DSL 解析失败时把错误保留在 `ok` 对象内部 |
| `format_logic_text` | `logic_json: &str`, `questions_json: &str` | 字符串 | 把规则 JSON 格式化回文本 DSL |
| `compile_document_logic` | `logic_json: &str`, `questions_json: &str` | `{ variable_order }` | 编译规则与流程，返回计算变量拓扑顺序；不执行完整文档的草稿输入容量预检 |
| `compile_document` | `document_json: &str` | `{ variable_order }` | 先反序列化 `Document`，调用 `Document::compile_logic()` 校验草稿输入、规则、流程与全部动态插值模板（含无 `logic` 文档与 `thank_you`）；无 `logic` 时变量顺序为空数组 |
| `piping_can_be_empty` | `source: &str` | 无信封，直接返回 `bool` | 判断文本是否为空，或是否只由可解析的 `{{ ... }}` 占位符组成 |
| `rewrite_piping_aliases` | `source: &str`, `changes_json: &str` | 字符串 | 按别名替换表改写占位符中的别名，保留空白、转义字面量与兜底字符串；`changes_json` 解析失败返回错误信封 |

几个具体细节：

- `compile_document_logic` 成功响应结构为 `CompiledDocumentLogicResponse { variable_order }`，其中 UUID 以字符串数组输出。
- `compile_document` 使用的 `Document` 反序列化实现只接受 JSON 对象；顶层位置数组会被边界拒绝并返回 `invalid_syntax`。这一约束同时来自 [`logic-core/src/domain.rs`](../logic-core/src/domain.rs) 中的自定义 `Deserialize` 与 `smoke.rs` 断言。
- `inspect_logic_text` 中，`questions_json` 非法时返回整体错误信封；DSL 语法或语义错误则保留在成功值内部，`logic` 为 `null`、`error` 携带 `LogicTextError`，并给出 `error_offset`（源码字节偏移）、`line` 与 `column`。绑定按类别 `question`、`option`、`row`、`variable`、`node` 返回，每个绑定包含 `category`、`alias`、`id`。
- `piping_can_be_empty` 是唯一不返回 JSON 信封的导出；其核心实现位于 [`logic-core/src/piping.rs`](../logic-core/src/piping.rs)。
- `rewrite_piping_aliases` 的核心实现同样位于 `logic-core/src/piping.rs`，解析失败或未闭合的占位符会跳过继续处理后续文本，`changes_json` 必须能反序列化为 `BTreeMap<String, String>`。

### 有状态 `FlowSession`

`FlowSession` 仅在 `target_arch = "wasm32"` 下导出。原因是 `wasm-bindgen` 的类导出在原生目标调用时会触发非 wasm32 的运行期限制。原生 `cargo test` 无法直接构造该导出类。

[`logic-wasm/src/lib.rs`](../logic-wasm/src/lib.rs) 中的包装结构持有 `CoreFlowSession`：

| 导出方法 | 签名 | 行为 |
| --- | --- | --- |
| `FlowSession::new` | `new(document_json: String) -> Result<FlowSession, JsValue>` | 解码 `Document`，调用 `CoreFlowSession::from_document` 接管文档所有权并编译；失败时抛出 JS 字符串，内容为 `{"error":...}` 信封 |
| `dispatch` | `dispatch(&mut self, event_json: String) -> String` | 直接调用 `serde_json::from_str` 将事件 JSON 解码为 `FlowEvent` 并交给状态机；成功返回 `{"ok":null}`，解码失败返回边界错误（消息形如 `event_json 不是合法事件：…`，不区分语法/契约），状态机拒绝返回领域错误 |
| `snapshot` | `snapshot(&self) -> String` | 序列化只读会话快照，返回 `{"ok":snapshot}` |

核心 [`logic-core/src/flow.rs`](../logic-core/src/flow.rs) 中的行为约束包括：

- `FlowSession::from_document` 通过 `FlowEvaluator` 编译一次文档，后续改答复用编译计划。
- `FlowEvent` 使用内部标签 `type`，取值为 `change`、`next`、`previous`，并启用 `deny_unknown_fields`。`change` 事件包含 `question_id` 与原始 JSON 值 `value`，`null` 表示清空。
- 状态机仅接受当前页面可见题目的改答；失败事件不改变会话状态。
- 快照字段固定为：`current_node`、`outcome`、`end_message`、`history`、`path`、`branch_exits`、`piping_error`、`visible`、`required`、`answers`、`errors`、`error_messages`、`route_error`、`cleared`、`rendered_titles`、`rendered_descriptions`、`rendered_end_message`。
- `FlowSession` 构造失败与普通导出不同：`wasm-bindgen` 约定只能通过 `JsValue` 抛出错误，因此 Rust 侧抛出的是错误信封 JSON 字符串，而不是返回值。

## 3. 前端包装层

前端唯一入口是 [`frontend/src/wasm/index.ts`](../frontend/src/wasm/index.ts)。

### 引擎加载

模块在顶层执行：

```ts
const engine = await loadEngine()
export const wasmReady: boolean = true
```

模块求值完成即意味着引擎可用；如果导入失败，模块本身拒绝求值。

`loadEngine()` 按运行环境选择加载方式：

- **浏览器 / Vite**：动态导入 `./pkg/logic_wasm.js`。该入口依赖打包器对 `.wasm` 静态导入的处理，由 Vite 将其纳入模块图。
- **Node 测试环境**：检测到 `process.versions?.node` 时使用 `loadNode()`：
  - 动态导入 `node:module` 与 `node:fs`，避免浏览器构建把它们当作外部模块；
  - 通过 `createRequire(import.meta.url)('./pkg/logic_wasm_bg.js')` 取得胶水模块；
  - 用 `readFileSync(new URL('./pkg/logic_wasm_bg.wasm', import.meta.url))` 读取二进制；
  - 调用 `WebAssembly.instantiate(bytes, { './logic_wasm_bg.js': glue })`；
  - 调用 `glue.__wbg_set_wasm(instance.exports)` 后返回胶水对象。

`WasmEngine` 接口描述了包装层依赖的最小导出集合，包含七个函数与 `FlowSession` 构造器；浏览器 bundler 产物与 Node 手动实例化产物都按同一接口使用。

### 编解码与错误还原

`frontend/src/wasm/index.ts` 使用 [`frontend/src/json.ts`](../frontend/src/json.ts) 的 `encode`（`JSON.stringify`）与 `decode`（`JSON.parse`）把领域对象压成 JSON 字符串传入 WASM，再解码返回信封。

- `unwrap<T>(text)`：解析 `{"ok": T} | {"error": EnvelopeError}`；存在 `ok` 键时返回 `envelope.ok`。
- 失败时 `revive(error)` 根据错误字段创建前端错误类：
  - 同时存在数值 `line` 与 `column` 时创建 [`LogicTextError`](../frontend/src/logic.ts)，保留 `code`、`line`、`column`、`path`、`question_id`、`message`；
  - 否则创建 [`LogicError`](../frontend/src/logic.ts)，保留 `code`、`path`、`question_id`、`message`。
- `reviveThrown(reason)` 处理 `FlowSession` 构造器抛出的 JS 字符串或 `Error`：尝试把字符串解析为 `{"error": EnvelopeError}` 并 `revive`；若无法识别为信封，则原样抛出 `Error` 或包装为 `new Error(String(reason))`，不伪装成领域语法错误。

`EnvelopeError` 接口字段为：`code`、`path`、`question_id`、可选 `message`、可选 `line`、可选 `column`。[`frontend/src/logic.ts`](../frontend/src/logic.ts) 中的 `LogicErrorCode` 是 18 个稳定分类的联合类型，与 Rust `LogicErrorCode` 的 snake_case 取值对应；同一文件还保存了前端默认中文文案。

### 公开 API

| 前端导出 | 输入 | 输出 / 行为 |
| --- | --- | --- |
| `pipingCanBeEmpty(source)` | 文本字符串 | 调用 `engine.piping_can_be_empty`，直接返回 `boolean` |
| `pipingRewriter(changes)` | `ReadonlyMap<string, string>` | 先把替换表 `Object.fromEntries` 并编码一次，返回 `(source: string) => string` 闭包；每次调用 `rewrite_piping_aliases` 后 `unwrap<string>` |
| `parseLogicText(source, questions)` | 字符串与 `Question[]` | 调用 `parse_logic_text`，返回 `DocumentLogic`；失败抛出 `LogicTextError` 或 `LogicError` |
| `inspectLogicText(source, questions)` | 字符串与 `Question[]` | 调用 `inspect_logic_text`，返回 `LogicTextInspection` |
| `formatLogicText(logic, questions)` | `DocumentLogic` 与 `Question[]` | 调用 `format_logic_text`，返回格式化后的字符串 |
| `compileDocumentLogic(logic, questions)` | `DocumentLogic` 与 `Question[]` | 调用 `compile_document_logic`，把 `variable_order` 映射为 `CompiledDocumentLogic.variableOrder` |
| `compileDocument(document)` | `SurveyDocument` | 调用 `compile_document`，返回 `CompiledDocumentLogic.variableOrder` |
| `new FlowSession(document)` | `SurveyDocument` | 调用原生 `FlowSession` 构造器；失败经 `reviveThrown` 还原为领域错误 |
| `FlowSession.snapshot()` | 无 | 调用原生 `snapshot` 并 `unwrap<FlowSnapshot>`，返回独立快照对象 |
| `FlowSession.dispatch(event)` | `FlowEvent` | 调用原生 `dispatch` 并 `unwrap<null>`；失败抛出领域错误且不改变会话状态 |

类型导出包括：

- `CompiledDocumentLogic`：只读数组 `variableOrder`。
- `LogicTextBindingCategory`：`'question' | 'option' | 'row' | 'variable' | 'node'`。
- `LogicTextBinding`：`category`、`alias`、`id`。
- `LogicTextInspection`：`logic: DocumentLogic | null`、`bindings`、`error: LogicError | LogicTextError | null`、`line`、`column`。

需要与 Rust 边界对照的一点是：`inspect_logic_text` 的 Rust 成功值还包含 `error_offset`，但前端 `InspectionEnvelope`/`LogicTextInspection` 没有声明或读取该字段；前端从 `line`/`column` 自行换算编辑器偏移，相关辅助函数位于 [`frontend/src/logic-text-tools.ts`](../frontend/src/logic-text-tools.ts) 的 `textErrorOffset`。`logic-text-tools.ts` 只以 `import type` 方式引用 `LogicTextBinding`，运行时不会再次加载 WASM。

## 4. 前端调用位置

直接导入 `frontend/src/wasm/index.ts` 的运行时模块与组件如下。

### 应用外壳：`App.vue`

[`frontend/src/App.vue`](../frontend/src/App.vue) 维护侧栏状态 `wasmReady = ref(false)`：

- `loadEngineStatus()` 通过动态 `import('./wasm/index')` 读取 `wasmReady`；只执行一次。
- 监听路由匹配与 `publicShell`：在路由已匹配且不处于公共外壳时加载引擎；登录页、访客公共路由不提前拉取 WASM。
- 导入失败时把状态置为 `false`。
- 侧栏显示 `WASM 已就绪` 或 `WASM 未就绪`。

### 文档编辑：`documents.ts`

[`frontend/src/documents.ts`](../frontend/src/documents.ts) 导入 `pipingRewriter`：

- `editWithPiping(document, edit)` 先检查 `thank_you`、题目标题/说明和流程结束节点 `message` 中是否存在 `{{`；全部没有模板时直接执行编辑回调，不调用 WASM。
- 对包含模板的文档，`editWithPiping` 在编辑前后分别调用 `resolvePipingAliases`，对比 `questionAliases`、`rowAliases`、`variableAliases`：
  - 已删除身份的别名改为 `_deleted_${id.replaceAll('-', '')}`；
  - 收集发生变化的别名对；
  - 通过 `pipingRewriter(changes)` 生成改写函数，对题目标题、说明、结束节点文案和问卷结束语应用改写。

该路径支撑题目复制、移动、删除，以及流程节点和计算变量删除等结构编辑，保证已有动态插值引用随身份变化同步更新。

### 编纂诊断与插值候选：`editor-logic.ts`

[`frontend/src/editor-logic.ts`](../frontend/src/editor-logic.ts) 导入 `compileDocument` 与 `pipingCanBeEmpty`：

- `documentDiagnostic(document)` 先执行本地 `inspectFlowStructure` 检查入口、空页、失效题目归属、前向出口、不可达节点与页面题目顺序，然后调用 `compileDocument(document)`。
- 捕获 `LogicError` 后由 `mapCompileError` 映射为编辑器的 `target`、`path`、`workspace` 与可选 `nodeId`。路径覆盖：
  - `$.thank_you`；
  - `$.title`、`$.description`、`$.purpose`；
  - `$.questions`；
  - `$.questions[i].title`、`$.questions[i].description`；
  - `variables[i]`、`rules[i]`、`nodes[i]`；
  - 以及仅带 `question_id` 的错误。
- `formatPipingMessage` 针对题干标题、题目说明、结束节点文案、提交结束语四类位置，把 `invalid_syntax`、`invalid_reference`、`forward_reference`、`unavailable_dependency` 转换为对应的中文定位提示；`limit_exceeded` 与空字符诊断保留原始消息。
- `flowErrorNodeIds` 在规则与流程诊断后收集出错的流程节点 ID。
- `pipingCandidates` 在计算问卷结束语可用候选时，对完成节点检查 `(!node.message || pipingCanBeEmpty(node.message))`，用该判断筛选“可能渲染为空”的结束节点并求取支配集合交集。

### 填写会话：`flow-inputs.ts`

[`frontend/src/flow-inputs.ts`](../frontend/src/flow-inputs.ts) 导入并封装 `FlowSession`：

- `FlowInputs` 构造器保存文档、创建 `FlowSession` 并取得初始快照。
- 界面侧保留原始输入字符串与未结算数字前缀，经过 `#apply` 类型转换后通过 `#session.dispatch({ type: 'change', question_id, value })` 送入 WASM；`next()`、`previous()` 直接分发导航事件。
- 每次成功事件后重新调用 `snapshot()` 并缓存；`cleared` 中的题目会从界面镜像删除。
- `submissionAnswers()` 从快照的 `answers` 按题目 ID 字典序导出答案数组。
- `replayEvents(form, stored, plain)` 对本地存储的不可信事件列表逐项收窄形状并重新分发到会话，遇到无法应用或损坏的事件立即停止，保留已成功前缀。
- [`FlowFields.vue`](../frontend/src/components/FlowFields.vue) 使用 `FlowInputs` 与 `replayEvents` 驱动填写页与预览页；`FillView.vue` 与 `DraftPreview.vue` 再通过 `FlowFields` 消费快照。

### DSL 文本工作台：`LogicTextEditor.vue`

[`frontend/src/components/LogicTextEditor.vue`](../frontend/src/components/LogicTextEditor.vue) 导入 `formatLogicText`、`inspectLogicText` 以及类型 `LogicTextInspection`：

- 文本或题目签名变化后，`scheduleCheck` 延迟 300 ms 调用 `inspect`；`inspectLogicText` 一次返回绑定与诊断。
- 巡检成功时更新 `inspection`、节点文本范围、拓扑预览所用 `previewFlow` 与 `previewAliases`；语法错误时仍保留已扫描绑定和最近一次有效拓扑。
- `generate` 与 `format` 使用 `formatLogicText` 从当前规则对象生成文本；`apply` 只在巡检无错误且存在未应用文本时写回解析结果。
- `LogicTextError` 的行列号用于 `DslCodeEditor` 的诊断偏移；无法识别的非领域错误会显示为导入/格式错误。

## 5. 跨端契约

### 共享领域模型与错误分类

`logic-core` 是后端与本机 WASM 的共同来源：

- 后端 [`backend/Cargo.toml`](../backend/Cargo.toml) 直接依赖 `questionnaire-logic`。
- `logic-wasm` 也依赖 `questionnaire-logic`，只增加 JSON 字符串信封和 `wasm-bindgen` 导出层。
- 两端通过 JSON 交换相同的 DTO 形状：`Document`、`Question`、`DocumentLogic`、`FlowEvent`、`FlowSnapshot`、答案值等。前端对应类型声明位于 [`frontend/src/types.ts`](../frontend/src/types.ts)，错误类与错误码位于 [`frontend/src/logic.ts`](../frontend/src/logic.ts)。

WASM 边界额外规定：

- 信封键互斥：成功只有 `ok`，失败只有 `error`。
- `error` 对象始终至少包含 `code`、`path`、`question_id`，领域错误与边界错误均可携带 `message`；文本错误额外携带 `line`、`column`。
- 边界解码错误固定为 `invalid_syntax`、`path = "$"`、`question_id = null`，消息指向失败参数名。
- 领域错误由核心错误类型序列化，不经过手工字段拼装。
- 标识符严格按核心身份边界解析；标准 36 字符连字符 UUID（十六进制大小写等价，解析与输出归一为小写）被接受，无连字符与全零 Nil UUID 等非规范配置身份会被拒绝，事件中的题目身份也会在反序列化层或领域层分别暴露边界/领域错误。共享夹具测试覆盖了这些行为，见 [`frontend/tests/contract/input-contracts.test.mjs`](../frontend/tests/contract/input-contracts.test.mjs)。

### 共享语义夹具

`fixtures/survey-logic/` 是两端共读的契约数据：

- `flows.json`：流程文档、编译错误用例与会话事件步骤用例。
- `texts.json`：DSL 文本源码、解析错误行列、格式化输出与覆盖规则。
- `input-contracts.json`：配置身份位置、规范 UUID 样例、文本答案归一化样例。

读取方式：

- Rust 侧 [`logic-core/tests/support/mod.rs`](../logic-core/tests/support/mod.rs) 通过 `include_str!("../../../fixtures/survey-logic/...")` 读取并按 `fragments` 展开。
- `logic-wasm/tests/smoke.rs` 通过 `#[path = "../../logic-core/tests/support/mod.rs"]` 复用这份支持模块。
- 前端侧 [`frontend/tests/helpers/fixtures.mjs`](../frontend/tests/helpers/fixtures.mjs) 同样读取这些文件，并实现与 Rust 侧一致的 `fragments` 展开逻辑。

因此 `logic-wasm` 的信封测试、`logic-core` 的领域契约测试和前端 WASM 包装层测试共享同一批预期数据，但断言层级不同：Rust DOMAIN 契约测试关注语义，`smoke.rs` 关注信封边界形状与字段穿透，前端测试关注错误类还原、Node 加载和快照消费。

## 6. 测试布局

### Rust 侧：`logic-wasm/tests/smoke.rs`

[`logic-wasm/tests/smoke.rs`](../logic-wasm/tests/smoke.rs) 在原生目标直接调用 `logic_wasm::*` 纯函数，不通过 wasm 实例；`FlowSession` 因仅在 wasm32 导出，不在此文件中测试。

当前用例覆盖：

1. `four_exported_functions_return_only_ok_envelope_on_success`
   - 校验 `parse_logic_text`、`format_logic_text`、`compile_document_logic`、`inspect_logic_text` 成功信封只含一个 `ok` 键且不包含 `error`。
   - 检查解析返回对象、格式化返回字符串、编译返回 `variable_order` 数组、巡检返回 `bindings`、`error`、`error_offset` 字段。

2. `invalid_json_and_wrong_dto_are_boundary_syntax_errors_by_parameter_name`
   - 覆盖 `questions_json`、`logic_json` 非法 JSON 与错误 DTO 形状。
   - 断言错误分类为 `invalid_syntax`、根路径、无题目身份，且消息点名对应参数。

3. `domain_error_fields_pass_through_envelope_unchanged`
   - 验证文本解析语法错误携带从 1 开始的行列号。
   - 验证规则编译的 `invalid_reference` 保留 AST 路径、题目 ID，且不携带 `line`/`column`。

4. `inspection_envelope_returns_scanned_bindings_after_syntax_error`
   - 验证后续语句出错时仍返回已扫描的 `bind` 绑定，同时输出错误代码、字节偏移、行列。

5. `end_node_custom_message_passes_through_wasm_parse_format_and_limit_error_envelope`
   - 验证 `multi_end` 的结束节点文案经过格式化和再解析保持。
   - 验证超过 1000 字符的结束语经 `parse_logic_text` 返回 `limit_exceeded`、准确字段路径与行列。

6. `compile_document_passes_through_piping_ok_and_thank_you_unavailable_dependency_envelope`
   - 验证 `compile_document` 对动态插值文档成功返回变量顺序。
   - 验证非法 JSON 边界错误指向 `document_json`。
   - 验证 `thank_you` 引用非必经分支题目时返回 `unavailable_dependency` 与 `$.thank_you`。

7. `compile_document_rejects_top_level_positional_array_as_boundary_syntax_error`
   - 验证与 `Document` 字段顺序一致的顶层位置数组和空数组都被归为 `invalid_syntax` 边界错误。

8. `compile_document_capacity_boundaries_keep_limit_exceeded_and_field_paths`
   - 覆盖题目说明、问卷结束语、结束节点文案的 1000/1001 字符边界、空字符语法错误、100/101 题题量边界，以及对应字段路径。

9. `matrix_document_passes_through_wasm_compile_inspect_row_bindings_and_limit_paths`
   - 验证矩阵题文档通过 `compile_document`、`format_logic_text`、`inspect_logic_text`。
   - 验证 `row` 类别绑定、矩阵分值超限和行数超限的 `limit_exceeded` 路径。

### 前端包装层测试

[`frontend/tests/unit/wasm-envelope.test.mjs`](../frontend/tests/unit/wasm-envelope.test.mjs) 面向真实入库 WASM 产物，通过 Node 手装路径运行，验证前端 `index.ts` 的还原逻辑：

- `parseLogicText` 语法错误还原为带行列号的 `LogicTextError`。
- `formatLogicText` 错误还原为 `LogicError` 并保留规则路径，不误用 `LogicTextError`。
- `FlowSession` 构造失败还原为 `LogicError` 并保留重复题目的 `question_id`。
- `FlowSession` 快照、改答、非法 `previous` 回退不改状态。
- `compileDocument` 与 `FlowSession` 暴露动态插值校验、`rendered_titles`、`rendered_descriptions`、`rendered_end_message` 稀疏字段，并把前向引用错误还原为带路径与题目 ID 的 `LogicError`。

### 跨端契约测试

[`frontend/tests/contract/flows.test.mjs`](../frontend/tests/contract/flows.test.mjs)：

- 用 `compileDocument` 运行共享 `flows` 编译样例，断言错误码与夹具一致。
- 用 `FlowSession` 回放共享会话步骤，断言每一步的错误码、失败事件不改状态，以及 17 个快照字段与夹具预期一致。

[`frontend/tests/contract/texts.test.mjs`](../frontend/tests/contract/texts.test.mjs)：

- 用 `parseLogicText` 验证共享文本样例的身份优先级、解析结果和错误行列。
- 用 `formatLogicText` 验证逐字节格式化输出、二次解析等值与二次格式化幂等。
- 验证全部共享流程文档的规则格式化后无损还原。

[`frontend/tests/contract/input-contracts.test.mjs`](../frontend/tests/contract/input-contracts.test.mjs)：

- 用 `compileDocumentLogic` 验证配置身份引用按核心规则接受标准 36 字符连字符 UUID（大小写等价）、拒绝无连字符与零值 UUID。
- 用 `FlowSession` 验证选项答案的 UUID 归一化（大写归一为小写）与错误记录。
- 验证交互事件中的题目身份在边界反序列化层与领域层分别产生 `invalid_syntax` 与 `invalid_event`。
- 验证文本答案归一化在必填/非必填场景下与共享夹具一致。

### 通过上层模块间接调用引擎的测试

以下测试通过业务模块使用 WASM 能力，而非直接测试信封：

- [`frontend/tests/unit/documents.test.mjs`](../frontend/tests/unit/documents.test.mjs)：通过 `editWithPiping`、`compileDocument`、`compileDocumentLogic`、`FlowSession` 验证复制/移动/删除题目后的别名改写、规则重写与流程可填写性。
- [`frontend/tests/unit/logic-text-tools.test.mjs`](../frontend/tests/unit/logic-text-tools.test.mjs)：通过 `inspectLogicText` 验证绑定扫描、注释/字符串跳过、错误保留和节点范围定位。
- [`frontend/tests/unit/survey-templates.test.mjs`](../frontend/tests/unit/survey-templates.test.mjs)：对五套校园模板运行 `compileDocument`、DSL 往返和 `FlowSession` 演练。
- [`frontend/tests/unit/editor-logic.test.mjs`](../frontend/tests/unit/editor-logic.test.mjs)：通过 `documentDiagnostic` / `flowErrorNodeIds` / `pipingCandidates` 间接调用 `compileDocument` 与 `pipingCanBeEmpty`。
- [`frontend/tests/integration/editor-workflow.test.mjs`](../frontend/tests/integration/editor-workflow.test.mjs)：在编纂闭环中使用 `formatLogicText`、`parseLogicText` 和 `FlowInputs`。
- [`frontend/tests/integration/flow-inputs.test.mjs`](../frontend/tests/integration/flow-inputs.test.mjs)：通过 `FlowInputs` 与 `FlowSession` 验证数字过渡前缀、改答清理、回放和提交答案导出。

前端测试入口由 `frontend/package.json` 的 `test:regression` 脚本执行 `node --test`；Node 环境中的 `loadNode()` 直接读取 `frontend/src/wasm/pkg/logic_wasm_bg.wasm` 与 `logic_wasm_bg.js`，因此测试针对的是仓库中实际同步的五件套产物。