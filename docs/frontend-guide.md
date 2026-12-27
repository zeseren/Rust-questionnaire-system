# 前端开发指南

`frontend/` 是问序（Wenxu）的 Vue 3 前端工作台，基于 **Vue 3 + TypeScript + Vite + Pinia + Vue Router** 构建，包管理器固定为 **pnpm**（锁文件 `frontend/pnpm-lock.yaml`）。前端通过入库的 WebAssembly 产物（`src/wasm/pkg/`）直接调用 Rust `logic-core` 规则与流程引擎，并采用 **Editorial Craft（纸本与松烟墨）** 视觉设计体系。

---

## 1. 核心业务流程与路由

| 路由路径 | 视图组件 | 核心流程与职责 |
| --- | --- | --- |
| `/plaza` | `PlazaView.vue` | **校园问卷广场**（免登录可访）：按五大校园分类、标题关键词与「最新发布 / 即将截止 / 名额紧俏」排序浏览公开征集中的已发布问卷，基于 `server_now` 实时校准开放/截止倒计时与剩余名额进度，不暴露草稿或发布者身份 |
| `/`、`/surveys`、`/archive` | `DashboardView.vue` | **工作台与案卷库**：展示核心指标账本栏（全部、回收中、草稿、已归档）、案卷列表/卡片视图切换、校园分类与广场公开标牌、开放/截止时间摘要、有效限额进度与口令保护标牌、已发布卡片行「二维码」快捷入口、按状态与标题搜索、新建问卷（空白或五套大学校园内置规则模板）、复制问卷 |
| `/login`、`/register` | `AuthView.vue` | **认证入口**：普通用户注册、全角色统一登录（管理员登录后侧边栏自动展示「平台管理」入口），支持安全站内跳转 `redirect` |
| `/surveys/:id/edit` | `EditorView.vue` | **四工作区编纂台**：<br>1. **题目设计**：问卷标题、说明、收集目的、结束语及七类题型配置（含矩阵量表题 `matrix_single` 的子行/量表列/李克特分值与预设量表一键套用，以及可选折叠「题目补充说明 `description`」）；题干、说明与结束语均提供「＋ 插入引用 `{{…}}`」下拉菜单（含矩阵子行 `{{q1_r1}}`，自动识别跨分支补全 `{{alias \| "未填写"}}` 兜底），实时展示文档级 Piping 诊断并一键定位；<br>2. **规则与跳题**：可视化条件/变量/页面流程（支持矩阵 `row_answered`/`row_selected`/`row_score`/`matrix_score` 构造，默认展示零依赖 SVG DAG 拓扑图，支持与紧凑列表切换、编译错误节点朱红高亮、点击定位节点，及 `end` 节点自定义结束语 Piping 插入）与松烟墨文本 DSL 控制台（附可开关的实时流程拓扑折叠窗，光标与图节点双向联动）；<br>3. **试填预览**：基于内存会话直接试填当前未保存草稿（支持 Piping 动态文本渲染、矩阵窄屏手风琴折叠与桌面/手机宽度切换），桌面视口右侧并排展示实时路径追踪 DAG（已走/当前/预测/跳过即时流转）；<br>4. **回收设置**：填写模式（公开匿名 / 登录限次）、校园问卷广场公开收录开关（`is_public`）与五大校园分类必选联动（`category`）、定时开放（`open_at`）、截止时间（`deadline`）、有效回收份数上限（`max_responses`）与进度条、访问口令状态/设置/清除、发布、关闭/恢复、归档、删除草稿，以及顶栏/回收设置「二维码与海报」弹窗（`QrShareModal.vue`） |
| `/s/:id` | `FillView.vue` | **受访者沉浸填写页**：支持 `?ch=` 渠道参数清洗与冻结；基于 `performance.now()` 与 `visibilitychange` 无感记录页面活跃填答耗时（跨刷新累加暂存，重置归零，首次提交冻结进 `FrozenPending.payload.duration_ms`）；先拉取免登录 `/meta`，未开放时基于 `server_now` 展示精准倒计时并自动解锁，启用口令时展示内存态口令门禁（经 `X-Survey-Access-Code` 发送），登录限次先认证，名额紧张时展示余量提醒；所有问卷统一由 WASM `FlowSession` 驱动，矩阵量表题宽屏呈表格式、`<760px` 自动切换为带完成度提示的手风琴折叠卡片，以纯文本 `{{ }}` 渲染 `rendered_titles` / `rendered_descriptions` 与终点 `rendered_end_message`（零 `v-html`），提交回执直接展示服务端 `receipt.message` 并提供直达 `/plaza` 出口；首次提交由 `newId()` 生成 UUIDv7 幂等键并在重试时原样冻结 |
| `/surveys/:id/reports` | `ReportsView.vue` | **分版本报表、交叉分析、课堂投屏与打印导出**：按发布版本、北京时间 `[from, to)`、分发渠道（含 `__direct__` 直达筛）、废卷过滤（`min_duration_seconds`，预设 `<5s`/`<15s`/`<30s` 或自定义秒数）与答卷状态（`outcome`，作用于明细与导出）筛选；顶栏提供「课堂投屏」（打开 `PresentationOverlay.vue` 全屏专注统计舞台：左栏实时扫码二维码与有效份数大字，右栏单题聚焦，默认防跟风遮罩，支持 5 秒静默轮询与 `Space`/`←`/`→`/`R`/`Esc` 快捷键，主观文本默认折叠且永不暴露回执号）与「打印 / 导出 PDF」（基于 `@media print` A4 专属排版，隐藏交互栏、附打印刊头、保留热力底纹与避免卡片跨页截断）；页签分为 **「统计概览」|「交叉分析」|「答卷明细」**：概览展示完成/甄别率漏斗、分日双色叠柱趋势、渠道统计与逐题三态统计（矩阵量表含各维度均分排序条形图与选项分布热力明细表）；交叉分析（`CrossTabPanel.vue`）提供行列选择、矩阵子行维度下拉与互换、三态样本漏斗条、热力阶梯列联表（行/列/总占比与频次切换）、数字/评分/矩阵分值分组均值条形图、Pearson χ²/df/p 值显著性星号与 Cramér's V 解读卡片（含 Cochran 警告）及交叉表 CSV 导出；答卷明细与详情展示单份渠道与填答耗时 |
| `/admin` | `AdminView.vue` | **平台治理**（仅管理员）：用户分页列表与禁用/启用、问卷治理列表（含校园分类与广场公开状态标记）与下架/恢复（可查看当前已发布题面，不暴露他人答卷）、操作审计日志列表 |
| `/settings` | `SettingsView.vue` | **账户设置**：查看账户角色、切换外观主题（浅色 / 深色 / 跟随系统）、修改密码（成功后全设备会话失效并跳转登录） |
| `/:pathMatch(.*)*` | `NotFoundView.vue` | **404 页面**：提供返回工作台出口 |

> 前端路由守卫（`router.ts`）仅控制界面导航体验，所有接口的数据归属与角色权限均由后端严格裁决。服务器 `GET /api/surveys/{id}/preview` 仍用于发布前校验已保存草稿（修订号与可发布性），但不再对应独立预览页面；未保存草稿的试填留在编辑器内，同样可切换桌面/手机宽度。

---

## 2. 本地运行、代理与构建

| 操作 | 命令 / 配置 | 说明 |
| --- | --- | --- |
| 安装依赖 | `pnpm install --frozen-lockfile` | 严格遵循 `pnpm-lock.yaml`，禁止使用 npm/yarn |
| 启动开发服 | `pnpm run dev` | 固定监听 `http://localhost:5173`（`strictPort: true`） |
| 后端同源配置 | 根目录 `.env` 设 `PUBLIC_ORIGIN=http://localhost:5173` | Vite 将 `/api` 代理至后端（默认 `http://127.0.0.1:3000`）并保留原始 `Origin` 与 Cookie |
| 自定义代理目标 | `frontend/.env` 设 `API_PROXY_TARGET=http://...` | 仅由 Vite 服务端读取，不暴露给浏览器包 |
| 类型检查与构建 | `pnpm run build` | 依次执行 `vue-tsc --noEmit` 与 `vite build`，产物输出至 `frontend/dist/` |
| 本地预览构建产物 | `pnpm run preview` | 需先停止 `dev`，同样监听 `http://localhost:5173` 并代理 `/api` |
| 回归测试与格式化 | `pnpm run test:regression`、`pnpm run format:check` | Node 内置测试运行器递归执行 `tests/{contract,unit,integration}/` 下的分层测试；Prettier 检查代码风格 |

---

## 3. 目录结构与模块职责

```text
frontend/
├── index.html                  # 应用入口与首绘前主题设置脚本（同步 data-theme 与 theme-color）
├── vite.config.ts              # 固定 5173 端口与 /api 同源代理配置
├── scripts/copy-wasm.mjs       # 将 wasm-pack 产物五件套同步到 src/wasm/pkg/
├── tests/                      # 分层测试：contract/ 跨端契约、unit/ 纯函数与基础设施、integration/ 跨模块流程
│   └── helpers/                # fixtures.mjs 夹具缓存、documents.mjs 固定身份构造器、browser.mjs 环境桩
└── src/
    ├── main.ts / App.vue       # 应用挂载、左侧编辑部导航栏、顶栏、全局提示与会话过期弹窗
    ├── router.ts / stores.ts   # 路由守卫与 Pinia 状态（useAuth、useAppearance、useNotice）
    ├── api.ts / resource.ts    # Fetch 封装（含 CSRF、X-Expected-Account 与 X-Survey-Access-Code 头及 30s 超时）、防竞态异步资源加载器
    ├── json.ts / types.ts      # JSON 编解码助手与完整 API / 领域 TypeScript 类型定义
    ├── value-contract.ts       # Unicode 空白判定（U+0085 为空白、U+FEFF 为内容）与标量计数校验
    ├── numbers.ts / format.ts  # 数字输入清洗与文法判定；北京时间格式化、倒计时格式化、sanitizeChannel、状态名与带渠道分享链接
    ├── qr.ts                   # 零外部依赖 ISO/IEC 18004 Byte UTF-8 V1–V12 ECC-M 二维码矩阵与单 <path> 矢量 SVG 生成器
    ├── pending-submission.ts   # 填报草稿与未决提交冻结作用域（含 channel 与 duration_ms 裁剪/校验，访问口令仅驻留内存不落盘）
    ├── uuid.ts                 # 浏览器与 Node 共用的 RFC 4122 UUIDv7 生成器
    ├── documents.ts / answers.ts # 新题与复制题身份生成、文本上限常量；作答输入类型、是否已答判定与本地提交载荷校验
    ├── survey-templates.ts     # 五套大学校园内置规则模板（课程评教、活动报名、学术调研、轻量测评、校园生活）
    ├── logic.ts                # LogicError / LogicTextError 错误类型与中文文案映射
    ├── editor-context.ts / editor-logic.ts # 编辑器禁用态与草稿注入、文档级 compileDocument Piping 诊断定位、支配集与前置 Piping 候选生成
    ├── condition-builder.ts    # 可视化简洁条件与表达式 AST 双向转换（同类运算符切换保留原操作数）
    ├── flow-graph.ts           # 零外部依赖分层 DAG 布局引擎（最长路径分层、虚拟航点绕障、2 轮重心法降交叉、贝塞尔路径与 6 态着色）
    ├── flow-tools.ts / flow-inputs.ts # 页面流程节点插入（自动回接后继出口）与填写会话输入适配器
    ├── logic-text-tools.ts     # 文本 DSL 签名比对、可读别名绑定提取、Unicode 行列偏移换算及节点行区间与光标双向定位
    ├── wasm/                   # index.ts 引擎包装层与 pkg/ 入库 WASM 五件套
    ├── styles.css              # Editorial Craft 设计令牌、字体阶梯、侧边栏、刊头、概览卡片与 @media print A4 报告打印排版
    ├── application.css         # 表单控件、面板、校园问卷广场卡片网格、公开填写纸张舞台（倒计时、口令门禁、题目说明）、报表漏斗/双色叠柱/渠道图/秒填提示/矩阵热力与交叉分析/课堂投屏舞台、治理表格与认证页样式
    ├── editor.css              # 四工作区切换栏、回收限额/广场收录/口令控件、二维码纸墨海报弹窗、Piping 下拉菜单、可视化规则卡片、SVG DAG 画布与松烟墨 DSL 控制台样式
    ├── matrix.css              # 矩阵量表题编纂与宽屏表格 / <760px 窄屏手风琴折叠填报专属样式
    ├── views/                  # 9 个路由页面组件（含免登录校园问卷广场 PlazaView.vue）
    └── components/             # 23 个业务与基础 UI 组件（含 QrShareModal.vue、FlowDagGraph.vue、CrossTabPanel.vue 与 PresentationOverlay.vue）
```

---

## 4. 状态一致性与关键交互设计

### 4.1 文本长度与数字语义

- **Unicode 标量计数**：文本长度按 `[...text].length`（Unicode 标量值）统计，单行文本默认上限 200、多行文本默认上限 1000（发布者可按题调低）。`value-contract.ts` 与后端共享同一空白标准（`U+0085` 视为空白，`U+FEFF` 视为有效字符），拒绝含 `U+0000` 或孤立代理项的输入。
- **有限 `f64` 数字**：前后端统一使用原生 JSON 数字与标准 JS `number`（IEEE 754 binary64 有限值），`1` 与 `1.0`、正零与负零等价（负零归一为 `0.0`）。

### 4.2 草稿修订号（`revision`）与冲突保护

- `EditorView.vue` 独立维护当前已加载草稿的 `revision`。修改回收设置（`PATCH /collection`）不会覆盖本地草稿修订号，防止掩盖其他窗口的并发草稿修改。
- 当保存或发布遇到 `409 revision_conflict` 时，界面不会丢弃当前未保存内容，而是提供 **「下载当前草稿（JSON）」** 与 **「重新加载服务器最新内容」** 两个显式操作。

### 4.3 可视化规则、SVG DAG 流程图与 Piping 编纂辅助

- 可视化配置（`LogicEditor.vue`）与文本 DSL（`LogicTextEditor.vue`）共享同一份 `DocumentLogic` 模型。
- **零依赖 SVG DAG 三处联动（`flow-graph.ts` + `FlowDagGraph.vue`）**：
  1. `FlowEditor.vue`：默认展示分层 DAG 拓扑图（可与紧凑列表切换），编译错误节点以朱红双线框标红，点击节点平滑滚动聚焦对应 `#logic-node-${id}`；
  2. `LogicTextEditor.vue`：在松烟墨控制台下方提供可开关的「实时流程拓扑」折叠窗，依托 `logic-text-tools.ts` 的节点行区间扫描实现光标所在节点高亮与点击图节点反向定位 DSL 偏移；
  3. `DraftPreview.vue` 直接显示试填会话的快照，按实际出口区分经过的分支与预测路径。数字输入失焦时，图和题面一起更新。
- **Piping 编纂辅助与诊断**：`QuestionEditor.vue`、`FlowEditor.vue`（`end` 节点自定义结束语）与 `EditorView.vue`（`survey-thank-you`）均接入「＋ 插入引用 `{{…}}`」下拉菜单；`editor-logic.ts` 基于 `computeFlowDominators` 自动识别非必经跨分支引用并补全 `{{alias | "未填写"}}` 兜底模板，并通过 WASM `compileDocument` 将题干/说明/结束语中的 Piping 编译错误精准定位回对应字段。
- **未应用保护**：文本缓冲区存在未应用的修改或语法错误时，不会覆盖当前规则模型，但会阻止误保存草稿或切回可视化模式，并在离开页面前触发提醒。

### 4.4 填写会话、活跃耗时记录与幂等提交重试

`__direct__` 仅用于报表筛选直接访问的答卷，不能用作分发渠道名。提交最后一个名额后如果未收到回执，刷新后仍可在原账号或匿名作用域内重试原提交。

- **定时开放、口令门禁与渠道采集**：进入 `/s/:id` 时经 `format.ts` 的 `sanitizeChannel` 清洗 `?ch=` 渠道参数；先读取 `/meta` 并以 `Date.parse(server_now) - Date.now()` 校准本地时钟，未到 `open_at` 时渲染翻页式倒计时牌并在归零瞬间自动解锁；启用口令时渲染门禁卡片，输入口令仅保存在组件内存与内存态 `FrozenPending.accessCode`（绝不写入 `localStorage`），经 `X-Survey-Access-Code` 请求头发送并在 403/429 时给出明确反馈。
- **WASM 会话、Piping 安全渲染与节点结束语驱动**：填写页与编辑器试填预览共用 `FlowFields.vue` + `FlowInputs` + WASM `FlowSession`。`SurveyFields.vue` 与 `FlowFields.vue` 优先展示快照 `rendered_titles`、`rendered_descriptions` 与 `rendered_end_message`，全程仅使用 Vue `{{ }}` 纯文本转义绑定（**严禁 `v-html`**），防止受访者输入触发 XSS。普通问卷以隐式单页呈现，提交时临时前进完成本页必填与格式校验，通过后直接提交、不进入核对页；有规则问卷修改答案（`change`）会从入口重算有效路径并立即清理被跳过分支上的旧输入，抵达终点后须显式确认才发起提交；提交成功回执直接展示服务端解析后的 `receipt.message`。`FlowSnapshot` 同时返回稳定错误码 `errors` 与题级可修正说明 `error_messages`；数字输入停留在未完成的过渡前缀（如 `-`、`12.`、`1e-`）时不提前判错，失焦结算后才显示结果。界面文案优先使用服务端题级错误，其次使用引擎 `error_messages`，最后才回退 `errors` 的稳定错误码文案。
- **暂存进度恢复与活跃作答耗时**：未提交进度按问卷与发布版本写入本地，同步累加基于 `performance.now()` 与 `document.visibilitychange` 统计的页面可见作答耗时 `duration_ms`（切后台暂停，清空重填归零，裁剪在 `0..=604_800_000` 毫秒区间）；重新打开时按顺序回放事件并恢复累计耗时，只应用形状有效且当前路径可用的成功前缀（普通问卷只认改答），跳过页或损坏事件不会被当作已恢复。`FlowFields` 通过 `replayed(applied, total)` 通知父级展示全成功、部分恢复或全失败反馈；重置与空草稿不会重新弹出恢复提示。
- **冻结载荷与幂等重放**：点击提交时由 `newId()` 生成一次 UUIDv7 作为 `idempotency_key`，随后将原版本、原答案、渠道标签 `channel`、冻结的填答耗时 `duration_ms` 与该键一起冻结，重试不会再生成新键或改写耗时（访问口令仅留在内存不落盘）。若遇到网络中断、30 秒读取超时或 `5xx` 错误，页面仅展示「重试原提交」按钮。`login_once` 模式重试时携带 `X-Expected-Account: <首次提交的账号 ID>` 条件头；后端先按 Cookie 认证，再核对声明账号与真实身份一致，不一致返回 `409 account_changed`，声明头绝不能覆盖认证结果。匿名模式完全不采集、不发送账号 ID。
- **版本更新保护**：若提交时返回 `409 version_changed`，页面保留用户已填内容并提示在新窗口打开最新题面核对，绝不把旧答案静默映射到新版本。

---

## 5. 视觉规范（Editorial Craft · 纸本与松烟墨）

界面设计以 `frontend/editorial-prototype.html` 为视觉基线，样式分为 `styles.css`、`application.css`、`editor.css` 三层：

1. **纸墨基底与经纬纹理**：
   - 宣纸浅色（`--bg-canvas: #f5f2eb`、`--bg-surface: #fdfcfa`、`--bg-subtle: #ede9df`）与玄墨深色（`--bg-canvas: #121210`、`--bg-surface: #1a1917`、`--bg-subtle: #22211e`）。
   - `body` 叠加 `32px × 32px` 极淡线性网格模拟编辑部稿纸秩序；`index.html` 首绘脚本在首次渲染前即同步 `data-theme` 与 `<meta name="theme-color">`，避免深色模式闪白。
2. **三级字体阶梯**：
   - `--font-serif`（中文衬线体）：用于品牌标题、页面刊头 `h1`、面板标题 `h2`、指标大数字及问卷题干。
   - `--font-mono`（等宽 `tabular-nums`）：用于眉题（`.eyebrow`）、案卷编号、修订号、回执编号、统计数值、时间戳及 DSL 代码。
   - `--font-sans`（无衬线体）：用于界面正文、表单输入与操作按钮。
3. **编辑部语义色盘**：
   - **朱砂印泥**（`--accent: #c84b31` / 深色 `#e4684e`）：品牌方印标志「问」、主操作按钮、必填徽章、选中项高亮与问卷纸张顶部标尺。
   - **松石绿**（`--jade: #1d634d` / 深色 `#46b593`）：「回收中」状态签、「WASM 已就绪」状态点、规则校验通过提示与流程结束节点。
   - **靛青**（`--indigo: #294c7a` / 深色 `#76a1de`）：计算变量、已绑定规则提示条、流程条件分支节点与报表趋势柱图。
   - **琥珀**（`--amber: #945d14` / 深色 `#e2a54f`）：草稿状态签与规则诊断提示。
   - **松烟墨控制台**（`--bg-ink-panel: #191816` / 深色 `#0d0d0c`）：专用于文本 DSL 代码工作台，配朱砂/靛青/松石绿语法高亮。
4. **响应式与无障碍**：
   - 覆盖 `1600px / 1190px / 980px / 900px / 760px / 540px` 断点，在 `375px` 手机视口下零横向溢出；支持键盘焦点环、`prefers-reduced-motion` 与 `forced-colors` 高对比度模式。
5. **交互与操作布局规范（Interaction & Action Placement Rules）**：
   - **对象与操作就近绑定**：实体级管理操作（删除草稿、重命名、导出、切换状态）绑定在入口卡片行（List Item Row）或编辑器顶部固定栏（Sticky Top Header）；禁止塞进分步表单的最后一步或页面流式末尾。
   - **全流程随时可退**：多步向导与长表单中，「保存草稿」「丢弃/删除草稿」「取消返回」属于全局逃生口，必须在每一步的顶栏或固定底栏左侧常驻可见，不能要求用户翻到流程终点才能删除或取消。
   - **主次与破坏性操作分离**：每个视图只允许 1 个最高视觉权重的主按钮（Primary CTA，置于主操作区右侧）；破坏性操作必须与主提交在空间上拉开距离（顶栏更多菜单、卡片操作列或固定栏最左端），使用低饱和度幽灵按钮（`button.text-button.danger-text`、`.ghost-danger` 等），静止态为 `--text-muted`，`:hover`/`:focus-visible` 时变为 `--rose` 与 `--rose-soft` 背景。
   - **写代码前先过动线自检**：生成任何带状态界面前，先用三行注释写明 `[入口在哪] -> [用户在第 1 步后悔了怎么删/退] -> [主提交通道在哪]`，并保留在对应 `.vue` 文件顶部第 1–3 行。

---

## 6. WASM DSL 引擎接入与重建

`frontend/src/wasm/index.ts` 在模块顶层通过 `await loadEngine()` 完成 WASM 实例化，对外同步暴露以下接口：

| 导出项 | 职责 |
| --- | --- |
| `parseLogicText(source, questions)` | 将文本 DSL 解析并编译为 `DocumentLogic`；失败抛出带行列号的 `LogicTextError` |
| `inspectLogicText(source, questions)` | 解析并返回绑定速查与诊断（不抛出），供规则文本编辑器使用 |
| `formatLogicText(logic, questions)` | 将 `DocumentLogic` 格式化为确定性文本 DSL（与后端逐字节一致） |
| `compileDocumentLogic(logic, questions)` | 校验整份规则模型，返回计算变量拓扑顺序 `variableOrder` |
| `compileDocument(document)` | 联合编译整份文档的规则、流程与动态文本插值（Piping），返回变量顺序并抛出精准路径诊断 |
| `pipingRewriter(changes)` | 移动、复制和删除题目时按原身份更新模板引用，删除来源后提示引用无效 |
| `FlowSession` | 有状态流程会话类：支持 `snapshot()` 与 `dispatch(event)`；快照除 `errors`、`error_messages` 外，还稀疏返回 `rendered_titles`、`rendered_descriptions` 与 `rendered_end_message` |

- **双环境兼容**：Vite 浏览器构建使用 `pkg/logic_wasm.js` bundler 胶水；Node 测试环境（`node --test`）通过 `pkg/logic_wasm_bg.js` 配合 `readFileSync` 加载本地 `logic_wasm_bg.wasm`。
- **重建命令**：修改 `logic-core/` 或 `logic-wasm/` 后，在 `frontend/` 下运行 `pnpm run wasm:build` 即可重新编译并更新 `src/wasm/pkg/` 下的五件套入库产物。

---

## 7. 测试结构与约定

`frontend/tests/` 按依赖边界分层，`pnpm run test:regression`（`node --test`）会递归执行全部 `*.test.mjs`：

| 目录 / 文件 | 覆盖内容 |
| --- | --- |
| `tests/contract/` | 与 Rust 共读 `fixtures/survey-logic/` 中 `flows`、`input-contracts` 与 `texts` 三份夹具的跨端语义契约 |
| `tests/unit/`（20 个模块） | 纯函数与基础设施契约：`value-contract`、`numbers`、`json`、`format`、`logic-errors`、`answers`、`documents`、`condition-builder`、`flow-tools`、`flow-graph`、`editor-logic`、`survey-templates`、`logic-text-tools`、`api`、`resource`、`stores`、`router`、`wasm-envelope`、`uuid`、`qr` |
| `tests/integration/` | 跨模块流程：`editor-workflow`、`flow-inputs`，组合编辑器工具、`FlowSession` 与页面级输入适配 |
| `tests/helpers/fixtures.mjs` | `fixtures/survey-logic/` 的进程内只读缓存与命名夹具读取 |
| `tests/helpers/documents.mjs` | 固定 v4 UUID 的问卷/题目构造器，断言可直接引用常量 |
| `tests/helpers/browser.mjs` | 浏览器环境桩：`installBrowserEnv(t, options)` 按需安装 `window`/`document`/`localStorage`/`matchMedia`/`history`/`fetch`/`URL` 与定时器 |

其中 `unit/api`、`unit/resource`、`unit/stores`、`unit/router`、`unit/wasm-envelope` 分别覆盖传输契约与下载链路、加载序号竞态与卸载作废、Pinia 状态迁移、开放重定向防护与守卫/`afterEach` 行为、WASM 信封错误还原。

约定：

- 单元测试直接导入 `src/*.ts`（依赖 Node 原生类型擦除），不启动 Vite、不打包，也不 mock 被测模块本身；外部边界（`fetch`、本地存储、媒体查询、定时器）统一由环境桩替换。
- `installBrowserEnv(t, options)` 通过 `t.after(restore)` 自动卸载，禁止在测试间遗留全局变量；需要同步断言 30 秒截止或对象地址释放时传入 `timers: 'manual'`。
- 契约测试只断言与 Rust 共读夹具的语义；跨模块组合行为放进 `tests/integration/`，避免重复覆盖同一代码路径。
