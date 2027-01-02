# 受访者填写前端

公开填写入口是 `/s/:id`。该路由命名为 `fill`，带有 `standalone: true`。在 [frontend/src/router.ts:76-82](../frontend/src/router.ts#L76-L82) 中，该路由被声明为懒加载 `FillView.vue`；在 `App.vue` 中，`standalone` 路由使用公共顶栏外壳，不显示工作台顶栏导航与账户操作。页面从免登录的问卷说明开始，依次经过定时开放、登录限次和访问口令三种门禁，再显示题面或直接给出终态。填写会话、题面渲染、本地草稿和未决提交分别由 `FlowFields.vue`、`SurveyFields.vue`、`flow-inputs.ts`、`answers.ts`、`pending-submission.ts` 协作完成。

## 文件构成

| 文件 | 职责 |
| --- | --- |
| [frontend/src/views/FillView.vue](../frontend/src/views/FillView.vue) | 填写页控制器：元信息加载、开放倒计时、登录/口令门禁、草稿与耗时、未决提交冻结与重试、回执展示、离开保护 |
| [frontend/src/components/FlowFields.vue](../frontend/src/components/FlowFields.vue) | 填写与预览共用的题面会话容器：持有 `FlowInputs`，负责分步导航、核对页、错误展示、提交与重置入口 |
| [frontend/src/components/SurveyFields.vue](../frontend/src/components/SurveyFields.vue) | 题型渲染组件：选择题、文本题、数字题、评分题、矩阵单选题，含逐题清除与错误文案 |
| [frontend/src/flow-inputs.ts](../frontend/src/flow-inputs.ts) | `FlowInputs` 适配器：把界面输入转换成引擎接受的事件，维护界面镜像、未结算前缀与回放助手 |
| [frontend/src/answers.ts](../frontend/src/answers.ts) | `InputValue`/`Inputs` 类型、矩阵与数组克隆、作答判定、`Submission` 形状校验 |
| [frontend/src/pending-submission.ts](../frontend/src/pending-submission.ts) | 草稿与未决提交的存储键、账号作用域、填答耗时裁剪与校验、`FrozenPending` 冻结 |
| [frontend/src/numbers.ts](../frontend/src/numbers.ts) | 数字字面量与过渡前缀的十进制文法判定 |
| [frontend/src/format.ts](../frontend/src/format.ts) | 渠道清洗 `sanitizeChannel`、分享链接 `shareLink`、北京时间格式化、答案文本格式化 |
| [frontend/src/components/DraftPreview.vue](../frontend/src/components/DraftPreview.vue) | 编辑器试填预览，复用 `FlowFields`，不向服务端提交 |
| [frontend/src/application.css](../frontend/src/application.css) | 填写页、固定底栏、倒计时、回执与窄屏布局 |
| [frontend/src/matrix.css](../frontend/src/matrix.css) | 矩阵题桌面表格与移动卡片双布局 |

## 页面入口与加载流程

`FillView.vue` 通过 `route.params.id` 获取问卷标识，通过 `sanitizeChannel(route.query.ch)` 从查询参数提取并清洗渠道标识，保存为 `initialChannel`。渠道值在首次冻结提交时写入载荷；如果值为空，则不写入 `channel` 字段。[frontend/src/format.ts:97-106](../frontend/src/format.ts#L97-L106) 定义了清洗规则：去除首尾空白，拒绝保留标记 `__direct__`、孤立代理项与控制字符，长度上限为 32 个 Unicode 标量值。

页面包含以下页面级状态（[frontend/src/views/FillView.vue:48-82](../frontend/src/views/FillView.vue#L48-L82)）：

- `meta`：免登录的问卷元信息；`survey`：完整题面；`receipt`：提交回执。
- 门禁与结果状态：`loading`、`busy`、`loginNeeded`、`loginPanel`、`accessCodeRequired`、`accessCodePanel`、`accessCodeModal`、`uncertain`、`versionChanged`、`accountMismatch`、`pendingNeedsLogin`、`quotaReached`。
- 进度状态：`flowDraft`（待回放事件）、`replayed`（回放结果）、`flowAnswered`（已答题数）、`pending`（内存中的冻结提交）、`loadedScope`（题面载入时冻结的作用域与版本）。
- `clockOffsetMs`/`nowMs` 用于按服务器时间校准倒计时；`accessCode` 与 `accessCodeInput` 仅在组件内存中保存，不写入本地存储。

`onMounted` 调用 `load()`，同时注册 `beforeunload` 与 `document.visibilitychange` 监听；`onBeforeUnmount` 递增请求序号以丢弃尚未返回的响应，清理定时器并停止计时。[frontend/src/views/FillView.vue:777-793](../frontend/src/views/FillView.vue#L777-L793)

### 元信息与门禁顺序

`load()` 先写入当前草稿，重置页面状态与请求序号，再请求 `GET /api/public/surveys/:id/meta`。[frontend/src/views/FillView.vue:371-432](../frontend/src/views/FillView.vue#L371-L432)

- `/meta` 成功：保存元信息、口令要求与 `server_now` 相对本机时钟的偏移；若剩余开放时间为正则启动 1 秒倒计时并显示倒计时阶段；否则进入 `proceedAfterOpen()`。
- `/meta` 失败：记录错误码与文案；若为 `quota_reached`，将 `quotaReached` 置为真并调用 `restoreRecoveredPending()` 从本地恢复可重试的未决提交。没有 `meta` 与 `survey` 时，若错误码为 `quota_reached` 或 `not_yet_open`，模板展示终态面板（`terminalStatus`，[frontend/src/views/FillView.vue:179-198](../frontend/src/views/FillView.vue#L179-L198)）；`not_yet_open` 终态提供「立即刷新状态」。

`proceedAfterOpen()` 的判定顺序为登录、口令、加载题面（[frontend/src/views/FillView.vue:364-370](../frontend/src/views/FillView.vue#L364-L370)）：

1. `mode === 'login_once'` 且当前未登录：切换 `loginPanel`，在页面内展示 `AuthForm` 与注册链接。
2. `requires_access_code` 或已有 `accessCodeRequired` 且尚未持有口令：停留在口令门禁面板。
3. 其余情况调用 `loadSurvey()`。

### 定时开放倒计时

`openAtMs` 解析 `meta.open_at`，`remainingOpenMs` 使用 `nowMs + clockOffsetMs` 计算；`notYetOpen` 仅在已有 `meta`、尚未取得 `survey` 且剩余时间大于 0 时为真。[frontend/src/views/FillView.vue:136-153](../frontend/src/views/FillView.vue#L136-L153)

`startCountdown()` 每秒更新 `nowMs`，归零时停止定时器并调用 `proceedAfterOpen()`；`stopCountdown()` 在重新加载、离开页面等路径清理定时器。倒计时文案由 `countdown` 计算，支持天数与 `HH:MM:SS`，倒计时面板在 `role="timer"` 元素中展示天数、时、分、秒。

### 登录限次

`scopeFor(mode, accountId)` 决定本地数据作用域：匿名问卷固定为 `anonymous`；登录限次绑定当前账号，缺少账号时返回 `null`，不会降级到匿名作用域。[frontend/src/pending-submission.ts:38-41](../frontend/src/pending-submission.ts#L38-L41)

`loadSurvey()` 在发起题面请求前读取 `auth.user?.id` 作为账号快照；响应返回后计算 `scope`，若为 `null` 则置 `loginNeeded` 并保留空题面。成功后记录 `loadedScope = { scope, versionId }`，后续草稿、冻结载荷和清理均以此作用域为准。

`loginSuccess()` 的处理如下（[frontend/src/views/FillView.vue:592-616](../frontend/src/views/FillView.vue#L592-L616)）：

- 若已存在未决提交且其 `scope` 与当前登录账号不匹配，调用 `rejectAccount()` 进入账号不一致状态，不发送原载荷。
- 若尚无题面：在已恢复满额未决提交时只做前置核对；`pendingNeedsLogin` 时拒绝当前账号；否则重新进入门禁流程。
- 若已有题面且载入账号与当前账号不一致：先写入旧草稿，再重新加载题面，避免沿用上一账号的草稿。

账号不一致时，`accountMismatch` 为真，题面表单仍保持挂载，但通过 `v-show="!accountMismatch"` 隐藏并禁用输入；`loginNeeded` 弹出不可关闭的重新登录弹窗，文案说明原回答与提交标识保留、不会转移给当前账号。`requestPendingLogin()` 用于在终态面板手动触发同一登录弹窗。

### 访问口令

口令门禁的检查流程由 `accessCodePanel`、口令表单和重新验证弹窗组成：

- 面板输入框限制 16 字符，`unlockWithAccessCode()` 校验非空且匹配 `/^[A-Za-z0-9]{4,16}$/`，然后保存到内存 `accessCode` 并重新加载题面（`silentLoading: true`），或从重新验证弹窗直接重试原提交。[frontend/src/views/FillView.vue:442-461](../frontend/src/views/FillView.vue#L442-L461)
- `loadSurvey()` 通过 `api()` 的 `SendOptions.accessCode` 发送 `X-Survey-Access-Code` 请求头；遇到 401 转登录、`invalid_access_code` 或 403 清除口令并置 `accessCodeRequired`、429/`rate_limited` 展示频率提示。[frontend/src/views/FillView.vue:462-549](../frontend/src/views/FillView.vue#L462-L549)
- 提交前若访问口令失效，页面把 `frozen.accessCode` 设为 undefined，保留原 `payload` 与幂等键，并弹出 `accessCodeModal` 要求重新输入；`cancelAccessCodeRevalidation()` 关闭弹窗且保留题面错误信息；`releasePendingForEditing()` 在非不确定、非提交中的情况下丢弃尚未入库的冻结载荷。

`api()` 对所有非 GET 请求附加 `X-CSRF-Protection: 1`，非空口令附加 `X-Survey-Access-Code`，并向公开填写提交附加可选 `X-Expected-Account`；请求超时与失败被包装为 `ApiError`。[frontend/src/api.ts:32-112](../frontend/src/api.ts#L32-L112)

### 满额与版本变化

- `/meta` 或题面接口返回 `quota_reached`：题干面板转入满额终态；如果本地存在匿名或当前匹配账号的未决提交，则恢复为 `pending`，显示「重试原提交」与「放弃恢复」，不会自动发起提交。
- 题面加载后 `remaining_responses` 存在且 `max_responses > 0` 时，页面展示剩余名额；当剩余数不超过 10 或占比不超过 20% 时，显示紧俏提示。
- 提交返回 `version_changed`：`versionChanged` 置为真，题面表单禁用并隐藏底部提交栏；页面展示提示和在新窗口打开最新题面的链接（`shareLink(id, initialChannel)`），底部提供「加载最新题面重填」按钮。

## 题面会话容器 FlowFields

`FlowFields.vue` 被填写页与 `DraftPreview.vue` 共用。输入属性包括 `document`、`disabled`、`submitDisabled`、`preview`、`errors`、`hideFooter`、`restore`；事件包括 `submit(answers)`、`change(count)`、`reset`、`replayed(applied, total)`（[frontend/src/components/FlowFields.vue:15-34](../frontend/src/components/FlowFields.vue#L15-L34)）；通过 `defineExpose` 暴露 `submissionAnswers`、`focusQuestion`、`reset`、`events` 与只读 `snapshot`（[frontend/src/components/FlowFields.vue:266-275](../frontend/src/components/FlowFields.vue#L266-L275)）。

内部状态包括 `FlowInputs` 会话、规则问卷已应用事件 `recorded`、当前快照、界面镜像 `values`、未结算题集合 `unsettled`、`touched`、`attempted`、会话错误和根节点引用。`plain` 计算属性以 `!props.document.logic` 区分普通问卷与配置了规则流程的问卷。

### 会话构建与回放

`buildSession(restore)` 每次创建新的 `FlowInputs(props.document)`，再调用 `replayEvents(session, restore, plain)` 回放暂存事件；构造失败时把错误文案写入 `error`。只有当传入的 `restore` 长度大于 0 时才触发 `replayed(applied, restore.length)`；随后触发 `change(answeredCount)`。[frontend/src/components/FlowFields.vue:54-74](../frontend/src/components/FlowFields.vue#L54-L74)

`watch` 同时监听 `document`、`document.logic`、`document.questions` 与 `restore`，并设置 `immediate: true`；草稿恢复、题面替换或试填文档变化都会重建会话。[frontend/src/components/FlowFields.vue:119-128](../frontend/src/components/FlowFields.vue#L119-L128)

`reset()` 在 `props.disabled` 时直接返回，否则以空事件重建会话并 emit `reset`。`confirmReset()` 在非预览模式下，若已有答案或历史步数大于 1，会弹出浏览器确认框，再调用 `reset()`。

`events()` 导出当前进度供页面暂存：

- 普通问卷只遍历文档题目，为每道已答题目生成一条 `change` 事件，值为克隆后的最新输入，不保留按键历史。
- 规则问卷返回 `recorded` 的副本，其中 `change` 事件的 `value` 同样克隆。
[frontend/src/components/FlowFields.vue:88-114](../frontend/src/components/FlowFields.vue#L88-L114)

### 当前页题目与错误

`pageDocument` 决定当前渲染的题目集合：[frontend/src/components/FlowFields.vue:129-148](../frontend/src/components/FlowFields.vue#L129-L148)

- 流程问卷查找 `snapshot.current_node` 对应的节点；若节点为 `page`，使用该节点的 `question_ids`，否则退回全部题目。
- 再按 `snapshot.visible` 过滤，并用 `snapshot.required` 覆盖每题的 `required` 状态。
- `numbers` 按整份文档的题目顺序编号，跨分页保持题号一致。

`fieldErrors` 合并服务端错误与会话校验错误（[frontend/src/components/FlowFields.vue:150-168](../frontend/src/components/FlowFields.vue#L150-L168)）：

- 处于 `unsettled` 的数字过渡前缀题目不展示错误。
- `props.errors[q.id]` 优先作为服务端字段错误。
- 未触发 `attempted` 且未被 `touched` 的题目不展示错误。
- 其余题目优先使用 `snapshot.error_messages[q.id]`，否则用 `LogicError(code, '$.answers', q.id).message` 生成文案。

`focus(id)` 在 `nextTick` 后聚焦指定题目的 `answer-${id}` 元素；未指定时聚焦第一道带错误题目，仍无则聚焦根容器。

### 输入、导航与核对

- `change(id, value)`：调用 `inputs.change`，规则问卷同时追加到 `recorded`，把题目加入 `touched`，清空会话错误，刷新状态并 emit `change`。异常转换为错误提示。[frontend/src/components/FlowFields.vue:176-193](../frontend/src/components/FlowFields.vue#L176-L193)
- `commit(id)`：调用 `inputs.commit(id)` 结算数字过渡前缀。
- `navigate(direction)`：调用 `inputs.next()` 或 `inputs.previous()`；前进时在分步问卷中标记 `attempted`，成功后记录导航事件并清除错误；失败则捕获错误并聚焦首个问题题。[frontend/src/components/FlowFields.vue:203-217](../frontend/src/components/FlowFields.vue#L203-L217)
- 规则问卷在 `snapshot.outcome` 为空时显示「下一步」；当 `history.length > 1` 时，左侧显示「上一步」。没有配置规则流程的问卷不显示「上一步」，只显示固定栏的进度提示、清空重填与提交按钮。
- 当规则问卷抵达 `outcome`（`complete` 或 `screen_out`）后，显示核对或结束页：标题区分「填写完成，请确认提交」与「本次填写已结束」，展示 `rendered_end_message`；`complete` 时列出可见题目及 `answerText()` 格式化后的答案，每道题带「修改」按钮调用 `focusQuestion()` 回到对应题目。`screen_out` 展示筛选结束说明。

`submissionAnswers()` 是 `FlowFields` 交付答案的唯一出口（[frontend/src/components/FlowFields.vue:218-250](../frontend/src/components/FlowFields.vue#L218-L250)）：

- 会话不可用、`disabled` 或 `submitDisabled` 时返回 `undefined`。
- 尚未抵达终点：规则问卷调用 `navigate('next')` 并返回 `undefined`，等待用户核对；普通问卷临时调用 `inputs.next()` 做必填与格式校验，失败则保留错误并聚焦，成功后调用 `inputs.submissionAnswers()`，最后通过 `inputs.previous()` 回到可编辑态。
- 抵达终点后，从会话快照导出按题目字典序排列的 `Answer[]`；导出失败时写入会话错误并返回 `undefined`。
- `confirm()` 在 `submissionAnswers()` 有值时 emit `submit`。

固定底栏 `fill-footer` 在 `hideFooter` 为假时渲染（[frontend/src/components/FlowFields.vue:346-410](../frontend/src/components/FlowFields.vue#L346-L410)）：

- 左侧：规则问卷的「上一步」、`preview ? '重新预览' : '清空重填'`，以及普通问卷的已答/总题数提示。
- 右侧：普通问卷显示「提交答卷」（预览态为「检查填写结果」），规则问卷未到终点时显示「下一步」，抵达终点后显示「确认提交答卷 / 确认提交（筛选结束）/ 确认预览结果」。

`DraftPreview.vue` 使用 `preview` 属性与 `@submit` 本地反馈「试填校验通过，未提交答卷。」；它从 `FlowFields.snapshot` 读取快照，驱动右侧路径追踪图，并可切换桌面与 375px 手机预览。

## 题面渲染 SurveyFields

`SurveyFields.vue` 接收 `v-model` 的 `Inputs` 镜像，以及 `document`、`errors`、`disabled`、`numbers`、`renderedTitles`、`renderedDescriptions` 属性；emit `change(id, value)` 与 `commit(id)`。[frontend/src/components/SurveyFields.vue:10-27](../frontend/src/components/SurveyFields.vue#L10-L27)

答案输入保留原生问卷控件（`radio`、`checkbox`、`input`、`textarea` 与矩阵结构）；题卡上的清除等通用动作使用 TDesign 按钮。

渲染规则：

- 标题与说明优先取 `renderedTitles[id]`、`renderedDescriptions[id]`，回退到题目原始 `title`/`description`；空说明不渲染。
- 所有文本均通过 Vue 模板插值 `{{ }}` 展示，没有 `v-html` 绑定。
- 每题渲染为 `section#answer-${id}`，带 `tabindex="-1"` 与 `panel-error` 类；`fieldset` 统一应用 `disabled`；`legend` 显示序号、标题、必填/选填标记；`aria-describedby` 组合说明与错误元素的 id。
- `change(question, value)` 以新对象替换镜像中的该题值，再 emit `change`。
- `update()` 从 `input`/`textarea` 的 `currentTarget.value` 读取文本。
- 所有非必填且已作答的题目（含 `matrix_single`）在题卡底部统一提供「清除此题回答」，点击后以 `null` 更新该题；非必填矩阵题另有逐行「清除」按钮（[frontend/src/components/SurveyFields.vue:295-302](../frontend/src/components/SurveyFields.vue#L295-L302)）。
- 错误文案显示在 `p#error-${id}`，带 `role="alert"`。

各题型的具体呈现形式如下（[frontend/src/components/SurveyFields.vue:106-294](../frontend/src/components/SurveyFields.vue#L106-L294)）：

| 题型 | 输入形态 | 细节 |
| --- | --- | --- |
| `single_choice` | 单选 `radio` | 每题同名分组；选项文案为空时显示「未填写选项」 |
| `multiple_choice` | 复选 `checkbox` | 提示允许选择数量的区间；切换时基于当前数组增删选项 |
| `text` / `textarea` | 单行 `input` / 多行 `textarea` | 实时显示字符计数 `[...value].length / max_length` |
| `number` | `type="text"` 且 `inputmode="decimal"` | 输入时只 emit `change`，失焦时 emit `commit` 结算；底部提示是否仅限整数以及最小/最大值 |
| `rating` | 分差在 0 到 10 之间（`max >= min && max - min <= 10`）时渲染等距数字按钮，否则渲染 `type="number"` 输入 | 按钮为隐藏的 `radio` 配可点击的方块标签；显示 `min_label`/`max_label` 或默认分值文案 |
| `matrix_single` | 桌面表格 + 移动卡片两套结构同挂载，由 CSS 切换 | 显示已答行数；必填时每行均需选择，选填时可逐行清除；行选择为单选 `radio` |

矩阵题的非必填子行带有「清除」按钮，调用 `clearMatrixRow()` 删除对应行；当对象为空时整体置为 `null`。桌面表格的 `radio` 分组名为 `${question.id}-${row.id}-table`，移动卡片的 `radio` 分组名为 `${question.id}-${row.id}-card`。

## 答案模型与流程输入适配

### answers.ts

`frontend/src/answers.ts` 定义：

- `InputValue = string | string[] | number | MatrixAnswer | null` 与 `Inputs = Record<string, InputValue>`；`MatrixAnswer` 为 `Record<string, string>`。
- `isMatrixAnswer()` 校验原型为 `Object.prototype` 或 `null`，并且每个值都为字符串。
- `cloneAnswerValue()` 浅拷贝数组与矩阵对象，其它原始值直接返回。
- `isAnswered()`：`null`、空白字符串、空数组、空矩阵或仅含空白值的矩阵都视为未作答；数字（包括 0）视为已作答。
- `isSubmission()`：校验 `version_id`、`idempotency_key` 为非空类型的字符串，且 `answers` 数组中每一项均含字符串 `question_id` 和合法 `AnswerValue`。

### FlowInputs

`FlowInputs` 封装 WASM `FlowSession`，是界面与流程引擎之间的适配层（[frontend/src/flow-inputs.ts:10-118](../frontend/src/flow-inputs.ts#L10-L118)）：

- 构造时用 `SurveyDocument` 创建会话并缓存首份只读快照。
- `snapshot()` 返回缓存的只读快照；`values()` 返回界面镜像的深拷贝；`unsettled()` 返回未结算题目集合的副本。
- `change(questionId, value)` 应用非结算输入；`commit(questionId)` 将字符串输入按已结算方式重新送入引擎。
- `next()` 会先刷新所有未结算前缀，再分发 `next`；`previous()` 直接分发 `previous`。
- `submissionAnswers()` 要求快照已带 `outcome`，否则抛出 `invalid_event`；随后按答案 `question_id` 字典序导出并克隆数组与矩阵值。

数值输入处理位于 `#apply()` 与 `#dispatch()`：

- 数字题与评分题的字符串值先经 `trimWhitespace()` 修剪。
- 未结算时，如果文本满足 `isNumberPrefix()`（例如 `-`、`12.`、`1e-`），只写入界面镜像、加入 `unsettled`，不送引擎；非当前页或不可编辑题目会抛出 `invalid_event`。
- 结算或完整数值时：空串转为 `null`；满足 `isNumberLiteral()` 的文本转为 `Number`；其它原文直接作为错误类型交给引擎，不先转成缺失值或舍入。
- `#editable()` 判断题目是否可见、未到终点，并且属于流程的当前 `page` 节点；没有流程节点时视为全部可见。
- 分发事件后，根据快照的 `cleared` 清理镜像中已被分支清除的题目。

数字文法由 [frontend/src/numbers.ts](../frontend/src/numbers.ts) 提供：`NUMBER_LITERAL` 只接受有限双精度的十进制写法，`NUMBER_PREFIX` 覆盖仍可补全为合法数字的前缀；空串、`.5`、`01` 等不会被视为过渡前缀。

### 回放助手 replayEvents

`replayEvents(form, stored, plain)` 处理来自本地存储的不可信事件数组：[frontend/src/flow-inputs.ts:120-183](../frontend/src/flow-inputs.ts#L120-L183)

- 仅接受合法形状的事件：`change` 需有字符串 `question_id` 与合法 `value`；`value` 收窄为 `null`、字符串、有限数字、字符串数组或矩阵对象。
- 普通问卷拒绝 `next`/`previous`，只接受 `change`。
- 事件按顺序应用；遇到形状无效、会话拒绝或领域错误时立即停止，保留已成功前缀。
- 返回 `applied`（成功前缀长度）、`total`（原始事件数）与收窄后的 `events`；领域校验错误（如超长文本、非法数字）仍算成功回放。

### 未决提交载荷边界

`frontend/src/pending-submission.ts` 维护本地键与载荷校验：[frontend/src/pending-submission.ts](../frontend/src/pending-submission.ts)

- 存储前缀为 `wenxu:fill-draft:`。
- 匿名草稿键：`wenxu:fill-draft:<surveyId>:<versionId>`；登录限次草稿：`wenxu:fill-draft:<surveyId>:<versionId>:<accountId>`。
- 未决提交键：`wenxu:fill-draft:<surveyId>:pending:<scope>`；`pendingScopeFromKey()` 仅解析同一问卷的 pending 键。
- `isRestorablePendingScope()` 只允许匿名作用域或当前登录账号的匹配作用域。
- `MAX_DURATION_MS = 604_800_000`（7 天）；`clampDurationMs()` 把非有限值或非正值归零并向上限裁剪；`parseStoredDurationMs()` 对损坏值归零；`isValidDurationMs()` 要求整数且位于 `0..=604_800_000`。
- `freezePending(value, scope)` 校验完整 `Submission`，额外校验 `channel` 经 `sanitizeChannel()` 后不变、`duration_ms` 合法；重新构造载荷以剥离本地存储中的额外字段（如口令），并把作用域作为独立字段包装为 `FrozenPending`。

## 填写页的草稿、耗时与未决提交

### 草稿读写与恢复

`FillView.vue` 在 `loadedScope` 存在时计算 `draftKey`；键按问卷 ID、版本 ID 与作用域隔离。[frontend/src/views/FillView.vue:133-135](../frontend/src/views/FillView.vue#L133-L135)

- `readStored`/`writeStored`/`removeStored` 对 `localStorage` 访问做异常捕获；存储不可用或内容损坏按无数据处理。
- `writeDraft()`：无草稿键或已有回执时跳过；从 `FlowFields.events()` 获取事件。如果事件为空，只有在不存在“回放未全部成功”的情况下才清除草稿；否则保留原暂存，等待用户明确清空。事件非空时保存 `{ events, duration_ms: currentDurationMs() }`。输入变化后 `flowChanged()` 以 400ms 防抖触发写入，并在变更时清空服务端错误、释放尚未入库的冻结提交。
- `readDraft()` 要求对象包含数组型 `events`，并按 `parseStoredDurationMs()` 解析耗时。
- `applyStoredDraft()` 在题面加载后读取草稿，把事件交给 `FlowFields` 的 `restore` 属性，并返回草稿中的耗时用于续接计时；父组件不预先断言恢复成功。
- `replayedDraft(applied, total)` 保存回放结果；`replayNotice` 生成三种中文提示：全部恢复、部分恢复（前 `applied` 项，共 `total` 项）、完全不兼容。若存在回放事件但成功数为 0，则把耗时重新归零开始计算。

### 页面活跃作答耗时

耗时的记录方式如下（[frontend/src/views/FillView.vue:88-126](../frontend/src/views/FillView.vue#L88-L126)）：

- 使用高精度 `performance.now()`，不可用时退回 `Date.now()`。
- 由 `accumulatedDurationMs` 保存已累计片段，`activeStartAt` 保存当前可见片段起点；`currentDurationMs()` 返回累计值加当前片段并经 `clampDurationMs()` 裁剪。
- 页面已隐藏时启动计时会保持暂停；`visibilitychange` 隐藏时暂停并写入草稿，重新可见时恢复。
- 题面加载后以草稿耗时启动；提交成功、卸载页面或「清空重填」时归零；重新回放失败时归零。
- 首次冻结提交时把当前耗时写入 `payload.duration_ms`。

### 未决提交的冻结与重试

提交逻辑位于 `submit()`（[frontend/src/views/FillView.vue:621-757](../frontend/src/views/FillView.vue#L621-L757)）：

1. 若正在提交、已有回执或 `versionChanged`，直接返回。
2. 题面已加载时：
   - 登录限次且未登录时设置 `loginNeeded`，不冻结为匿名作用域。
   - 校验 `loadedScope.scope` 等于当前账号作用域，且已有冻结提交的作用域也与之相同；不满足则 `rejectAccount()`。
   - 尚无冻结提交时调用 `flowFields.submissionAnswers()`；成功生成 `FrozenPending`：`scope` 为载入作用域，`accessCode` 为内存口令，`payload` 含 `version_id`、由 `newId()` 生成的 `idempotency_key`、克隆后的 `answers`、非空时的 `channel` 与 `duration_ms`。
3. 仅有满额恢复的未决提交、没有题面时：只接受匿名或当前匹配账号的冻结提交，否则要求登录或提示账号不一致。
4. 请求前先 `writePending(frozen)`，把载荷写入本地存储键；随后 `POST /api/public/surveys/:id/responses`，匿名作用域不传 `expectedAccount`，非匿名作用域通过 `X-Expected-Account` 传递冻结作用域，同时附带冻结口令或当前内存口令。请求返回的 `status` 必须为 `submitted`，否则按 `invalid_response` 错误处理。

提交错误的处理：

- `idempotency_conflict`：提示该提交标识已记录另一份回答，不重复计入；该错误不进入不确定锁定，并清除本地未决记录。
- `account_changed`：调用 `rejectAccount()`，保留原未决提交并进入锁定。
- `invalid_access_code`：清除内存口令与 `frozen.accessCode`，保留冻结载荷与幂等键，弹出重新验证弹窗；该错误不把表单置为不确定状态。
- 401 设置 `loginNeeded`；`version_changed` 设置版本变化；429/`rate_limited` 显示频率提示；`not_yet_open` 与 `quota_reached` 覆写对应文案。
- 结果未知判定为 `uncertain`：包括 `account_changed`、冲突以外的网络错误（状态 0）、5xx、401、此前已处于不确定状态且再次遇到 429 或非口令错误的 403，以及非 `ApiError` 异常。不确定状态下表单禁用、底部栏隐藏，显示「重试原提交」与「放弃并重新填写」；冻结载荷继续保留在本地。
- 明确失败且非口令重验时，清除内存 `pending` 与本地未决键。
- 若 `ApiError` 携带 `question_id`，写入服务端错误并聚焦该题。

提交成功时停止计时，清空 `pending`、回放结果、配额标记、口令输入与草稿，移除对应草稿键与未决键，保存回执并滚动到顶部、聚焦回执面板。

### 放弃、恢复与作用域隔离

- `readPending(scope)` 从本地键读取并交给 `freezePending()`；`writePending()` 仅保存 `payload`，口令不写入本地存储。
- 题面重新加载时，仅当本地未决提交的 `version_id` 与当前版本一致才恢复为 `pending` 并进入不确定状态；版本不一致则删除旧未决记录。
- 满额 `/meta` 失败时，`restoreRecoveredPending()` 扫描同问卷所有 pending 键，优先恢复匿名或当前匹配账号的载荷；否则进入 `pendingNeedsLogin`，等待用户手动登录后恢复。
- `abandonPending()` 在用户确认后清除未决提交与本地键，并解除不确定状态；确认文案区分仅满额恢复与原题面已加载两种情况。
- `resetFill()` 在 `busy`/`uncertain`/`versionChanged` 时不可用；已有答案时需确认。它释放未入库的冻结提交、清空题面答案与回放结果、归零耗时并删除草稿；若未取得 `FlowFields` 实例则直接清理本地状态。`resetFlowDraft()` 响应 `FlowFields` 的重置事件，同样清理冻结提交、草稿与计时。

### 回执与终态

`receipt` 存在时，页面展示回执面板（`role="status"`）：

- `outcome === 'screen_out'`：显示「本次填写已结束」与 `receipt.message` 或默认说明，提示回答不计入各题统计。
- 其它情况（`complete`）：显示「回答已收到」、回执文案与 `receipt.receipt_id`。

回执面板提供已登录用户的「返回工作台」、所有用户的「浏览校园问卷广场」链接；未登录时提示可关闭页面。

页面中的离开保护：

- `beforeunload` 先写入草稿；若尚无回执且正在提交、已有作答或存在未决不确定状态，则阻止直接关闭。
- 路由离开守卫先写入草稿；有回执、无任何进行中状态时直接放行，否则确认是否离开，文案区分题面填写与仅保留未决提交两种情况。

## 移动端与响应式布局

### 填写页布局

- `.public-container` 宽度为 `min(720px, calc(100% - 36px))`，居中；在 `<= 540px` 时顶部间距缩小为 12px。[frontend/src/application.css:618-622](../frontend/src/application.css#L618-L622)
- `.fill-footer` 为吸附底部的固定栏：桌面端左右分布，左侧为返回/重置/进度，右侧为唯一主按钮；`<= 540px` 时改为纵向排列，左右区域与按钮均占满宽度。[frontend/src/application.css:784-820](../frontend/src/application.css#L784-L820) 与 [frontend/src/application.css:1873-1887](../frontend/src/application.css#L1873-L1887)
- `<= 760px` 时按钮、页签、图标按钮等最小高度或宽度提升至 40px，作为触控目标的大小。[frontend/src/application.css:1705-1722](../frontend/src/application.css#L1705-L1722)
- `<= 540px` 时表单控件字号为 16px；面板、题卡与问卷头部减小内边距；倒计时数字、单位与分隔符同步缩小；口令字段取消最大宽度限制。[frontend/src/application.css:1764-1888](../frontend/src/application.css#L1764-L1888)
- 倒计时面板 `.countdown-board` 使用可换行的单位块，包含天、时、分、秒与冒号分隔符。

### 矩阵题移动布局

`matrix.css` 同时定义桌面表格 `.matrix-desktop` 与移动卡片 `.matrix-mobile-cards`：[frontend/src/matrix.css](../frontend/src/matrix.css)

- 桌面视口（大于 680px 且非手机预览）：显示带固定表头的表格，行头可换行，单选格提供点击热区与选中背景。
- 窄屏视口（`<= 680px`）或带 `.preview-mobile` 的编辑器手机预览：隐藏表格，改为逐行渲染的卡片组，每行显示序号、行标题、可选的「清除」按钮，以及纵向排列的带分值与单选按钮的选项。
- 两套结构共享同一份答案对象；选中状态与清除操作都通过 `change()` 写回镜像。

### 编辑器试填预览的手机模式

`DraftPreview.vue` 提供「桌面 / 手机」切换，手机模式给预览纸张添加 `.preview-mobile`（`max-width: 375px`），矩阵题随该容器切换为卡片布局；桌面且有流程定义时右侧并排显示 `FlowDagGraph` 实时路径追踪，手机模式隐藏该侧栏。[frontend/src/components/DraftPreview.vue:48-110](../frontend/src/components/DraftPreview.vue#L48-L110)

## 测试覆盖

现有与填写前端直接相关的测试位于 `frontend/tests/`。这些测试在 Node 测试环境中直接调用逻辑模块，并与 WASM 会话协作：

- [frontend/tests/unit/answers.test.mjs](../frontend/tests/unit/answers.test.mjs)（2 项）
  - `isAnswered` 对空白、空数组、空矩阵、矩阵全空白、数字 0 与有效数组/矩阵对象的判定。
  - `isSubmission` 对完整载荷的接受与对缺失字段、非法答案值类型、非普通对象矩阵的拒绝。
- [frontend/tests/unit/pending-submission.test.mjs](../frontend/tests/unit/pending-submission.test.mjs)（8 项）
  - 匿名与登录限次作用域、登录限次缺少账号时不降级、草稿键隔离、pending 键隔离、本地载荷校验与作用域来自读取键、pending 键解析、可恢复作用域白名单、渠道与耗时字段校验及剥离额外字段。
- [frontend/tests/integration/flow-inputs.test.mjs](../frontend/tests/integration/flow-inputs.test.mjs)（18 项）
  - 评分与数字原文转换、空串与非法数字透传、数字过渡前缀在失焦与翻页前的结算、永久非法写法立即报错、分支切换清理镜像、答案字典序导出与数组克隆隔离、无流程问卷的必填校验与临时提交回退、合法暂存完整回放、首个不可应用事件截断与成功前缀保留、数字前缀仅接受当前页、首个事件失败不改变会话、普通问卷仅接受改答与损坏事件停止、无答案但成功回放与领域错误计入回放、题级错误文案生成、动态插值更新标题/说明/结束语、耗时裁剪与未决载荷校验、矩阵题必填/选填/克隆/回放。
- [frontend/tests/contract/input-contracts.test.mjs](../frontend/tests/contract/input-contracts.test.mjs) 使用 `fixtures/survey-logic/input-contracts.json`，从配置身份、选项答案、事件题目身份与文本归一四个方面校对共享夹具在配置编译与 `FlowSession` 引擎中的一致性，其中文本归一测试覆盖引擎对必填/选填文本空白的判定。

当前测试目录中没有针对 `FillView.vue`、`FlowFields.vue`、`SurveyFields.vue` 组件本身的挂载或交互测试；上述测试覆盖它们依赖的答案判定、草稿作用域、输入适配、回放与耗时逻辑。

## 相关文档

- [前端总入口](./frontend-guide.md)
- [问卷领域模型与规范化](./domain.md)
- [流程与动态文本](./flow.md)
- [WASM 引擎边界](./wasm.md)
- [正式提交接口与回执](./submissions.md)
- [认证与请求防护](./auth.md)
- [发布者工作台与编纂前端](./editor.md)