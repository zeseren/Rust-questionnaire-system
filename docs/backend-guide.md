# 后端开发指南

`backend/` 是 Cargo workspace 中的 `questionnaire-api` crate，采用 Rust 2024 edition，提供基于 Axum 与 SeaORM 的 HTTP JSON API。后端不直接实现表达式、流程或题面规范化逻辑，而是复用 `logic-core`（包名 `questionnaire-logic`）导出的领域模型；`backend/src/lib.rs` 通过 `pub use questionnaire_logic::domain;` 再导出该模块。

环境配置、依赖安装、数据库启动与生产部署见 [README](../README.md)。各业务域的详细接口与规则见本文末尾的[业务模块导航](#业务模块导航)。

## 1. 模块结构

| 路径 | 职责 |
| --- | --- |
| `backend/src/main.rs` | 二进制入口，仅调用 `questionnaire_api::run()` |
| `backend/src/lib.rs` | 组合根、配置与数据库初始化、迁移执行、子命令分发、路由装配、OpenAPI 生成、健康检查、优雅停机 |
| `backend/src/config.rs` | 环境变量解析与启动期配置校验 |
| `backend/src/http.rs` | `ApiJson` / `ApiQuery` / `ApiPath` 抽取器、分页参数与分页响应类型 |
| `backend/src/error.rs` | 统一错误类型 `AppError`、错误响应结构与内部错误日志标识 |
| `backend/src/security.rs` | 请求守卫、CSRF 校验、固定窗口限流、客户端地址归一化、访问口令摘要与比较 |
| `backend/src/migration.rs`、`backend/src/schema.sql` | 唯一数据库结构与迁移入口、结构指纹校验 |
| `backend/src/entities.rs` | 六张业务表的 SeaORM Entity 与强类型枚举 |
| `backend/src/repository.rs` | 共享归属查询、行锁、版本缓存、草稿标题投影、回收资格校验 |
| `backend/src/auth.rs` | 注册、登录、退出、当前用户、改密、Session 清理与管理员创建入口 |
| `backend/src/surveys.rs` | 发布者问卷管理接口 |
| `backend/src/submissions.rs` | 公开问卷读取与正式提交接口 |
| `backend/src/plaza.rs` | 校园问卷广场公开目录接口 |
| `backend/src/reports.rs`、`backend/src/stats_math.rs` | 答卷列表、统计、交叉分析与 CSV 导出 |
| `backend/src/admin.rs` | 管理员治理接口与审计记录 |
| `backend/src/tests/` | 后端单元测试、HTTP 边界测试与真实 PostgreSQL 集成测试 |

`logic-core` 与 `logic-wasm` 的职责分别见 [domain.md](domain.md)、[flow.md](flow.md)、[survey-dsl-plan.md](survey-dsl-plan.md) 与 [wasm.md](wasm.md)。

## 2. 组合根与启动流程

### 2.1 `run()` 的初始化顺序

`backend/src/lib.rs` 中的 `run()` 按以下固定顺序启动：

1. 调用 `dotenvy::dotenv()` 加载仓库目录的 `.env`。文件不存在时继续；文件存在但读取失败时直接返回“无法读取 .env”错误。
2. 初始化 `tracing_subscriber`。过滤级别读取 `RUST_LOG`；未配置时使用 `questionnaire_api=info`，并关闭日志中的 target 展示。
3. 通过 `Config::from_env()` 解析全部配置。
4. 创建 SeaORM PostgreSQL 连接池：最多 10 个连接、最少 1 个连接、连接超时 5 秒、获取连接超时 5 秒、关闭 SQLx 日志。
5. 执行 `migration::Migrator::up(&db, None)` 应用迁移。
6. 执行 `migration::verify_schema(&db)` 校验数据库结构与 `schema.sql` 指纹一致。
7. 解析命令行参数并执行 `serve`、`migrate` 或 `create-admin`。

配置错误、数据库连接失败、迁移失败或结构指纹不一致都会中止启动，不会自动切换数据库或绕过校验。

### 2.2 子命令

| 命令 | 行为 |
| --- | --- |
| `questionnaire-api` 或 `questionnaire-api serve` | 启动 HTTP 服务 |
| `questionnaire-api migrate` | 完成迁移与结构校验后记录日志、关闭数据库连接并退出 |
| `questionnaire-api create-admin` | 从进程环境变量读取 `ADMIN_USERNAME` 与 `ADMIN_PASSWORD`，调用 `auth::create_admin` 创建管理员，随后关闭数据库连接并退出 |
| 其他参数 | 返回用法错误：`用法: questionnaire-api [serve\|migrate\|create-admin]` |

`create-admin` 和 `migrate` 同样会先执行数据库连接、迁移与结构校验。`create-admin` 只接受无附加参数的精确命令形式。

### 2.3 共享状态 `AppState`

`AppState` 是各路由处理函数共享的可克隆状态，包含四个字段：

| 字段 | 类型 | 用途 |
| --- | --- | --- |
| `db` | `DatabaseConnection` | PostgreSQL 连接池 |
| `config` | `Arc<Config>` | 启动时校验后的配置 |
| `limits` | `Arc<Limits>` | 进程内固定窗口限流桶与每日盐 |
| `versions` | `Arc<repository::VersionCache>` | 已发布版本编译结果的有界缓存 |

### 2.4 服务监听与停机

`serve` 模式下：

- 绑定 `Config.listen` 指定的 TCP 地址，监听失败返回错误。
- 启动后台任务 `auth::purge_expired_sessions_loop`，立即完成第一次等待后每 10 分钟清理一次过期 Session；清理失败只记录日志。
- 使用 `axum::serve` 并启用 `ConnectInfo<SocketAddr>`，以便请求守卫读取 TCP 对端地址。
- 等待停机信号：Unix 上同时监听 `Ctrl+C` 与 `SIGTERM`；若 `SIGTERM` 注册失败，会记录错误并只等待 `Ctrl+C`。其他平台等待 `Ctrl+C`。
- 优雅停机完成后中止 Session 清理任务并关闭数据库连接。

### 2.5 配置项

`Config::from_env()` 与 `Config::from_lookup()` 使用同一套解析逻辑；测试可通过查找表注入环境值。必填项缺失、值格式错误或配置间矛盾都会返回启动错误。

| 环境变量 | 必填 | 默认值 | 校验与含义 |
| --- | --- | --- | --- |
| `DATABASE_URL` | 是 | — | 必须是合法 PostgreSQL URL，协议仅允许 `postgres` 或 `postgresql` |
| `LISTEN_ADDR` | 否 | `127.0.0.1:3000` | 必须解析为 IP 与端口 |
| `PUBLIC_ORIGIN` | 否 | `http://localhost:3000` | 必须是无路径、无查询串、无末尾斜杠的 `http` 或 `https` origin；规范化 origin 必须与原始字符串一致 |
| `COOKIE_SECURE` | 否 | `false` | 布尔值；HTTPS 部署必须为 `true`，HTTP 部署不能为 `true` |
| `ALLOW_INSECURE_HTTP` | 否 | `false` | 布尔值；非本机 `http` origin 必须显式开启，开启后启动时记录警告 |
| `TRUST_PROXY` | 否 | `false` | 布尔值；仅在为 `true` 时读取 `X-Forwarded-For` / `X-Real-IP` |
| `SESSION_TTL_SECONDS` | 否 | `86400` | 整数秒，范围 `1..=2_592_000` |
| `AUTH_REQUESTS_PER_MINUTE` | 否 | `60` | 正整数；认证限流桶每分钟次数（`config.rs` 字段注释仍写作“单实例”，实际在 `security.rs` 按盲化客户端 IP 分桶） |
| `SUBMISSIONS_PER_MINUTE` | 否 | `600` | 正整数；公开提交限流桶每分钟次数（`config.rs` 字段注释仍写作“单实例”，实际在 `security.rs` 按（盲化客户端 IP，问卷 ID）分桶） |

`ADMIN_USERNAME` 与 `ADMIN_PASSWORD` 不进入 `Config`，仅在执行 `create-admin` 子命令时直接读取进程环境变量。

## 3. 路由装配与 OpenAPI

### 3.1 路由合并

`backend/src/lib.rs` 中 `router(state)` 使用 `utoipa_axum::router::OpenApiRouter` 合并以下子路由，并返回统一的 `Router<AppState>`：

| 路由模块 | 处理路径范围 |
| --- | --- |
| `auth::router()` | `/api/auth/register`、`/api/auth/login`、`/api/auth/logout`、`/api/auth/me`、`/api/auth/password` |
| `surveys::router()` | `/api/surveys`、`/api/surveys/counts`、`/api/surveys/{id}` 及其草稿、预览、复制、发布、回收设置、关闭、恢复、归档、版本、已发布标题等子路径 |
| `submissions::router()` | `/api/public/surveys/{id}`、`/api/public/surveys/{id}/meta`、`/api/public/surveys/{id}/responses` |
| `plaza::router()` | `/api/public/plaza` |
| `reports::router()` | `/api/surveys/{id}/responses`、`/api/surveys/{id}/responses/{receipt_id}`、`/api/surveys/{id}/questions/{question_id}/responses`、`/api/surveys/{id}/statistics`、`/api/surveys/{id}/export.csv`、`/api/surveys/{id}/cross-tab`、`/api/surveys/{id}/cross-tab.csv` |
| `admin::router()` | `/api/admin/users`、`/api/admin/users/{id}`、`/api/admin/surveys`、`/api/admin/surveys/{id}`、`/api/admin/audits` |
| 本地路由 | `GET /health`、`GET /api/openapi.json` |

附加路由与兜底行为：

- `GET /health` 调用 `state.db.ping()`：成功返回 `200 {"status":"ready"}`；数据库不可用返回 `503`，错误码 `not_ready`，消息为“数据库尚未就绪”。
- 未知路径由 fallback 返回 `404`，错误码 `not_found`。
- 已知路径使用了不支持的方法时返回 `405`，错误码 `method_not_allowed`，消息为“不支持此请求方法”。
- 路由最后加上全局 `DefaultBodyLimit::max(DEFAULT_BODY_LIMIT)`、请求守卫中间件 `security::guard` 和 `with_state(state)`。

### 3.2 OpenAPI 文档

路由与 OpenAPI 文档由同一组 `#[utoipa::path]` / `#[derive(ToSchema)]` 注解生成，避免路由注册与文档声明分开维护。

- 文档标题为 `问卷调查系统 API`。
- 文档描述声明：所有写请求必须携带等于 `PUBLIC_ORIGIN` 的 `Origin` 与 `X-CSRF-Protection: 1`；认证使用 HttpOnly Session Cookie；JSON 时间为 RFC3339；时间范围左闭右开；文本为普通文本，前端负责转义渲染。
- 全局安全方案 `cookieAuth` 定义为 Cookie API Key，Cookie 名为 `session`。受保护端点在自己的文档注解中引用该方案。
- 文档在构造路由时通过 `split_for_parts()` 取出，并使用 `serde_json::to_vec` 序列化为一次性的 `Bytes`；每次请求 `/api/openapi.json` 只克隆该字节缓冲并返回 `Content-Type: application/json`。
- 开放文档与业务路由共用请求守卫：GET 请求免于写请求校验，但响应仍包含统一的 `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`。

### 3.3 请求参数与 JSON 边界

`backend/src/http.rs` 提供三个抽取器，使处理函数只接收已解析的类型：

| 抽取器 | 解析对象 | 失败响应 |
| --- | --- | --- |
| `ApiJson<T>` | JSON 请求体，委托 Axum `Json<T>::from_request` 解析 | 请求体超限映射为 `413 body_too_large`；语法错误、字段类型错误、未知字段、缺失或非 JSON 内容类型统一映射为 `400 invalid_json`，消息为“请求 JSON 格式或字段类型错误”，不返回或记录原始 serde 错误文本 |
| `ApiQuery<T>` | 查询串 | 解析失败返回 `400 invalid_query`，消息为“查询参数格式错误” |
| `ApiPath<T>` | 路径参数 | 解析失败返回 `400 invalid_path`，消息为“路径参数格式错误” |

`Pagination` 是共享分页查询 DTO，包含可选的 `page` 与 `page_size`。由于查询 DTO 使用 `flatten` 时 Serde 会把值缓冲成字符串，`optional_decimal` 同时接受 JSON 数字和十进制字符串，并拒绝负数、空串、小数和溢出值。

`Pagination::bounds()` 负责一次性计算分页范围：

- `page` 默认 1，必须大于等于 1。
- `page_size` 默认 20，必须在 `1..=100` 内。
- `(page - 1) * page_size` 使用受检运算并检查结果可放入 `i64`。
- 非法页码或页大小返回 `422 validation_failed`，消息为“page 至少为 1，page_size 必须在 1..=100”；偏移溢出返回 `422 validation_failed`，消息为“页码过大”。

`Page<T>` 是共享分页响应信封，字段为 `items`、`total`、`page`、`page_size`，页码和页大小直接从 `PageBounds` 复制。

## 4. 错误模型、请求防护与容量边界

### 4.1 错误响应

`backend/src/error.rs` 定义统一错误信封：

```json
{
  "error": {
    "code": "...",
    "message": "...",
    "question_id": null
  }
}
```

`question_id` 仅在题目级校验错误中填入；其他错误为 `null`。

`AppError` 的主要构造方式：

| 构造方式 | HTTP 状态 | `code` |
| --- | --- | --- |
| `AppError::validation(message)` | `422` | `validation_failed` |
| `AppError::field(question_id, message)` | `422` | `validation_failed`，并填入 `question_id` |
| `AppError::conflict(code, message)` | `409` | 由调用方传入 |
| `AppError::not_found()` | `404` | `not_found` |
| `AppError::unauthorized()` | `401` | `unauthorized` |
| `AppError::forbidden()` | `403` | `forbidden` |
| `AppError::internal(error)` | `500` | `internal_error` |

内部错误处理方式：

- 生成 8 字节随机 UUID 片的十六进制字符串作为 `error_id`，长度为 16。
- 通过 `tracing::error!` 记录 `error_id`、错误类型、发起位置和原始错误文本；`#[track_caller]` 使日志位置指向发起操作的位置。
- 响应体只包含通用消息“服务暂时无法完成请求”，不包含原始错误文本。
- 响应头附带 `x-error-id`，用于与服务端日志关联。
- `DbErr` 与 `serde_json::Error` 通过 `From` 自动收敛为内部错误；`domain::ValidationError` 转换为 `422 validation_failed`，带题目编号时转换为题目级错误。

测试覆盖其他稳定错误码，包括 `invalid_json`、`invalid_query`、`invalid_path`、`body_too_large`、`method_not_allowed`、`not_ready`、`rate_limited`、`csrf_rejected`、`taken_down`、`archived`、`deadline_passed`、`quota_reached`、`collection_closed` 等；各业务域的具体冲突码见对应模块文档。

### 4.2 请求守卫与统一响应头

`backend/src/security.rs` 中的 `guard` 是覆盖整个路由的 Axum 中间件：

1. 在调用后续处理前执行 `security::check`。
2. 无论请求成功、被 CSRF 拒绝、被限流拒绝，还是进入 fallback / 方法不匹配处理，最终响应都写入：
   - `Cache-Control: no-store`
   - `X-Content-Type-Options: nosniff`
3. 路由不开放 CORS，响应不设置 `Access-Control-Allow-Origin`。

`security::check` 的行为：

- `GET`、`HEAD`、`OPTIONS` 直接放行，不消耗限流配额。
- 其他方法的写请求必须同时满足：
  - `Origin` 请求头精确等于 `Config.public_origin`；
  - `X-CSRF-Protection` 请求头等于 `1`。

  不满足时返回 `403 csrf_rejected`，消息为“写请求必须来自配置的同源站点并携带 X-CSRF-Protection: 1”。CSRF 失败发生在限流之前，不消耗限流配额。
- `POST /api/auth/login` 与 `POST /api/auth/register` 消耗认证限流桶，桶键为盲化客户端 IP，上限取 `AUTH_REQUESTS_PER_MINUTE`。
- `POST /api/public/surveys/{id}/responses`（路径匹配 `starts_with("/api/public/surveys/") && ends_with("/responses")`）消耗公开提交限流桶，桶键为（盲化客户端 IP，问卷 ID），上限取 `SUBMISSIONS_PER_MINUTE`；路径中的问卷 ID 无法解析为 UUID 时落入 `Uuid::nil()` 哨兵桶，随后由 `ApiPath<Uuid>` 返回 `400 invalid_path`。
- 其他写路径不进入全局限流桶；访问口令另有独立门禁，由提交和读题处理函数在执行口令核验前调用 `security::admit_access_code`，按（盲化客户端 IP，问卷 ID）每分钟最多 20 次。

客户端 IP 与限流实现：

- 每个 `Limits` 包含 `auth`、`submissions`、`access_codes` 三个 `Mutex<HashMap<...>>` 桶表。
- 每个桶表最多跟踪 10,000 个键；新键导致超限时，先删除开始时间已超过 60 秒窗口的条目，如仍满则删除开始时间最早的条目。
- 窗口为固定 60 秒窗口；命中上限返回 `429 rate_limited`，消息为“请求过于频繁，请稍后重试”。
- 桶键使用当日随机盐计算 `SHA256(salt || 类型标签 || 地址字节)`，类型标签为 `b"v4"`、`b"v6"` 或 `b"unknown-connection"`；IPv4-mapped IPv6 通过 `to_canonical()` 归一化为 IPv4；缺少对端地址时使用统一的 `unknown-connection` 哨兵键。
- 盐按 UTC 自然日轮换；换日时在盐锁和三个桶锁之间清空全部旧桶，旧桶键不会跨日复用。
- 当 `TRUST_PROXY=true` 时，优先读取最后一条 `X-Forwarded-For` 头中最后一项可解析的非空 IP；该项无法解析时不向左回退，而是尝试 `X-Real-IP`，再回退到 TCP 对端地址。`TRUST_PROXY=false` 时忽略所有转发头，只使用 TCP 对端地址。

### 4.3 请求体与内存容量

| 边界 | 当前值 | 来源与范围 |
| --- | --- | --- |
| 默认请求体上限 | `1 MiB`（`1024 * 1024` 字节） | `backend/src/lib.rs` 的 `DEFAULT_BODY_LIMIT`，作为全局 `DefaultBodyLimit` |
| 草稿创建与保存上限 | `8 MiB`（`8 * 1024 * 1024` 字节） | `MAX_DRAFT_BYTES`；`surveys::router()` 对 `list, create` 路由组与 `save_draft` 路由额外加限 |
| 公开提交上限 | `1 MiB`（`1024 * 1024` 字节） | `logic-core` 的 `domain::MAX_SUBMISSION_BYTES`；`submissions::router()` 对该子路由统一加限 |
| 分页页大小 | `1..=100`，默认 20 | `http::Pagination::bounds()` |
| 数据库连接池 | 最大 10、最小 1 | `backend/src/lib.rs` 的 `ConnectOptions` |
| 版本编译缓存 | 最多 256 条 | `repository::VersionCache::CAPACITY` |
| 限流桶表容量 | 每个桶表最多 10,000 个键 | `security::MAX_TRACKED_BUCKETS` |
| 访问口令限流 | 每客户端 IP + 问卷每分钟 20 次 | `security::ACCESS_CODE_ATTEMPTS_PER_MINUTE` |

版本缓存：

- `VersionCache` 使用 `Mutex<Vec<((survey_id, version_id), Arc<PublishedVersion>)>>` 保存条目。
- 命中时把条目移动到队尾；插入新键超过 256 条时淘汰队首最久未使用条目。
- 缓存键包含问卷 ID 与版本 ID；缓存命中不跳过版本归属校验，加载路径始终按版本 ID 与问卷 ID 联合过滤。
- 缓存为进程内内存状态，进程重启后重新从数据库加载。

数据库层还通过约束限制以下容量边界：

- `users.username` 最大 32 字符；
- `surveys.max_responses` 为 `1..=1_000_000`，`complete_count >= 0`；
- `surveys.access_code_hash` 为 64 字符的 SHA-256 十六进制摘要；
- `surveys.revision > 0`；
- `surveys.open_at < deadline`；
- `responses.channel` 最大 32 字符，去空白后必须非空且不含控制字符；
- `responses.duration_ms` 为 `0..=604_800_000` 毫秒（7 天）；
- `audits.reason` 最大 500 字符且去空白后非空。

## 5. 数据库迁移、结构与索引

### 5.1 迁移与结构指纹

数据库结构的唯一定义位于 `backend/src/schema.sql`。`backend/src/migration.rs` 仅定义了一个迁移 `InitialSchema`：

- `up` 直接执行 `schema.sql` 全文，并计算、记录结构指纹。
- `down` 删除 `schema_meta`，再删除 `audits`、`responses`，移除 `surveys` 上的 `survey_current_version` 约束，最后删除 `versions`、`surveys`、`sessions`、`users`。
- 迁移版本记录由 `sea-orm-migration` 的 `seaql_migrations` 管理；`schema_meta` 不属于业务表，不写入 `schema.sql`。

结构指纹的计算规则：

- 对 `schema.sql` 逐行去掉 `--` 之后的注释部分并去除首尾空白；
- 过滤空行后以换行符拼接；
- 对结果计算 SHA-256 并编码为十六进制字符串；
- 注释与空行变化不影响指纹，SQL 结构变化会改变指纹。

`verify_schema` 在每次启动时执行：

1. 检查当前 `search_path` 下是否存在 `schema_meta`。
2. 比较其中保存的指纹与当前 `schema.sql` 指纹。
3. 指纹一致则通过。
4. 指纹不一致或缺少指纹时，检查环境变量 `SCHEMA_REBASELINE`：
   - `1` 或 `true`（允许前后空白）会重新写入当前指纹并记录一条 WARN 日志；
   - `0`、`false`、空值或未设置时返回错误，提示使用 `./start.ps1 -ResetDb` 重建开发库，或在确认结构已对齐后设置 `SCHEMA_REBASELINE=1` 重启；
   - 其他取值直接报错。
5. 校验失败时启动中止，不会将结构漂移拖到运行时才暴露。

### 5.2 表结构与约束

`backend/src/schema.sql` 创建六张业务表：

| 表 | 主要字段与约束 |
| --- | --- |
| `users` | `id uuid PRIMARY KEY`；`username varchar(32) NOT NULL UNIQUE`；`password_hash text NOT NULL`；`role text`，限定 `user` / `admin`；`disabled boolean NOT NULL DEFAULT false`；`created_at timestamptz NOT NULL` |
| `sessions` | `id_hash text PRIMARY KEY`；`user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE`；`expires_at timestamptz NOT NULL` |
| `surveys` | `id uuid PRIMARY KEY`；`owner_id uuid NOT NULL REFERENCES users(id)`；`status` 限定 `unpublished` / `collecting` / `closed` / `archived`；`mode` 限定 `anonymous` / `login_once` 且可为空；`open_at`、`deadline`；`max_responses` 限定 `1..=1_000_000` 或为空；`complete_count` 默认 0 且不小于 0；`access_code_hash` 为 64 字符或空；`is_public` 默认 false；`category` 限定 `course_feedback` / `event_signup` / `academic_research` / `campus_life` / `self_assessment` 或为空；`taken_down` 默认 false；`draft jsonb` 必须是对象；`revision bigint > 0`；`current_version_id`；`created_at`、`updated_at`。额外 CHECK：`open_at < deadline`；`is_public` 为真时 `category` 必须非空；`unpublished` 状态必须没有 `current_version_id`，其他状态必须同时有 `current_version_id` 与 `mode` |
| `versions` | `id uuid PRIMARY KEY`；`survey_id uuid NOT NULL REFERENCES surveys(id)`；`number integer > 0`；`document jsonb` 必须是对象；`published_at timestamptz NOT NULL`；唯一约束 `(survey_id, number)` 与 `(survey_id, id)` |
| `responses` | `id uuid PRIMARY KEY`；`survey_id uuid NOT NULL REFERENCES surveys(id)`；`version_id uuid NOT NULL`，且 `(survey_id, version_id)` 通过复合外键引用 `versions(survey_id, id)`；`respondent_id uuid REFERENCES users(id)`；`scope text NOT NULL`；`key_hash text NOT NULL`；`payload_hash text NOT NULL`；`answers jsonb` 必须是对象；`outcome` 限定 `complete` / `screen_out`；`question_states jsonb` 必须是对象；`channel varchar(32)` 可空但非空时必须去空白非空且不含控制字符；`duration_ms bigint` 可空但必须在 `0..=604_800_000`；`submitted_at timestamptz NOT NULL`；`UNIQUE (survey_id, scope, key_hash)`；CHECK 保证匿名提交时 `respondent_id` 为空且 `scope = 'anonymous'`，登录提交时两者关联且 `scope = respondent_id::text` |
| `audits` | `id uuid PRIMARY KEY`；`actor_id uuid NOT NULL REFERENCES users(id)`；`action` 限定 `disable_user` / `enable_user` / `take_down` / `restore_survey`；`target_id uuid NOT NULL`；`reason varchar(500) NOT NULL` 且 `char_length(btrim(reason)) > 0`；`created_at timestamptz NOT NULL` |

`surveys` 还通过复合外键 `survey_current_version` 约束 `(id, current_version_id) REFERENCES versions(survey_id, id)`。

### 5.3 索引

| 索引 / 约束 | 表与列 | 条件 |
| --- | --- | --- |
| `users_created` | `users(created_at DESC, id DESC)` | — |
| `sessions_user` | `sessions(user_id)` | — |
| `sessions_expiry` | `sessions(expires_at)` | — |
| `surveys_owner_created` | `surveys(owner_id, created_at DESC, id DESC)` | — |
| `surveys_owner_updated` | `surveys(owner_id, updated_at DESC, id DESC)` | — |
| `surveys_created` | `surveys(created_at DESC, id DESC)` | — |
| `surveys_plaza` | `surveys(category, updated_at DESC, id DESC)` | 部分索引，仅 `is_public = true AND taken_down = false AND status = 'collecting'` |
| `versions` 唯一约束 | `(survey_id, number)` | — |
| `versions` 唯一约束 | `(survey_id, id)` | 供复合外键引用 |
| `responses` 唯一约束 | `(survey_id, scope, key_hash)` | 幂等提交键 |
| `responses_once_per_account` | `responses(survey_id, respondent_id)` | 部分唯一索引，仅 `respondent_id IS NOT NULL` |
| `responses_version_time` | `responses(survey_id, version_id, submitted_at, id)` | — |
| `responses_version_outcome_time` | `responses(survey_id, version_id, outcome, submitted_at, id)` | — |
| `responses_version_channel_time` | `responses(survey_id, version_id, channel, submitted_at, id)` | 部分索引，仅 `channel IS NOT NULL` |
| `responses_version_duration_time` | `responses(survey_id, version_id, duration_ms, submitted_at, id)` | — |
| `audits_created` | `audits(created_at DESC, id DESC)` | — |

## 6. 实体模型与共享仓储

### 6.1 SeaORM 实体

`backend/src/entities.rs` 将六张业务表映射为 SeaORM Entity：`user`、`session`、`survey`、`version`、`response`、`audit`。Entity 仅用于数据库读写，HTTP 响应使用各业务模块自己的 DTO，避免将密码哈希等内部字段暴露到响应中。

状态、模式、分类、角色、治理动作与提交结果均以强类型枚举映射文本列：

| 枚举 | 取值与映射 |
| --- | --- |
| `SurveyStatus` | `unpublished`、`collecting`、`closed`、`archived`；`effective()` 在 `collecting` 且已过截止时间或达到有效份数上限时返回 `closed` |
| `FillingMode` | `anonymous`、`login_once` |
| `CampusCategory` | `course_feedback`、`event_signup`、`academic_research`、`campus_life`、`self_assessment` |
| `UserRole` | `user`、`admin` |
| `AuditAction` | `disable_user`、`enable_user`、`take_down`（枚举值 `TakedownSurvey`）、`restore_survey` |
| `Outcome` | `complete`、`screen_out`；可由 `domain::FlowOutcome` 转换 |

`SurveyStatus::effective()` 只在读取判断时物化“到期/满额即关闭”的语义，不依赖后台定时任务。管理员下架标志 `taken_down` 独立于发布者状态。

### 6.2 `repository.rs` 共享能力

`backend/src/repository.rs` 汇总跨模块复用的数据库查询、投影与锁序：

**字段投影与文本校验**

- `title_column()` 使用 PostgreSQL JSONB 字段投影 `"surveys"."draft" ->> 'title'`，供列表查询避免加载完整 `draft`。
- `title_contains(title)` 使用绑定参数的 `strpos(lower("surveys"."draft" ->> 'title'), lower($1)) > 0` 实现字面标题子串筛选，不经过 `LIKE`，因此 `%` 等字符不具通配含义。
- `load_survey_draft(tx, id)` 接收 `&DatabaseTransaction`，只投影已锁定问卷的 `draft` 单列；行缺失视为内部不一致并返回 `internal_error`。
- `now_micros()` 将当前时间截断到微秒，与 PostgreSQL `timestamptz` 精度一致。

**问卷元数据与行锁**

- `SurveyMetaRow` 投影 16 个元数据列（不含 `draft`）：`id`、`owner_id`、`status`、`mode`、`open_at`、`deadline`、`max_responses`、`complete_count`、`access_code_hash`、`is_public`、`category`、`taken_down`、`revision`、`current_version_id`、`created_at`、`updated_at`。
- `survey_meta_columns()` 提供上述列的单一清单，供只读题面读取与行锁查询共用。
- `lock_survey_meta_by(tx, id, owner_id)` 是行锁查询的单一实现：`lock_survey_meta(tx, id)` 传入 `owner_id = None`（管理员路径），`lock_owned_survey_meta(tx, owner_id, id)` 传入 `Some(owner_id)`，将所有者过滤与 `FOR UPDATE` 放在同一条查询中，非所有者行不会被锁定，查询不到时返回 `not_found`。
- `begin_owned_survey_write(db, owner_id, id)` 统一执行：开启事务 → 锁定本人问卷元数据行 → 取当前微秒时间 → 通过 `expire_survey` 物化到期关闭状态 → 返回 `(tx, meta, now)`。提交仍由调用方在同一事务中完成。
- `expire_survey(tx, meta, now)` 仅在 `SurveyStatus::effective` 与原状态不同时，将状态更新为 `closed` 并写回 `updated_at`，不重写草稿列。
- `owned_survey_meta(db, owner_id, id)` 接受任意 `impl ConnectionTrait`，只投影 `id` 与 `current_version_id` 做归属校验；`owned_survey(db, owner_id, id)` 同样接受 `impl ConnectionTrait` 并读取完整问卷实体。只读复制问卷（`surveys::copy_survey`）与版本列表（`surveys::list_versions`）均使用 `RepeatableRead + ReadOnly` 快照，不加行锁。

**发布版本加载与缓存**

- `PublishedVersion` 包含版本 `id`、版本号 `number` 与编译后的 `PreparedDocument`。
- `load_version(db, cache, survey_id, version_id)` 接受任意 `impl ConnectionTrait`，先查进程内 `VersionCache`；未命中时按 `version_id` 与 `survey_id` 联合过滤查询版本行，将 `document` 反序列化并调用 `PreparedDocument::new` 编译后放入缓存。版本不存在或不属于该问卷时返回 `None`。

**回收状态辅助**

- `remaining_responses(max_responses, complete_count)` 返回 `Some(max(0, max_responses - complete_count))`；未设置上限时返回 `None`。
- `ensure_collecting(status, deadline, max_responses, complete_count, taken_down, now)` 按固定顺序检查新提交与公开读取的回收资格：
  1. `taken_down` 为真返回 `409 taken_down`；
  2. `unpublished` 返回 `404 not_found`；
  3. `archived` 返回 `409 archived`；
  4. 截止时间 `<= now` 返回 `409 deadline_passed`；
  5. `complete_count >= max_responses` 返回 `409 quota_reached`；
  6. 状态为 `closed` 返回 `409 collection_closed`。
- `ensure_collecting` 不检查尚未到达的 `open_at`；公开元信息接口在未开放时仍需返回 `200` 与服务器时间，题面读取与正式提交由各自调用方另行执行开放时间校验。

## 7. 测试入口

### 7.1 测试模块结构

`backend/src/lib.rs` 通过 `#[cfg(test)] mod tests;` 编译 `backend/src/tests/mod.rs`。后端测试全部位于 `backend/src/tests/`，作为库测试模块运行。

| 文件 | 覆盖面 |
| --- | --- |
| `tests/config.rs` | 环境变量解析、默认值、必填项、URL 形式、HTTP/HTTPS 与 Cookie 安全设置、数值范围及不可解码变量 |
| `tests/error_and_http.rs` | 错误构造器与状态码映射、内部错误检索标识与信息隐藏、`ApiJson` / `ApiQuery` / `ApiPath` 拒绝行为、请求体超限与分页边界 |
| `tests/security_and_router.rs` | 安全方法免校验、写请求同源校验、限流桶隔离、代理头信任、访问口令限流、路由 fallback、405、`/health`、OpenAPI 32 条核心路由与安全方案、统一响应头与无 CORS |
| `tests/auth_and_admin.rs` | 用户名与密码规则、Argon2id 哈希、Cookie 解析、Session 秘密生成与摘要、管理员治理校验 |
| `tests/surveys_and_submissions.rs` | 问卷状态物化、状态转移、乐观锁、回收设置、公开提交校验、渠道与耗时、幂等键、广场 SQL/DTO 契约及 OpenAPI 广场路径（免 `cookieAuth`） |
| `tests/stats_math.rs` | 双题交叉列联表、三态剔除、分组数值与 Pearson 卡方精度等纯数学逻辑 |
| `tests/reports.rs` | 时间范围、版本选择、三态统计、耗时过滤、渠道筛选、交叉表与 CSV 导出及 OpenAPI 报表路径 |
| `tests/pg_integration.rs` | 由 `TEST_DATABASE_URL` 门控的真实 PostgreSQL 迁移、约束、并发提交与广场治理闭环测试 |
| `tests/support.rs` | 测试共用夹具（`test_config`、`test_state`、`survey_document`、`survey_model`、`user_model`、`raw_request`、`error_json`）与原始 HTTP 往返辅助函数 `send_raw_http` |

### 7.2 测试夹具

`tests/support.rs` 提供以下能力：

- `test_config()`：构造固定测试配置，认证限流上限为 2 次/分钟、公开提交限流上限为 3 次/分钟，便于用少量请求验证窗口边界。
- `test_state()`：使用 `DatabaseConnection::default()` 创建显式的断开连接占位对象，使纯内存测试一旦真正访问数据库就立即失败，不会连接本地数据库；同时创建新的 `Limits` 与 `VersionCache`。
- `error_json(error)`：通过 `IntoResponse` 观察错误状态码、响应头与 JSON 响应体。
- `send_raw_http(app, request)`：在临时本地端口启动 `axum::serve`，发送原始 HTTP 请求并解析状态行、响应头与 JSON 响应体，用于验证方法匹配、fallback、中间件与统一响应头等协议层行为。

### 7.3 真实 PostgreSQL 集成测试

`tests/pg_integration.rs` 包含三个由 `TEST_DATABASE_URL` 门控的集成测试入口：

- `real_postgresql_migration_and_contract`：验证标题字面子串筛选（`%` 非通配符）、`COUNTS_SQL` 状态聚合口径（到期/满额/手动关闭均计入 `closed`）、`login_once` 下 `complete` 与 `screen_out` 共享 `(survey_id, respondent_id)` 唯一约束及并发互斥、`question_states` JSON 对象 CHECK 约束。
- `real_postgresql_concurrent_quota_prevents_oversubscription`：经真实 Axum 路由创建/配置/发布含 `complete` 与 `screen_out` 双路的版本，验证修改草稿后 `GET /api/surveys/{id}/published-title` 仍返回发布标题、`open_at >= deadline` / `max_responses = 0` / 非 64 位 `access_code_hash` CHECK 拒绝、`screen_out` 不占有效名额、20 个并发 `complete` 抢 5 名额不超发并自动置为 `closed`、幂等关闭、关闭后重放原 `screen_out`/`complete` 载荷重返原回执、`channel` 控制字符 CHECK 以及 `duration_ms` 越界 CHECK 与耗时过滤口径。
- `real_postgresql_plaza_filtering_sorting_isolation_and_governance_loop`：验证 `is_public = true` 且无分类及未知分类的 CHECK、`PATCH /api/surveys/{id}/collection` 强制先选分类、免 Cookie 广场分类与字面关键词筛选、`latest`/`closing_soon`/`quota_tight` 三种排序、未发布草稿隔离、过期/满额/禁用发布者自动隐藏、管理员列表展示 `is_public`/`category` 及下架/恢复对广场的即时生效。

每个用例通过统一助手 `在独立测试库运行` 执行：

- 若未设置 `TEST_DATABASE_URL`，测试直接返回，不访问数据库。
- 若设置了 `TEST_DATABASE_URL`，测试连接该连接串（测试连接池 `max_connections(20)`），为单个用例创建唯一 UUIDv7 名称的独立 schema，例如 `wenxu_test_<uuid>`。
- 连接池所有连接统一设置该 schema 的 `search_path`，并断言 `current_schema()` 与测试 schema 一致。
- 在独立 schema 中执行 `Migrator::up` 与 `verify_schema` 后运行测试主体。
- 无论断言成功或失败，外层都会执行 `DROP SCHEMA ... CASCADE` 并关闭连接。
- 测试账号需要拥有在目标数据库中创建 schema 的权限。

### 7.4 运行方式

仓库根目录的常用测试入口：

```powershell
# 纯内存后端测试（不设置 TEST_DATABASE_URL 时 pg_integration 自动跳过）
cargo test --locked --workspace

# 启用真实 PostgreSQL 集成测试
$env:TEST_DATABASE_URL = 'postgres://questionnaire:change_me@127.0.0.1:5432/questionnaire'
cargo test --locked --workspace
```

`cargo test --locked --workspace` 同时运行 `logic-core`、`logic-wasm` 与 `backend` 的测试。Rust 格式与 lint 检查入口为 `cargo fmt --all -- --check` 与 `cargo clippy --locked --workspace --all-targets -- -D warnings`。

## 业务模块导航

| 文档 | 覆盖内容 | 对应后端源码 |
| --- | --- | --- |
| [auth.md](auth.md) | 账号接口、密码哈希、HttpOnly Session Cookie、CSRF 与限流、管理员创建 | `backend/src/auth.rs`、`backend/src/security.rs` |
| [surveys.md](surveys.md) | 发布者问卷管理接口、草稿乐观锁、发布版本持久化、回收状态机 | `backend/src/surveys.rs`、`backend/src/repository.rs` |
| [submissions.md](submissions.md) | 公开读题与元信息、访问口令、正式提交事务、幂等与回执 | `backend/src/submissions.rs` |
| [governance.md](governance.md) | 校园问卷广场、管理员治理接口、用户与问卷处置、审计日志 | `backend/src/plaza.rs`、`backend/src/admin.rs` |
| [reports.md](reports.md) | 答卷列表与详情、分版本统计、交叉分析、CSV 导出与过滤口径 | `backend/src/reports.rs`、`backend/src/stats_math.rs` |

其他相关文档：

- [domain.md](domain.md)：问卷文档模型、草稿与发布校验、规范化。
- [flow.md](flow.md)：流程状态机、分支与动态文本。
- [survey-dsl-plan.md](survey-dsl-plan.md)：规则引擎入口与表达式语法。
- [wasm.md](wasm.md)：`logic-wasm` 的 JSON 信封与前端调用边界。
- [frontend-guide.md](frontend-guide.md)：前端总体结构与运行入口。