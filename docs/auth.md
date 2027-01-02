# 认证与请求防护

本文描述问卷系统当前代码中的账号认证、会话管理、同源写请求校验、固定窗口限流、客户端地址归一化及相关配置与测试。主要实现位于后端 `auth` 与 `security` 模块，前端通过统一的传输层和会话 store 消费这些接口。

相关入口与边界：

- 后端模块：[backend/src/auth.rs](../backend/src/auth.rs)、[backend/src/security.rs](../backend/src/security.rs)
- 配置解析：[backend/src/config.rs](../backend/src/config.rs)
- 路由装配与 OpenAPI 文档：[backend/src/lib.rs](../backend/src/lib.rs)
- 数据表结构：[backend/src/schema.sql](../backend/src/schema.sql)
- 错误契约：[backend/src/error.rs](../backend/src/error.rs)、[backend/src/http.rs](../backend/src/http.rs)
- 前端消费：[frontend/src/api.ts](../frontend/src/api.ts)、[frontend/src/stores.ts](../frontend/src/stores.ts)、[frontend/src/router.ts](../frontend/src/router.ts)、[frontend/src/App.vue](../frontend/src/App.vue)、[frontend/src/components/AuthForm.vue](../frontend/src/components/AuthForm.vue)、[frontend/src/views/AuthView.vue](../frontend/src/views/AuthView.vue)、[frontend/src/views/SettingsView.vue](../frontend/src/views/SettingsView.vue)

## 总体结构

后端把认证与请求防护拆成两层：

1. **认证与授权**：`auth::router()` 挂载 `/api/auth/register`、`/api/auth/login`、`/api/auth/logout`、`/api/auth/me`、`/api/auth/password`。受保护 handler 通过 `AuthUser` 提取器获取当前账号，管理员接口再调用 `admin::require_admin`。
2. **统一请求闸门**：`lib::router` 在所有业务路由、`/api/openapi.json`、fallback 之外包一层 `security::guard` 中间件。非安全方法先过同源 CSRF 校验，再按路径进入认证或公开提交限流桶；所有响应统一附加 `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`。

`AppState` 持有数据库连接、`Arc<Config>`、`Arc<Limits>` 与版本缓存。`Limits` 的所有计数均在单实例进程内存中，不写数据库、不写日志；重启后限流桶自然清空。认证使用 HttpOnly `session` Cookie，浏览器脚本无法读取会话秘密。

## 账号与数据模型

### 数据表

[backend/src/schema.sql](../backend/src/schema.sql) 中与认证相关的表：

```sql
CREATE TABLE users (
    id uuid PRIMARY KEY,
    username varchar(32) NOT NULL UNIQUE,
    password_hash text NOT NULL,
    role text NOT NULL CHECK (role IN ('user', 'admin')),
    disabled boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL
);
CREATE TABLE sessions (
    id_hash text PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX sessions_user ON sessions(user_id);
CREATE INDEX sessions_expiry ON sessions(expires_at);
```

- `users.role` 只有 `user`、`admin` 两种取值；普通注册只能创建 `user`，管理员仅通过受控 CLI 创建。
- `sessions.id_hash` 是会话秘密的 SHA-256 十六进制摘要，作为主键；数据库不保存秘密明文。
- 删除用户会通过外键级联删除其全部会话；`sessions_user` 支持按账号批量撤销，`sessions_expiry` 支持清理过期会话。

### 请求 DTO 与输出 DTO

- `RegisterRequest`、`LoginRequest`、`ChangePasswordRequest` 均使用 `#[serde(deny_unknown_fields)]`，传入额外字段（例如注册时附带 `role`）会被 JSON 提取器拒绝为 `400 invalid_json`。
- 注册与登录 DTO 对用户名声明 `^[A-Za-z0-9_]{3,32}$`，密码声明 8—128 字符并标记 `write_only`。
- `AuthUser` 只包含 `id`、`username`、`role`，不携带密码哈希或会话秘密。
- `UserProfile` 对外只序列化 `id`、`username`、`role` 三个字段，由 `user::Model` 或 `AuthUser` 转换，不直接暴露 ORM 实体。

### 用户名与密码规则

- 用户名：`normalize_username` 要求长度为 3—32 且每个字节均为 ASCII 字母、数字或下划线，保存前统一转为小写。非法输入返回 `422 validation_failed`，消息为“用户名须为 3—32 个 ASCII 字母、数字或下划线”。
- 密码：`validate_password` 按 Unicode 标量值计数，要求 8—128 个字符，不截断、不去除空白；非法输入返回 `422 validation_failed`，消息为“密码长度须为 8—128 个字符”。
- 密码哈希使用 `argon2` 的 `Argon2::default()`（测试断言 PHC 前缀为 `$argon2id$`），每次哈希自动生成随机盐。哈希与校验都通过 `tokio::task::spawn_blocking` 执行。
- 进程内静态信号量 `ARGON2_PERMITS` 上限为 4，限制同时进行的 Argon2 派生数量，避免并发登录或注册耗尽内存。许可随阻塞任务移动，任务结束后才释放。
- 密码校验的结果分为三种：匹配返回 `Ok(true)`，不匹配返回 `Ok(false)`，库中摘要损坏（无法解析 PHC 或 Argon2 其他错误）返回 `500 internal_error`，响应体不包含摘要原文。

## 会话与认证流程

### 会话秘密与 Cookie 属性

- `new_session_token()` 取 32 字节 `getrandom` 随机数并编码为 64 位小写十六进制字符串。
- `hash_secret(token)` / `hash_secret_bytes(bytes)` 计算标准 SHA-256 十六进制摘要；高熵会话秘密和幂等键使用快速摘要，用户密码不使用该函数。
- `session_cookie(token, max_age, secure)` 构造 `Set-Cookie`，固定属性为：`HttpOnly`、`SameSite=Lax`、`Path=/`、`Max-Age=<max_age>`，并依据配置决定是否附加 `Secure`；不设置 `Domain`。
- 退出登录与改密通过 `session_cookie("", 0, cookie_secure)` 发送 `Max-Age=0` 清除 Cookie。

### Cookie 读取规则

`session_token(headers)` 遍历请求中的全部 `Cookie` 头：

- 非 UTF-8 的 `Cookie` 头单独跳过，不影响其他头中的合法会话。
- 用 `Cookie::split_parse` 解析每条头，只识别名为 `session` 的 Cookie。
- 秘密必须恰好 64 位且全部为 ASCII 十六进制字符（经 `cookie.value_raw()` 读取原始值，不做百分号解码；`is_ascii_hexdigit()` 允许大小写十六进制，而 `new_session_token()` 仅生成小写）。
- 同名 `session` Cookie 重复出现（同头或跨头）或任意 `session` 值格式非法时，整体返回 `None`，不选取其中任意一个作为身份。

### 认证提取器

`AuthUser` 实现 `FromRequestParts<AppState>`，拒绝类型为 `AppError`，内部调用：

```rust
authenticate(headers, &state.db).await
```

`authenticate(headers, db)` 接受任意 `ConnectionTrait`（连接池或当前事务）：

1. 从请求头解析会话秘密，缺失或格式异常返回 `401 unauthorized`（“请重新登录”）。
2. 用一条查询同时校验会话与账号：子查询 `sessions` 中 `id_hash = SHA-256(token)` 且 `expires_at > now()`，外层查询 `users` 中 `id` 在该子查询内且 `disabled = false`，只投影 `id`、`username`、`role`。
3. 查不到记录或数据库错误分别返回 `401 unauthorized` 或统一内部错误。

会话采用固定过期时间，没有滑动续期；过期后需重新登录。账号被禁用后，即使会话行尚未删除，认证查询也会因 `disabled = false` 条件拒绝。

### 接口一览

| 方法与路径 | 认证要求 | 限流桶 | 成功响应 | 主要失败 |
| --- | --- | --- | --- | --- |
| `POST /api/auth/register` | 无 | 认证桶 | `201 UserProfile`，不建立会话 | `409 username_taken`、`422 validation_failed`、`403 csrf_rejected`、`429 rate_limited` |
| `POST /api/auth/login` | 无 | 认证桶 | `200 UserProfile` + `Set-Cookie: session=...` | `401 invalid_credentials`、`403 csrf_rejected`、`429 rate_limited`（OpenAPI 亦标注 `422`，但 handler 将用户名/密码格式错误统一映射为 `401 invalid_credentials`） |
| `POST /api/auth/logout` | 不要求有效会话 | 无限流 | `204` + 清除 Cookie | `403 csrf_rejected` |
| `GET /api/auth/me` | `AuthUser` | 无限流 | `200 UserProfile` | `401 unauthorized` |
| `PUT /api/auth/password` | `AuthUser` | 无限流 | `204` + 清除 Cookie，撤销全部会话 | `401 invalid_credentials` / `unauthorized`、`422 validation_failed`、`403 csrf_rejected` |

所有非安全方法（包括 `logout`）都会先经过全局 CSRF 校验；`login`、`register` 的认证限流在 CSRF 校验之后进行，被 CSRF 拒绝的请求不占配额。

### 注册

`register` 调用 `create_user(&state.db, username, password, UserRole::User)`：

1. 校验并规范化用户名、校验密码。
2. 计算 Argon2id 哈希。
3. 插入 `users`：`id = Uuid::now_v7()`、`disabled = false`、`created_at = Utc::now()`。
4. 唯一约束冲突（`SqlErr::UniqueConstraintViolation`）映射为 `409 username_taken`（“用户名已被使用”）。

注册成功不创建会话，响应 `201` 与 `UserProfile`。

### 登录

`login` 流程：

1. 对用户名做规范化、对密码做长度校验；任一失败都映射为 `401 invalid_credentials`（“用户名或密码错误”），与后续凭据失败不可区分。
2. 按规范化的用户名查询用户，不存在直接返回 `invalid_credentials`；调用 `verify_password` 校验密码，不匹配返回 `invalid_credentials`。
3. 生成新会话秘密与新 Cookie（`Max-Age = session_ttl_seconds`）。
4. 开启事务，在 `users` 行上以 `LockType::NoKeyUpdate`（`FOR NO KEY UPDATE`）锁定候选账号，并在 `lock_unchanged_credentials` 中复核账号未禁用且 `password_hash` 与验证前读取值一致；不满足则返回 `invalid_credentials`，这样锁前完成的密码校验只对同一密码版本有效。
5. 在持锁状态下删除该账号已过期的会话（只操作本账号行，保持 `users → sessions` 的锁序）。
6. 如果请求携带了合法格式的旧 `session` Cookie，按旧秘密摘要删除对应会话行；旧 Cookie 本身即撤销凭证，不再锁定旧账号。
7. 插入新会话：`id_hash = hash_secret(&token)`、`user_id = current.id`、`expires_at = now + session_ttl_seconds`。
8. 提交事务，返回 `200 UserProfile` 与 `Set-Cookie`。

账号不存在、密码错误、已禁用、密码版本已变化在登录接口统一表现为 `401 invalid_credentials`。

### 退出登录

`logout` 不提取 `AuthUser`，可重复调用：

- 若请求中存在合法格式的 `session` Cookie，按摘要执行一次主键删除；已过期或不存在的会话同样无副作用。
- 无论是否删到记录，都返回 `204` 并通过 `Set-Cookie` 清除浏览器 Cookie。
- 会话删除为单条按主键的语句，不使用事务或账号行锁。

### 当前账号与修改密码

- `GET /api/auth/me` 通过 `AuthUser` 提取器直接返回当前账号的 `UserProfile`；会话失效、过期或账号禁用时由提取器返回 `401 unauthorized`。
- `PUT /api/auth/password`：
  1. 先校验 `new_password` 长度（失败为 `422 validation_failed`）。
  2. 按 `user.id` 读取当前账号；若账号已不存在返回 `401 unauthorized`。
  3. 验证 `old_password`，失败返回 `401 invalid_credentials`；旧密码校验通过后才计算新密码哈希。
  4. 开启事务，以 `FOR NO KEY UPDATE` 锁定账号并复核未禁用且密码哈希未变化；不复核通过返回 `401 unauthorized`。
  5. 更新 `password_hash`，删除该账号的全部会话，提交事务。
  6. 返回 `204` 并清除当前 Cookie。

修改密码成功后，包括当前请求在内的所有设备会话均失效，需重新登录。

### 管理员初始化与过期会话清理

- `questionnaire-api create-admin` 子命令（默认命令为 `serve`，另有 `migrate`）从进程环境读取必填的 `ADMIN_USERNAME`、`ADMIN_PASSWORD`，调用 `auth::create_admin`。该函数只插入新的 `admin` 账号，不覆盖或升级已有账号；用户名重复时返回 `409 username_taken`。这两个变量由 `lib.rs` 在子命令分支直接读取，不属于 `Config` 结构。
- `purge_expired_sessions(db)` 删除 `expires_at <= now()` 的全部会话行并返回删除数量。
- `run()` 在绑定监听端口后启动 `purge_expired_sessions_loop` 后台任务：`tokio::time::interval` 周期为 600 秒，先消耗首个立即 tick，此后每 10 分钟清理一次；清理失败只记录 `warn` 日志，不终止循环。服务优雅停机后任务被 `abort`。

## 授权边界

认证模块只负责确认“当前是谁”，资源级授权分布在各自业务模块：

- **问卷管理**（`surveys.rs`）所有路由使用 `AuthUser`，业务查询与写入以 `owner_id = user.id` 为条件；非本人问卷表现为 `404 not_found`。写路径对本人元数据行加 `FOR UPDATE` 锁，只读复制（`copy_survey`）与版本列表（`list_versions`）使用 `RepeatableRead + ReadOnly` 快照。
- **报表与导出**（`reports.rs`）同样使用 `AuthUser` 并以所有者身份查询问卷。
- **平台治理**（`admin.rs`）所有路由在使用 `AuthUser` 后调用 `require_admin`，非管理员返回 `403 forbidden`（“没有执行此操作的权限”）。治理操作约束、禁用账号删除会话与审计记录的完整链路见 [governance.md](governance.md)。
- **禁用账号**：管理员禁用用户时，在同一事务中更新 `disabled = true` 并删除该用户全部会话、写入审计；管理员不能修改自己的状态。被禁用账号的既有 Cookie 立即失效。
- **公开填写**（`submissions.rs`）：`anonymous` 模式完全忽略 Cookie；`login_once` 模式读取题面与正式提交时通过 `auth::authenticate` 校验会话并要求未提交过。`X-Expected-Account` 只在真实 Cookie 认证后核对浏览器冻结的账号，缺失时保持原行为，格式非法或不匹配返回 `409 account_changed`；详见 [submissions.md](submissions.md)。
- **公开广场与公开元信息**（`plaza.rs`、`submissions.rs`）不要求认证；OpenAPI 中公开广场不声明 `cookieAuth`。

## 请求防护闸门

### 中间件挂载与统一响应头

`lib::router` 的装配顺序：

1. 合并 `auth`、`surveys`、`submissions`、`plaza`、`reports`、`admin` 子路由与 `/health`，由 `OpenApiRouter` 生成文档并加入 `/api/openapi.json` 路由。
2. 设置 `fallback` 返回 `404 not_found`，`method_not_allowed_fallback` 返回 `405 method_not_allowed`（“不支持此请求方法”）。
3. 挂载 `DefaultBodyLimit::max(1 MiB)`（`DEFAULT_BODY_LIMIT`）；`surveys::router()` 对 `list, create` 路由组与 `save_draft` 放宽至 `MAX_DRAFT_BYTES = 8 MiB`；`submissions::router()` 显式挂载 `domain::MAX_SUBMISSION_BYTES = 1 MiB`（与全局默认值相同）。
4. 最外层挂载 `security::guard`。

`guard` 调用 `security::check(&state, &request)`：

- `Ok(())` 时放行到内部服务；`Err(error)` 时直接转换为统一错误响应。
- 无论成功、CSRF 拒绝、限流拒绝、404、405 还是 500，都会在响应上写入 `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`。
- 全链路不添加任何 CORS 响应头，测试明确断言响应不含 `Access-Control-Allow-Origin`。

`security::check` 在进入 handler 与 JSON 提取之前执行，因此被拒绝的请求不会解析请求体。

### 同源写请求校验（CSRF）

- 安全方法 `GET`、`HEAD`、`OPTIONS` 直接通过，不校验来源、不占限流配额。
- 其他方法（`POST`、`PUT`、`PATCH`、`DELETE` 等）同时要求：
  - 请求头 `Origin` 的字符串值精确等于配置项 `PUBLIC_ORIGIN`；
  - 请求头 `X-CSRF-Protection` 精确等于 `"1"`。
- 任一条件不满足返回：

| 状态 | 错误码 | 消息 |
| --- | --- | --- |
| `403` | `csrf_rejected` | `写请求必须来自配置的同源站点并携带 X-CSRF-Protection: 1` |

该校验与 HttpOnly `SameSite=Lax` Cookie、无 CORS 共同约束浏览器写操作。CSRF 校验在限流之前完成，失败请求不消耗任何限流配额。

### 固定窗口限流

`Limits` 维护三类桶：

| 桶字段 | 键 | 上限 | 触发条件 |
| --- | --- | --- | --- |
| `auth` | 当日加盐盲化客户端 IP 摘要 | `AUTH_REQUESTS_PER_MINUTE`（默认 60） | 非安全方法且路径精确等于 `/api/auth/login` 或 `/api/auth/register` |
| `submissions` | （盲化客户端 IP 摘要，问卷 UUID） | `SUBMISSIONS_PER_MINUTE`（默认 600） | `POST` 且路径以 `/api/public/surveys/` 开头并以 `/responses` 结尾 |
| `access_codes` | （盲化客户端 IP 摘要，问卷 UUID） | 常量 `ACCESS_CODE_ATTEMPTS_PER_MINUTE = 20` | 业务 handler 调用 `security::admit_access_code` |

共同规则：

- 固定窗口长度为 60 秒（`WINDOW`）。`Window` 记录 `started: Instant` 与 `count: u32`。
- 距 `started` 达到或超过 60 秒时，将 `started` 重置为当前时刻、`count` 清零后再计数。
- `count >= maximum` 时返回 `429 rate_limited`（“请求过于频繁，请稍后重试”）；否则 `count += 1` 并放行。
- 每张映射表最多保留 `MAX_TRACKED_BUCKETS = 10_000` 个键。插入新键且已达上限时，先移除窗口已过期的条目；若仍满，则移除 `started` 最早的一个键。已存在的键即使表满也继续按自身窗口计数，不会被淘汰重置。
- 所有桶锁与盐锁在互斥锁中毒时通过 `PoisonError::into_inner` 恢复使用，不会因一次持锁线程崩溃导致后续请求持续 500。
- `logout`、`/api/auth/password` 以及其他普通写路径不进入认证或提交限流桶，避免认证桶耗尽后用户无法退出或改密自助恢复。
- 提交路径中的问卷 ID 非法时使用 `Uuid::nil()` 作为哨兵桶计数，后续仍由路径提取器返回 `400`。
- 认证桶与提交桶、不同问卷的提交桶彼此独立计数；`auth` 桶由 `/api/auth/login` 与 `/api/auth/register` 共用。

### 客户端 IP 归一化与 `TRUST_PROXY`

`ClientIp` 提取器与 `check` 共享 `client_ip_from_headers`：

1. 先从 `ConnectInfo<SocketAddr>` 扩展读取 TCP 对端地址。
2. 当 `TRUST_PROXY=false`（默认）时，完全忽略 `X-Forwarded-For` 与 `X-Real-IP`，只使用对端地址；所有缺少对端地址的请求（包括测试或未启用 `ConnectInfo` 的调用方）统一落入 `unknown-connection` 哨兵键，同样受限流约束。
3. 当 `TRUST_PROXY=true` 时：
   - 最多查看最后一条 `X-Forwarded-For` 头，取逗号分隔后的最右侧非空项解析为 IP；解析成功即采用。
   - 最右侧非空项无法解析时不向左回退到客户端可伪造的条目，而是改查 `X-Real-IP`（去除首尾空白后解析）。
   - `X-Real-IP` 也无效或缺失时回退到 TCP 对端地址。
4. 分桶时使用 `IpAddr::to_canonical()` 将 IPv4 映射的 IPv6 地址归一化为 IPv4。

客户端地址只用于内存盲化限流。桶键计算为 `SHA-256(salt || 类型标签 || 地址字节)`，类型标签为 `b"v4"`、`b"v6"` 或 `b"unknown-connection"`。

### 每日随机盐与盲化

- `Limits` 的 `salt` 在首次使用时（`daily_salt()`）才通过 `getrandom` 生成 32 字节，因此 `Limits::new()` 本身不可失败。
- 盐按 UTC 自然日切换；跨日时重新生成随机盐并在同一临界区内清空 `auth`、`submissions`、`access_codes` 三张表，旧键自然失效。
- `admit_bucket` 只持桶锁、不再获取盐锁，换日清理不会产生锁顺序反转。
- IP 明文不进入桶键、不落数据库、不写日志。

### 访问口令摘要与核验

`security.rs` 还提供访问口令相关辅助，由公开题面与提交接口调用（详细业务见 [submissions.md](submissions.md)）：

- `hash_access_code(survey_id, code)`：计算 `SHA-256(survey_id 的 16 字节 || ":" || code 字节)` 的十六进制摘要，相同口令在不同问卷下得到不同摘要。
- `verify_access_code(survey_id, provided, expected_hash)`：重新计算摘要后用 `constant_time_eq` 做常量时间字节比较（长度不等直接返回 `false`，其余按位异或累积并用 `std::hint::black_box` 阻止优化）。
- `admit_access_code(limits, client, survey_id)` / `admit_access_code_at`：按（盲化 IP，问卷 UUID）计入 `access_codes` 桶，固定上限 20 次/分钟。调用方先占用配额再核验口令，使正确口令也不能绕过已耗尽的守卫。

## 配置项

`Config::from_env()` 读取进程环境，`run()` 在解析配置前通过 `dotenvy::dotenv()` 加载可选的 `.env` 文件；`Config::from_lookup` 允许测试注入查找表。配置错误直接中止启动，不自动降级安全策略。

| 环境变量 | 默认值 | 解析与校验 | 作用位置 |
| --- | --- | --- | --- |
| `DATABASE_URL` | 必填 | 必须可解析为 `postgres` 或 `postgresql` URL | 数据库连接 |
| `LISTEN_ADDR` | `127.0.0.1:3000` | 必须为 `IP:端口` | 监听地址 |
| `PUBLIC_ORIGIN` | `http://localhost:3000` | 必须是无路径、无查询、无尾斜杠的 `http`/`https` origin，且 `Url::origin().ascii_serialization()` 与原文一致 | CSRF 的 `Origin` 精确比较基准 |
| `COOKIE_SECURE` | `false` | 只接受 `true`/`false` | `Set-Cookie` 是否带 `Secure` |
| `ALLOW_INSECURE_HTTP` | `false` | 只接受 `true`/`false` | 是否允许非本机 `http://` 来源启动 |
| `TRUST_PROXY` | `false` | 只接受 `true`/`false` | 是否读取 `X-Forwarded-For` / `X-Real-IP` |
| `SESSION_TTL_SECONDS` | `86400` | 整数秒，范围 `1..=2592000` | 会话 `expires_at` 与 Cookie `Max-Age` |
| `AUTH_REQUESTS_PER_MINUTE` | `60` | 无符号整数且大于 0 | 每个盲化 IP 的认证桶上限 |
| `SUBMISSIONS_PER_MINUTE` | `600` | 无符号整数且大于 0 | 每个（盲化 IP，问卷）的提交桶上限 |
| `ADMIN_USERNAME` / `ADMIN_PASSWORD` | 仅 `create-admin` 子命令必填 | 非空文本，用户名需通过账号规则，密码需通过长度规则 | 创建管理员账号 |

组合校验：

- `PUBLIC_ORIGIN` 为 `https` 时要求 `COOKIE_SECURE=true`，否则报错“HTTPS 部署要求 COOKIE_SECURE=true”。
- `PUBLIC_ORIGIN` 为 `http` 时要求 `COOKIE_SECURE=false`，否则报错“HTTP 无法使用 Secure Cookie；请使用 HTTPS 或本机开发设置”。
- `http` 来源且主机不是 `localhost`、`127.0.0.1`、`[::1]` 时，必须显式设置 `ALLOW_INSECURE_HTTP=true`，否则报错“非本机部署必须使用 HTTPS”；开启后会记录一条 `warn` 日志说明非本机站点使用明文 HTTP。
- `SESSION_TTL_SECONDS` 越界或任一限流次数为 0 时统一报错“会话有效期须为 1..=2592000 秒，限流次数必须大于零”。
- 不可解码（非 UTF-8）的环境变量视为非法文本并点名对应变量。
- 仓库根目录的 [.env.example](../.env.example) 列出了这些配置项的示例值与默认说明。

`Config` 中的 `auth_requests_per_minute` 与 `submissions_per_minute` 注释均写作“整个单实例每分钟允许的……请求数”，当前实现实际分别按盲化客户端 IP、以及（盲化客户端 IP，问卷 UUID）分桶计数，桶存储在单实例内存中。

## 前端消费

### 传输层 `frontend/src/api.ts`

所有请求经由 `send` 统一发出：

- 请求头固定包含 `Accept: application/json`；非 `GET` 方法附加 `X-CSRF-Protection: 1`；仅在存在请求体时附加 `Content-Type: application/json`。
- `fetch` 固定使用 `credentials: 'same-origin'`、`cache: 'no-store'`，并通过 `AbortController` 设置 30 秒截止时间；定时器在响应体消费结束后清除，失败路径立即清除。
- 窄发送选项 `SendOptions`：
  - `expectedAccount` 非空时附加 `X-Expected-Account`，用于登录限次答卷的账号核对；
  - `accessCode` 去除首尾空白后非空时附加 `X-Survey-Access-Code`。
- 响应非 2xx 时解析统一错误信封为 `ApiError(status, code, message, question_id)`；非 JSON 或缺字段时回退为 `request_failed` 与通用文案。网络异常转为 `status = 0`、`code = network_error`，读请求与写请求使用不同提示文案。
- 若错误码为 `unauthorized` 且路径不是 `/api/auth/me`，派发 `window` 事件 `session-expired`；认证探测接口的 401 不触发该事件。
- 204 响应直接返回 `undefined`；响应正文解析失败转为 `invalid_response`。

### 会话 store `frontend/src/stores.ts`

`useAuth` 只把用户信息保存在内存中，不写入本地存储：

- 状态：`user`、`expired`、`restoreError`。
- `restore()`：
  - 初始化完成后不再请求 `/api/auth/me`；
  - 并发调用共享同一个挂起 promise；
  - 成功写入 `user` 并清空错误；
  - 收到 `401` 视为明确未登录终态，`user` 置空且不记录错误；
  - 其他错误记录后端文案，保持未初始化，下次导航或重试会再次请求。
- `login(username, password)` 调用 `POST /api/auth/login`，成功后写入 `user`、清除 `expired` 与 `restoreError` 并将状态标记为已初始化；失败时抛出 `ApiError`，不清空现有 `user`。
- `logout()` 调用 `POST /api/auth/logout`，成功后清空 `user` 与 `expired`。
- 其他 `localStorage` 使用仅限外观主题偏好 `wenxu-theme`；`passwordProblem` 提供登录、注册与改密共用的密码长度（按展开后的 Unicode 字符计数 8—128）与确认一致性检查。

### 路由守卫 `frontend/src/router.ts`

- 全局 `beforeEach` 先等待 `auth.restore()`。
- 标记 `meta.auth` 的路由在无 `auth.user` 时重定向到登录页并携带 `redirect` 查询参数；工作台、问卷、编辑、报表、设置、管理页均要求登录。
- 标记 `meta.admin` 的路由在角色不是 `admin` 时显示提示“没有访问平台管理的权限。”并返回 `/`。
- 公开路由包括 `/plaza`、`/login`、`/register`、`/s/:id` 与兜底页。
- `safeReturn` 只允许以单个斜杠开头、不含反斜杠与换行的站内路径，拒绝 `/login`、`/register` 及其带查询或片段的地址，其余回退为 `/`，用于登录后回跳与返回链接。
- 路由守卫只控制页面展示，资源权限仍由后端接口校验。

### 登录、注册与账户页面

- `AuthView.vue`：`/login` 与 `/register` 共用；展示 `auth.restoreError` 并提供重试恢复入口；注册与登录之间切换时保留 `redirect` 参数；未登录且无合法回跳目标时不显示返回链接。
- `AuthForm.vue`：提交前在浏览器校验用户名 `^[A-Za-z0-9_]{3,32}$`、密码长度与注册确认密码。注册模式先调用 `POST /api/auth/register`，成功后立即调用 `auth.login` 完成自动登录；注册成功但自动登录失败时保留“更换账号重新注册”入口清空输入。密码只用于当前认证请求，成功后清空输入框。
- `SettingsView.vue`：修改密码调用 `PUT /api/auth/password`，携带 `old_password`、`new_password`；成功后清空 `auth.user` 与 `auth.expired`，提示“密码已修改，所有设备需重新登录。”并跳转 `/login`。页面同时提供“退出当前登录”。
- `App.vue`：
  - 监听 `session-expired` 事件，仅在当前路由要求登录（`meta.auth`）时设置 `auth.expired = true`。
  - 会话过期时展示不可关闭的“请重新登录”弹窗，以预填当前用户名的 `AuthForm` 允许就地重新登录，并提供“退出并稍后处理”执行登出；当前页面与未保存输入保持不变。
  - 退出登录通过 `router.beforeResolve` 拦截，只有离开当前页面被允许后才调用 `auth.logout()`；登出失败时取消导航并提示错误，不切换页面。
- `FillView.vue`：公开答卷提交时把冻结的账号作用域作为 `expectedAccount` 传给传输层（匿名不传），并附带内存中的访问口令。具体填写流程见 [fill.md](fill.md)。

## OpenAPI 文档中的认证约定

`lib::router` 生成文档时写入：

- `info.description` 声明“所有写请求必须携带 Origin（等于 PUBLIC_ORIGIN）和 X-CSRF-Protection: 1。认证使用 HttpOnly session Cookie。JSON 时间为 RFC3339，时间范围左闭右开；文本为普通文本，前端必须转义渲染。”
- `components.securitySchemes.cookieAuth` 注册为 `ApiKey` + `Cookie`，Cookie 名称 `session`。
- 受认证保护的 handler（`/api/auth/me`、`/api/auth/password`、问卷管理、报表、admin 治理接口）在路径注解中声明 `security(("cookieAuth" = []))`；公开填写接口声明可选认证 `security((), ("cookieAuth" = []))`；公开广场不声明认证要求。
- 文档路由 `/api/openapi.json` 与健康检查 `/health` 不经过认证，但同样经过 `security::guard` 的统一响应头处理。

## 测试覆盖

后端测试位于 `backend/src/tests/`，除门控的集成测试外均为纯内存运行，不需要 PostgreSQL：

- [backend/src/tests/auth_and_admin.rs](../backend/src/tests/auth_and_admin.rs)：用户名大小写与 3—32 位边界、密码 8—128 字符边界（含 Emoji 按字符计数）、Argon2id 加盐与验证、损坏摘要返回内部错误且不泄露原文、会话秘密为 64 位小写十六进制且每次不同、SHA-256 摘要确定性、`session_token` 对单 Cookie/多 Cookie/重复同名/长度与十六进制非法的处理、`session_cookie` 固定属性与清除 Cookie、`UserProfile` 仅含 `id/username/role`、`require_admin` 拒绝普通用户，以及治理原因与筛选参数校验。
- [backend/src/tests/security_and_router.rs](../backend/src/tests/security_and_router.rs)：`GET/HEAD/OPTIONS` 免 CSRF 与限流、写方法缺少或错误 `Origin`/`X-CSRF-Protection` 返回 `403 csrf_rejected`、CSRF 失败不消耗配额、认证桶与提交桶独立、登录与注册共用桶、退出与改密不受认证限流、`TRUST_PROXY` 开启时按最后一条转发头最右有效项分桶、关闭时忽略转发头、提交桶按问卷独立、普通写路径不入桶、60 秒窗口边界重置、桶满淘汰最早窗口、互斥锁中毒后恢复、OpenAPI 32 条核心路由表与 `cookieAuth` 方案、404/405、健康检查 503、统一安全响应头与无 CORS、访问口令 20 次/分钟限流及按问卷加域的常量时间核验。
- [backend/src/tests/config.rs](../backend/src/tests/config.rs)：仅设置 `DATABASE_URL` 时的默认值、`DATABASE_URL` 必填与协议校验、`PUBLIC_ORIGIN` 裸 origin 校验、本机 `http` 放行与非本机 `http` 需 `ALLOW_INSECURE_HTTP=true`、HTTPS 与 `COOKIE_SECURE` 一致性、布尔值严格解析、`LISTEN_ADDR` 格式、会话有效期与限流次数边界、不可解码环境变量的报错文案。
- [backend/src/tests/error_and_http.rs](../backend/src/tests/error_and_http.rs)：非法 JSON、未知字段（含注册附带 `role`）、缺失内容类型映射为 `400 invalid_json`，超过请求体上限映射为 `413 body_too_large`，内部错误响应不泄露原始输入且带 `x-error-id`。
- 其余测试（`surveys_and_submissions.rs`、`reports.rs`、`stats_math.rs`）覆盖业务与权限相关校验（其中 `surveys_and_submissions.rs` 另外验证 `GET /api/public/plaza` 免 `cookieAuth`）；`pg_integration.rs` 在设置 `TEST_DATABASE_URL` 时运行三个真实 PostgreSQL 隔离 schema 集成测试，其中 HTTP 测试通过 `auth::new_session_token()`、`auth::hash_secret()` 直接向 `sessions` 表写入会话并携带 `Cookie: session=...` 发起真实 HTTP 请求，写请求固定附带同源 `Origin` 与 `X-CSRF-Protection: 1`。

前端测试位于 `frontend/tests/unit/`：

- [frontend/tests/unit/api.test.mjs](../frontend/tests/unit/api.test.mjs)：`GET` 不发送 CSRF 头、固定 `credentials` 与 `cache` 策略、所有写方法附加 `X-CSRF-Protection: 1`、`X-Expected-Account` 与 `X-Survey-Access-Code` 的附加与省略规则、204 处理、错误信封还原、非 `/api/auth/me` 的 401 派发 `session-expired` 而认证探测不派发、网络失败与 30 秒超时行为。
- [frontend/tests/unit/stores.test.mjs](../frontend/tests/unit/stores.test.mjs)：`restore` 并发合并与成功/401/非 401/重试恢复、`login` 成功清错与失败保留现有用户、`logout` 清空用户与过期标记，以及外观偏好与提示计时器行为。
- [frontend/tests/unit/router.test.mjs](../frontend/tests/unit/router.test.mjs)：`safeReturn` 开放重定向防护与拒绝登录/注册回跳、路由表权限元数据完整性、未登录访问受保护路由重定向并保留回跳地址、普通用户访问管理页被重定向并提示、管理员与公开广场放行。
- [frontend/tests/unit/pending-submission.test.mjs](../frontend/tests/unit/pending-submission.test.mjs) 等填写相关测试覆盖冻结账号作用域与待提交载荷的客户端行为，见 [fill.md](fill.md)。