# 发布者工作台与编纂前端

本文描述 `frontend/` 中发布者工作台、问卷编辑器、模板与规则编辑、流程图、试填预览、回收设置及账户设置的当前实现。入口路由与布局见 [router.ts](../frontend/src/router.ts) 和 [App.vue](../frontend/src/App.vue)；后端接口与答卷提交的完整语义分别见 [surveys.md](surveys.md)、[submissions.md](submissions.md)；WASM 引擎边界见 [wasm.md](wasm.md)。

## 1. 入口、路由与整体布局

### 1.1 相关路由

| 路径 | 路由名 | 组件 | 说明 |
| --- | --- | --- | --- |
| `/` | `home` | [DashboardView.vue](../frontend/src/views/DashboardView.vue) | 登录后的工作台，显示概览指标与问卷列表 |
| `/surveys` | `surveys` | [DashboardView.vue](../frontend/src/views/DashboardView.vue) | 我的问卷，状态筛选、搜索与分页 |
| `/archive` | `archive` | [DashboardView.vue](../frontend/src/views/DashboardView.vue) | 已归档问卷专用列表 |
| `/surveys/:id/edit` | `editor` | [EditorView.vue](../frontend/src/views/EditorView.vue) | 问卷编纂页，含题目设计、规则与跳题、试填预览、回收设置四个工作区 |
| `/settings` | `settings` | [SettingsView.vue](../frontend/src/views/SettingsView.vue) | 账户、外观与修改密码 |

`/`、`/surveys`、`/archive` 共用 `DashboardView`；组件通过 `route.name === 'archive'` 区分归档模式。`EditorView` 与 `SettingsView` 都要求已登录。`App.vue` 在已登录工作区提供顶栏导航（窄屏折叠为移动导航）、账户入口、主题切换、退出登录和 WASM 就绪状态；`RouterView` 的 `key` 由路由名和 `route.params.id` 组成，因此不同问卷编辑页或不同路由间切换会重新挂载视图。

`EditorView.vue` 直接导入 [editor.css](../frontend/src/editor.css)；工作台样式位于 `DashboardView.vue` 的 `<style scoped>`，模板卡片样式由 `SurveyTemplatePicker.vue` 加载的 `templates.css` 提供。编辑页头部通过 `.editor-heading` 固定在页面顶部，包含返回列表入口和实体级操作。

### 1.2 主要数据流

- 工作台通过 `/api/surveys` 获取列表，通过 `/api/surveys/counts` 获取状态数量统计；新建问卷后跳转到编辑页。
- 编辑页通过 `GET /api/surveys/:id` 加载完整详情，将服务端草稿放入本地 `draft`，将回收配置拆分为独立表单状态。
- 保存时先按需调用 `PUT /api/surveys/:id/draft` 保存文档，再按需调用 `PATCH /api/surveys/:id/collection` 保存回收设置；两步共用同一条修订主线。
- 发布前调用 `GET /api/surveys/:id/preview` 做预检，确认后调用 `POST /api/surveys/:id/publish`。
- 规则编辑、诊断、试填会话和流程图布局全部基于前端本地草稿完成；规则编译、文本 DSL 解析/格式化与流程求值通过 [wasm/index.ts](../frontend/src/wasm/index.ts) 进入 Rust WASM 引擎。

## 2. 发布者工作台：DashboardView

文件：[DashboardView.vue](../frontend/src/views/DashboardView.vue)。该视图同时承载工作台、我的问卷、已归档三类页面。

### 2.1 列表数据、筛选与分页

- 列表请求：`GET /api/surveys`，参数包括 `title`、`status`、`page`、`page_size`。固定 `PAGE_SIZE = 12`，`query()` 会省略空字符串参数。
- 状态统计请求：`GET /api/surveys/counts`；仅在 `route.name === 'home'` 时展示水墨横幅与四项概览指标：“全部问卷”（对 `SurveyCounts` 各值求和）、“回收中”、“草稿”与“已归档”。
- 默认筛选：普通页面为“全部”，归档页固定为“archived”。普通页面提供 `unpublished`、`collecting`、`closed`、`archived` 四个状态标签；归档页只显示“已归档”标签。
- 搜索框保留输入值 `title`，提交或触发 `search` 事件后才写入 `keyword`；`filter` 或 `keyword` 变化会把页码重置为 `1`。
- 列表资源由 [resource.ts](../frontend/src/resource.ts) 的 `useResource` 管理：加载失败展示错误并支持重试，旧请求不会覆盖新请求结果。
- 桌面默认显示五列表格（问卷 / 状态 / 答卷进度 / 时间 / 操作），可在表格与卡片视图之间切换；`1080px` 以下固定使用卡片视图并隐藏视图切换。分页组件接收总条数并在操作后校正当前页码。
- `scheduleNote` 根据 `open_at`、`deadline` 和 `mode` 生成卡片说明，例如“定时开放于…”“截止于…”“未设置截止时间”或草稿提示。

### 2.2 问卷表格、卡片与生命周期操作

桌面端默认以五列表格展示问卷（`1080px` 以下以及卡片视图改为卡片网格，`700px` 以下单列）：

- **问卷**：标题链接（归档页固定进入 `/surveys/:id/reports`，其他页面进入 `/surveys/:id/edit`），下方元信息包含校园分类、填写模式（匿名填写 / 登录限次 / 填写模式待设置）、是否广场公开、是否口令保护与修订号。
- **状态**：状态标签（`statusNames`），`taken_down` 时追加“已下架”标签。
- **答卷进度**：有回收上限时显示“有效完成数 / 上限 份”与进度条（达到上限时以危险色显示）；未设上限时，已发布问卷显示“有效 N 份”和“未设限额”，未发布草稿显示“草稿未发布”。
- **时间**：最近更新 `updated_at` 与 `scheduleNote` 说明。
- **操作**：由 [SurveyRowActions.vue](../frontend/src/components/SurveyRowActions.vue) 提供“编辑 / 继续编辑”（非归档）、存在 `current_version_id` 时的“统计”链接，以及“更多操作”弹出菜单。

卡片视图（窄屏固定使用）展示相同的状态、标题、`scheduleNote`、元信息、进度与更新时间，并复用同一操作组件。“更多操作”菜单项按状态显示，具体条件如下：

| 操作 | 显示条件 | 行为 |
| --- | --- | --- |
| 二维码 | 未归档且存在 `current_version_id` | 先请求已发布标题，再打开 `QrShareModal` |
| 复制链接 | 未归档且存在 `current_version_id` | 将 `/s/:id` 复制到剪贴板 |
| 复制问卷 | 始终显示 | 调用 `POST /api/surveys/:id/copy`，成功后打开新草稿编辑页 |
| 关闭回收 | 状态为 `collecting` | 确认后 `POST /api/surveys/:id/close` |
| 恢复回收 | 状态为 `closed` 且未下架 | 确认后 `POST /api/surveys/:id/resume` |
| 归档问卷 | 未归档且存在 `current_version_id` | 确认后 `POST /api/surveys/:id/archive` |
| 删除草稿 | 非归档且无 `current_version_id` | 确认后 `DELETE /api/surveys/:id` |

删除草稿与归档问卷作为危险项置于菜单末尾并以分隔线隔开；操作进行期间禁用除二维码与复制链接外的菜单项。

生命周期操作统一经过 [SurveyActionDialog.vue](../frontend/src/components/SurveyActionDialog.vue)，操作名称和说明来自 [survey-actions.ts](../frontend/src/survey-actions.ts)；操作进行期间 `busy` 阻止重复提交且弹窗不可关闭。操作成功后刷新列表和计数，必要时把当前页限制到新的总页数内。列表页操作失败时错误显示在弹窗或页面顶部错误提示中，弹窗保持打开。

### 2.3 新建问卷与复制

首页横幅的“新建问卷 / 模板库”与非首页页头的“新建问卷”都打开宽模态框，组合 [SurveyTemplatePicker.vue](../frontend/src/components/SurveyTemplatePicker.vue) 与标题输入：

- `SurveyTemplatePicker` 默认支持“从空白开始”（`selectedTemplate === null`）和 5 套预设模板；首页“模板库”入口会预选第一套模板（`course_eval`）并填入其标题，普通“新建问卷”入口从空白开始。
- 选择模板时，如果标题为空或仍等于上一模板标题，会自动填入新模板标题；用户手动输入过的标题不会被覆盖。
- 创建请求为 `POST /api/surveys`，请求体为 `{ document: { ...createSurveyTemplate(selectedTemplate), title: newTitle.trim() } }`。
- 创建成功后提示“问卷草稿已创建。”并跳转到 `/surveys/:id/edit`。
- 未选择模板时，`createSurveyTemplate(null)` 生成没有 `logic` 的空文档，默认结束语为“感谢你的认真回答。”。

行内“更多操作”菜单的“复制问卷”直接调用 `POST /api/surveys/:id/copy`，成功后将新草稿打开到编辑页。

### 2.4 二维码与海报入口

`openQr` 先调用 `fetchPublishedTitle(survey.id)` 读取已发布版本标题，再展示 [QrShareModal.vue](../frontend/src/components/QrShareModal.vue)。弹窗内支持：

- 分发渠道标签输入与清洗（`sanitizeChannel`），链接自动追加 `?ch=<渠道>`；
- 生成并校验二维码（`qr.ts`），提供二维码版本和纠错等级展示；
- 对启用访问口令的问卷，默认可只提示“需输入访问口令”，也可选择在海报上附注手动输入的口令；
- 复制渠道链接、下载 SVG、通过 Canvas 生成并下载 PNG 海报。

## 3. 试卷编辑器：EditorView

文件：[EditorView.vue](../frontend/src/views/EditorView.vue)。

### 3.1 加载、修订与脏状态

- 初始状态为 `loading = true`，挂载后调用 `load()`，请求 `GET /api/surveys/:id`。
- `applySurveyDetail(result, resetDraft = true)` 统一回写服务端详情：
  - `resetDraft = true` 时同步 `survey`、`revision`、`mode`、`is_public`、`category`、`open_at`、`deadline`、`max_responses`，并把 `result.draft` 写入 `draft`，同时记录 `savedDraft = encode(result.draft)`、调用 `markSaved()`。
  - `resetDraft = false` 时用于回收设置保存后的响应，只更新回收字段，不覆盖本地草稿；若响应中的 `revision` 与本地不同，则置 `conflict = true`。
- 草稿通过深层 `watch` 标记 `dirty = true`，并在 250ms 防抖后比较 `encode(draft)` 与 `savedDraft`，因此能识别“改了又改回去”的还原状态。
- `settingsDirty` 逐项比较填写模式、公开开关、分类、开放/截止时间、有效回收上限、口令输入与清除状态；`mode` 仅在尚无 `current_version_id` 时纳入比较。
- `changed` 为 `textPending || dirty || (survey.status !== 'archived' && settingsDirty)`。路由离开时通过 `onBeforeRouteLeave` 弹出“还有未保存的修改，确定离开此页面吗？”；页面卸载前通过 `beforeunload` 阻止浏览器离开。
- `locked = busy || survey.status === 'archived'`，通过 `provide(editorDisabledKey, locked)` 和原生 `<fieldset :disabled="locked">` 共同禁用编辑控件；同时 `provide(editorDraftKey, draft)` 把完整草稿引用共享给深层编辑器。
- 保存或发布接口返回 `revision_conflict`，或回收设置响应修订号与本地不一致时，显示冲突提示条，提供“下载当前草稿”和“重新加载”按钮。重新加载前若存在未保存修改会再次确认。
- 加载失败时显示错误；在尚未取得 `survey` 时提供重试按钮。

### 3.2 顶部固定栏与实体级操作

页面顶部固定栏包含返回 `/surveys` 的链接、问卷标题（来自 `draft.title`）、状态/修订/保存状态摘要；未发布时常驻“删除草稿”，右侧常驻“保存修改”与“发布问卷 / 发布新版本”，其余实体操作收进“更多操作”下拉菜单：

| 控件 | 显示条件 | 禁用条件 | 行为与接口 |
| --- | --- | --- | --- |
| 删除草稿（固定栏） | 无 `current_version_id` | `busy` | 确认后 `DELETE /api/surveys/:id`，成功返回 `/surveys` |
| 更多操作 · 二维码 | 有 `current_version_id` 且非归档 | 无 | 读取已发布标题后打开二维码弹窗 |
| 更多操作 · 复制链接 | 有 `current_version_id` 且非归档 | 无 | 复制 `/s/:id` |
| 更多操作 · 导出草稿 | 始终显示 | 无 | 下载 `draft-${id}.json` |
| 更多操作 · 答卷与统计 | 有 `current_version_id` | 无 | 跳转 `/surveys/:id/reports` |
| 更多操作 · 复制问卷 | 始终显示 | `busy \|\| changed` | `POST /api/surveys/:id/copy`，跳转到新问卷编辑页 |
| 更多操作 · 关闭回收 | 状态 `collecting` | `busy \|\| changed` | 确认后 `POST /api/surveys/:id/close` |
| 更多操作 · 恢复回收 | 状态 `closed` 且未下架 | `busy \|\| changed` | 确认后 `POST /api/surveys/:id/resume` |
| 更多操作 · 归档问卷 | 有 `current_version_id` 且非归档 | `busy \|\| changed` | 确认后 `POST /api/surveys/:id/archive`（危险项，分隔线后） |
| 保存修改（固定栏） | 始终显示 | `locked \|\| !changed` | 进入保存流程 |
| 发布问卷 / 发布新版本（固定栏） | 始终显示 | `locked \|\| changed` | 进入发布预检；按钮文案按是否有 `current_version_id` 切换 |

编辑器在问卷被管理员下架（`taken_down`）时显示“问卷已被管理员下架，暂不接受新提交。”；在已归档状态下显示归档提示并锁定编辑。`action` 弹窗与列表页复用 `SurveyActionDialog`，发布确认框中额外显示待发布修订号与题目数量。

### 3.3 保存流程与两步事务

1. `save()` 检查 `draft`、`survey`、`locked` 和表单引用。若当前存在未应用的文本规则草稿（`textPending`），打开“文本规则尚未应用”三步弹窗：
   - “应用并保存”：调用 `LogicEditor.applyText()`；应用失败时切到逻辑工作区并显示“文本规则存在错误，请修正后再保存。”；
   - “忽略草稿保存”：调用 `discardText()`，按当前可视化规则保存；
   - “取消保存”：关闭弹窗，不丢弃内容。
2. `commit()` 先检查表单原生有效性，并依据第一个无效控件所在区域切回 `questions`、`logic` 或 `settings`；再检查回收设置错误（广场公开未选分类、开放时间不早于截止时间、回收上限非法、口令格式非法），有错误时切到设置工作区并阻止保存。
3. 保存前计算 `collection` 增量补丁：
   - 未修改的字段省略；
   - 显式清空回收上限、开放时间或截止时间时发送 `null`；
   - 仅在没有 `current_version_id` 且模式有值时发送 `mode`；
   - 填写新口令时发送 `access_code` 字符串，点击清除并确认时发送 `access_code: null`。
4. 若 `dirty` 为真，将草稿序列化为 `payload` 后发送 `PUT /api/surveys/:id/draft`，请求体为 `{ revision, document }`。成功后更新 `survey`、`revision`、`savedDraft` 和脏状态；若请求等待期间草稿又被修改，会重新标记 `dirty` 并安排比对。
5. 若存在 `collection` 补丁，再发送 `PATCH /api/surveys/:id/collection`。该步失败时草稿已经落库，页面报告“草稿已保存（修订 N），但回收设置保存失败：…”并保留回收设置输入供重试；若返回 `revision_conflict` 同时置冲突状态。
6. 保存成功提示“草稿已保存。”或“草稿与回收设置已保存。”。

### 3.4 发布流程

- 点击“发布问卷 / 发布新版本”调用 `preparePublish()`：
  - 请求 `GET /api/surveys/:id/preview`；
  - 若 `preview.revision !== revision`，按 409 `revision_conflict` 处理，提示草稿已被其他窗口修改；
  - 若 `!preview.publishable`，按 422 `validation_failed` 处理，使用 `preview.validation_error.message` 或默认文案，并携带可选 `question_id`；
  - 预检成功后设置 `action = 'publish'`，打开确认弹窗。
- 确认后 `performAction()` 调用 `POST /api/surveys/:id/publish`，请求体为 `{ revision }`。成功响应包含 `survey` 与 `version`，页面更新详情并提示“版本 Vn 已发布”；若发布后仍为 `closed`，提示会明确“问卷仍保持关闭”。
- 发布按钮在 `changed` 时不可用，因此发布前必须先保存当前修改；发布前预检仍会再次核对修订号。

### 3.5 实时诊断、错误定位与动态插值

编辑页从 [editor-context.ts](../frontend/src/editor-context.ts) 引入 `editorDisabledKey` 与 `editorDraftKey`，从 [editor-logic.ts](../frontend/src/editor-logic.ts) 引入 `documentDiagnostic` 和 `pipingCandidates`：

- `docDiagnostic` 对当前 `draft` 实时调用 `documentDiagnostic()`。该函数先检查流程结构（入口、空页面、失效题目引用、出口顺序、不可达节点、页面题目归属顺序），再调用 WASM 的 `compileDocument` 检查规则与全部动态插值。
- 当诊断落在 `questions` 工作区时，页面顶部横幅显示消息与路径，并提供“定位问题”按钮，滚动并聚焦到对应题目、题干/说明、结束语或题目设计区；题目卡片与结束语字段分别通过 `questionError()`、`thankYouError` 展示对应错误。
- `handleError()` 处理 `ApiError`：`revision_conflict` 置冲突状态；带 `question_id` 时切到题目设计并聚焦对应题目卡片。
- 处理 `LogicError` 时，优先采用 `docDiagnostic` 的路径文案；若错误位于题目工作区则定位题目，否则切到逻辑工作区并调用 `LogicEditor.locate()`。
- 结束语和题目题干、说明支持“＋ 插入引用”菜单。`pipingCandidates()` 只列出严格前置的题目（矩阵题展开为子行别名）、依赖题目都严格前置的计算变量；若来源页不支配目标位置，自动生成 `{{alias | "未填写"}}` 形式并标注“跨分支 · 自动兜底”。

### 3.6 四个编辑工作区

`workspaceTabs` 固定为：

1. `questions`：题目设计
2. `logic`：规则与跳题
3. `preview`：试填预览
4. `settings`：回收设置

默认进入 `questions`；`questions` 显示右侧添加题目/题目大纲面板，`settings` 显示右侧回收设置面板，其他工作区切换为宽布局（`is-wide`）。逻辑工作区标签在存在 `draft.logic` 时显示一个小圆点；题目标签显示题目数量。

### 3.7 题目设计工作区

题目设计区包含：

- **问卷信息面板**：问卷标题、调查说明、数据收集目的、提交结束语。结束语输入框旁有插入引用菜单。
- **QuestionEditor 列表**：每道题渲染一个 [QuestionEditor.vue](../frontend/src/components/QuestionEditor.vue)。
- **空状态**：没有题目时显示添加提示与“使用含规则的问卷模板”按钮。
- **添加题目**：底部按钮固定添加 `single_choice`；右侧题目面板按 `questionNames` 列出全部 7 种题型，题目数量达到 100 后禁用添加。
- **右侧题目大纲**：显示题号、标题（空标题显示“未命名题目”），已配置规则时显示圆点；点击后切回题目工作区并聚焦该题。

`QuestionEditor` 的当前行为：

- 支持 `single_choice`、`multiple_choice`、`text`、`textarea`、`number`、`rating`、`matrix_single` 七种题型；题型切换时生成新题型配置，保留题目 `id`、标题、补充说明和必填状态，并缓存非空选项列表或矩阵行列以便切回时恢复。切换操作通过 `editWithPiping()` 包住，以同步维护插值别名。
- 题干与补充说明均支持插入引用；补充说明按需展开，为空时删除 `description` 字段，最多 1000 字。
- 单选题/多选题选项可增删；最多 50 个选项。多选题显示最少/最多选择数输入（最小 0、最大 50，最多选择至少 1）。文本/多行文本字数上限受 `TEXT_ANSWER_LIMITS` 限制（200 / 1000）。数字题支持整数开关与可选最小/最大值。评分题支持最小/最大分值（整数）及两端文案。
- 矩阵题支持 4 套预设量表、最多 20 个子问题行与 10 个量表列、每列整数分值范围 -10000 至 10000；默认保留至少 1 行、至少 2 列。行列可增删和上下移动，删除或移动行列时通过 `editWithPiping()` 处理插值别名。
- 数值输入使用本地草稿：允许暂时输入空串、`-`、`+` 等过渡原文，失焦时结算；非法值恢复为模型值，矩阵列分值输入也保留临时文本直到失焦或超出范围时回退。
- 工具栏支持上移、下移、复制、删除题目；复制题目使用 `duplicateQuestion()`，会为题目及其选项/矩阵行列生成新身份，并复制自身规则。
- 每张卡片底部提供“设置规则 / 编辑规则”，点击后进入逻辑工作区并定位到该题的规则卡片；若存在未应用的文本规则草稿则阻止跳转并提示。

编辑页删除题目时，如果题目有标题或被规则引用，会弹出确认，提示“该题自身的规则会一并删除；其他规则中对它的引用需要手动修正”；实际删除通过 `removeQuestion()` 完成题目移除、规则清理、流程页面归属清理及流程顺序同步。

### 3.8 回收设置工作区

回收设置面板直接编辑本地状态，保存时通过 `collectionPatch` 生成增量补丁：

- **填写模式**：`anonymous`（公开匿名）或 `login_once`（每个账号限填一次）。`null` 选项禁用并提示发布前必填；一旦问卷存在 `current_version_id`，该控件禁用，说明首次发布后不能更改。
- **公开收录与校园分类**：勾选“公开收录至校园问卷广场”后必须选择校园分类，否则显示“公开收录到校园问卷广场前请选择校园分类。”；分类选项来自 `categoryNames` 的五个分类。
- **定时开放时间 / 截止时间**：使用共享 `SurveyTime` 控件，`640px` 以下为原生 `datetime-local`，宽屏为 TDesign `TDatePicker`（`YYYY-MM-DD HH:mm`），均按北京时间处理；`localInput` 用于服务端时间转输入值，`toTimestamp` 追加 `:00+08:00`。同时填写且开放时间不早于截止时间时显示错误。
- **有效回收份数上限**：空白表示不限；非空必须匹配正整数且不超过 1,000,000。已有上限时显示有效答卷进度条与百分比（上限为 0 不显示）；未设上限但已发布时显示当前有效答卷数。提示仅统计正常完成答卷、甄别淘汰不占名额、满额自动关闭，以及调高/清空上限后需手动“恢复回收”。
- **访问口令门禁**：显示当前是否启用；已启用时可“清除口令”，清除状态可“撤销清除”；输入新口令则取消待清除状态。输入需为 4–16 位英文字母或数字；界面提示服务端仅保存摘要、不回显明文。
- **填写链接分享区**：当存在 `current_version_id` 且状态不是 `unpublished` 时展示只读填写链接、二维码与海报、复制链接、打开填写页入口。
- 面板底部显示 `survey.updated_at` 对应的最近保存时间。

### 3.9 试填预览

`preview` 工作区渲染 [DraftPreview.vue](../frontend/src/components/DraftPreview.vue)，传入当前 `draft` 和 `textPending`：

- 顶部提供“桌面 / 手机”预览宽度切换。
- 若有未应用的文本规则草稿，会显示“文本规则尚未应用，当前试填使用上一次应用的规则。”。
- 预览标题、说明、收集目的来自当前草稿；没有题目时显示空状态。
- 内嵌 [FlowFields.vue](../frontend/src/components/FlowFields.vue)，使用 `preview` 模式，只在内存中创建 `FlowInputs` 会话，不向服务端提交。
- 存在流程且有题目时，桌面预览右侧并排展示实时路径追踪 [FlowDagGraph.vue](../frontend/src/components/FlowDagGraph.vue)（`direction="TB"`、`compact`）；追踪摘要根据 `snapshot.history.length`、`snapshot.outcome` 和 `snapshot.path` 显示“已完成”“筛选结束”或“已预测 N 个阶段”。
- `FlowFields` 在预览中仍执行完整的可见题过滤、动态必填、当前页导航与核对页逻辑；点击“检查填写结果”或“确认预览结果”后由 `DraftPreview` 只显示“试填校验通过，未提交答卷。”。
- `FlowFields` 的普通问卷判定为 `!document.logic`；无逻辑问卷按单页处理，有逻辑时使用 `FlowSession` 当前节点/可见题目。数字输入的过渡原文、失焦结算、翻页前结算由 [flow-inputs.ts](../frontend/src/flow-inputs.ts) 的 `FlowInputs` 负责。

### 3.10 模板应用

编辑页的“从模板开始”打开模板选择弹窗：

- 固定传入 `:allow-blank="false"`，只展示 5 套模板，默认选中 `course_eval`。
- 应用模板时若当前草稿已有标题则保留标题，其余文档字段（包括题目、规则、流程、说明、目的、结束语）整体替换为模板生成结果；若当前 `category` 为 `null` 且模板带分类，会顺手设置分类。
- 已有题目时按钮文案变为“替换并应用模板”并使用危险样式；未应用文本规则草稿时按钮禁用，不能直接覆盖。
- 模板应用只修改本地草稿并递增 `editorKey` 重新挂载逻辑编辑器，需要后续“保存修改”才写入服务端。

## 4. 问卷模板与文档编辑原语

### 4.1 五套校园模板

文件：[survey-templates.ts](../frontend/src/survey-templates.ts)。模板元数据包含 `id`、`title`、`category`、`description`、`detail`、`icon`、`color`；`createSurveyTemplate(template)` 每次调用都会通过 `newId()` 生成全新 UUIDv7 身份（题目、选项、矩阵行列、变量、流程节点均不复用）。除空模板外，文档均带 `logic.dsl_version = 1`、`semantics_version = 1`。

| 模板 ID | 标题 / 分类 | 题目与核心配置 |
| --- | --- | --- |
| `course_eval` | 课程教学质量评教 / `course_feedback` | 3 题：4×5 李克特矩阵、改进建议多行文本（选填）、总体推荐度评分。计算变量 `avg_score` 对矩阵总分除以 4 并四舍五入 2 位；均分 `<= 3` 时显示并必填建议题；结束语引用 `{{avg_score}}` 与 `{{q3}}`。 |
| `event_signup` | 讲座 / 社团活动限量报名 / `event_signup` | 5 题：校园身份单选、学号/工号文本（上限 32）、场次单选、校区单选、跨校区乘车点文本（上限 100，选填）。学号校验正则为 `^[0-9]{8,12}$`；选择东校区或南校区时显示并必填乘车点；结束语回显学号、身份、场次与校区。 |
| `academic_research` | 学术实证调研（含资格甄别） / `academic_research` | 6 题，4 页流程 + 1 个条件分支 + 2 个结束节点。非在读样本分流至 `screen_out`；高频与低频用户分别进入不同评分页，并经 `coalesce` 计算变量 `branch_rating` 汇合；汇合页包含 3 行矩阵量表与年级单选；完成结束语引用 `branch_rating` 与 `q6`。 |
| `psych_assessment` | 学习投入与压力状态自测 / `self_assessment` | 3 题：6×4 频率矩阵（0–3 分）、支持需求多选（1–4 项，选填）、补充倾诉多行文本（选填）。变量 `total` 为矩阵总分，`level` 与 `advice` 按 `>= 13`、`>= 7` 分三档；总分 `>= 13` 时分支进入支持需求页，再汇合到完成节点；结束语包含总分、等级与建议。 |
| `campus_logistics` | 校园后勤与生活服务满意度 / `campus_life` | 6 题：年级单选、常去服务点多选（1–4 项）、设施满意度矩阵（选填）、报修耗时数字（选填，允许小数，0–720）、校医院评分（选填）、改进建议多行文本（选填）。根据多选结果用 `contains_any` 控制矩阵、报修耗时与评分的显隐/必填；结束语与说明引用 `{{q2}}`。 |

模板测试会验证全部模板满足标题/目的/题目完整性、通过 `compileDocument`、文本 DSL 格式化往返一致，并用真实 `FlowSession` 演练各模板的显隐、分支、算分和结束语；另校验重复创建不会产生重复身份。

### 4.2 题目与文档操作原语

文件：[documents.ts](../frontend/src/documents.ts)。

- 常量：`TEXT_ANSWER_LIMITS = { text: 200, textarea: 1000 }`、`MAX_MATRIX_ROWS = 20`、`MAX_MATRIX_COLUMNS = 10`、`MAX_MATRIX_SCORE = 10_000`。
- `MATRIX_SCALE_PRESETS` 包含五级满意度（1–5）、五级同意度（1–5）、四级频率（0–3）和反向计分（5–1）；`buildMatrixColumns()` 为每列生成新身份。
- `newQuestion(type)` 为 7 种题型生成独立身份与默认约束；未知题型抛出“未知题型”。
- `editWithPiping(document, edit)` 在修改前通过 `resolvePipingAliases` 记录题目、矩阵子行与变量别名，修改后若有别名变化，使用 WASM 的 `pipingRewriter` 重写题干、补充说明、流程结束节点文案和 `thank_you`。被删除身份的旧引用会被改成 `_deleted_<去连字符 id>`，避免新题目接管旧别名。
- `duplicateQuestion(question, document)` 深拷贝题目并重新生成题目、选项或矩阵行列身份；插入到来源题之后，复制来源题规则并把规则中对来源题与自身选项/行列的引用改写为新身份；外部依赖保持不变；最后同步流程页面归属。
- `syncFlowOrder(document)` 清理页面中失效或重复的题目归属，把未归属题目追加到末页，并保持“所有页面按节点顺序拼接后的题目序列严格等于 `document.questions`”。题目数量足够时会把空页从题库较满的页面调剂一题；末尾余量补到末页。
- `moveQuestion()` 移动题目后调用 `syncFlowOrder()`；`removeQuestion()` 删除题目、移除该题的规则、从流程页面移除题目归属，再同步流程顺序。其他规则或变量中的间接引用不会在删除时自动改写，而是留给编译诊断报错。

### 4.3 编辑器共享诊断与插值

文件：[editor-logic.ts](../frontend/src/editor-logic.ts)。

- `documentDiagnostic(document)` 是整份问卷的诊断入口：先做流程结构检查，再调用 `compileDocument`；把 `LogicError` 的路径映射到可聚焦目标（问卷标题/说明/目的/结束语、题目卡片及题干/说明、逻辑变量、规则、流程节点或逻辑编辑器兜底），并返回 `workspace` 与可选的 `nodeId`。`EditorView.vue` 与 `LogicEditor.vue` 均直接调用 `documentDiagnostic()`。
- `formatPipingMessage()` 识别 `$.questions[i].title`、`$.questions[i].description`、`$.logic.flow.nodes[i].message` 与 `$.thank_you` 路径的插值编译错误（`limit_exceeded` 与 `U+0000` 错误除外），生成面向作者的中文修正提示。
- `flowErrorNodeIds()` 汇总结构错误的节点集合或编译诊断涉及的流程节点，供流程 DAG 标红。
- `resolvePipingAliases()` 计算与后端一致的别名表：优先使用 `logic.aliases` 自定义别名，否则生成 `qN`、`qN_rM`、`vN`，并避让已占用的自定义别名。
- `computeFlowDominators()` 按前向边计算支配集合；`pipingCandidates()` 根据题目位置、结束节点或 `thank_you` 上下文过滤严格前置题目/变量（`thank_you` 上下文会对文案为空或可渲染为空的 `complete` 结束节点求支配交集），对被分支绕过的依赖自动标记 `needsFallback` 并生成带默认文案的片段。
- `PipingCandidate` 的 `snippet` 直接用于输入框插入；`needsFallback` 在菜单中显示“跨分支 · 自动兜底”。

## 5. 可视化规则编辑

### 5.1 LogicEditor

文件：[LogicEditor.vue](../frontend/src/components/LogicEditor.vue)。

- 未配置逻辑时展示规则、计算与分流介绍页，点击“开始配置规则”创建空的 `DocumentLogic`（`dsl_version: 1`、`semantics_version: 1`、空的 `variables` 与 `rules`，无 `flow`）。
- 顶部提供“移除全部逻辑”按钮（在存在未应用文本规则草稿 `textPending` 时禁用），确认后通过 `editWithPiping` 将 `document.logic` 置空，同时保留文档其他内容。
- 右上角切换“可视化配置 / 文本 DSL”。切到文本模式时，若没有未应用草稿会重新生成文本；存在未应用草稿时保留缓冲区并提示保存时的处理方式。
- 可视化配置有“题目规则 / 计算变量 / 页面流程”三个子页：
  - **题目规则**：每题最多一组规则；可添加题目规则（默认带 `visible_if: boolean true`），每张规则卡可独立开关 `visible_if`（显示条件）、`required_if`（动态必填）、`validate`（答案校验）三个字段；三个字段全部关闭时该规则被删除。作用题目选择器会禁用已经配置规则的其他题目。显示/必填条件的可选引用题目为当前题之前的题目；答案校验可引用当前题及之前的题目。
  - **计算变量**：可添加变量（默认 `boolean` 常量 true），选择值类型 `boolean / number / text / choice / choices`，通过 `ExpressionEditor` 编辑表达式；显示变量序号与默认别名 `v1`、`v2` 等；变量数量达到 100 后禁用添加；删除变量使用 `editWithPiping`。
  - **页面流程**：渲染 `FlowEditor`。
- 顶部状态区实时调用 `documentDiagnostic(getDraft())` 显示“规则检查通过”或第一处错误与路径，并提供“定位配置”按钮；定位会切换到对应子页并聚焦目标元素。

### 5.2 ConditionBuilder 与 ExpressionEditor

文件：[ConditionBuilder.vue](../frontend/src/components/ConditionBuilder.vue)、[condition-builder.ts](../frontend/src/condition-builder.ts)、[ExpressionEditor.vue](../frontend/src/components/ExpressionEditor.vue)。

- `ConditionBuilder` 通过 `readConditionGroup(expression)` 判断当前 AST 是否能无损表示为简洁条件组。
  - 可表示时提供模式选择：始终成立、始终不成立、满足全部、满足任一；支持增删条件（最多 64 条）。
  - 条件编辑行包含题目搜索选择器、按题型生成的比较方式：所有题支持“已回答/未回答”；单选题/多选题支持“选中了/未选中”；文本/多行文本仅支持等于/不等于；数字/评分支持六种比较；矩阵题额外支持子行已答/未答、子行选中/未选中、子行分值比较和矩阵总分比较（含子行选择器与量表列选择器）。
  - 切换比较方式时 `changeConditionOperator` 清理不适用操作数并为兼容值保留原输入；不可用的当前比较方式会显示禁用选项“比较方式不可用”。
  - 如果 AST 不能被无损收敛（例如变量或嵌套计算），或用户点击“高级表达式”，直接渲染 `ExpressionEditor`。
- `ExpressionEditor` 逐层编辑任意 AST 节点：
  - 支持的操作符覆盖布尔/数字/文本常量、题目答案与已答判断、选项选中与选项常量、包含任一/全部选项、矩阵子行答案/选中/分值、矩阵总分、计算变量、取反、全部/任一、比较、缺失替代、长度、条件选择、取负、包含子串、前缀匹配、正则匹配、算术、四舍五入、向下/向上取整等。
  - 题目、选项、矩阵行/列、变量均使用 `SearchSelect` 按身份绑定；`SearchSelect` 在模型值不在候选列表中时显示“当前引用不可用，请重新选择”，保留失效引用可见。
  - 数字常量以字符串原文保存；`digits` 被限制为 0–6 的整数；表达式递归深度上限为 16；`all` / `any` 的子表达式数量上限为 255；失效选项可逐项移除。
  - 编辑通过 `update:modelValue` 替换节点对象，不就地修改旧 AST。
- `condition-builder.ts` 的 `conditionExpression` / `groupExpression` 负责从简洁条件生成 AST，`readConditionGroup` 只接受可无损还原的节点；对 `not(answered)`、`not(selected)` 等可归一化为简洁的否定操作符。矩阵运算符与分值比较有对应双向映射。

### 5.3 共享编辑锁与草稿注入

[editor-context.ts](../frontend/src/editor-context.ts) 提供 `editorDisabledKey`、`editorDraftKey` 与 `useEditorDraft()`。`EditorView.vue` 同时注入禁用状态与完整草稿引用：`SearchSelect.vue`、`ExpressionEditor.vue`、`ConditionBuilder.vue` 等自定义控件注入 `editorDisabledKey` 以避免归档或请求期间绕过原生 `fieldset` 禁用；`QuestionEditor.vue`、`LogicEditor.vue` 与 `FlowEditor.vue` 通过 `useEditorDraft()` 读取草稿执行 `editWithPiping` 与整文档诊断 `documentDiagnostic()`。

## 6. 页面流程与流程图

### 6.1 FlowEditor 与流程结构工具

文件：[FlowEditor.vue](../frontend/src/components/FlowEditor.vue)、[flow-tools.ts](../frontend/src/flow-tools.ts)。

- 没有流程时显示空态，提供“每题一页”和“从一个页面开始”两个入口；两种方式都会生成页面节点与一个 `complete` 结束节点，并将入口设为第一页。
- 已有流程时：
  - 顶部可在“DAG 拓扑图 / 紧凑列表”之间切换，并提供“移除页面流程”按钮；移除会确认并经 `editWithPiping` 将 `logic.flow` 置空，保留题目规则和变量。
  - 入口页面通过 `SearchSelect` 选择页面节点。
  - “题目归属”区为每道题提供所属页面选择器；可选页面由 `assignablePageIds` 按全局题序约束计算，`assignQuestion` 将题目移入目标页并按全局顺序排序。违反顺序的页面在选项中禁用，非法的 `assignQuestion` 调用返回 `false` 且不改动流程。
  - 每个节点显示序号、类型标题、上移/下移/删除按钮，删除节点前确认。
  - **页面节点**：展示已分配题目标签与失效题目引用（可单独移除）；“填写后前往”使用 `FlowTarget` 只允许选择当前节点之后的节点。
  - **分支节点**：按从上到下顺序检查条件，命中第一条后跳转；每条条件可提高优先级、编辑 `ConditionBuilder`（可用题目为此前页面中的题目）、选择成立目标并删除（至少保留 1 条条件）；最多 16 条条件；另有“以上条件均不成立时”的默认出口。
  - **结束节点**：可选择 `complete`（完成填写，允许确认提交）或 `screen_out`（筛选结束，落库为甄别记录）；可填写最多 1000 字的自定义结束语，留空回退到问卷结束语或系统默认说明；结束语支持通过引用菜单插入动态插值。
  - 页面或分支节点设有“在后面插入”按钮，通过 `insertFlowNode` 插入页面、条件分支或结束节点；插入的新节点接管前驱节点的 `next` 或分支的 `otherwise`，原目标成为新节点出口。结束节点、无出口节点或节点数达到 256 时不允许继续插入。
- `FlowEditor.vue` 通过 `useEditorDraft()` 获取完整草稿，在 `removeNode()` 与 `removeFlow()` 中经 `editWithPiping()` 维护动态插值别名，并将 `flowAliases` 传入 `FlowDagGraph`；分支列表使用 `WeakMap<FlowBranch, number>` 分配稳定 key，确保提高优先级换位时不串用编辑状态。
- `FlowTarget` 只列出当前节点之后的节点；若当前绑定的节点不在后续列表中，保留下拉中的“请选择后续节点（当前出口无效）”，让失效引用保持可见。
- `FlowOverview` 以紧凑列表展示真实出口：页面显示题目列表与下一步目标，分支逐条列出条件目标与否则目标，结束节点显示完成/筛选类型与结束语，入口节点带“入口”标记。节点点击统一通过 `select` 事件定位到详情区。
- 流程结构改变时保留失效引用，不在编辑器中自动吞掉；结构错误由 `flowErrorNodeIds()` 与实时诊断提示。

### 6.2 FlowDagGraph 与布局引擎

文件：[FlowDagGraph.vue](../frontend/src/components/FlowDagGraph.vue)、[flow-graph.ts](../frontend/src/flow-graph.ts)。

- `buildFlowGraphLayout` 是纯函数布局器，不依赖 DOM、Vue 或第三方图库：
  - 按前向拓扑序做最长路径分层；
  - 对跨多层长边在层间空隙插入虚拟航点，避免边穿过中间层节点；
  - 做两轮前向 + 后向重心排序降低边交叉；
  - 输出确定的节点坐标与 C1 连续的三次贝塞尔边路径，支持 `LR`（节点 `208×82`，层/交叉间距 `84/28`）与 `TB`（节点 `228×76`，间距 `68/28`）方向；多出口节点在 `portRatio` `[0.28, 0.72]` 区间分散出端口；
  - 草稿中临时的回跳或自环边不会导致死循环或非法坐标，会从节点外侧弧形绕回（`arch = 28`）并标记为 `error`（默认标签「非法回跳」）。
- `applyFlowGraphStatus` 只在静态几何布局上叠加状态，不改变坐标与边路径：
  - 状态优先级为 `error` > `current` > `visited` > `predicted` > `skipped` > `default`；
  - 先通过 `expandSnapshotPath` 依据 `branch_exits` 补全页面之间的条件分支节点，再推导节点与边状态；
  - 分支出口严格按 `branch_exits` 的下标着色，使多个同目标出口不会串色；
  - 当预测路径尚未抵达结束节点（如分支条件未决）时，从预测前沿可达的下游保持 `default`。
- `buildFlowGraph` 是依次调用上述两步的便捷包装。
- `FlowDagGraph` 组件 props 包括 `flow`、`questions`、`errorNodeIds`、`snapshot`、`activeNodeId`、`aliases`、`direction`、`compact`、`title`；`computed` 将静态布局和动态状态分离，改答或聚焦不会重排布局。
- 图中节点支持点击、Enter 和 Space 触发 `select`；分支节点绘制为切角多边形配靛青左饰条，页面与结束节点为圆角卡片；节点包含题目胶囊（超过 3 题折叠为 `+N`）、入口/终点/当前/已走状态徽章、别名与错误双线内框；工具栏提供图例（存在快照或错误时）、适应画布/100% 缩放；`compact` 模式用于预览侧栏。

## 7. 文本 DSL 工作台

### 7.1 LogicTextEditor

文件：[LogicTextEditor.vue](../frontend/src/components/LogicTextEditor.vue)。

- 初始化及每次需要重建时调用 `formatLogicText(logic, questions)` 生成当前规则的格式化文本，`baseline` 记录已同步文本；`pending = text !== baseline`。
- 文本或题目签名变化后延迟 300ms 调用 `inspectLogicText(text, questions)`，同时取得 `logic`、`bindings`、诊断和行列号；语法错误保留在 `inspection.error` 中，绑定速查栏不会因错误清空。若题目列表发生变化（题目身份、题型、标题、说明、选项等），也会重新检查。
- 右侧“引用速查”按当前题目把绑定映射为可读名称（题目、矩阵子行、选项、变量、流程节点；找不到时显示未命名/已删除占位），支持搜索并最多展示 60 项；点击题目绑定插入 `answer(alias)`，其他绑定插入别名本身。
- 顶部工具栏提供：
  - “导入文本”：接受 `.dsl`、`.txt` 或 `text/plain`，最大 1 MiB；导入会替换当前文本，存在未应用修改时先确认；
  - “下载文本”：下载 `survey-logic.dsl`；
  - “整理文本”：仅在检查通过且无诊断时可用，确认后按格式化器重排并移除注释，别名保持不变；
  - 实时流程拓扑展开/收起。
- 检查结果通过 `DslCodeEditor` 的 `diagnostic` 在光标处标记错误；底部状态栏显示“语法与规则检查通过 / 发现 1 处问题 / 正在检查…”、光标行列与“定位问题”按钮。
- 流程节点语句（`page` / `branch` / `end`）通过 `findDslNodeSpans` 识别；光标所在行确定 `activeNodeId`，实时 DAG 拓扑图高亮该节点；点击图中节点通过 `dslNodeOffset` 定位到对应语句起点，若尚未写出节点语句则回退到 `bind node <alias>`。
- 底部“恢复当前规则文本”在存在未应用草稿时确认后重新生成；`apply()` 先检查，存在错误时聚焦错误位置并返回 `false`，成功时把解析出的 `DocumentLogic` 写回父级模型并同步 `baseline`；`discard()` 直接重新生成。
- 组件通过 `pending` 事件实时通知父级 `LogicEditor`，自身卸载时发出 `pending(false)`。

### 7.2 DslCodeEditor

文件：[DslCodeEditor.vue](../frontend/src/components/DslCodeEditor.vue)。

- 基于 CodeMirror 6，提供行号、历史、括号匹配、自动补全、搜索、诊断 gutter 与只读 Compartment。
- 自定义 StreamLanguage 词法高亮覆盖 DSL 关键字、类型、布尔、数字、字符串、注释与标识符。
- 自动补全包含当前问卷绑定别名、表达式/规则/流程语句片段（如 `answered`、`selected`、`coalesce`、`if`、`visible`、`required`、`validate`、`page`、`branch`、`end` 等）以及 DSL 关键字。
- 诊断通过 `setDiagnostics` 标在 `diagnostic.offset` 对应的单字符位置。
- 暴露 `focus(offset)` 与 `insert(text)` 给 `LogicTextEditor`；键盘阻止默认行为并支持 `Mod-Enter` 触发 `apply`，帮助文本列出 Ctrl/⌘+Enter 应用、Ctrl+Space 补全、Ctrl/⌘+F 查找、Tab 移至下一控件。
- 受 `disabled` 控制时通过 `EditorState.readOnly` 与 `EditorView.editable` 禁用编辑。

### 7.3 文本定位辅助

文件：[logic-text-tools.ts](../frontend/src/logic-text-tools.ts)。

- `textBindingLabel()` 根据绑定类别与当前题目列表解析可读名称。
- `textErrorOffset(source, line, column)` 将 1 起始行列转换为 JS UTF-16 偏移，按 Unicode 标量处理列号并兼容 CRLF。
- `findDslNodeSpans()` 轻量扫描 `page` / `branch` / `end` 语句，跳过 `//` 注释、字符串字面量与 `if...end` 表达式；`activeDslNodeId()` 根据光标行匹配节点；`dslNodeOffset()` 优先返回节点语句起点，否则回退到 `bind node` 声明起点。
- 绑定扫描与语法诊断来自 `inspectLogicText` 的 WASM 结果，前端不维护第二套文法解析器。

### 7.4 前端 WASM 包装边界

[wasm/index.ts](../frontend/src/wasm/index.ts) 是编辑器使用引擎的唯一入口，导出 `compileDocument`、`compileDocumentLogic`、`parseLogicText`、`inspectLogicText`、`formatLogicText`、`pipingCanBeEmpty`、`pipingRewriter`、`FlowSession` 与 `wasmReady`。浏览器与 Vite 使用 wasm-pack bundler 胶水，Node 测试通过手动实例化 `_bg.js` + `.wasm`；JSON 信封成功返回 `ok`，失败还原为 `LogicError` 或带行列号的 `LogicTextError`。引擎内部验证细节见 [wasm.md](wasm.md) 与 [flow.md](flow.md)。

## 8. 账户设置页：SettingsView

文件：[SettingsView.vue](../frontend/src/views/SettingsView.vue)。

- 显示当前用户名与角色（`admin` 显示“平台管理员”，其他显示“普通用户”）。
- 账户面板右侧提供“退出当前登录”，调用 `auth.logout()`（由 [stores.ts](../frontend/src/stores.ts) 发起 `POST /api/auth/logout`），成功或失败分别处理；成功后 `router.replace('/login')`。
- 外观面板通过 `themeOptions('跟随系统')` 渲染“浅色 / 深色 / 跟随系统”，点击调用 `appearance.setTheme()`；主题偏好由 `useAppearance` 写入 `localStorage` 的 `wenxu-theme` 并同步文档主题。
- 修改密码表单包含当前密码、新密码、确认新密码：
  - `passwordProblem()` 检查新密码 Unicode 标量长度 8–128、两次输入是否一致；
  - 提交 `PUT /api/auth/password`，请求体 `{ old_password, new_password }`；
  - 成功后清空本地登录态（`auth.user = null`、`auth.expired = false`），清空表单，提示“密码已修改，所有设备需重新登录。”并跳转到 `/login`；
  - “清空输入”按钮在三个输入框均为空时禁用；失败时在表单内显示错误。

## 9. 测试与契约覆盖

前端测试通过 `pnpm run test:regression` 调用 Node 内置测试运行器（`node --test`），当前 `frontend/tests/` 下没有加载 `.vue` 单文件组件的测试；`router.test.mjs` 明确使用空组件替换路由以绕过 Node 无法解析 SFC 的限制。与发布者工作台和编纂前端直接相关的测试如下：

| 测试文件 | 覆盖内容 |
| --- | --- |
| [survey-templates.test.mjs](../frontend/tests/unit/survey-templates.test.mjs) | 5 套模板编译、文本往返、各模板真实会话行为、空模板与未知模板、重复创建身份唯一性 |
| [editor-logic.test.mjs](../frontend/tests/unit/editor-logic.test.mjs) | 结构错误目标映射、编译错误路径映射、动态插值诊断、流程支配与 `pipingCandidates`、矩阵子行别名与兜底 |
| [documents.test.mjs](../frontend/tests/unit/documents.test.mjs) | 各题型默认配置、题目/矩阵复制身份、插值别名重写、移动/删除题目后的流程同步、规则自引用重写 |
| [condition-builder.test.mjs](../frontend/tests/unit/condition-builder.test.mjs) | 按题型的运算符、操作数清理、简洁条件与 AST 双向映射、不可无损表达节点拒绝、矩阵条件往返 |
| [flow-tools.test.mjs](../frontend/tests/unit/flow-tools.test.mjs) | 页面/分支/结束节点插入接管出口、无出口拒绝、题目页面归属顺序约束 |
| [flow-graph.test.mjs](../frontend/tests/unit/flow-graph.test.mjs) | 分层布局确定性、节点不重叠与长边避障、六态着色、同目标多出口区分、快照下几何稳定、回跳边与重心排序 |
| [logic-text-tools.test.mjs](../frontend/tests/unit/logic-text-tools.test.mjs) | 文本巡检绑定与诊断、绑定名称、UTF-16 行列偏移、节点语句扫描与双向定位 |
| [wasm-envelope.test.mjs](../frontend/tests/unit/wasm-envelope.test.mjs) | WASM 信封成功/失败还原、`LogicTextError` 行列、`FlowSession` 快照与错误契约 |
| [editor-workflow.test.mjs](../frontend/tests/integration/editor-workflow.test.mjs) | 模板生成、规则追加、矩阵题复制、流程插入、DSL 往返到可填写会话的完整编纂闭环 |
| [flow-inputs.test.mjs](../frontend/tests/integration/flow-inputs.test.mjs) | 数字原文转换与过渡前缀、失焦/翻页结算、分支改答清理、答案导出、暂存事件回放 |
| [flows.test.mjs](../frontend/tests/contract/flows.test.mjs)、[texts.test.mjs](../frontend/tests/contract/texts.test.mjs) | 共享流程/文本夹具与引擎的契约一致性；夹具位于 `fixtures/survey-logic/` |
| [router.test.mjs](../frontend/tests/unit/router.test.mjs) | 路由懒加载、名称唯一性、登录/管理员守卫、页面标题更新与 `safeReturn` |

## 10. 相关文档

- 后端问卷管理、发布版本与生命周期接口：[surveys.md](surveys.md)
- 公开读题与答卷提交：[submissions.md](submissions.md)
- 认证、会话与请求防护：[auth.md](auth.md)
- 流程模型与动态文本：[flow.md](flow.md)
- 规则引擎与表达式：[survey-dsl-plan.md](survey-dsl-plan.md)、[domain.md](domain.md)
- WASM 引擎边界：[wasm.md](wasm.md)
- 前端总览与运行方式：[frontend-guide.md](frontend-guide.md)、[README.md](../README.md)
- 受访者填写前端：[fill.md](fill.md)
- 分发与报表前端：[report-ui.md](report-ui.md)