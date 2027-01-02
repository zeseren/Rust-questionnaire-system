# 前端开发指南

`frontend/` 是问序的 Vue 3 + TypeScript 单页应用，负责发布者工作台、问卷编纂、公开填写、校园问卷广场、报表与平台治理界面。应用使用 Vite 构建、Pinia 管理状态、Vue Router 管理路由，并通过入库的 WebAssembly 包调用与后端同源的 Rust 规则与流程引擎。包管理器为 pnpm，锁文件为 `frontend/pnpm-lock.yaml`。

## 模块导航

| 文档 | 覆盖内容 |
| --- | --- |
| [发布者工作台与编纂前端](editor.md) | 工作台问卷列表、四工作区编辑器、模板、规则与流程、试填预览、回收设置 |
| [受访者填写前端](fill.md) | `/s/:id` 公开填写、开放倒计时、登录与口令门禁、流程会话、草稿恢复、幂等提交 |
| [分发与报表前端](report-ui.md) | 二维码与分享海报、统计概览、交叉分析、答卷明细、课堂投屏、CSV 与打印导出 |
| [校园问卷广场与治理全链路](governance.md) | `/plaza` 公开广场、`/admin` 用户与问卷治理、审计日志 |
| [WASM 引擎边界](wasm.md) | `logic-wasm` 产物、信封协议、引擎包装层与重建流程 |

相关文档还包括 [认证和请求防护](auth.md)、[问卷模型与规范化](domain.md)、[流程与动态文本](flow.md)、[规则引擎入口与表达式](survey-dsl-plan.md) 与 [后端开发指南](backend-guide.md)。

---

## 1. 应用入口与应用壳

### 1.1 入口与挂载

- 浏览器入口为 `frontend/index.html` 中的 `<div id="app">`，模块脚本指向 `/src/main.ts`。
- `index.html` 在首次绘制前执行内联主题脚本：读取 `localStorage` 的 `wenxu-theme`，缺省或非法值按 `system` 处理；根据显式偏好或 `matchMedia('(prefers-color-scheme: dark)')` 设置 `document.documentElement.dataset.theme` 与 `theme-mode`（TDesign 设计令牌），并同步 `meta[name="theme-color"]` 的浅色 `#f5f2eb` / 深色 `#121210`（与 `styles.css` 的 `--bg-canvas` 和 `stores.ts` 的 `CANVAS_COLORS` 一致）。
- [main.ts](../frontend/src/main.ts) 创建 Vue 应用，安装 Pinia 与路由实例，再导入 `styles.css`、`application.css`，最后挂载到 `#app`；TDesign 基础令牌由 `styles.css` 首行以 `@import` 先行引入，保证令牌与覆盖顺序由同一份 CSS 定义。
- 根组件为 [App.vue](../frontend/src/App.vue)。业务样式以全局 CSS 文件为主，少量组件内 `<style scoped>` 承担顶栏外壳、工作台首页、表格卡片与行操作菜单等局部布局。

### 1.2 工作台外壳与公共外壳

`App.vue` 根据路由元信息和登录状态切换两套外壳：

```text
publicShell = route.meta.standalone || (route.meta.public && !auth.user)
```

- **工作台外壳**：当路由不是 standalone、且不是匿名访问的 `public` 路由时显示。
  - 顶部栏（sticky）左侧为「问序」方印品牌链接，桌面横向导航包含「工作台」「我的问卷」「问卷广场」「已归档」（管理员额外显示「平台管理」）与「账户设置」，当前路由带下划线高亮。
  - 顶栏右侧为规则引擎状态标牌、账户入口（用户名首字母与用户名，指向 `/settings`）、退出登录按钮和外观主题菜单（浅色 / 深色 / 系统，`themeOptions('系统')`）；`1120px` 以下隐藏横向导航并显示菜单按钮，打开原生 `<dialog>` 移动导航，包含同样导航项、引擎状态、用户名与「退出登录」；`760px` 以下隐藏账户名与主题文字标签。
  - 主内容区为 `<main id="main-content" class="main-content">`。
- **公共外壳**：用于 `meta.standalone` 路由（登录、注册、填写问卷、404），以及未登录访客访问 `meta.public` 路由（校园问卷广场）。
  - 公共顶栏左侧为品牌链接：已登录时指向 `/`，未登录时指向 `/plaza`。
  - 已登录时显示「返回工作台」；未登录访问登录/注册页时显示「问卷广场」；未登录访问广场时显示「登录 / 发布问卷」。
  - 顶栏始终提供主题切换菜单；主体直接渲染路由视图。
- 两套外壳都渲染全局跳转链接 `<a href="#main-content">跳至主要内容</a>` 与 `RouterView`。路由视图的 `key` 为路由名加 `route.params.id`，因此切换列表、创建/编辑不同问卷或进入不同报表会重新挂载视图。
- 工作台顶栏的规则引擎状态通过动态 `import('./wasm/index')` 读取 `wasmReady` 得到。该导入只在进入工作台外壳后触发一次，导入失败时将状态置为 `WASM 未就绪`；登录页与匿名广场不加载该模块。引擎边界细节见 [WASM 引擎边界](wasm.md)。

### 1.3 全局提示、退出与会话过期

- 全局提示来自 `useNotice`，以 TDesign `Message` 渲染在 `.notice-host`（`role="status"`），带关闭按钮；连续调用 `show()` 会重置 4.5 秒计时器。
- 顶栏和移动导航的退出逻辑由 `App.vue` 统一处理：先通过临时 `router.beforeResolve` 确认离开当前路由的守卫已放行，再调用 `auth.logout()`；登出请求失败时会取消跳转并显示错误，成功后跳转 `/login` 并提示「已退出登录。」。
- [api.ts](../frontend/src/api.ts) 在非 `/api/auth/me` 请求收到 `code: "unauthorized"` 错误信封时派发 `window` 事件 `session-expired`。`App.vue` 仅当当前路由 `meta.auth` 为真时把 `auth.expired` 置为真，并显示不可通过右上角关闭的「请重新登录」模态框；弹窗内按需加载 `AuthForm`，登录成功会清除 `expired`，页面与当前输入保留。底部另提供「退出并稍后处理」逃生按钮，执行退出并进入登录页。
- 模态框、提示和错误展示组件分别见后文「共享组件」一节。

---

## 2. 路由与访问守卫

路由定义位于 [router.ts](../frontend/src/router.ts)，使用 `createWebHistory()`，切换路由时滚动到顶部。所有页面组件均通过动态 `import()` 懒加载。

### 2.1 路由表

| 路径 | 名称 | 视图 | `meta` | 说明 |
| --- | --- | --- | --- | --- |
| `/` | `home` | `DashboardView.vue` | `auth: true, title: '工作台'` | 工作台问卷概览与列表 |
| `/surveys` | `surveys` | `DashboardView.vue` | `auth: true, title: '我的问卷'` | 我的问卷列表 |
| `/plaza` | `plaza` | `PlazaView.vue` | `public: true, title: '校园问卷广场'` | 公开广场；登录用户仍使用工作台外壳 |
| `/archive` | `archive` | `DashboardView.vue` | `auth: true, title: '已归档'` | 已归档问卷 |
| `/surveys/:id/edit` | `editor` | `EditorView.vue` | `auth: true, title: '编辑问卷'` | 发布者编辑器 |
| `/surveys/:id/reports` | `reports` | `ReportsView.vue` | `auth: true, title: '答卷与统计'` | 报表与答卷 |
| `/settings` | `settings` | `SettingsView.vue` | `auth: true, title: '账户设置'` | 账户、外观与修改密码 |
| `/admin` | `admin` | `AdminView.vue` | `auth: true, admin: true, title: '平台管理'` | 管理员治理界面 |
| `/login` | `login` | `AuthView.vue` | `standalone: true, title: '登录'` | 登录 |
| `/register` | `register` | `AuthView.vue` | `standalone: true, title: '注册'` | 注册 |
| `/s/:id` | `fill` | `FillView.vue` | `standalone: true, title: '填写问卷'` | 公开填写 |
| `/:pathMatch(.*)*` | `not-found` | `NotFoundView.vue` | `standalone: true, title: '页面不存在'` | 404 页，提供返回上一页与返回工作台 |

### 2.2 守卫与回跳保护

- `router.beforeEach` 每次导航都会 `await auth.restore()`。如果会话尚未初始化，会先请求 `/api/auth/me`；该请求只在首次尝试时执行，并可在进行中的请求之间复用。401 被视为未登录并完成初始化，非 401 错误会记录到 `restoreError` 且保持未初始化，后续导航会再次尝试。
- 受保护路由在 `auth.user` 为空时重定向到 `{ name: 'login', query: { redirect: to.fullPath } }`。
- `meta.admin` 路由在非管理员访问时展示「没有访问平台管理的权限。」提示并返回 `/`。
- `safeReturn()` 只接受以单个 `/` 开头、不含反斜杠与换行的站内路径，并拒绝 `/login`、`/register` 及其带查询或哈希的地址；其他值统一回退到 `/`，用于登录/注册成功后的回跳。
- `router.afterEach` 将文档标题设为 `${route.meta.title} · 问序`。路由守卫只处理界面入口和提示，接口权限仍由后端判定。
- `/login`、`/register`、`/s/:id` 与 404 页使用公共外壳；`/plaza` 的匿名访客使用公共外壳，已登录访客使用工作台外壳。

---

## 3. 账户、登录与会话

### 3.1 登录与注册

`AuthView.vue` 同时承载 `/login` 与 `/register`，根据路由名称切换文案和 `AuthForm` 模式：

- 登录/注册切换链接保留当前 `route.query.redirect`。
- 页面顶部展示 `auth.restoreError`，并带有「重试」按钮，调用 `auth.restore()` 后如已登录则执行安全回跳。
- 页面底部返回链接的规则：已登录时指向工作台；未登录且存在 `redirect` 时，只有解析结果既非需要认证的路由，也不是 404、`login`、`register` 时才显示返回链接；目标是 `fill` 时文案为「← 返回问卷」，其他为「← 返回上一页」。
- 表单成功后使用 `router.replace(safeReturn(route.query.redirect))` 返回目标页。

`AuthForm.vue` 由登录/注册页和会话过期弹窗共用：

- 默认 `mode: 'login'`，可传入 `initialUsername`。
- 用户名校验为 `^[A-Za-z0-9_]{3,32}$`；密码长度由 `passwordProblem()` 按 Unicode 标量值 `[...password].length` 校验为 8–128，注册时还需两次输入一致。
- 注册模式下先调用 `POST /api/auth/register`，成功后置 `registered` 并继续调用 `auth.login()`；若自动登录失败，表单保留「账号已创建」状态，用户名锁定，提供「更换账号重新注册」以重置注册流程。最终成功后清空密码并发出 `success` 事件。

### 3.2 账户设置

`SettingsView.vue` 包含三个面板：

1. **个人账户**：展示用户名与账户角色（平台管理员/普通用户），并提供「退出当前登录」。退出失败显示错误，成功则跳转 `/login`。
2. **外观**：通过共享 `themeOptions('跟随系统')` 渲染浅色、深色、跟随系统三个选项（TDesign 单选按钮组）；选择后更新 `useAppearance`。
3. **修改密码**：字段为当前密码、新密码、确认新密码；前端先校验新密码长度与两次输入一致性，再调用 `PUT /api/auth/password`。成功后清空本地 `auth.user` 与 `expired`，显示「密码已修改，所有设备需重新登录。」并跳转 `/login`。表单提供「清空输入」和「更新密码」按钮，处理中禁用输入。

---

## 4. 请求层、状态管理与异步资源

### 4.1 `api.ts` 传输契约

[api.ts](../frontend/src/api.ts) 封装全部浏览器端 HTTP 访问：

- 导出 `ApiError`，包含 `status`、`code`、`message`、`question_id`（缺省为 `null`）。`message(error, fallback)` 对 `Error` 取 `error.message`，否则返回回退文案。
- `query(values)` 丢弃 `''`、`null`、`undefined`，保留 `0`、`false` 等假值，使用 `URLSearchParams` 编码。
- `send()` 统一设置：
  - 请求头 `Accept: application/json`；
  - 非 GET 请求附加 `X-CSRF-Protection: 1`；
  - 请求体存在时附加 `Content-Type: application/json` 并序列化；
  - `SendOptions` 仅在非空时附加 `X-Expected-Account` 与去除首尾空白后的 `X-Survey-Access-Code`；
  - `credentials: 'same-origin'`、`cache: 'no-store'`；
  - 使用 `AbortController` 设置 30 秒截止，计时器持续到响应正文读取完成后才清除；所有失败路径也清除计时器。
- 非 2xx 响应会尝试解析 `{ error: { code, message, question_id } }`，缺失字段回退到 `request_failed`、通用错误文案与 `null`。当错误码为 `unauthorized` 且路径不是 `/api/auth/me` 时派发 `session-expired`。
- `api()` 对 `204` 返回 `undefined`；成功正文 JSON 解析失败时抛出 `ApiError(0, 'invalid_response', ...)`。`fetch` 阶段的网络失败按读写语义返回不同提示：GET 为「无法连接服务…」，写请求为「尚未确认操作结果，请保留当前内容后重试。」。
- `download(path, filename)` 以 GET 拉取二进制内容，读取 Blob 失败时报网络错误；`downloadBlob()` 通过临时 `<a download>` 触发浏览器下载，并在 1 秒后释放对象 URL。
- 前端未使用单独的服务地址，所有请求均为同源相对路径。开发环境由 Vite 将 `/api` 代理到后端。

主要接口分组如下，具体业务行为分别见对应模块文档：

| 范围 | 主要路径 |
| --- | --- |
| 账户 | `/api/auth/me`、`/api/auth/login`、`/api/auth/logout`、`/api/auth/register`、`/api/auth/password` |
| 问卷与发布者 | `/api/surveys`、`/api/surveys/counts`、`/api/surveys/:id`、`/draft`、`/collection`、`/preview`、`/publish`、`/copy`、`/close`、`/resume`、`/archive`、`/published-title` |
| 公开广场与填写 | `/api/public/plaza`、`/api/public/surveys/:id/meta`、`/api/public/surveys/:id`、`/api/public/surveys/:id/responses` |
| 报表 | `/api/surveys/:id/versions`、`/statistics`、`/responses`、`/export.csv`、`/questions/:question_id/responses`、`/cross-tab`、`/cross-tab.csv` |
| 平台治理 | `/api/admin/users`、`/api/admin/surveys`、`/api/admin/audits` 及对应详情/更新接口 |

### 4.2 Pinia 状态

[stores.ts](../frontend/src/stores.ts) 定义三个组合式 store：

| Store | 状态与职责 |
| --- | --- |
| `useAuth` | 持有 `user`、`expired`、`restoreError`；提供 `restore`、`login`、`logout`。`restore()` 内部使用 `initialized` 与共享中的 `restoring` Promise 避免并发重复请求；登录成功清除过期和恢复错误；退出请求成功后才清空用户与过期标记。认证会话只保存在内存中，页面刷新依赖 `/api/auth/me` 恢复。 |
| `useAppearance` | 持有 `preference`（`light`/`dark`/`system`）与计算值 `dark`；读取/写入 `localStorage` 的 `wenxu-theme`，监听系统深色偏好变化；`setTheme()` 同步 `data-theme`、`theme-mode`、`meta[name="theme-color"]` 与本地存储，本地存储异常时仍保留内存偏好。 |
| `useNotice` | 持有单条 `text`，`show()` 设置提示并重置 4.5 秒自动清除计时器。 |

`themeOptions(systemLabel)` 统一生成浅色/深色/系统三个选项，顶栏主题菜单传入「系统」，设置页传入「跟随系统」。`passwordProblem(password, confirmation?)` 对登录、注册、改密共享密码长度与确认密码校验。

填报页的草稿与未决提交使用 `FillView` 自身的本地存储逻辑，访问口令仅驻留内存，具体规则见 [受访者填写前端](fill.md)。

### 4.3 异步资源与基础工具

- [resource.ts](../frontend/src/resource.ts) 的 `useResource(loader, sources)` 返回 `data`（`shallowRef`）、`error`、`loading`、`refresh`。创建时立即加载，`sources` 变化时重新加载；每次请求递增序号，只有最新请求可以写入数据、错误与加载状态；刷新会先清空旧数据；组件卸载时递增序号使挂起请求作废。
- `json.ts` 的 `decode`、`encode` 直接使用原生 `JSON.parse` / `JSON.stringify`；`copy` 通过 JSON 往返实现深拷贝。
- `value-contract.ts` 提供与 Rust `str::trim` 一致的 Unicode 空白判定 `isBlank()` 与修剪 `trimWhitespace()`；`numbers.ts` 提供有限双精度十进制字面量 `isNumberLiteral()` 与可补全过渡前缀 `isNumberPrefix()` 判定。
- `uuid.ts` 的 `newId()` 使用 `crypto.getRandomValues` 生成 RFC 9562 UUIDv7；`qr.ts` 提供零依赖 ISO/IEC 18004 Byte UTF-8、Version 1–12、纠错等级 M 的二维码矩阵编码与 SVG 渲染（最大 `MAX_QR_BYTES = 287` UTF-8 字节）。
- `format.ts` 负责北京时间日期时间、状态/题型/校园分类名称、答案文本、倒计时 `formatCountdown()`、`+08:00` 时间输入转换、数组守卫 `isUnknownArray()`、渠道清洗 `sanitizeChannel()` 与站内分享链接 `shareLink()` 生成。
- `survey-actions.ts` 统一问卷生命周期操作名称、确认描述、请求调用（`deleteSurvey`、`transitionSurvey`）与成功提示；`published-title.ts` 读取 `/api/surveys/:id/published-title` 并校验标题字段。
- [editor-context.ts](../frontend/src/editor-context.ts) 导出 `editorDisabledKey` 与 `editorDraftKey` 两个注入键，以及 `useEditorDraft()` 助手（缺少注入或草稿未就绪时立即抛错），供编辑器深层组件共享只读锁与完整草稿引用。
- `logic.ts` 定义 `LogicError`、`LogicTextError` 与中文错误码映射；`types.ts` 定义与后端字段对应的问卷（含 `matrix_single`）、用户、广场、填写、报表、交叉分析与规则流程 DTO 类型。
- 编辑器与填写页的领域辅助模块还包括 `documents.ts`、`editor-logic.ts`、`condition-builder.ts`、`flow-tools.ts`、`flow-graph.ts`、`logic-text-tools.ts`、`survey-templates.ts`、`answers.ts`、`flow-inputs.ts` 与 `pending-submission.ts`，详见 [发布者工作台与编纂前端](editor.md) 与 [受访者填写前端](fill.md)。

---

## 5. 共享组件

共享基础组件位于 `frontend/src/components/`，供多个视图复用：

| 组件 | 职责 |
| --- | --- |
| `Icons.vue` / `Icon.vue` | `Icons.vue` 在应用根部一次性注入内联 SVG `<symbol>` 集合；`Icon` 通过 `<use href="#i-${name}">` 渲染图标，图标默认 `aria-hidden="true"`，不依赖外部图片资源；个别界面图标按需取自 `tdesign-icons-vue-next`。 |
| `Modal.vue` | 基于原生 `<dialog>`，挂载时 `showModal()`，卸载时关闭并归还焦点；支持 `title`、`dismissible`、`wide` 与默认/页脚插槽。`dismissible` 为假时隐藏关闭按钮并阻止 Esc、遮罩点击关闭；页脚使用粘性定位。 |
| `ErrorNotice.vue` | 以 `role="alert"` 展示错误信息，可选 `retry` 按钮并发出 `retry` 事件。 |
| `LoadingState.vue` | 以 `role="status"` 展示转圈与「正在加载…」。 |
| `Pagination.vue` | 封装 TDesign `Pagination`，根据 `total`、`page`、`pageSize`（默认 20）计算并夹取页数，发出 `change` 事件；支持键盘 ←/→/Home/End，`disabled` 时禁用翻页并播报当前页。 |
| `AuthForm.vue` | 登录/注册表单，供 `AuthView` 与会话过期弹窗共用。 |
| `SearchSelect.vue` | 封装 TDesign `TSelect`（ESM 入口自带对应样式）；支持过滤搜索，注入 `editorDisabledKey` 与 `disabled` 组合锁定；当前值不在选项列表中时显示「当前引用不可用，请重新选择」的禁用选项。 |
| `SurveyTime.vue` | 编辑器与报表筛选共用的北京时间日期时间输入；`640px` 以下使用原生 `datetime-local`，宽屏使用 TDesign `TDatePicker`（`YYYY-MM-DD HH:mm`），外部值保持 `YYYY-MM-DDTHH:mm`。 |
| `SurveyRowActions.vue` | 工作台表格行与卡片的操作列：编辑/继续编辑、统计链接与「更多操作」弹出菜单（二维码、复制链接、复制问卷、关闭/恢复回收、归档问卷、删除草稿），破坏性操作以分隔线隔开并交由 `SurveyActionDialog` 确认。 |
| `SurveyTemplatePicker.vue` | 新建与模板弹窗共用的模板卡片网格，加载 `templates.css`；支持可选的“从空白开始”与 5 套预设模板。 |
| `SurveyActionDialog.vue` | 基于 `Modal` 的问卷生命周期确认框，复用 `survey-actions.ts` 的标题和描述；`busy` 时不可关闭，删除、归档、关闭使用危险按钮样式，发布、恢复使用主按钮样式。 |
| `QrShareModal.vue` | 工作台与编辑器共用的二维码和分享海报弹窗，加载 `share.css`，使用 `qr.ts`、`downloadBlob`、`format.ts` 的渠道清洗和分享链接；分布与导出细节见 [分发与报表前端](report-ui.md)。 |

编辑器、填写、报表与治理相关的业务组件（如 `QuestionEditor.vue`、`FlowEditor.vue`、`FlowFields.vue`、`SurveyFields.vue`、`QuestionStats.vue`、`CrossTabPanel.vue` 等）由对应模块文档说明。

---

## 6. 主题、样式与交互规范

### 6.1 主题与设计令牌

[styles.css](../frontend/src/styles.css) 定义浅色 `:root` 与深色 `:root[data-theme='dark'], :root[theme-mode='dark']` 两套 CSS 变量，并映射到 TDesign 的 `--td-*` 令牌。主要令牌如下：

| 类别 | 浅色 | 深色 |
| --- | --- | --- |
| 画布 / 表面 / 次级表面 | `#f5f2eb` / `#fdfcfa` / `#ede9df` | `#121210` / `#1a1917` / `#22211e` |
| 主文本 / 次文本 / 弱文本 | `#181715` / `#57534d` / `#878177` | `#f2efe9` / `#a8a298` / `#706b62` |
| 朱砂主色 | `#c84b31` | `#e4684e` |
| 松石绿 | `#1d634d` | `#46b593` |
| 靛青 | `#294c7a` | `#76a1de` |
| 琥珀 | `#945d14` | `#e2a54f` |
| 玫瑰 / 李紫 | `#9e3b33` / `#6b3a5d` | `#e07a72` / `#c88bb5` |
| DSL 墨色面板 | `#191816` | `#0d0d0c` |

其他基础样式包括：

- 字体阶梯：无衬线界面字体 `--font-sans`、中文衬线标题字体 `--font-serif`、等宽数据字体 `--font-mono`（`.mono` 同时启用 `tabular-nums`）。
- 圆角与阴影令牌 `--radius-*`、`--shadow-card`、`--shadow-float`。
- `body` 使用 32px 网格线性渐变模拟纸面纹理；`:focus-visible` 使用 `--border-focus` 描边；`::selection` 使用主色浅底。
- `index.html` 首绘脚本与 `useAppearance` 保持 `wenxu-theme`、`dataset.theme`、`theme-mode` 与 `meta[name="theme-color"]` 同步。

### 6.2 样式文件与加载方式

| 文件 | 加载位置 | 内容 |
| --- | --- | --- |
| `styles.css` | `main.ts` 全局导入 | 首行 `@import` TDesign 基础令牌，随后定义设计令牌与 TDesign 令牌映射、基础重置、字体与焦点样式、共享按钮/卡片/空态、原生对话框与提示、响应式规则、减少动效/强制颜色、基础打印排版 |
| `application.css` | `main.ts` 全局导入 | 表单控件、提示条、面板、搜索框、登录注册页、设置页、广场、公开填写舞台、报表与交叉分析、治理表格等业务布局；同时包含报表 A4 打印专用规则 |
| `editor.css` | 仅由 `EditorView.vue` 显式导入 | 编辑器顶栏与工作区、回收设置、口令控件、DAG 画布、DSL 控制台与试填预览专属样式 |
| `templates.css` | 由 `SurveyTemplatePicker.vue` 导入 | 模板卡片网格、分类标签与图标底色（工作台与编辑器模板弹窗共用） |
| `share.css` | 由 `QrShareModal.vue` 导入 | 二维码与分享海报弹窗布局 |
| `matrix.css` | 由 `SurveyFields.vue` 导入 | 矩阵单选/量表题样式；宽屏为表格式，窄屏（`<=680px` 或编辑器手机预览）切换为逐行折叠卡片 |

TDesign 组件由正式的 ESM 入口（`tdesign-vue-next/es/<name>/index.mjs`）按需自带对应 CSS，无需在组件内再显式导入样式；`AuthForm` 仅在会话过期弹窗中按需加载。

### 6.3 响应式、无障碍与打印

- 外壳断点为 `1120px` 与 `760px`：`1120px` 以下隐藏桌面横向导航并启用移动导航菜单，`760px` 以下收紧顶栏、隐藏账户名与主题文字标签；工作台首页在 `760px` 将四指标改为两列，列表在 `1080px` 以下固定使用卡片（卡片网格两列，`700px` 以下单列），`540px` 以下将表单输入字号提升至 `16px`。
- 其他模块使用 `1190px`、`1100px`、`900px`、`820px`、`720px`、`680px`、`640px`、`480px` 等断点适配编辑器、登录页、矩阵题、时间控件、分享弹窗与报表布局。
- 无障碍相关实现包括：跳转到主内容的 `.skip-link`、`.sr-only` 文本、`role="alert"` / `role="status"`、`aria-label` / `aria-pressed` / `aria-expanded`、原生 `<dialog>` 焦点管理、键盘焦点样式。`@media (prefers-reduced-motion: reduce)` 禁用过渡和动画；`@media (forced-colors: active)` 为选中项和按钮补充可见轮廓。
- 打印样式在 `styles.css` 中定义 `@page { size: A4 portrait; margin: 15mm 14mm; }`，强制使用浅色纸面色盘，隐藏顶栏、移动导航、跳转链接、提示、工具栏等界面元素；`application.css` 进一步隐藏报表筛选和投屏控件，显示 `.print-masthead` 打印刊头，并对统计卡片、表格行、标题设置避免跨页截断的规则。报表打印细节见 [分发与报表前端](report-ui.md)。
- 按钮体系以 TDesign `TButton` 为主，并保留 `.button`、`.button-primary`、`.text-button`、`.ghost-danger` 等共享类；破坏性操作使用危险主题或 `.ghost-danger` 弱文本色，主按钮使用朱砂填色。模态框页脚与编辑器顶栏使用粘性定位，便于操作入口持续可见。

---

## 7. 前端工程与测试

### 7.1 工具链与配置

`frontend/package.json` 声明：

- 运行环境：`node: ^22.18.0 || >=24.12.0`，包管理器 `pnpm@12.9.1`。
- 核心依赖：`vue` 3.5.47、`vue-router` 4.6.5、`pinia` 3.0.4、`tdesign-vue-next` 1.22.0（正式组件库）与 `tdesign-icons-vue-next` 0.4.12、CodeMirror 6 系列（用于 `DslCodeEditor.vue`）。
- 开发依赖：`vite` 8.4.2、`@vitejs/plugin-vue` 6.1.1、`typescript` 5.9.3、`vue-tsc` 3.4.1、`prettier` 3.10.2。

`tsconfig.json` 开启 `strict`、`noUncheckedIndexedAccess`、`noUnusedLocals`、`noUnusedParameters`、`verbatimModuleSyntax`、`isolatedModules`、`allowImportingTsExtensions` 与 `noEmit`，模块解析为 `Bundler`，目标 `ES2022`，检查范围为 `src/**/*.ts`、`src/**/*.vue` 与 `vite.config.ts`。Prettier 配置为不使用分号、单引号、`printWidth: 100`、`htmlWhitespaceSensitivity: "ignore"`。

`vite.config.ts` 配置：

- 开发服务器与预览服务器固定监听 `localhost:5173`，开启 `strictPort`。
- `/api` 代理到 `API_PROXY_TARGET`，缺省为 `http://127.0.0.1:3000`，`changeOrigin: false`，保留浏览器 `Origin`。
- `frontend/.env.example` 声明 `API_PROXY_TARGET`，仅供 Vite 开发/预览服务器读取。
- 构建目标为 `es2022`。

### 7.2 脚本

| 脚本 | 命令 | 作用 |
| --- | --- | --- |
| `dev` | `vite` | 启动开发服务器 |
| `typecheck` | `vue-tsc --noEmit` | 类型检查 |
| `build` | `vue-tsc --noEmit && vite build` | 类型检查并构建生产资源 |
| `preview` | `vite preview` | 预览构建产物 |
| `test:regression` | `node --test` | 使用 Node 内置测试运行器执行回归测试 |
| `format` | `prettier --write ...` | 格式化指定源码、脚本与配置文件 |
| `format:check` | `prettier --check ...` | 检查格式 |
| `wasm:build` | `wasm-pack build ../logic-wasm --target bundler --release --no-opt && node scripts/copy-wasm.mjs` | 重建 WASM 并同步前端产物 |

`scripts/copy-wasm.mjs` 从 `logic-wasm/pkg` 复制 `logic_wasm.js`、`logic_wasm_bg.js`、`logic_wasm_bg.wasm`、`logic_wasm.d.ts`、`logic_wasm_bg.wasm.d.ts` 到 `src/wasm/pkg/`，并对 `logic_wasm_bg.js` 做兼容性与类型注释改写后经 Prettier 格式化。WASM 包装层与重建契约见 [WASM 引擎边界](wasm.md)。

### 7.3 测试结构

回归测试位于 `frontend/tests/`，由 `node --test` 执行，均为 `.mjs` 文件，直接导入 `src/*.ts` 并使用 Node 原生 TypeScript 类型擦除，不启动 Vite 构建，也不挂载 Vue 单文件组件。

| 目录 | 文件 | 覆盖内容 |
| --- | --- | --- |
| `tests/unit/` | 21 个模块 | `api`、`resource`、`stores`、`router`、`json`、`wasm-envelope`、`value-contract`、`numbers`、`format`、`logic-errors`、`answers`、`documents`、`condition-builder`、`editor-logic`、`flow-graph`、`flow-tools`、`logic-text-tools`、`survey-templates`、`pending-submission`、`uuid`、`qr` |
| `tests/integration/` | 2 个模块 | `editor-workflow` 覆盖模板、拓扑插入、矩阵与规则复制、文本往返后实际填写的编纂闭环；`flow-inputs` 覆盖界面原文与引擎原生值、过渡数字输入及未决提交边界 |
| `tests/contract/` | 3 个模块 | `flows`、`texts`、`input-contracts`，与 Rust 共读 `fixtures/survey-logic/` 中的同名夹具，校验流程、文本 DSL 与输入契约 |
| `tests/helpers/` | 3 个模块 | `browser.mjs` 安装/恢复浏览器环境桩；`fixtures.mjs` 缓存并展开共享夹具；`documents.mjs` 提供固定 UUID 的问卷与题目构造器 |

前端基础设施测试的重点包括：

- `api.test.mjs`：请求头、CSRF 标记、预期账号与访问口令头、204、错误信封、401 会话事件、网络错误文案、30 秒截止、无效 JSON 与下载链路。
- `stores.test.mjs`：认证恢复的并发复用与重试、登录/退出状态迁移、外观偏好读取/降级/同步、提示计时器重置。
- `resource.test.mjs`：自动加载、刷新清空旧值、最新请求生效、过期响应/错误忽略与卸载作废。
- `router.test.mjs`：`safeReturn` 开放重定向防护、路由表懒加载/唯一名称/权限元数据、守卫跳转、管理员拦截与标题更新。由于 Node 无法加载 `.vue` 文件，该测试用空组件替换视图，只验证路由元数据和守卫行为。
- `wasm-envelope.test.mjs`：WASM 包装层成功/错误信封还原与 `FlowSession` 失败注入。

`browser.mjs` 的 `installBrowserEnv(t, options)` 按需提供 `window`、`document`、`localStorage`、`matchMedia`、`location`、`history`、`fetch`、定时器与对象 URL 桩，支持 `timers: 'manual'`、`storageThrows`、`systemDark`、`pathname` 等选项，并通过 `t.after(restore)` 或显式 `restore()` 清理全局状态。测试中不使用 Vitest、Vue Test Utils、Playwright 或其他浏览器自动化依赖。