# 跨端系统现状总览

问序（Wenxu）是一个前后端分离的校园问卷系统：浏览器端用 Vue 完成问卷编纂、公开填写、报表查看和平台治理界面；Rust 后端提供 HTTP API、事务和权限约束；问卷模型、规则表达式、流程、动态文本与文本 DSL 由独立 Rust 领域 crate 维护，同一套逻辑再编译为 WASM 供浏览器复用。以下按当前仓库中的源码、数据库结构和测试描述系统现状；各层入口见文末[文档导航](#文档导航)。

## 系统组成与运行边界

| 组成 | 主要位置 | 当前职责 |
| --- | --- | --- |
| 浏览器单页应用 | [frontend](../frontend) | Vue 3、Vue Router、Pinia、Vite；包含工作台、编辑器、填写页、校园广场、报表、管理与设置视图。路由入口见 [router.ts](../frontend/src/router.ts)，接口传输见 [api.ts](../frontend/src/api.ts)。 |
| WASM 引擎封装 | [frontend/src/wasm/index.ts](../frontend/src/wasm/index.ts)、[logic-wasm](../logic-wasm) | 将 `questionnaire-logic` 编译到浏览器，提供文档编译、DSL 解析/格式化/巡检以及有状态填写会话。生成产物位于 `frontend/src/wasm/pkg/`。 |
| 后端 API | [backend](../backend) | `questionnaire-api` 使用 Axum、SeaORM 与 PostgreSQL；对外提供 `/api/**`、`/health` 与 `/api/openapi.json`，不托管前端静态页面。 |
| 共享领域核心 | [logic-core](../logic-core) | 纯 Rust 领域逻辑，不依赖 HTTP、数据库或文件系统；负责文档校验、题型与答案规范化、三值表达式、规则变量、流程、动态文本和文本 DSL。入口为 [logic-core/src/lib.rs](../logic-core/src/lib.rs)。 |
| PostgreSQL | [backend/src/schema.sql](../backend/src/schema.sql) | 保存用户、会话、问卷、发布版本、答卷和治理审计。应用启动时执行迁移并校验结构摘要。 |

后端二进制支持 `serve`、`migrate`、`create-admin` 三个子命令，默认启动服务；启动流程依次读取 `.env`、校验配置、连接 PostgreSQL、执行迁移、校验 `schema.sql` 摘要，然后启动 HTTP 服务和过期会话清理任务。HTTP 监听、数据库连接和浏览器安全配置由 [config.rs](../backend/src/config.rs) 与 [lib.rs](../backend/src/lib.rs) 定义。开发环境中的 Vite 将 `/api` 代理到后端，并保持浏览器 `Origin` 不被改写；本地启动脚本见 [start.ps1](../start.ps1)，部署与配置入口见 [README.md](../README.md)。

API 进程内还保存两类易失状态：已发布版本的编译结果缓存（最多 256 条）和 CSRF 之后的限流计数。会话与业务数据在 PostgreSQL 中，服务重启后上述内存状态会清空。

## 角色与权限范围

系统账号角色只有 `user` 和 `admin`，由 `users.role` 的数据库约束限制。公开注册只能创建普通账号，请求中出现额外字段会被拒绝；管理员只能通过 `create-admin` 子命令创建，不会覆盖或升级已有账号。

| 角色 | 获得方式 | 可进入的能力 | 权限边界 |
| --- | --- | --- | --- |
| 访客 | 无需账号 | 浏览免登录的校园问卷广场、读取公开问卷元信息、填写允许匿名访问的公开问卷、登录或注册。 | 不能进入工作台、编辑问卷或查看答卷；`login_once` 问卷仍要求有效会话。 |
| 普通账号 | 自助注册，或管理员通过 CLI 创建 | 管理本人问卷草稿、发布版本、回收设置、分享与报表；作为填写者参与公开问卷；修改本人密码与退出登录。 | 只能访问 `owner_id` 为本人 ID 的问卷与答卷；不能进入管理接口。管理员若本人是某问卷的拥有者，同样按拥有者路径访问该问卷。 |
| 管理员 | 受控 CLI `create-admin` | 在普通账号能力之外，查看用户和问卷治理列表、禁用或启用用户、下架或恢复问卷、查看审计记录和问卷已发布题面。 | 不能通过管理接口读取他人答卷；不能修改自己的账号状态。 |

认证使用随机 32 字节十六进制秘密放在 `session` Cookie 中，数据库只保存秘密的 SHA-256 摘要。Cookie 固定带 `HttpOnly`、`SameSite=Lax`、`Path=/`，按 `COOKIE_SECURE` 决定是否带 `Secure`；会话有 TTL，登录时会撤销旧 Cookie 对应会话，改密会撤销该账号全部会话，管理员禁用账号也会删除其会话。过期会话由进程内后台任务每 10 分钟清理一次。前端路由守卫只决定页面入口展示，实际资源归属和角色权限仍由后端查询与行锁校验，后端规则见 [auth.rs](../backend/src/auth.rs)、[security.rs](../backend/src/security.rs) 与 [admin.rs](../backend/src/admin.rs)。

## 主要业务路径

### 账号访问

1. 用户通过 `POST /api/auth/register` 注册普通账号，用户名统一转为小写，注册本身不建立会话。
2. 通过 `POST /api/auth/login` 验证密码并写入会话 Cookie；用户名不存在、密码错误或账号禁用统一返回凭据错误。
3. `GET /api/auth/me` 用于页面刷新后的会话恢复。前端将当前用户只保存在 Pinia 内存中，不写入本地存储。
4. `PUT /api/auth/password` 先验证旧密码，再更新密码并撤销该账号所有会话；`POST /api/auth/logout` 可重复调用并清除 Cookie。
5. 任一受保护接口返回 `unauthorized` 时，前端会保留当前页面与输入并弹出重新登录表单；路由守卫根据登录结果继续原页面。

### 问卷编制、发布与生命周期

发布者在工作台创建草稿，进入编辑器后在“题目设计”“规则与跳题”“试填预览”“回收设置”四个工作区操作。题面支持七种题型：单选、多选、单行文本、多行文本、数字、评分和矩阵单选；文档与规则存储在同一个 `Document` JSON 对象中。编辑器通过 WASM 引擎即时检查规则、流程、动态文本和题面，题目变更会同步维护流程与引用，保存时整份草稿覆盖上传并携带 `revision`；旧修订号提交会返回冲突，而不是覆盖其他窗口的修改。编辑器以显式保存为主，离开或刷新前会提示未保存变更。

问卷元数据和草稿、发布内容分开保存：

- `surveys.draft` 是持续可编辑的当前草稿，`revision` 每次成功保存递增。
- 首次发布要求先设置填写模式并通过完整发布校验，之后创建不可变的 `versions` 记录并成为 `current_version_id`。
- 再次发布只有在草稿内容与当前版本完全一致时才按幂等重放返回现有版本；内容变化会生成新版本号并切换当前版本。历史版本不会改写，历史答卷继续绑定原版本。
- 草稿未发布时可以彻底删除；发布过的问卷不能删除，只能归档。归档后不能编辑、发布或恢复，但保留版本、答卷、统计和复制能力；复制归档问卷时以当前发布版本为源，复制其他问卷时以草稿为源，均重新生成题目与选项身份，不复制回收设置、答卷和填写资格。

问卷状态为 `unpublished`、`collecting`、`closed`、`archived`，关键规则集中在 [surveys.rs](../backend/src/surveys.rs) 与实体枚举：

- 首次发布使问卷进入 `collecting`；之后重新发布会保持当前状态，不会把已关闭问卷自动恢复为回收中。
- 发布者可以主动关闭回收；恢复回收要求当前是已关闭状态，且截止时间未到、有效完成数未达上限。关闭和恢复不会取消管理员下架标志。
- 已归档为终态；未发布问卷不能关闭、恢复或归档。
- 读取时会把“回收中但已过截止时间或有效完成数已达上限”的问卷视为 `closed`；写操作和提交事务会在取得行锁后把该事实落库。延后截止时间或提高上限不会自动恢复此前已经关闭的问卷。
- 定时开放时间允许晚于当前时刻，此时状态仍可显示为 `collecting`，但公开题面读取与提交会被 `not_yet_open` 拦截。
- 首次发布后填写模式永久冻结；`is_public` 为真时必须配置五类校园分类之一；开放时间必须早于截止时间；`max_responses` 范围是 `1..=1_000_000`；访问口令为 4 至 16 位 ASCII 字母数字，服务端只保存摘要。

### 公开分发、填写与提交

发布者通过填写链接 `/s/:id`、渠道查询参数 `?ch=` 或前端生成的二维码海报分发问卷；二维码和海报在浏览器端生成，服务端只提供当前发布版本标题等接口数据。校园问卷广场读取 `GET /api/public/plaza`，按分类、标题关键词和三种排序展示同时满足以下条件的问卷：已公开、处于回收中、未下架、发布者未禁用、存在当前版本、未过期且未达有效份数上限。广场内容只取当前发布版本的标题、简介摘录和题目数量，不读取未发布草稿或发布者身份；尚未到达开放时间的问卷可以先进入列表并展示倒计时。

填写页的进入顺序如下：

1. 先读取 `GET /api/public/surveys/{id}/meta`，展示标题、说明、收集目的、填写模式、开放/截止信息、剩余名额和隐私提示。该接口不读取 Cookie、不要求访问口令；已关闭、已过期、已满额、已下架或发布者禁用会返回冲突，未到开放时间仍返回 200 与 `server_now` 供前端校准倒计时。
2. 到达开放时间后，`login_once` 问卷要求登录会话；启用访问口令时还要通过 `X-Survey-Access-Code` 校验。口令在浏览器只驻留内存，不写入本地存储。
3. 题面通过 `GET /api/public/surveys/{id}` 读取，响应仅包含当前可填写版本、填写模式、时间与名额、隐私提示和题面。匿名模式完全不解释 Cookie；登录限次模式要求有效会话且该账号尚无正式提交记录。
4. 浏览器使用 WASM `FlowSession` 和 `FlowInputs` 维护填写会话。普通问卷单页填写；带流程问卷按页面、分支和终点推进，支持上一步、改答、规则显示/隐藏、动态必填、答案约束和动态文本。题面校验失败不改变会话状态；被分支跳过的答案会按引擎结果清理。
5. 填写进度按“问卷 + 发布版本 + 作用域”保存为浏览器本地事件序列，作用域为匿名 `anonymous` 或题面载入时的登录账号。恢复时逐项回放，只保留能够成功应用的前缀。
6. 提交时，浏览器先冻结 `version_id`、随机 UUIDv4/v7 幂等键、答案、渠道和填答耗时，再写入本地未决提交后发送 `POST /api/public/surveys/{id}/responses`。提交过程中断、服务端 5xx 或身份需要重新确认时保留冻结载荷，用户可“重试原提交”；网络明确失败或版本变更则按界面流程处理。
7. 后端在事务中以排他行锁（`FOR UPDATE`）锁定问卷元数据行，校验开放状态、口令、配额与账号资格，使用该版本编译后的规则从入口重新规范化答案并计算路径、三态、流程终点和结束语。前端提交的快照和三态不被当作可信结果。成功后原子写入答卷与幂等记录，返回回执 ID、`complete` 或 `screen_out` 以及最终结束语；仅 `complete` 增加 `complete_count`，达到上限时同事务自动关闭问卷。

提交的幂等语义是公开填写链路的核心约束：

- 成功重试同一幂等键、同版本、同渠道、同耗时和同规范化答案时返回 200 与原回执；载荷不同返回 `idempotency_conflict`。题目顺序与多选集合顺序不改变幂等摘要。
- 成功回执可跨关闭、满额、口令变更、下架、发布者禁用和版本切换重放，但 `login_once` 仍要求当前填写者身份匹配。
- `anonymous` 作用域固定为 `anonymous`，即使请求携带 Cookie 也不关联账号；`login_once` 作用域为账号 ID，并通过数据库唯一约束保证同一账号跨版本只能有一份正式记录，`screen_out` 与 `complete` 都占用该资格。
- 浏览器在 `login_once` 提交时会额外发送 `X-Expected-Account`，服务端只把它与 Cookie 认证得到的真实账号核对，不作为身份来源；不一致返回 `account_changed` 且不写库。
- 访问口令校验与公开提交都有按客户端摘要分桶的限流；口令校验按“客户端 + 问卷”限制为每分钟 20 次，题面读取和首次提交共用配额，成功幂等重放跳过口令门禁。

### 答卷、统计与导出

问卷发布后，发布者从“答卷与统计”页查看数据。后端所有报表接口都以 `owner_id` 确认问卷归属，并且一次只读取一个发布版本：省略 `version_id` 时使用当前版本，未发布问卷返回 `not_published`。`from` 含边界、`to` 不含边界，均要求带时区的 RFC3339；输出时间与自然日趋势统一按 `Asia/Shanghai (+08:00)` 展示。

主要能力由 [reports.rs](../backend/src/reports.rs) 和前端报表页共同承担：

- 答卷列表按提交时间和回执 ID 稳定排序，可按时间、渠道、结果和最短耗时过滤；`__direct__` 表示无渠道直达样本，`outcome` 只作用于列表和导出，不改变统计概览漏斗。
- 答卷详情返回该答卷绑定版本的不可变题面、规范化答案、提交时持久化的三态、流程终点、渠道和耗时；不随当前发布版本或问卷归档状态改变。
- 统计概览中，正式提交总数等于 `complete` 加 `screen_out`；完成率、甄别率、分日趋势和渠道分布覆盖全部正式提交，逐题分布、均值及“已答/适用未答/规则跳过”只统计 `complete` 样本。最短耗时过滤会排除未上报耗时或不足阈值的正式提交，并单独返回被排除份数。
- 摘要统计覆盖七种题型：选择/多选的选项频次、文本题不内嵌正文而通过独立分页接口读取、数字与评分的均值/范围及评分分布、矩阵题的逐行统计与总体均值。
- 双题交叉分析支持单选、多选、矩阵子行、有限跨度评分题和数字题，基于有效完成样本生成列联表、行/列占比与 Pearson 卡方检验；被规则跳过的样本单独计数，不进入列联分母。
- 答卷 CSV 与交叉分析 CSV 由后端直接下载，带 UTF-8 BOM，固定包含回执、终点、渠道、耗时、版本、上海时间及题目列；既有规则的版本会在题目列后增加三态列。导出对单元格执行公式注入防护，文件名只使用问卷和版本 UUID。答卷 CSV 按 `(submitted_at, id)` 键集每 500 行读取，再按顺序拼装成响应。
- 前端报表页提供“统计概览 / 交叉分析 / 答卷明细”页签、全屏课堂投屏、静默刷新、打印/PDF 导出及 CSV 下载。

### 平台治理

管理员界面只调用 `/api/admin/**`：

- 用户治理可查询用户列表并切换禁用状态；禁用会删除目标账号会话并写入审计，管理员不能修改自己。
- 问卷治理可按标题、有效状态和下架标志筛选全部问卷，查看治理详情和当前发布题面，并切换 `taken_down` 标志；下架与恢复只修改治理标志和审计，不改变问卷回收状态。下架问卷会从广场消失并阻止公开题面读取与提交，恢复后仍需满足原状态、时间、配额等回收条件。
- 审计列表可按动作、操作者 ID、目标 ID 筛选，动作包括 `disable_user`、`enable_user`、`take_down`、`restore_survey`；每次状态变化必须携带 1 至 500 个字符的原因，且状态未变化时拒绝无操作请求。

管理员的治理详情只暴露治理元数据和已发布题面；治理列表中的标题列来自 `surveys.draft.title`，但不会返回整份草稿。答卷、统计和导出仍然只对问卷拥有者开放。

## 数据模型与跨端交接

### 持久化模型

[schema.sql](../backend/src/schema.sql) 定义了全部业务约束，Entity 映射见 [entities.rs](../backend/src/entities.rs)：

| 表 | 关键内容与约束 |
| --- | --- |
| `users` | 用户 ID、唯一用户名、Argon2 密码摘要、角色（`user`/`admin`）、禁用标志和创建时间。 |
| `sessions` | `id_hash` 主键（会话秘密摘要）、所属用户、过期时间；删除用户时级联删除。 |
| `surveys` | 拥有者、状态、填写模式、开放/截止时间、有效份数上限与完成计数、访问口令摘要、公开收录与分类、下架标志、草稿 JSONB、草稿修订号、当前版本 ID、时间戳。约束保证未发布问卷没有当前版本、已发布问卷必须有当前版本和模式、公开收录必须有分类、开放时间早于截止时间等。 |
| `versions` | 问卷 ID、递增版本号、不可变题面 JSONB、发布时间；`(survey_id, id)` 被 `surveys` 的复合外键引用，保证当前版本属于同一问卷。 |
| `responses` | 回执 ID、问卷 ID、版本 ID、可选的 `respondent_id`、幂等作用域、幂等键摘要、载荷摘要、规范化答案 JSONB、流程终点、题目三态 JSONB、渠道、耗时和提交时间。唯一约束 `(survey_id, scope, key_hash)` 保证幂等，登录限次另有按 `(survey_id, respondent_id)` 的部分唯一索引。 |
| `audits` | 操作管理员、治理动作、目标 ID、原因和创建时间。 |

迁移器使用单一初始迁移直接执行 `schema.sql`，并将去掉注释和空行后的 SHA-256 摘要记录到 `schema_meta`。每次启动校验当前文件摘要与数据库记录，不一致时拒绝继续启动，除非显式设置 `SCHEMA_REBASELINE=true/1`。系统没有独立的后台关闭任务，问卷的到期与满额关闭在读取时投影于 DTO，并在写事务取得行锁后物化。

### 各端职责与交界

| 层 | 当前负责 | 交付给下一层的内容 |
| --- | --- | --- |
| `logic-core` | 文档草稿/发布校验、答案规范化、计算变量与规则、三值表达式、流程结构与事件求值、动态文本、文本 DSL 解析与格式化；维护纯领域错误码、路径、题目 ID 与行列信息。 | 强类型 `Document`、`DocumentLogic`、`FlowDefinition`、`FlowSession` 及相关错误。 |
| `logic-wasm` | 用 JSON 字符串信封包装核心函数：`{"ok": ...}` 或 `{"error": {...}}`；在 wasm32 下导出有状态 `FlowSession`。 | 浏览器可直接调用的解析、巡检、格式化、文档编译和填写会话接口；前端包装层负责把错误信封还原为 `LogicError` / `LogicTextError`。 |
| 前端 | 页面与交互、表单原文适配、路由守卫、会话恢复、本地填写草稿与未决提交、二维码海报、报表展示；通过 `FlowInputs` 把界面字符串转换为引擎需要的原生 JSON 类型，再消费快照。 | 对后端发送 `Document`、草稿修订号、回收设置和正式提交载荷；展示后端回执与统计结果。 |
| 后端 | 认证、CSRF、限流、资源和角色授权、事务与行锁、发布快照、提交幂等与配额、报表聚合、CSV、审计；在发布和提交时使用同一 `logic-core` 原生编译与求值。 | REST JSON DTO、错误信封、回执、统计报表和 OpenAPI 文档。 |
| PostgreSQL | 持久化数据并兜底强制唯一性、归属、状态、JSON 对象类型、枚举和数值范围等约束。 | 单条或事务内一致的读写结果。 |

几处关键交界如下：

- **题面格式**：前后端以同一 `Document` JSON 结构交互。前端 TypeScript 类型在 [frontend/src/types.ts](../frontend/src/types.ts) 手工镜像后端 DTO；领域核心的强类型定义在 [logic-core/src/domain.rs](../logic-core/src/domain.rs)。所有配置、答案和流程引用统一使用非零连字符 UUID（大小写十六进制均接受，拒绝无连字符与 Nil UUID），解析与序列化输出统一小写。
- **发布快照**：草稿只在 `surveys.draft` 中编辑，发布时将当前草稿复制为 `versions.document`，之后所有公开读取、提交评估、答卷详情和报表都绑定该不可变版本。
- **填写交互**：浏览器中的流程事件、路径、可见题、必填集、错误和渲染文本来自 WASM 会话快照；真正提交时只发送 `version_id`、`idempotency_key`、答案数组及可选 `channel`、`duration_ms`。后端重新从入口编译和求值，持久化最终答案、三态和 `outcome`。
- **报表数据来源**：统计、交叉分析和导出读取 `responses` 中已经持久化的 `outcome`、`question_states`、`answers`、渠道和耗时，不按当前规则重算历史答卷。
- **接口与错误**：写请求必须来自配置的 `PUBLIC_ORIGIN` 并携带 `X-CSRF-Protection: 1`；浏览器通过同源 `fetch` 自动携带 Cookie。业务错误使用 `{ "error": { "code", "message", "question_id" } }`，题目级错误可在界面定位到对应题目；内部错误仅返回通用文案和 `x-error-id` 响应头，详情写入服务端日志。OpenAPI JSON 在 `/api/openapi.json` 动态生成，前端没有代码生成客户端。
- **请求大小**：全局默认请求体上限为 1 MiB；创建问卷与保存草稿单独放宽到 8 MiB；公开提交使用领域定义的 1 MiB 上限。
- **本地作用域**：登录会话与访问口令只在内存；`localStorage` 保存主题偏好、按“问卷 + 版本 + 作用域”隔离的填写草稿事件，以及按“问卷 + 作用域”隔离的未决提交载荷。登录限次草稿和未决提交不允许降级到匿名作用域，其他账号也不能读取或恢复。

## 数据与隐私边界

- **账号凭据**：密码使用带随机盐的 Argon2id 哈希保存；会话 Cookie 中保存高熵随机秘密，数据库只保存其 SHA-256 摘要。会话 Cookie 不通过前端脚本读取，前端账号状态只在内存中。
- **访问口令**：口令只用于公开题面和首次提交的请求头校验；数据库保存按问卷 ID 加域计算的 SHA-256 摘要，管理 DTO 只返回 `has_access_code`，公开 DTO 只返回 `requires_access_code`，明文不回显。浏览器中已验证口令只驻留内存，不写入本地存储或 Cookie。
- **填写者身份与幂等秘密**：匿名提交不会关联账号，也不采集进入答卷的设备指纹或地理位置；`login_once` 在 `responses.respondent_id` 和 `scope` 中保留账号关联以执行跨版本限次，但报表列表、详情、统计和导出均不返回填写者账号、作用域、幂等键摘要或载荷摘要。幂等键和规范化载荷以 SHA-256 摘要存储，不保存原文。
- **公开面投影**：广场、公开元信息和公开题面只读取当前发布版本及必要的回收元数据，不返回发布者账号、草稿、内部配置或口令摘要。未发布草稿与已发布内容在表结构、接口和处理路径上分离。
- **报告与治理隔离**：答卷、统计和导出仅向问卷拥有者开放；管理员治理接口不提供他人答卷读取权限。治理列表只取草稿标题，治理详情提供已发布题面，不返回整份草稿。浏览器本地草稿和未决提交仍属于浏览器同源存储，其中包含填写答案正文，代码不提供本地加密。
- **传输与错误信息**：所有 API 响应统一带 `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`；CSRF 使用精确 Origin、非简单请求头且不开放 CORS。限流桶只保存当日加盐哈希后的客户端摘要，不把 IP 明文写入进程状态或日志；`TRUST_PROXY` 默认关闭，仅在显式信任代理时读取转发头。内部数据库与解析错误不出现在响应体中。
- **导出安全**：答卷与交叉分析 CSV 对所有文本单元格做公式注入防护，下载文件名只使用 UUID，不拼接用户标题或渠道。

## 当前验证方式与测试分层

仓库中的自动化验证分布在 Rust 领域核心、WASM 边界、后端 HTTP/数据层和前端 Node 测试。当前测试文档与代码均未把 Vue 页面放进真实浏览器运行，也没有“真实浏览器 + 后端”的端到端自动化用例。

| 层级 | 位置 | 运行入口 | 覆盖内容与约束 |
| --- | --- | --- | --- |
| 领域核心单元测试 | [logic-core/src/tests](../logic-core/src/tests) | `cargo test --workspace` 中的 `logic-core` 测试 | 身份解析、草稿与发布校验、答案规范化、三值与表达式、规则文档、流程结构/事件、文本 DSL、动态文本。 |
| 领域核心夹具集成测试 | [logic-core/tests](../logic-core/tests) | 同上 | 通过 `include_str!` 读取 [fixtures/survey-logic](../fixtures/survey-logic) 的共享 JSON，验证流程编译错误、事件序列、答案规范化、规则表达式、变量拓扑、文本解析与格式化。 |
| WASM 边界原生冒烟 | [logic-wasm/tests/smoke.rs](../logic-wasm/tests/smoke.rs) | 同上 | 直接调用与 WASM 导出同体的纯函数，验证 JSON 字符串信封的成功/错误互斥、非法入参归为 `invalid_syntax`、领域错误字段和行列号穿透。`FlowSession` 仅在 wasm32 导出，由前端契约测试加载实际 `.wasm` 覆盖。 |
| 后端纯内存测试 | [backend/src/tests](../backend/src/tests) | `cargo test --workspace` 中的 `questionnaire-api` 测试 | 使用显式断连数据库和测试配置验证环境配置、错误出口、CSRF、限流、认证凭据、管理员校验、问卷状态机、提交资格与幂等、报表解析/统计/CSV、卡方数学精度；协议测试通过真实 TCP 和 `axum::serve` 发送原始 HTTP，但不需要数据库。 |
| PostgreSQL 集成测试 | [pg_integration.rs](../backend/src/tests/pg_integration.rs) | 仅在设置 `TEST_DATABASE_URL` 时实际执行；未设置直接返回 | 每个用例在指定数据库创建独立 UUID schema、执行迁移与结构校验后清理。覆盖数据库约束、标题字面匹配、状态计数、登录限次唯一约束、三态 JSONB、渠道/耗时约束、真实 HTTP 创建/发布/提交、并发争抢名额不超发、筛选不占额、自动关闭、广场过滤排序与管理员下架治理闭环。 |
| 前端单元测试 | [frontend/tests/unit](../frontend/tests/unit) | `pnpm --dir frontend run test:regression`，即 `node --test` | 21 个模块：传输层请求头与错误信封、会话/主题 store、资源加载竞态、文档与流程工具、条件构建、流程图布局、填写输入适配辅助、二维码、UUID、格式化、本地作用域与未决提交、WASM 包装层错误还原。 |
| 前端集成与契约测试 | [frontend/tests/integration](../frontend/tests/integration)、[frontend/tests/contract](../frontend/tests/contract) | 同上 | 集成测试串起模板、复制矩阵题、流程插入、文本 DSL 往返和实际填写会话；契约测试在 Node 中加载 [logic-wasm 生成物](../frontend/src/wasm/pkg)，与 Rust 共用 `fixtures/survey-logic`，校验流程、文本 DSL 和输入身份在两端一致。 |
| 前端浏览器环境桩 | [browser.mjs](../frontend/tests/helpers/browser.mjs) | 被 Node 测试引入 | 只模拟被测模块读取的 `window`、`document`、`localStorage`、`matchMedia`、`history`、`fetch`、定时器和对象 URL，不启动真实浏览器。 |
| 静态与构建检查 | [frontend/package.json](../frontend/package.json) | `typecheck`、`build`、`wasm:build` | `typecheck` 运行 `vue-tsc --noEmit`；`build` 先类型检查再由 Vite 构建；`wasm:build` 用 wasm-pack 构建引擎并复制五件产物到前端源码树。 |

共享夹具目录共六份文件（`documents.json`、`expressions.json`、`flows.json`、`input-contracts.json`、`submissions.json`、`texts.json`）；前端契约测试读取其中的 `flows`、`input-contracts` 与 `texts` 三份，因此领域语义的跨端一致性由夹具和两侧测试共同确认，而不是由运行时网络同步。测试配置与启动命令应由仓库的 [README.md](../README.md) 统一说明。

## 文档导航

| 范围 | 入口 |
| --- | --- |
| 仓库入口与运行部署 | [README.md](../README.md) |
| 系统层现状（本文） | `docs/requirements-analysis.md` |
| 后端总入口 | [docs/backend-guide.md](backend-guide.md) |
| 认证与请求防护 | [docs/auth.md](auth.md) |
| 发布者问卷管理、持久化与状态机 | [docs/surveys.md](surveys.md) |
| 公开读题、正式提交、事务与回执 | [docs/submissions.md](submissions.md) |
| 校园广场与治理全链路 | [docs/governance.md](governance.md) |
| 报表服务与导出数据 | [docs/reports.md](reports.md) |
| 规则引擎入口与表达式 | [docs/survey-dsl-plan.md](survey-dsl-plan.md) |
| 问卷模型与规范化 | [docs/domain.md](domain.md) |
| 流程与动态文本 | [docs/flow.md](flow.md) |
| WASM 引擎边界 | [docs/wasm.md](wasm.md) |
| 前端总入口 | [docs/frontend-guide.md](frontend-guide.md) |
| 发布者工作台与编纂前端 | [docs/editor.md](editor.md) |
| 受访者填写前端 | [docs/fill.md](fill.md) |
| 分发与报表前端 | [docs/report-ui.md](report-ui.md) |