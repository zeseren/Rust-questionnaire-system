# 后端开发指南

本文面向开发与维护者，完整说明 `questionnaire-api`（`backend/`）与 `questionnaire-logic`（`logic-core/`）的请求链路、数据库 Schema、版本与并发锁序、数据校验与统计口径、API 路由速查以及数据库备份恢复流程。

环境配置与快速启动见 [README](../README.md)。

---

## 1. 工作区结构与模块导读

后端位于三成员 Cargo workspace 中，严格分为「HTTP 边界 → 业务用例 → 领域核心 / 数据访问 → PostgreSQL 18」：

| 位置 | 包名 / 模块 | 职责说明 |
| --- | --- | --- |
| `backend/src/main.rs`、`lib.rs` | `questionnaire-api` | 二进制入口、组合根 `run()`、共享状态 `AppState`、OpenAPI 路由合并与 `/health` |
| `backend/src/config.rs` | 配置边界 | 解析并校验环境变量（`DATABASE_URL`、`LISTEN_ADDR`、`PUBLIC_ORIGIN`、`COOKIE_SECURE` 等） |
| `backend/src/error.rs`、`http.rs` | 协议边界 | 统一错误类型 `AppError`（含 500 `X-Error-Id` 追踪）；`ApiJson` / `ApiQuery` / `ApiPath` 抽取器與 `Pagination` |
| `backend/src/security.rs`、`auth.rs` | 安全与鉴权 | 同源 `Origin` + `X-CSRF-Protection: 1` 写请求守卫、认证/提交/口令三分桶盲化 IP 固定窗口限流（口令 20 次/分钟）、`ClientIp` 提取器、按问卷加域 SHA-256 口令摘要与常量时间校验、`no-store`/`nosniff` 响应头；Argon2id 密码哈希与 Cookie Session |
| `backend/src/entities.rs`、`repository.rs` | 持久化与锁序 | 6 张表的 SeaORM Entity 定义；归属查询、`SurveyMetaRow` 元数据投影、剩余名额与回收资格校验、行锁助手 |
| `backend/src/migration.rs`、`schema.sql` | 迁移与 DDL | 唯一权威 PostgreSQL 建表 DDL（服务启动时自动执行 `Migrator::up` 与结构指纹校验） |
| `backend/src/surveys.rs` | 发布者生命周期 | 创建问卷、乐观锁草稿保存、预览、整卷复制、幂等发布、回收设置（`mode`/`is_public`/`category`/`open_at`/`deadline`/`max_responses`/`access_code` 三态更新，开启公开收录必选校园分类）、关闭/恢复（含满额拦截）/归档与删除 |
| `backend/src/plaza.rs` | 校园问卷广场 | 免登录、无行锁的 `RepeatableRead + ReadOnly` 公开目录投影（`GET /api/public/plaza`），支持 `category`、`keyword`、`sort`（`latest`/`closing_soon`/`quota_tight`）与分页，仅投影已发布版本标题/简介摘录/题数与剩余名额，绝不泄露草稿或发布者身份 |
| `backend/src/submissions.rs` | 公开填写与提交 | 免口令元信息（`GET /api/public/surveys/{id}/meta`，附 `server_now` 与剩余名额）、公开题面读取（`open_at` 与 `X-Survey-Access-Code` 核验）；`FOR UPDATE` 排他行锁防超发、路径重建、渠道与填答耗时（`duration_ms`）落库、满额自动关闭与经 Piping 插值的节点结束语回执（`POST .../responses`） |
| `backend/src/reports.rs`、`stats_math.rs` | 报表、交叉分析与导出 | 按版本、`[from, to)` 时间区间、渠道（含 `__direct__` 直达筛）、最短耗时废卷过滤（`min_duration_seconds`）与 `outcome` 筛选的答卷分页、单份详情、完成/甄别率、耗时摘要与七类题型统计（含矩阵量表 `matrix_single` 各子行频次/占比/均分与整题 `overall_mean`）、零外部依赖双题及矩阵子行（`row_sub_id`/`col_sub_id`）交叉列联表与 Pearson χ²/Cramér's V 引擎（`cross-tab` / `cross-tab.csv`）、防公式注入 CSV 导出（含矩阵子行展开列、`channel` 与 `duration_ms` 列） |
| `backend/src/admin.rs` | 平台治理 | 管理员分页查看用户/问卷/审计日志，同事务执行账号禁用/启用与问卷下架/恢复并记录原因 |
| `logic-core/src/*` | `questionnaire-logic` | 纯领域核心（`domain.rs`、`identity.rs`、`logic.rs`、`logic_document.rs`、`flow.rs`、`piping.rs`、`logic_text.rs`）；由 `backend/src/lib.rs` 通过 `pub use questionnaire_logic::domain;` 聚合再导出 |
| `logic-core/tests/`、`logic-wasm/tests/`、`backend/src/tests/` | 测试分层 | 领域契约集成测试、WASM JSON 信封边界测试与后端模块化单元/HTTP 边界测试；全部纯内存运行 |

---

## 2. PowerShell 端到端真实闭环

以下脚本在已启动后端服务（默认 `http://localhost:3000`）的前提下，演示从注册、登录、创建含六种题型的问卷、设置回收模式、发布版本、匿名幂等提交到查询统计与导出 CSV 的完整闭环：

```powershell
$Base = 'http://localhost:3000'
$Origin = 'http://localhost:5173' # 须与后端 .env 中的 PUBLIC_ORIGIN 完全一致
$WriteOpts = @{
    Headers     = @{ Origin = $Origin; 'X-CSRF-Protection' = '1' }
    ContentType = 'application/json; charset=utf-8'
    ErrorAction = 'Stop'
}
function To-Utf8Json($Obj) {
    [System.Text.Encoding]::UTF8.GetBytes(($Obj | ConvertTo-Json -Depth 20 -Compress))
}

# 1. 注册并登录发布者账号
$AuthPayload = To-Utf8Json @{
    username = 'demo_' + [guid]::NewGuid().ToString('N').Substring(0, 8)
    password = 'demo_password_123'
}
Invoke-RestMethod -Method Post -Uri "$Base/api/auth/register" @WriteOpts -Body $AuthPayload | Out-Null
Invoke-RestMethod -Method Post -Uri "$Base/api/auth/login" @WriteOpts -Body $AuthPayload -SessionVariable PubSession | Out-Null

# 2. 创建包含六类题型的问卷草稿
$Q1 = [guid]::NewGuid().ToString(); $OptA = [guid]::NewGuid().ToString(); $OptB = [guid]::NewGuid().ToString()
$Q2 = [guid]::NewGuid().ToString(); $OptC = [guid]::NewGuid().ToString(); $OptD = [guid]::NewGuid().ToString()
$Q3 = [guid]::NewGuid().ToString(); $Q4 = [guid]::NewGuid().ToString()
$Q5 = [guid]::NewGuid().ToString(); $Q6 = [guid]::NewGuid().ToString()

$Survey = Invoke-RestMethod -Method Post -Uri "$Base/api/surveys" @WriteOpts -WebSession $PubSession -Body (To-Utf8Json @{
    document = @{
        title       = '课程与工具链体验调查'
        description = '用于本机端到端接口验证。'
        purpose     = '验证六类题型、版本发布与统计导出的完整闭环。'
        thank_you   = '感谢您的参与！'
        questions   = @(
            @{ id = $Q1; title = '整体评价'; required = $true; type = 'single_choice'; options = @(@{ id = $OptA; label = '满意' }, @{ id = $OptB; label = '需改进' }) }
            @{ id = $Q2; title = '关注模块'; required = $true; type = 'multiple_choice'; min_choices = 1; max_choices = 2; options = @(@{ id = $OptC; label = 'DSL 引擎' }, @{ id = $OptD; label = '统计导出' }) }
            @{ id = $Q3; title = '一句话总结'; required = $false; type = 'text'; max_length = 200 }
            @{ id = $Q4; title = '详细建议'; required = $false; type = 'textarea'; max_length = 1000 }
            @{ id = $Q5; title = '每周使用时长（小时）'; required = $true; type = 'number'; integer = $false; min = 0; max = 168 }
            @{ id = $Q6; title = '易用性评分'; required = $true; type = 'rating'; min = 1; max = 5; min_label = '困难'; max_label = '顺畅' }
        )
    }
})
$SurveyId = $Survey.id

# 3. 设置公开匿名模式并发布 V1
Invoke-RestMethod -Method Patch -Uri "$Base/api/surveys/$SurveyId/collection" @WriteOpts -WebSession $PubSession -Body (To-Utf8Json @{
    mode = 'anonymous'; deadline = $null
}) | Out-Null
$Published = Invoke-RestMethod -Method Post -Uri "$Base/api/surveys/$SurveyId/publish" @WriteOpts -WebSession $PubSession -Body (To-Utf8Json @{
    revision = $Survey.revision
})
$VersionId = $Published.version.id

# 4. 匿名读取公开题面并提交答卷（附幂等重放验证）
$Public = Invoke-RestMethod -Uri "$Base/api/public/surveys/$SurveyId"
$SubmitPayload = To-Utf8Json @{
    version_id      = $Public.version_id
    idempotency_key = [guid]::NewGuid().ToString()
    answers         = @(
        @{ question_id = $Q1; value = $OptA }
        @{ question_id = $Q2; value = @($OptC, $OptD) }
        @{ question_id = $Q3; value = '响应迅速' }
        @{ question_id = $Q4; value = "纸本排版清晰。`n规则校验准确。" }
        @{ question_id = $Q5; value = 12.5 }
        @{ question_id = $Q6; value = 5 }
    )
}
$Receipt1 = Invoke-RestMethod -Method Post -Uri "$Base/api/public/surveys/$SurveyId/responses" @WriteOpts -Body $SubmitPayload
$Receipt2 = Invoke-RestMethod -Method Post -Uri "$Base/api/public/surveys/$SurveyId/responses" @WriteOpts -Body $SubmitPayload
# $Receipt1.receipt_id 与 $Receipt2.receipt_id 完全相同（首次 201，重试 200）

# 5. 查看分版本统计与答卷详情
$Stats = Invoke-RestMethod -Uri "$Base/api/surveys/$SurveyId/statistics?version_id=$VersionId" -WebSession $PubSession
$Stats | Select-Object version_number, total_count, timezone
```

---

## 3. 数据库 Schema、版本隔离与并发控制

### 3.1 六张核心业务表（`backend/src/schema.sql`）

| 表名 | 核心字段与数据库级约束 |
| --- | --- |
| `users` | `id` (UUID PK)、唯一小写 `username`、Argon2id `password_hash`、`role` (`user`/`admin`)、`disabled`、`created_at` |
| `sessions` | `id_hash` (SHA-256 PK)、`user_id` (FK → `users`，级联删除)、`expires_at` |
| `surveys` | `id` (UUID PK)、`owner_id` (FK → `users`)、`status` (`unpublished`/`collecting`/`closed`/`archived`)、`mode` (`anonymous`/`login_once`)、`is_public`（布尔，是否公开收录至校园问卷广场）、`category`（五大校园分类枚举，与 `is_public` 构成数据库级约束：公开时非空）、`open_at`（定时开放，约束 `open_at < deadline`）、`deadline`、`max_responses`（`1..=1000000`）、`complete_count`（已收 `complete` 样本物化计数）、`access_code_hash`（64 位 SHA-256 摘要）、`taken_down`、`draft` (JSONB)、`revision` (乐观锁版本号)、`current_version_id` |
| `versions` | `id` (UUID PK)、`survey_id` (FK → `surveys`)、`number` (递增版本号，`(survey_id, number)` 唯一)、不可变快照 `document` (JSONB)、`published_at`；与 `surveys(id, current_version_id)` 构成复合外键 |
| `responses` | `id` (回执 UUID PK)、`survey_id`、`version_id`（复合外键 → `versions(survey_id, id)`）、`respondent_id`（部分唯一索引 `responses_once_per_account(survey_id, respondent_id) WHERE respondent_id IS NOT NULL`）、`scope`、`key_hash`（`UNIQUE (survey_id, scope, key_hash)`）、`payload_hash`、`answers` (JSONB)、`outcome`（`complete`/`screen_out`）、`question_states` (JSONB 三态)、`channel`（`varchar(32)`，非空白且无控制字符，配部分索引 `responses_version_channel_time`）、`duration_ms`（`bigint`，`0..=604800000` 即最多 7 天，配索引 `responses_version_duration_time`）、`submitted_at` |
| `audits` | `id` (UUID PK)、`actor_id`、`action` (`disable_user`/`enable_user`/`take_down`/`restore_survey`)、`target_id`、`reason` (1–500 字符)、`created_at` |

### 3.2 草稿 `revision` 与发布版本 `version`

1. **草稿乐观锁**：`surveys.revision` 从 `1` 起始，每次 `PUT /api/surveys/{id}/draft` 保存成功后递增。保存与发布均需传入客户端持有的 `revision`，不匹配时返回 `409 revision_conflict`。
2. **发布顺序与幂等重放**：`POST /api/surveys/{id}/publish` 在持锁事务内校验可编辑状态、`revision` 一致性及 `mode` 非空后，先比对当前草稿与 `current_version_id` 指向的版本内容——若完全相同则直接返回 `200 OK` 与当前版本（不新增版本号，且先于发布内容校验）；否则执行 `Document::prepare_publish()`，插入 `versions` 新行（`number = max + 1`）并更新 `current_version_id`，返回 `201 Created`。
3. **状态正交性**：
   - 定时开放时间（`open_at > now`）**不改变**数据库 `surveys.status`（仍为 `collecting`）；`/meta` 正常返回 `200` 与 `server_now` 供前端倒计时，题面读取与首次提交拦截并返回 `409 not_yet_open`。
   - 截止时间（`deadline <= now`）或有效份数满额（`complete_count >= max_responses`）后，问卷读取状态按 `closed` 处理；达到上限的最后一份 `complete` 提交会在同事务内将 `status` 落库置为 `closed`。后续延长/清空 `deadline` 或调高/清空 `max_responses` 不会自动重开回收，必须显式调用 `POST .../resume`（若仍过期或仍满额分别返回 `409 deadline_expired` / `409 quota_reached`）。
   - 管理员下架标志 `taken_down` 与发布者的 `status` 相互独立：发布者 `resume` 不会解除 `taken_down`，管理员恢复问卷也不会自动开启已关闭或已归档的问卷。

### 3.3 并发控制与无锁只读查询

- **排他行锁与防超发**：发布者修改问卷（保存草稿、发布、更新回收设置、关闭/恢复/归档）与公开提交答卷均在事务内对目标 `surveys` 元数据行（`SurveyMetaRow`，不含 1 MiB `draft` 列）加 `FOR UPDATE` 排他锁。公开提交先 `INSERT INTO responses` 再在 `outcome == Complete` 时原子更新 `surveys.complete_count`（满额时同事务置 `status = 'closed'`），杜绝 PostgreSQL `Read Committed` 下的写偏斜超发，且唯一约束冲突回滚绝不污染计数。
- **无锁只读查询**：公开元信息（`GET /api/public/surveys/{id}/meta`）、公开读题面（`GET /api/public/surveys/{id}`）、问卷列表、答卷列表、统计、CSV 导出与管理员列表直接通过连接池执行无锁查询（版本列表使用 `RepeatableRead + ReadOnly` 快照），不持有行锁。已发布版本命中进程内有界 LRU `VersionCache`，列表查询通过 JSONB 字段投影（`cast_json_field("title")`）仅读取标题，不反序列化整份 `Document`。

### 3.4 幂等提交判定流程

`POST /api/public/surveys/{id}/responses` 按以下顺序处理：

1. 先在边界校验 `idempotency_key` 必须为标准随机 UUIDv4 或时间有序 UUIDv7、可选 `channel` 为 `1..=32` 个非控制 Unicode 字符且首尾无空白、可选 `duration_ms` 位于 `0..=604_800_000` 毫秒区间（违例均返回 `422`）。
2. 开启事务并对 `surveys` 元数据行加 `FOR UPDATE` 排他锁后，由真实 Cookie 得到认证身份：登录限次模式解析出 `respondent_id`，匿名模式绝不解析 Cookie；浏览器声明的 `X-Expected-Account` 只在认证之后做条件校验——存在该头时，其值必须是合法 UUID 且与真实 `respondent_id` 完全一致，否则返回 `409 account_changed`，不查询回执、不写入任何答卷数据。
3. 计算幂等作用域 `scope`（匿名模式固定为 `"anonymous"`，登录限次模式为认证后的填写者用户 UUID）与 `key_hash = SHA256(idempotency_key)`，查询 `(survey_id, scope, key_hash)` 是否已有历史记录。
4. **仅当无历史记录（首次新提交）时**：校验发布者未禁用、回收可用（未下架、`collecting`、未过 `deadline`、未达 `max_responses`）、已到 `open_at`（否则 `409 not_yet_open`）；若启用门禁口令，常量时间核验 `X-Survey-Access-Code`（失败先消费 `(盲化 IP, survey_id)` 每分钟 20 次的 `access_codes` 限流桶再返回 `403 invalid_access_code`）；校验 `login_once` 唯一资格与 `version_id == current_version_id`（不一致返回 `409 version_changed`）。已有历史记录且 `version_id` 一致的重放跳过口令、开放时间、截止、满额与关闭拦截。
5. 使用目标版本的不可变 `PublishedVersion` 执行 `evaluate_submission`，得到规范化答案、三态 `question_states`、`outcome` 与经 Piping 插值求值后的结束语 `end_message`（按「节点自定义文案 > 问卷 `thank_you`（仅 `complete`）> 系统默认文案」解析为 `SubmissionReceipt.message`），将 `(version_id, answers, channel, duration_ms)` 流式计算 `payload_hash`。
6. 若命中历史记录且 `payload_hash` 一致，返回 `200 OK` 与原 `receipt_id`、`outcome` 与 `message`；若 `payload_hash` 不同，返回 `409 idempotency_conflict`；若为首次提交，先执行 `INSERT INTO responses`，成功且 `outcome == Complete` 时同事务更新 `surveys.complete_count`（并在达 `max_responses` 时置 `status = 'closed'`），提交事务返回 `201 Created`。

### 3.5 结构指纹与启动期校验

`backend/src/schema.sql` 是唯一权威 DDL，但迁移只执行一次（`seaql_migrations` 记录版本），已存在的表不会随文件更新。因此迁移在首次建库时把 `schema.sql` 的归一化 SHA-256（去掉 `--` 注释与空行）写入 `schema_meta` 表，之后**每次启动**（`serve`、`migrate`、`create-admin`）在 `Migrator::up` 之后由 `migration::verify_schema` 比对一次：

| 情形 | 行为 |
| --- | --- |
| 指纹一致 | 正常启动 |
| `schema.sql` 已变更，指纹不一致 | 启动失败，提示重建开发库或重新基线 |
| 库由旧版本创建，缺少 `schema_meta` | 启动失败，提示对齐后重新基线或重建 |

处理办法：开发库直接执行 `./start.ps1 -ResetDb` 重建；确实要保留数据时，先手动把结构对齐（或确认当前结构就是目标结构），再以 `SCHEMA_REBASELINE=1` 启动一次，让迁移记录新指纹并输出一条 `WARN` 日志。

`migration.rs` 的单元测试锁定“注释与空行变化不影响指纹、结构变化必然改变指纹”；改写语句本身（包括换行拆句、行内空格）仍会改变指纹，这是有意的。开关只认 `1`/`true`（关闭用 `0`/`false` 或不设置），其它取值在启动时报错。

---

## 4. 数据校验、统计与 CSV 导出口径

### 4.1 身份、文本与数值契约

- **严格 UUID 身份**（`logic-core/src/identity.rs`）：配置中的题目、选项、计算变量、规则、流程节点，以及作答中的 `question_id` 与选择题选项值，统一只接受 **36 字节、非全零、小写连字符 UUID**。
- **文本与空白**：长度按 Unicode 标量值（`str::chars().count()`）统计；空白判定遵循 Unicode `White_Space`（`U+0085` 为空白，`U+FEFF` 为非空白内容）；全面拒绝含 `U+0000` (NUL) 的字符串。
- **数值语义**：统一使用有限 `f64`（IEEE 754 binary64），拒绝 `NaN` 与 `Infinity`；`1` 与 `1.0`、`-0.0` 与 `0.0` 归一为同一数值 `0.0`；评分题分值同时受 `i32` 与题面闭区间 `[min, max]` 约束。

### 4.2 分版本三态统计、渠道与耗时废卷过滤口径

统计（`GET /api/surveys/{id}/statistics`）、双题交叉分析（`GET /api/surveys/{id}/cross-tab`）、文本回答分页、答卷列表与导出共用同一 `ReportFilter`：单个发布版本（默认当前版本）、左闭右开时间区间 `[from, to)`（RFC3339，精度至微秒；展示时区固定为 `Asia/Shanghai` `+08:00`）、可选渠道筛选 `channel`（传 `__direct__` 匹配 `channel IS NULL`）以及可选最短填答耗时过滤 `min_duration_seconds`（`0..=86_400` 秒，超限返回 `422`；大于 `0` 时按 SQL `duration_ms >= min_duration_seconds * 1000` 自动排除 `duration_ms IS NULL` 与过快样本）。答卷分页列表与 CSV 导出额外支持按 `outcome`（`complete` / `screen_out`）筛选，统计概览忽略 `outcome` 以保持完整完成/甄别漏斗：

- **完成/甄别漏斗、废卷计数与耗时摘要**：`total_count = complete_count + screen_out_count`；`completion_rate` 与 `screen_out_rate` 在 `total_count == 0` 时为 `null`；`excluded_fast_count` 统计同版本、同时间与渠道范围内因未达到 `min_duration_seconds` 被排除的正式提交数；`duration_summary` 针对过滤后 `complete` 样本中的非空 `duration_ms` 返回 `{ count, mean_ms, median_ms, min_ms, max_ms }`；`trend`（`DailyCount`）按上海自然日同时返回 `count`、`complete_count` 与 `screen_out_count`；`channels`（`ChannelCount`）按总提交数降序返回各渠道（含 `channel: null` 直达）的构成。
- **三态恒等式**：直接读取提交时持久化的 `question_states`（不重算规则）：
  - `answered`（已答）、`unanswered`（路径内适用但未答）、`skipped`（被显示规则或分支跳过）。
  - 各题仅统计 `outcome = complete` 样本，恒满足：`applicable_count = answered_count + unanswered_count`，且 `complete_count = applicable_count + skipped_count`。
- **分母与空值**：选择题选项 `proportion = count / answered_count`（当 `answered_count == 0` 时返回 `null`）；数字题与评分题的均值/最值仅对 `answered` 样本计算（含合法 `0` 值，无有效回答时返回 `null`）；矩阵量表题（`matrix_single`）返回列元信息 `columns`（含 `score`）、各子行 `rows`（含子行 `answered_count`/`unanswered_count`、各列频次占比与按列分值计算的算术均值 `mean`）以及整题 `overall_mean`。

### 4.3 双题与矩阵子行交叉列联分析及 Pearson 卡方独立性检验（`backend/src/stats_math.rs`）

`GET /api/surveys/{id}/cross-tab` 与 `GET /api/surveys/{id}/cross-tab.csv` 复用 `ReportFilter` 并新增必填 `row_question_id`、`col_question_id` 及可选矩阵子行 `row_sub_id`、`col_sub_id`，在无锁只读查询后通过 `tokio::task::spawn_blocking` 执行纯 Rust 零外部依赖统计计算：

- **题型边界**：两题须属于同一发布版本；行题支持 `single_choice`、`multiple_choice`、矩阵量表子行（`matrix_single` 须配合 `row_sub_id`）与跨度 `max - min <= 20` 的 `rating`；列题额外支持 `number`（仅输出分组数值统计，不生成列联分类桶）；同一矩阵题允许不同子行（`row_sub_id != col_sub_id`）交叉，文本题或相同维度自身交叉返回 `422`。
- **三态剔除恒等式**：仅纳入过滤后的 `outcome = complete` 样本；任一题 `question_states == skipped` 一律计入 `excluded_skipped_count` 并彻底排除，严格满足 `complete_count == excluded_skipped_count + both_applicable_count` 与 `both_applicable_count == unanswered_either_count + joint_answered_count`。
- **列联与分组数值统计**：输出单元格 `count`、`row_proportion`、`col_proportion`、`total_proportion` 及互斥场景下的 `expected_count`；当列题为 `number`、`rating` 或 `matrix_single`（按量表列 `score`）时，按行组通过 Welford 在线算法输出 `count`、`mean`、样本标准差 `std_dev`（分母 `n - 1`）、`median`、`min`、`max`。
- **Pearson χ²、精确 p 值与 Cochran 提醒**：仅当两题均为互斥分类（非 `multiple_choice`、非 `number`）且剔除零边缘行列后有效规模 $\ge 2 \times 2$ 时计算卡方；通过 Lanczos `ln_gamma`（$g=7, n=9$）配合分段正则化上不完全伽马函数 $Q(df/2, \chi^2/2)$（$x < a + 1$ 走幂级数 $1 - P$，$x \ge a + 1$ 走改进 Lentz 连分式）计算精确上尾 $p$ 值及 Cramér's $V$；当最小期望频数 $< 1$ 或超过 $20\%$ 单元格期望频数 $< 5$ 时输出 Cochran 中文警告；含多选题、数字列题或有效行列不足时返回 `chi_square = null` 并附中文 `chi_square_note`。

### 4.4 CSV 导出与电子表格公式注入防护

- **答卷导出（`export.csv`）**：以 UTF-8 BOM（`EF BB BF`）开头、CRLF 换行；表头依次为 `receipt_id`、`outcome`、`channel`、`duration_ms`、`version_id`、`version_number`、`submitted_at (Asia/Shanghai +08:00)`，随后为每道题的 `标题 [题目 UUID]`（矩阵量表题按子行展开为各子行选列文本及分值列；有规则版本紧跟 `状态 [题目 UUID]` 列）。多选题答案编码为单个单元格内的 JSON 字符串数组。
- **交叉表导出（`cross-tab.csv`）**：同样以 UTF-8 BOM 开头，依次输出「样本三态与过滤说明」「列联频次与行/列/总占比与期望频数」「分组数值统计（若适用）」「Pearson 卡方检验摘要」四段。
- **公式防护（`formula_safe`）**：答卷与交叉表 CSV 的所有单元格（含表头、选项与 `channel`）若在去除前导空白、控制字符或不可见格式符后以 `=`、`+`、`-`、`@` 开头，自动前置单引号 `'` 防护电子表格公式注入。

---

## 5. API 路由与错误码速查

完整 OpenAPI 3.1 规范可在启动服务后访问 `GET /api/openapi.json` 获取。

### 5.1 路由总表

| 模块 | 方法 | 路径 | 说明 |
| --- | --- | --- | --- |
| 系统 | `GET` | `/health`、`/api/openapi.json` | 数据库就绪探针、OpenAPI 3.1 文档 |
| 认证 | `POST` | `/api/auth/register`、`/api/auth/login`、`/api/auth/logout` | 注册普通用户、登录下发 Cookie、退出销毁当前 Session |
| 认证 | `GET` / `PUT` | `/api/auth/me`、`/api/auth/password` | 获取当前登录用户、修改密码并撤销该账号全部 Session |
| 问卷 | `GET` / `POST` | `/api/surveys`、`/api/surveys/counts` | 本人问卷分页列表（支持 `title`、`status`）、四种有效状态聚合计数 / 创建新问卷草稿 |
| 问卷 | `GET` / `DELETE` | `/api/surveys/{id}` | 获取问卷详情与草稿 / 删除从未发布的草稿 |
| 问卷 | `PUT` / `GET` | `/api/surveys/{id}/draft`、`/api/surveys/{id}/preview` | 保存草稿（校验 `revision`）/ 预览已保存草稿与发布校验结果 |
| 问卷 | `POST` | `/api/surveys/{id}/copy`、`/api/surveys/{id}/publish` | 复制为全新草稿 / 发布指定 `revision` 为不可变版本 |
| 问卷 | `GET` | `/api/surveys/{id}/published-title` | 读取本人当前发布版本的海报标题，未发布时返回 404 |
| 问卷 | `PATCH` | `/api/surveys/{id}/collection` | 只提交改动的字段。`mode` 首次发布后冻结，`is_public` 开启时必选 `category`，`category`、`open_at`、`deadline`、`max_responses` 与 `access_code` 可传 null 清空。时间截断到微秒 |
| 问卷 | `POST` | `/api/surveys/{id}/close`、`.../resume`、`.../archive` | 关闭回收 / 显式恢复回收（校验未到期且未满额）/ 不可撤销归档 |
| 报表 | `GET` | `/api/surveys/{id}/versions`、`.../responses`、`.../responses/{receipt_id}` | 版本列表、支持 `channel`/`min_duration_seconds`/`outcome` 筛选的答卷分页、含原版本题面/渠道/耗时的答卷详情 |
| 报表 | `GET` | `/api/surveys/{id}/statistics`、`.../questions/{qid}/responses`、`.../export.csv` | 分版本漏斗/耗时摘要/趋势/渠道/七类题型逐题统计（含矩阵量表各子行分布与总均分）、支持废卷过滤的文本题分页回答、含矩阵展开列、`channel` 与 `duration_ms` 列的 UTF-8 CSV 导出 |
| 报表 | `GET` | `/api/surveys/{id}/cross-tab`、`.../cross-tab.csv` | 双题与矩阵子行（`row_sub_id`/`col_sub_id`）交叉列联表、分组数值统计、Pearson χ²/Cramér's V 独立性检验（JSON）及 UTF-8 BOM 防公式注入 CSV 导出 |
| 广场 | `GET` | `/api/public/plaza` | 免登录、无行锁只读校园问卷广场目录（支持 `category`/`keyword`/`sort`/`page`/`page_size`，返回 `server_now`、已发布版本投影与 `remaining_responses`） |
| 公开 | `GET` / `POST` | `/api/public/surveys/{id}/meta`、`/api/public/surveys/{id}`、`.../responses` | 免口令元信息与 `server_now` / 校验开放时间与 `X-Survey-Access-Code` 后读取题面 / 防超发幂等提交 |
| 治理 | `GET` / `PATCH` | `/api/admin/users`、`/api/admin/users/{id}` | 用户分页列表 / 禁用或启用账号（必填 `reason`） |
| 治理 | `GET` / `PATCH` | `/api/admin/surveys`、`/api/admin/surveys/{id}` | 问卷治理列表、查看已发布题面 / 下架或恢复问卷（必填 `reason`） |
| 治理 | `GET` | `/api/admin/audits` | 治理审计日志分页列表 |

### 5.2 错误响应契约

所有错误均返回结构化信封 `{"error":{"code":"...","message":"...","question_id":null}}`：

| HTTP 状态码 | 典型 `code` | 触发场景 |
| --- | --- | --- |
| `400 Bad Request` | `invalid_json`、`invalid_path`、`invalid_query` | JSON 语法/类型不匹配、包含未知字段、非规范 UUID |
| `401 Unauthorized` | `unauthorized` | 未登录、Session 过期或被撤销、密码错误 |
| `403 Forbidden` | `csrf_rejected`、`forbidden`、`account_disabled`、`invalid_access_code` | `Origin` 不匹配或缺少 `X-CSRF-Protection: 1`、非管理员访问 `/api/admin/*`、访问口令错误或未提供 |
| `404 Not Found` | `not_found` | 资源不存在或不属于当前发布者 |
| `409 Conflict` | `revision_conflict`、`mode_frozen`、`version_changed`、`idempotency_conflict`、`already_submitted`、`account_changed`、`not_yet_open`、`quota_reached`、`deadline_passed`、`collection_closed` | 草稿修订号过期、首次发布后改模式、提交版本已过期、同幂等键载荷不同、登录限次已交过、浏览器声明账号与真实 Cookie 身份不一致、未到开放时间、有效份数已满额或未扩容尝试恢复、已过截止时间或回收已关闭 |
| `413 Payload Too Large` | `body_too_large` | 请求体超过 `1 MiB`（`MAX_SUBMISSION_BYTES`，草稿接口为 `8 MiB`） |
| `422 Unprocessable Entity` | `validation_failed` | 题面/规则/流程/答案/时间窗/限额/口令格式/渠道校验未通过（题目级错误携带 `question_id`） |
| `429 Too Many Requests` | `rate_limited` | 触发认证、公开提交或访问口令校验（20 次/分钟）固定窗口限流 |
| `500 Internal Server Error` | `internal_error` | 内部异常（响应头附带 `X-Error-Id`，不泄露 SQL/ORM 原文） |
| `503 Service Unavailable` | `not_ready` | `/health` 探测数据库不可达 |

---

## 6. 测试结构

测试按「模块内单元 → 跨模块契约 → 边界信封」三档组织，`cargo test --locked --workspace` 全部执行，无需数据库或环境变量：

| 目标 / 文件 | 覆盖内容 |
| --- | --- |
| `logic-core/src/tests/{identity,domain,logic,logic_document,flow,piping,logic_text}.rs` | 模块内部不变量：身份严格解析、表达式类型检查与三值求值、变量拓扑排序、流程状态机、动态文本插值与支配校验、文本 DSL 词法与格式化 |
| `logic-core/tests/domain.rs` | 文档与答案的草稿/发布校验、容量边界与题目级错误定位 |
| `logic-core/tests/logic.rs` | 与 `fixtures/survey-logic/expressions.json` 共读的单表达式语义 |
| `logic-core/tests/flow.rs` | 与 `fixtures/survey-logic/flows.json` 共读的前向流程、改答清理与路径重建 |
| `logic-core/tests/logic_text.rs` | 与 `fixtures/survey-logic/texts.json` 共读的文本 DSL 解析、错误行列与格式化往返 |
| `logic-wasm/tests/smoke.rs` | WASM JSON 字符串信封：成功值解码、错误对象字段与领域错误分类穿透 |
| `backend/src/tests/config.rs` | 环境变量解析、默认值与非法值边界 |
| `backend/src/tests/error_and_http.rs` | `AppError` 信封、状态码映射、抽取器与分页参数 |
| `backend/src/tests/security_and_router.rs` | CSRF/Origin 守卫、固定窗口限流、安全响应头与路由合并 |
| `backend/src/tests/auth_and_admin.rs` | 纯策略与 DTO 边界：用户名/密码规则、Argon2id 哈希验证、Session Cookie 解析与生成、管理员角色与治理原因校验 |
| `backend/src/tests/surveys_and_submissions.rs` | 纯策略与契约：有效状态计算、实体枚举与 `schema.sql` 对齐、回收资格优先级、定时开放/满额/口令校验、乐观锁与状态转移矩阵、模式冻结、UUIDv4/UUIDv7 幂等键、渠道与耗时（`duration_ms`）校验及提交载荷哈希 |
| `backend/src/tests/stats_math.rs` | 纯数学交叉分析单元测试：教材卡方真值表（误差 `< 1e-9`）、Cochran 低期望预警边界、三态跳过剔除恒等式、零边缘行列剔除、Welford 分组数值统计与多选/数字题禁卡方说明 |
| `backend/src/tests/reports.rs` | 三态统计恒等式、完成/甄别率、`min_duration_seconds` 废卷过滤与耗时摘要、双序列趋势、渠道聚合与 `__direct__` 筛选、交叉表 JSON/CSV/OpenAPI 边界及防公式注入 CSV（含 `channel` 与 `duration_ms` 列） |
| `backend/src/tests/pg_integration.rs` | 设置 `TEST_DATABASE_URL` 后，在独立 schema 中验证 PostgreSQL 18 的标题筛选、耗时约束、限次唯一性及真实 HTTP 并发抢名额、满额关闭和回执重放。测试账号需要创建 schema 的权限 |

编写约定：单元测试只验证本模块不变量，跨模块语义放进 `logic-core/tests/` 的契约集成测试，服务端真实 HTTP 路由与中间件行为在 `backend/src/tests/` 断言，避免同一路径被多层重复覆盖。

---

## 7. 数据库备份与独立恢复

1. **导出自定义格式备份**（勿通过 PowerShell 文本管道重定向二进制流）：
   ```powershell
   pg_dump -h 127.0.0.1 -p 5432 -U questionnaire -d questionnaire -W -Fc -f questionnaire.dump
   ```
2. **恢复至全新独立空库**（目标库预先由 `createdb` 创建且不跑应用迁移）：
   ```powershell
   createdb -h 127.0.0.1 -p 5432 -U postgres -W --owner=questionnaire --encoding=UTF8 --template=template0 --locale=C questionnaire_restore
   pg_restore -h 127.0.0.1 -p 5432 -U questionnaire -d questionnaire_restore -W --exit-on-error --no-owner --no-privileges questionnaire.dump
   ```
3. **核对**：比对源库与恢复库的 `users`、`surveys`、`versions`、`responses`、`audits` 行数及分版本统计结果。备份文件包含密码哈希、Session 摘要与完整答卷，须按敏感数据严格限制访问权限。
