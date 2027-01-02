# 校园问卷广场与平台治理

本文描述当前代码中校园问卷广场（`/plaza`）与平台管理（`/admin`）的全链路：公开目录的查询与投影、管理员治理接口与审计、数据约束、前端视图与路由，以及现有测试覆盖。

## 1. 数据模型与约束

治理与广场共用 `surveys`、`users`、`versions` 和 `audits` 四张表，定义位于 [backend/src/schema.sql](../backend/src/schema.sql)，对应的强类型枚举与实体位于 [backend/src/entities.rs](../backend/src/entities.rs)。

### `surveys` 中与广场和治理相关的列

| 列 | 约束与含义 |
| --- | --- |
| `status` | `unpublished`、`collecting`、`closed`、`archived` 四态；到期或满额时接口在读取时按 `closed` 物化。 |
| `mode` | `anonymous` 或 `login_once`；发布后非空。 |
| `is_public` | 是否公开收录至广场；`true` 时必须同时设置 `category`。 |
| `category` | 校园分类，限定为 `course_feedback`、`event_signup`、`academic_research`、`campus_life`、`self_assessment`。 |
| `taken_down` | 管理员下架标志，默认 `false`；独立于回收状态。 |
| `max_responses` / `complete_count` | 有效回收份数上限与已完成份数，用于满额判断和剩余名额计算。 |
| `open_at` / `deadline` | 定时开放时间与截止时间；两者同时存在时要求 `open_at < deadline`。 |
| `access_code_hash` | 访问口令摘要；广场只投影是否设置，不暴露摘要。 |
| `current_version_id` | 当前已发布版本；未发布问卷为 `NULL`。 |

数据库还定义了部分索引 `surveys_plaza`，索引列为 `(category, updated_at DESC, id DESC)`，过滤条件为 `is_public = true AND taken_down = false AND status = 'collecting'`。

### 治理相关枚举与审计表

- `UserRole`：`user`、`admin`。注册接口只能创建 `user`，管理员通过受控 CLI 子命令创建。
- `AuditAction`：`disable_user`、`enable_user`、`take_down`、`restore_survey`。其中 `TakedownSurvey` 的序列化名和数据库字符串值均为 `take_down`，其余按 snake_case 映射。
- `audits` 表字段为 `id`、`actor_id`（外键指向 `users`）、`action`（四个动作的 CHECK 约束）、`target_id`（UUID，无外键约束）、`reason`（`varchar(500)`，要求去空白后非空）、`created_at`。索引 `audits_created` 为 `(created_at DESC, id DESC)`。

`audits` 只由管理员治理接口的禁用/启用账号与下架/恢复问卷操作写入；现有接口只提供审计列表查询，没有修改或删除审计记录的入口。

## 2. 校园问卷广场（公开只读）

实现位于 [backend/src/plaza.rs](../backend/src/plaza.rs)，路由挂在主路由器上，开放文档中不要求 Cookie 认证。

### 2.1 接口与查询参数

`GET /api/public/plaza` 免登录，查询参数如下：

| 参数 | 类型 | 默认值 | 校验与说明 |
| --- | --- | --- | --- |
| `category` | `CampusCategory` | 无 | 省略时返回全部分类；未知分类由查询反序列化拒绝为 `400 invalid_query`。 |
| `keyword` | `string` | 无 | 先去除首尾空白；空串或纯空白视为无筛选；包含 NUL 字符返回 `422 validation_failed`。 |
| `sort` | `latest` / `closing_soon` / `quota_tight` | `latest` | 未知排序值返回 `400 invalid_query`。 |
| `page` | 非负十进制整数 | `1` | `0` 或乘法溢出返回 `422`；页码偏移不得超过 `i64::MAX`。 |
| `page_size` | 非负十进制整数 | `12` | 允许 `1..=50`，越界返回 `422`。 |

查询参数格式错误由 `ApiQuery` 统一返回 `400 invalid_query`；业务边界校验返回 `422 validation_failed`。响应以 `Page` 的字段展开，并额外包含 `server_now`。

### 2.2 收录条件、联合查询与隔离

广场只读取满足以下全部条件的问卷：

```sql
s.is_public = true
AND s.status = 'collecting'
AND s.taken_down = false
AND u.disabled = false
AND (s.deadline IS NULL OR s.deadline > $1)
AND (s.max_responses IS NULL OR s.complete_count < s.max_responses)
```

查询从 `surveys s` 内连接 `versions v`（`v.survey_id = s.id AND v.id = s.current_version_id`）与 `users u`（`u.id = s.owner_id`）。`$1` 为服务端当前时间 `repository::now_micros()`。数据库 CHECK 约束已保证公开且非未发布问卷必有非空的 `category` 与 `mode`，因此 SQL 不再冗余判断 `s.category IS NOT NULL` / `s.mode IS NOT NULL`。

需要注意的边界行为：

- 未到 `open_at` 的问卷仍会出现在广场中；`open_at` 不参与 SQL 过滤，前端据此显示开放倒计时并进入填写页。
- 已到期、已满额、已关闭、已下架、发布者已禁用、未开启公开收录或未设置分类的问卷不会出现在结果中。
- 标题和简介摘录只取当前已发布版本 `versions.document` 的 `title`、`description`，不读取 `surveys.draft`。
- 名称关键词只匹配当前已发布版本的标题：`strpos(lower(v.document ->> 'title'), lower($n)) > 0`（已发布文档结构由边界保证，不使用 `COALESCE`）。因此 `%` 等字符按字面匹配，不会作为 SQL 通配符，也不会匹配未发布草稿。
- 不投影 `owner_id`、用户名、密码摘要、访问口令摘要或草稿字段；只返回 `(s.access_code_hash IS NOT NULL)` 作为布尔标志。

读取在 `RepeatableRead` + `ReadOnly` 事务中完成，总数查询与分页投影共享同一快照，不加 `FOR UPDATE` 或 `FOR SHARE` 行锁。排序子句由固定白名单函数返回，不拼接外部输入：

| `sort` | SQL 排序 |
| --- | --- |
| `latest` | `v.published_at DESC, s.id DESC` |
| `closing_soon` | `s.deadline ASC NULLS LAST, v.published_at DESC, s.id DESC` |
| `quota_tight` | `(s.max_responses - s.complete_count) ASC NULLS LAST, v.published_at DESC, s.id DESC` |

### 2.3 投影字段与响应

列表 SQL 只投影以下字段：

| 字段 | 来源或计算方式 |
| --- | --- |
| `id` | `surveys.id` |
| `title` | 当前发布版本 `v.document ->> 'title'` |
| `description_excerpt` | 当前发布版本 `left(v.document ->> 'description', 160)` |
| `question_count` | `jsonb_array_length(v.document -> 'questions')::int` |
| `category`、`mode` | `surveys` 列，均非空 |
| `open_at`、`deadline` | `surveys` 列 |
| `max_responses`、`complete_count` | `surveys` 列 |
| `remaining_responses` | 配置上限时由 `repository::remaining_responses` 计算为 `max(0, max_responses - complete_count)`；未设上限时为 `null` |
| `requires_access_code` | `access_code_hash IS NOT NULL` |
| `published_at` | 当前版本 `versions.published_at` |

响应结构包含 `server_now` 和 `Page` 的 `items`、`total`、`page`、`page_size`。广场接口文档列出 `200`、`400`、`422`、`500` 响应；不声明 `cookieAuth`。

### 2.4 前端 `/plaza`

路由定义在 [frontend/src/router.ts](../frontend/src/router.ts)：`/plaza` 的元信息为 `{ public: true, title: '校园问卷广场' }`，不要求登录，也不使用 `standalone` 布局。`App.vue` 中：

- 工作台顶栏导航（桌面横向导航与移动端菜单）始终包含「问卷广场」。
- `publicShell` 在 `standalone` 路由或「公开路由且未登录用户」时启用公共顶栏；未登录访客在 `/plaza` 使用公共顶栏，并显示「登录 / 发布问卷」按钮；已登录用户访问 `/plaza` 使用工作台外壳。
- 公共顶栏的品牌链接对未登录用户指向 `/plaza`，登录/注册页提供直达广场的文字链接。

视图实现位于 [frontend/src/views/PlazaView.vue](../frontend/src/views/PlazaView.vue)，类型定义位于 [frontend/src/types.ts](../frontend/src/types.ts) 的 `PlazaItem`、`PlazaPage`、`PlazaSort`，分类名称、状态名称、时间与倒计时格式化位于 [frontend/src/format.ts](../frontend/src/format.ts)。

页面状态与行为：

- 每页大小固定为 `12`，通过 `useResource`（[frontend/src/resource.ts](../frontend/src/resource.ts)）请求 `/api/public/plaza`。请求参数包括 `category`、`keyword`（仅使用已提交的 `appliedKeyword`）、`sort`、`page`、`page_size`。资源切换筛选或页码时重新加载，只采用最后一次请求的结果。
- 分类栏包括「全部问卷」和五类校园分类；切换分类或排序会将页码重置为 1。关键词输入与已应用关键词分离，提交搜索时去除首尾空白、重置页码，关键词未变化时直接刷新资源。
- 存在筛选状态（分类、已应用关键词、未提交关键词输入或非默认排序）时「重置筛选」可用；重置会清空分类、关键词、排序并将页码设为 1。
- 页面从 `server_now` 计算服务端与本机时钟的偏移 `clockOffsetMs`，用校准后的时间驱动倒计时。只有当前页至少一条问卷包含 `open_at` 或 `deadline` 时，才启动每秒更新的定时器，并在组件卸载时清理。
- 每张卡片展示：分类徽标、题目数量、填写模式（`anonymous` 显示「匿名填写」，否则显示「登录限次」）、口令保护标记、标题、简介摘录、时间/名额信息、发布时间和进入 `/s/{id}` 的 CTA。
- 时间状态：`open_at` 在未来时显示「距开放」倒计时，CTA 为「查看开放倒计时」；否则有 `deadline` 时显示「距截止」，剩余不超过 24 小时时标记为紧急，已到/超过时显示「即将截止」；两者都未设置时显示「采集中 · 暂未设截止时间」。倒计时由 `formatCountdown` 格式化，超过一天时附带天数。
- 名额信息在 `max_responses !== null` 时显示（数据库 CHECK 保证上限 `>= 1`）：优先使用 `remaining_responses`，否则回退为 `max_responses - complete_count` 且不小于 0；进度条使用完成数占上限的百分比并限制在 0–100%；剩余不超过 10 份或比例不超过 20% 时标记为「名额紧俏」。
- 卡片底部使用 `RouterLink` 指向 `/s/{id}`。加载、请求错误（可重试）、空列表（区分有筛选与无筛选，未登录时提供登录并发布入口）和分页组件均有对应呈现。

### 2.5 发布者侧公开收录配置

公开收录开关与校园分类由发布者在回收设置中维护，入口位于 [frontend/src/views/EditorView.vue](../frontend/src/views/EditorView.vue) 的回收设置区域。前端提供「公开收录至校园问卷广场」复选框和校园分类下拉框；开启公开收录但未选择分类时显示校验错误。

后端在 `PATCH /api/surveys/{id}/collection` 的更新路径中调用 [backend/src/surveys.rs](../backend/src/surveys.rs) 的 `validate_public_listing`：`is_public = true` 且 `category = NULL` 时返回 `422 validation_failed`，消息为「公开收录到问卷广场前请选择校园分类」。数据库层也有同义 CHECK 约束 `CHECK (NOT is_public OR category IS NOT NULL)`。

## 3. 平台治理与审计

实现位于 [backend/src/admin.rs](../backend/src/admin.rs)，路由合并到主路由器，所有接口都经过 `AuthUser` 提取器并调用 `require_admin`。

### 3.1 权限边界

- `AuthUser` 由 [backend/src/auth.rs](../backend/src/auth.rs) 的 `authenticate` 查询会话和用户获得：要求会话未过期、`users.disabled = false`。被禁用账号即使仍持有旧 Cookie，也会在认证边界返回 `401 unauthorized`。
- `require_admin` 只允许 `role == Admin`，普通用户返回 `403 forbidden`（错误码 `forbidden`，消息「没有执行此操作的权限」）。
- `/api/admin/*` 在 OpenAPI 中声明 `security(("cookieAuth"=[]))`，不提供匿名访问。
- 所有治理 `PATCH` 请求同时受全局请求闸门约束：非安全方法必须携带与 `PUBLIC_ORIGIN` 完全一致的 `Origin` 和 `X-CSRF-Protection: 1`，否则返回 `403 csrf_rejected`。`security::check` 未为管理员路径设置单独限流桶。
- 管理员只访问治理数据：用户列表只返回账号身份与状态；问卷治理详情返回元数据和发布版题面；没有任何接口读取其他用户的答卷或答案明细。

### 3.2 通用治理校验

`reason` 函数对 `PATCH /api/admin/users/{id}` 和 `PATCH /api/admin/surveys/{id}` 的原因字段统一校验：

- 包含 NUL 字符 → `422 validation_failed`，消息「治理原因不能包含 NUL 字符」。
- 去除首尾空白后为空，或原字符串的 Unicode 字符数超过 500（`value.trim().is_empty() || value.chars().count() > 500`）→ `422 validation_failed`，消息「治理原因须为 1..=500 个字符且不能全为空白」。

请求体结构均使用 `#[serde(deny_unknown_fields)]`，额外字段会导致 JSON 提取失败。后端保存传入的原始 `reason` 字符串；前端提交前会去除首尾空白。

### 3.3 管理员接口

#### `GET /api/admin/users`

- 分页参数使用统一 `Pagination`：默认 `page=1`、`page_size=20`，允许 `page_size` 在 `1..=100`。
- 返回 `Page<UserItem>`，`UserItem` 字段为 `id`、`username`、`role`、`disabled`、`created_at`。
- 按 `created_at DESC, id DESC` 排序；总数统计全部用户，不筛选角色或禁用状态。

#### `PATCH /api/admin/users/{id}`

- 请求体：`{ "disabled": bool, "reason": string }`。
- 成功返回 `204 No Content`。
- 流程：
  1. 校验管理员身份和 `reason`。
  2. 开启事务，按 `FOR NO KEY UPDATE` 锁定目标用户行（不阻塞审计外键的 `KEY SHARE`，避免管理员交叉治理互锁）；目标不存在返回 `404 not_found`。
  3. 目标 ID 等于当前管理员 ID 时返回 `422`，消息「不能修改自己的账号状态」；允许管理员修改其他管理员账号的禁用状态，代码中未额外限制目标角色。
  4. 目标当前 `disabled` 与请求值相同则返回 `422`，消息「账号状态未变化」，不写审计。
  5. 更新 `users.disabled`；当请求为禁用（`disabled = true`）时，在同一事务中删除该用户的全部会话记录。
  6. 在同一事务中插入 `audits` 记录：动作 `disable_user` 或 `enable_user`，记录操作者、目标、原因与创建时间（`Utc::now()`）。
  7. 提交事务。
- 启用账号不会自动恢复旧会话；被禁用的账号不会因启用而获得新会话。

#### `GET /api/admin/surveys`

- 查询参数：
  - `title`：按草稿 JSONB 中的 `draft ->> 'title'` 做不区分大小写的字面子串匹配，复用 `repository::title_contains`。
  - `status`：按读取时刻的有效状态筛选，复用 `surveys::effective_status_condition`。`collecting` 需同时满足未到期且未满额；`closed` 包含真实 `closed` 以及已到期或满额的 `collecting`；`unpublished`、`archived` 按数据库状态精确匹配。
  - `taken_down`：按 `surveys.taken_down` 精确筛选。
  - 分页参数同 `Pagination`（默认 20，最大 100）。
- 列表查询只投影治理列及草稿标题列，不加载完整草稿 JSON；不读取写锁。总数与项目在同一查询条件下分别统计。
- 结果按 `created_at DESC, id DESC` 排序，返回 `Page<SurveyItem>`。
- `SurveyItem` 字段：`id`、`owner_id`、`title`、`status`、`is_public`、`category`、`taken_down`、`deadline`、`current_version_id`。其中 `status` 由数据库状态、截止时间、上限和完成数在读取时物化；`title` 来自草稿，而不是发布版标题。`max_responses` 与 `complete_count` 不包含在 `SurveyItem` 响应中。

#### `GET /api/admin/surveys/{id}`

- 返回 `GovernanceDetail`：
  - `survey`：与列表相同字段结构的 `SurveyItem`，状态按读取时刻（`Utc::now()`）物化。
  - `published_document`：若 `current_version_id` 存在，通过 `repository::load_version(&state.db, &state.versions, id, version_id)`（复用进程内有界 LRU `VersionCache`）加载对应版本并返回 `Arc<Document>`（`version.prepared.document_arc()`）；若不存在则为 `null`。若 `current_version_id` 非空但对应版本记录缺失，则返回 `500` 内部错误（「当前发布版本缺失」）。
- 仅使用治理列表查询投影与已发布版本，不返回草稿完整内容、分享链接或口令摘要。
- 治理列表和详情中的 `survey.title` 仍为草稿标题；`published_document.title` 是发布版本题目标题，二者可能不同。

#### `PATCH /api/admin/surveys/{id}`

- 请求体：`{ "taken_down": bool, "reason": string }`。
- 成功返回 `204 No Content`。
- 流程：
  1. 校验管理员身份和 `reason`。
  2. 开启事务，通过 `repository::lock_survey_meta` 对目标问卷元数据行加 `FOR UPDATE` 行锁；目标不存在返回 `404 not_found`。
  3. 当前 `taken_down` 与请求值相同则返回 `422`，消息「问卷状态未变化」，不写审计。
  4. 更新 `surveys.taken_down` 与 `updated_at`（`update_without_returning`）。
  5. 在同一事务中写入审计记录，动作 `take_down` 或 `restore_survey`，并与问卷更新时间共用同一个 `repository::now_micros()` 时间戳。
  6. 提交事务。
- 该操作只改变 `taken_down` 治理标志，不修改 `status`；恢复问卷不会把 `closed` 或 `archived` 自动改回 `collecting`。前端确认弹窗也明确提示这一点。

#### `GET /api/admin/audits`

- 查询参数均为精确匹配，省略时不筛选：
  - `action`：`AuditAction` 枚举（`disable_user`、`enable_user`、`take_down`、`restore_survey`）；未知值返回 `400 invalid_query`。
  - `actor_id`：管理员账号 UUID。
  - `target_id`：被治理账号或问卷 UUID。
  - `page`、`page_size`：默认 `page=1`、`page_size=20`，最大 `100`。
- 结果按 `created_at DESC, id DESC` 排序，返回 `Page<AuditItem>`，字段为 `id`、`actor_id`、`action`、`target_id`、`reason`、`created_at`。响应只返回账号/目标 ID，不联表返回用户名或问卷标题。

### 3.4 治理动作的跨模块效果

- **禁用发布者**：广场 SQL 通过 `users u` 的 `u.disabled = false` 过滤，立即不再展示其问卷；公开题面读取和正式提交在 [backend/src/submissions.rs](../backend/src/submissions.rs) 中检查发布者禁用状态，返回 `409 publisher_disabled`（消息「发布者账号暂不可用，问卷暂停接受填写」）。账号登录与认证同样拒绝禁用账号。已成功的提交重试不被该检查阻断（代码注释与事务检查路径保留该边界）。
- **下架问卷**：广场 SQL 通过 `s.taken_down = false` 过滤；公开读取/提交由 [backend/src/repository.rs](../backend/src/repository.rs) 的 `ensure_collecting` 检查，返回 `409 taken_down`（消息「问卷已被下架」）。
- **修改公开收录与分类**：由发布者的回收设置接口维护；开启公开收录但缺少分类会被应用层校验和数据库 CHECK 约束同时拒绝。

### 3.5 前端 `/admin`

路由定义在 [frontend/src/router.ts](../frontend/src/router.ts)：`/admin` 的元信息为 `{ auth: true, admin: true, title: '平台管理' }`。全局守卫在进入前调用 `auth.restore()`：

- 未登录：重定向至登录页并携带 `redirect` 查询参数。
- 已登录但角色不是 `admin`：调用通知「没有访问平台管理的权限。」并重定向至 `/`。
- 管理员：放行，`afterEach` 将页面标题设置为「平台管理 · 问序」。

`App.vue` 仅对 `auth.user?.role === 'admin'` 在工作台顶栏导航中显示「平台管理」入口。后端权限检查独立于前端路由守卫。

视图实现位于 [frontend/src/views/AdminView.vue](../frontend/src/views/AdminView.vue)，类型 `AdminUser`、`AdminSurvey`、`Audit` 位于 [frontend/src/types.ts](../frontend/src/types.ts)。页面默认打开「用户管理」页签，页签包括「用户管理」「问卷治理」「操作审计」，列表固定 `page_size = 20`，通过 `useResource` 按当前页签、页码与已应用筛选加载。

#### 列表与筛选

- 「问卷治理」筛选区：按标题关键词、回收状态（四态全部/草稿/回收中/已关闭/已归档）、下架状态（全部/已下架/未下架）。
- 「操作审计」筛选区：操作类型（四个动作）、操作者账号 ID、目标 ID。账号 ID 与目标 ID 在应用筛选前按 36 位连字符 UUID 校验；非法值阻止请求并显示提示「账号 ID 与目标 ID 需要是 36 位连字符 UUID；留空表示不筛选。」。
- 筛选输入与已应用值分离，只有「应用筛选」才更新已应用值并将页码重置为 1。切换页签会重置页码和错误状态；应用筛选只更新当前页签对应的筛选项，隐藏页签中未应用的输入不会进入当前请求。
- 「重置筛选」清空所有输入并应用清空结果。
- 三个页签的列表表格使用 TDesign `TTable` 渲染，分页仍由 `Pagination` 控制。
- 列表表头与列：
  - 用户：用户名与账号 ID、角色（管理员/普通用户）、状态（已禁用/正常）、创建时间、操作按钮。当前登录管理员自己所在行的禁用按钮被禁用。
  - 问卷：标题、发布者账号 ID、广场公开/仅链接访问标签与分类徽标、回收状态、治理状态（已下架/正常）、操作按钮（查看题面、下架/恢复）。
  - 审计：操作时间、操作（动作中文映射）、原因、操作者/目标 UUID。
- 空列表显示「暂无记录」；错误通过 `ErrorNotice` 重试；分页组件根据 `total` 与 `page_size` 切换页码。

#### 治理确认弹窗

- 点击用户行的启用/禁用或问卷行的下架/恢复后打开 `Modal`，根据当前状态计算操作名：「禁用账号」「启用账号」「下架问卷」「恢复问卷」。
- 破坏性操作（禁用正常账号、下架未下架问卷）使用危险按钮样式；正向操作使用主按钮样式。
- 必须填写非空原因；提交前调用 `PATCH /api/admin/users/{id}` 或 `PATCH /api/admin/surveys/{id}`，请求体为切换后的布尔值加去除首尾空白的原因。当前管理员对自身行发起禁用时，提交逻辑会直接返回（后端也有同样的自身限制）。
- 成功后关闭弹窗、提示 `${operation}成功，操作已记录。`、刷新列表，并在总页数减少时将当前页码收敛到最后一页。失败时在弹窗内显示错误。

#### 问卷治理详情弹窗

- 点击「查看题面」请求 `GET /api/admin/surveys/{id}`，加载期间展示加载状态，失败时显示错误。
- 弹窗展示：草稿标题 `survey.title`、发布者账号 ID、回收状态与下架状态、公开收录标签、分类徽标；若 `published_document` 存在，还展示其 `description`、`purpose` 以及题目列表（含选项题选项文本、矩阵题 `子问题：…` 与 `量表等级：标签(分值分)`）；若不存在则显示「尚无发布版本，暂无公开题面。」。
- 弹窗底部固定「关闭」按钮，提示只读查看不会改变问卷状态。

## 4. 现有测试覆盖

### 后端测试

- [backend/src/tests/auth_and_admin.rs](../backend/src/tests/auth_and_admin.rs)
  - `admin_endpoints_allow_only_administrators`：验证 `require_admin` 对管理员放行、对普通用户返回 `403 forbidden`。
  - `admin_reason_must_be_one_to_five_hundred_displayable_characters`：验证 NUL、空串、纯空白和超长原因的 `422` 错误契约，以及合法原因通过。
  - `admin_list_filters_accept_title_status_takedown_and_audit_conditions`：验证问卷治理筛选与审计筛选的查询反序列化，包括 `take_down` 动作和未知动作拒绝。
  - `admin_list_materializes_status_by_deadline_and_preserves_fields`：验证治理列表 DTO 按截止时间和满额上限物化状态并保留公开/分类/下架等字段。
- [backend/src/tests/surveys_and_submissions.rs](../backend/src/tests/surveys_and_submissions.rs)
  - `public_listing_requires_campus_category_validation`：验证公开收录必须设置分类。
  - `plaza_filters_bounds_keyword_and_sort_sql_contract`：验证广场默认分页、上限、非法分页、关键词归一化与 NUL 拒绝、查询提取、未知排序 `400`、三种排序 SQL、收录条件 SQL，并显式断言 SQL 不含 `COALESCE`、`s.category IS NOT NULL`、`s.mode IS NOT NULL`、行锁、草稿、用户名与发布者 ID 投影。
  - `plaza_item_and_page_serialization_matches_contract_and_hides_private_fields`：验证广场卡片与分页响应的精确字段集合及隐藏字段。
  - `openapi_includes_public_plaza_route_without_cookie_auth`：验证开放文档登记广场路由且不要求 Cookie 认证。
  - 枚举序列化测试覆盖四个 `AuditAction` 值和五个 `CampusCategory` 值；`ensure_collecting` 测试覆盖下架问卷返回 `409 taken_down`。
- [backend/src/tests/pg_integration.rs](../backend/src/tests/pg_integration.rs)（受 `TEST_DATABASE_URL` 门控，未设置时用例提前返回）
  - `real_postgresql_plaza_filtering_sorting_isolation_and_governance_loop`：在真实 PostgreSQL 中验证 `is_public`/分类 CHECK 约束、公开收录接口拒绝缺少分类、广场默认最新排序与发布版标题隔离、剩余名额与口令标志、`closing_soon` 与 `quota_tight` 排序、字面关键词（`%` 不通配）与分类筛选、禁用发布者/过期/满额/未公开/草稿隔离，以及管理员列表的公开分类字段、管理员下架后广场立即隐藏、恢复后重新出现的闭环。
- [backend/src/tests/security_and_router.rs](../backend/src/tests/security_and_router.rs)
  - 验证开放文档包含管理员各路由及对应方法；其他用例验证全局写请求 CSRF 校验与响应头。

### 前端测试

- [frontend/tests/unit/router.test.mjs](../frontend/tests/unit/router.test.mjs) 覆盖了与本模块相关的路由契约：
  - 路由表校验：`/plaza` 为公开路由且无 `auth`、`standalone` 元信息；`/admin` 标记 `meta.admin = true`。
  - 未登录访问广场直接放行并设置标题；已登录用户访问广场直接放行并保留标题。
  - 普通用户访问 `/admin` 被重定向至 `/` 并显示权限提示；管理员访问 `/admin` 放行并更新标题为「平台管理 · 问序」。
- 当前前端测试目录中未发现针对 `PlazaView.vue` 或 `AdminView.vue` 的组件级测试文件；上述路由测试只覆盖路由元数据、守卫和标题行为，不覆盖两个视图的筛选、弹窗与表格渲染逻辑。