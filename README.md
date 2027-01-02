# 问序（Wenxu）

问序是一个前后端分离的动态问卷系统。后端是不直接提供 TLS 的 Rust HTTP JSON API；问卷领域规则、流程引擎与文本 DSL 由纯 Rust crate `questionnaire-logic` 实现，并经 `logic-wasm` 编译为 WebAssembly 供 Vue 3 前端调用；持久化只使用 PostgreSQL。

## 仓库结构

| 路径 | 包 / 产物 | 当前职责 |
| --- | --- | --- |
| `backend/` | Rust 包 `questionnaire-api` | Axum 0.8 HTTP API、Cookie 会话认证、问卷管理、公开填写与提交、校园问卷广场、报表与导出、平台管理；数据库迁移与结构校验 |
| `logic-core/` | Rust 库 `questionnaire-logic` | 无 HTTP / 数据库 / 文件系统依赖的领域核心；导出 `domain` 与 `identity`，包含表达式、逻辑文档、流程引擎、文本 DSL 与动态插值 |
| `logic-wasm/` | Rust cdylib / rlib `logic-wasm` | 使用 `wasm-bindgen` 将领域能力包装为 JSON 字符串信封 `{"ok":…}` / `{"error":…}`；原生 rlib 供 `cargo test` 使用 |
| `frontend/` | Vue 3 + TypeScript + Vite 应用 `questionnaire-web` | 发布者工作台、问卷编辑、公开填写、校园广场、答卷与统计、账户设置、平台管理与登录注册页面 |
| `fixtures/survey-logic/` | JSON 夹具 | 逻辑、流程、动态文本、表达式与输入契约测试共读数据 |
| `docs/` | Markdown 文档 | 系统现状与各模块说明 |

根 `Cargo.toml` 是 Cargo workspace，成员为 `backend`、`logic-core`、`logic-wasm`，`resolver = "3"`。后端在 `backend/src/lib.rs` 中通过 `pub use questionnaire_logic::domain;` 复用领域类型；前端通过 `frontend/src/wasm/index.ts` 调用 `frontend/src/wasm/pkg/` 中随源码保存的 WASM 产物。

### 文档入口

- [需求与系统现状总览](docs/requirements-analysis.md)
- [后端开发指南](docs/backend-guide.md)
- [前端开发指南](docs/frontend-guide.md)
- [DSL 与流程引擎规范](docs/survey-dsl-plan.md)

## 工具版本与运行要求

| 组件 | 版本 / 约束 | 依据与说明 |
| --- | --- | --- |
| Rust / Cargo | stable ≥ 1.94，Rust 2024 edition | 三个 Rust 包均声明 `rust-version = "1.94"`、`edition = "2024"`；根目录 `Cargo.lock` 锁定依赖，仓库内命令使用 `--locked` |
| 原生构建工具链 | 平台 C 编译工具与本机链接器 | 部分依赖需要编译本地代码（如 `ring`）；Windows 通常需要 MSVC Build Tools 与 Windows SDK，Unix 使用系统 GCC/Clang |
| PostgreSQL | PostgreSQL 18 | `compose.yaml` 使用 `postgres:18`；`start.ps1` 使用本机 PostgreSQL 18 的 `initdb`、`pg_ctl`、`psql`、`createdb` 工具；无 SQLite 或内存数据库回退 |
| Node.js | `^22.18.0 \|\| >=24.12.0` | 定义于 `frontend/package.json` 的 `engines.node` |
| pnpm | `12.9.1` | 定义于 `frontend/package.json` 的 `packageManager`；依赖锁文件为 `frontend/pnpm-lock.yaml` |
| PowerShell | 5.1+ | `start.ps1` 开头声明 `#Requires -Version 5.1`；该脚本用于本地 Windows 开发启动 |
| wasm-pack 与 `wasm32-unknown-unknown` | 仅在重建 WASM 时需要 | `frontend/package.json` 的 `wasm:build` 直接调用 `wasm-pack`，未锁定其版本；`logic-wasm/Cargo.toml` 的 `wasm-pack` 元数据说明了 wasm-pack 0.15 的兼容设置并禁用默认 `wasm-opt` |

前端开发和测试直接使用仓库内的 `frontend/src/wasm/pkg/` 五个产物文件，不需要安装 Rust WASM 工具链。修改 `logic-core/` 或 `logic-wasm/` 后才需要重新构建并同步这些文件。

## 配置与本地启动

### 环境变量

后端启动时由 `dotenvy::dotenv()` 读取当前工作目录下的 `.env`；文件不存在会被忽略，其他读取错误会中止启动；进程环境变量优先于 `.env`。仓库根目录提供 `.env.example` 模板。配置在 `backend/src/config.rs` 中统一解析和校验，错误会直接阻止启动。

| 变量 | 必填 / 默认值 | 当前行为 |
| --- | --- | --- |
| `DATABASE_URL` | 必填 | PostgreSQL 连接串，只接受 `postgres://` 或 `postgresql://`；缺失、格式错误或协议不符合都会导致启动失败 |
| `LISTEN_ADDR` | 默认 `127.0.0.1:3000` | 必须是 `IP:端口` 形式的 `SocketAddr`，不接受主机名 |
| `PUBLIC_ORIGIN` | 默认 `http://localhost:3000` | 必须是规范化后的裸 `http(s)` origin：无路径、查询串、末尾 `/`；HTTPS 时必须设置 `COOKIE_SECURE=true`，HTTP 时禁止设置 `COOKIE_SECURE=true`；`http://` 且非 localhost/127.0.0.1/[::1] 时必须显式允许 `ALLOW_INSECURE_HTTP` |
| `COOKIE_SECURE` | 默认 `false` | 仅接受 `true` / `false`；决定会话 Cookie 是否带 `Secure`；必须与 `PUBLIC_ORIGIN` 的协议严格匹配（HTTPS 必为 `true`，HTTP 必为 `false`） |
| `ALLOW_INSECURE_HTTP` | 默认 `false` | 设为 `true` 时允许非本机明文 HTTP 启动，并记录告警；默认拒绝 |
| `TRUST_PROXY` | 默认 `false` | 设为 `true` 时，限流用的客户端地址从最后一个 `X-Forwarded-For` 头的最后一项、或 `X-Real-IP` 读取；否则只使用 TCP 连接对端地址 |
| `SESSION_TTL_SECONDS` | 默认 `86400` | 整数秒，允许范围 `1..=2592000`；用于会话过期时间和 Cookie `Max-Age` |
| `AUTH_REQUESTS_PER_MINUTE` | 默认 `60` | 正整数；按盲化客户端 IP 分桶，只限制 `/api/auth/login` 与 `/api/auth/register` |
| `SUBMISSIONS_PER_MINUTE` | 默认 `600` | 正整数；按盲化客户端 IP 与问卷 ID 分桶，限制 `POST /api/public/surveys/{id}/responses` |
| `RUST_LOG` | 默认 `questionnaire_api=info` | 传给 `tracing_subscriber::EnvFilter`；未设置或无效时使用默认过滤级别 |
| `ADMIN_USERNAME` | 仅 `create-admin` 命令必填 | 3—32 个 ASCII 字母、数字或下划线；创建时统一转为小写 |
| `ADMIN_PASSWORD` | 仅 `create-admin` 命令必填 | 8—128 个字符 |
| `SCHEMA_REBASELINE` | 默认关闭 | 只接受 `1`/`true` 或 `0`/`false`（空值视为关闭）；数据库结构指纹与 `backend/src/schema.sql` 不一致时，显式设置后启动会重新记录当前指纹并输出告警 |
| `TEST_DATABASE_URL` | 默认未设置 | 仅用于后端 PostgreSQL 集成测试；设置后测试在目标库中创建并删除独立 UUID schema |

前端 Vite 配置读取 `API_PROXY_TARGET`，可选文件为 `frontend/.env`，模板为 `frontend/.env.example`。该变量只用于 Vite 开发/预览服务器把 `/api` 代理到后端，默认值为 `http://127.0.0.1:3000`，不会注入浏览器运行时代码。

后端进程环境中的 `.env` 示例：

```dotenv
DATABASE_URL=postgres://questionnaire:change_me@127.0.0.1:5432/questionnaire
LISTEN_ADDR=127.0.0.1:3000
PUBLIC_ORIGIN=http://localhost:3000
COOKIE_SECURE=false
ALLOW_INSECURE_HTTP=false
TRUST_PROXY=false
SESSION_TTL_SECONDS=86400
AUTH_REQUESTS_PER_MINUTE=60
SUBMISSIONS_PER_MINUTE=600
RUST_LOG=questionnaire_api=info
```

与 Vite 开发服务器联调时，浏览器访问的是 `http://localhost:5173`，因此 `PUBLIC_ORIGIN` 需要配置为 `http://localhost:5173`，否则写请求会因同源校验失败返回 `403 csrf_rejected`。

### 一键启动：`start.ps1`

在仓库根目录执行 `.\start.ps1`。脚本执行以下流程：

1. 若指定 `-Stop`，停止 `.pgdata/` 管理的测试数据库后退出；与 `-ResetDb` 同时指定时只执行停止。
2. 若指定 `-ResetDb`，先停止并删除 `.pgdata/`，随后重新初始化。
3. 根目录没有 `.env` 时生成无 BOM UTF-8 的测试配置：`DATABASE_URL=postgres://questionnaire@127.0.0.1:55432/questionnaire_test`、`LISTEN_ADDR=127.0.0.1:3000`、`PUBLIC_ORIGIN=http://localhost:5173`，其余使用开发默认值；已有 `.env` 保持原样。
4. 在 `.pgdata/` 初始化并启动测试专用 PostgreSQL 实例：监听 `127.0.0.1:55432`，用户 `questionnaire`，`trust` 认证，编码 UTF-8，无 locale；数据库 `questionnaire_test` 不存在时创建。
5. 检查测试库中 `users` 表和管理员记录：不存在时以 `ADMIN_USERNAME=admin`、`ADMIN_PASSWORD=admin123456` 执行 `cargo run --locked -p questionnaire-api -- create-admin`；管理员已存在时执行 `cargo run --locked -p questionnaire-api -- migrate`。
6. 指定 `-DbOnly` 时在该步骤后退出，数据库保持运行。
7. 否则先启动 `pnpm --dir frontend run dev`，再运行 `cargo run --locked -p questionnaire-api`；后端按 Ctrl+C 停止后，脚本通过进程树终止前端开发服务器。测试数据库在脚本退出后继续由 `.pgdata/` 保存，除非手动停止或重置。

脚本要求 `initdb`、`pg_ctl`、`pg_isready`、`psql`、`createdb`、`cargo`、`pnpm` 位于 `PATH` 中，并对缺失命令给出对应提示。默认管理员 `admin` / `admin123456` 是脚本硬编码的本地测试凭据，仅在对应账号不存在时创建。

| 参数 | 作用 |
| --- | --- |
| `-ResetDb` | 停止并删除 `.pgdata/`，重新初始化干净测试数据库 |
| `-Stop` | 停止 `.pgdata/` 管理的测试数据库并退出 |
| `-DbOnly` | 只完成测试数据库、迁移与默认管理员初始化后退出 |

### 手动启动

#### 1. 准备 PostgreSQL

使用本机 PostgreSQL 18 时，创建数据库和角色后把连接串写入 `DATABASE_URL`。也可以使用仓库根目录的 `compose.yaml` 启动容器数据库：

```powershell
$env:POSTGRES_PASSWORD = 'change_me'
docker compose up -d db
```

Compose 服务 `db` 固定使用 `postgres:18`，创建数据库和用户 `questionnaire`，仅映射本机 `127.0.0.1:5432:5432`，数据保存在卷 `postgres_data`；`POSTGRES_PASSWORD` 未设置时 Compose 会直接报错。后端仍需在本机通过 Cargo 启动。

#### 2. 配置 `.env`

```powershell
Copy-Item .env.example .env
```

编辑根目录 `.env`，至少保证 `DATABASE_URL` 可用；本地前端通过 Vite 启动时把 `PUBLIC_ORIGIN` 设为 `http://localhost:5173`。

#### 3. 启动后端

```powershell
cargo run --locked -p questionnaire-api
```

默认进入 `serve` 命令。启动顺序为：读取 `.env`、初始化日志、解析并校验配置、连接 PostgreSQL（连接池最大 10、最小 1，连接和获取超时均为 5 秒）、执行数据库迁移、校验 `schema_meta` 中的结构指纹、绑定 `LISTEN_ADDR` 并开始监听，同时启动过期会话清理循环。Unix 下监听 Ctrl+C 与 SIGTERM，Windows 下监听 Ctrl+C，收到信号后优雅停机并关闭数据库连接。

健康检查与接口文档：

- `GET http://127.0.0.1:3000/health`：数据库 `ping` 成功返回 `200 {"status":"ready"}`，失败返回 `503 not_ready`。
- `GET http://127.0.0.1:3000/api/openapi.json`：OpenAPI 3.1 JSON 文档。

数据库结构定义唯一来源是 `backend/src/schema.sql`。每次启动都会执行迁移并校验 `schema.sql` 归一化摘要；指纹缺失或不一致时启动失败，提示使用 `SCHEMA_REBASELINE=1` 重新记录基线或重建开发库。

#### 4. 创建管理员

公开注册接口只能创建 `user` 角色。管理员通过 CLI 子命令插入：

```powershell
$env:ADMIN_USERNAME = 'admin'
$env:ADMIN_PASSWORD = 'your_strong_password'
cargo run --locked -p questionnaire-api -- create-admin
Remove-Item Env:ADMIN_USERNAME, Env:ADMIN_PASSWORD
```

`create-admin` 同样会先加载配置、连接数据库、执行迁移和结构校验。该命令只插入新的管理员，不覆盖或将已有普通用户升级为管理员；用户名重复时返回 `username_taken` 冲突并退出。管理员和普通用户共用 `POST /api/auth/login` 与前端 `/login` 页面。

其他服务子命令：

```powershell
cargo run --locked -p questionnaire-api -- migrate
cargo run --locked -p questionnaire-api -- serve
```

参数只接受 `serve`、`migrate`、`create-admin`，其他参数会返回用法错误。`migrate` 完成迁移与结构校验后退出；`serve` 是省略命令时的默认值。

#### 5. 启动前端

另开终端执行：

```powershell
Set-Location frontend
pnpm install --frozen-lockfile
pnpm run dev
```

浏览器访问 `http://localhost:5173`。Vite 固定监听 `localhost:5173` 且启用 `strictPort`；开发与预览服务器均只代理 `/api` 到 `API_PROXY_TARGET`（默认 `http://127.0.0.1:3000`），并设置 `changeOrigin: false` 以保留浏览器 `Origin`，后端继续执行同源校验。请统一使用 `http://localhost:5173` 访问前端，不要混用 `127.0.0.1:5173`。`/health` 不在 Vite 代理路径中，开发时直接访问后端地址。

## 运行模式与当前边界

### 后端命令模式

| 模式 | 行为 |
| --- | --- |
| `serve`（默认） | 完成迁移和结构校验后启动 HTTP 服务、过期会话清理循环与优雅停机 |
| `migrate` | 完成迁移和结构校验后关闭数据库连接并退出 |
| `create-admin` | 完成迁移和结构校验后，读取 `ADMIN_USERNAME` / `ADMIN_PASSWORD` 创建管理员并退出 |

### 问卷回收模式与状态

`surveys.status` 取值为 `unpublished`、`collecting`、`closed`、`archived`。发布后产生不可变版本记录 `versions`，当前版本由 `surveys.current_version_id` 指向。截止时间到达或有效回收份数达到 `max_responses` 时，读取逻辑会把仍为 `collecting` 的问卷视为 `closed`；定时开放时间之前仍保持 `collecting`，由公开填写边界拦截。

发布版本同时确定填写模式 `surveys.mode`：

- `anonymous`：不关联账号，`responses.respondent_id` 为空，数据库不通过问卷维度限制同一自然人重复提交。
- `login_once`：记录 `respondent_id`，通过唯一索引 `responses_once_per_account` 对同一问卷跨版本限制同一账号最多一次正式提交。

前端路由使用 HTML5 history 模式（`createWebHistory`），主要页面包括工作台 `/` 与 `/surveys`、归档 `/archive`、问卷编辑 `/surveys/:id/edit`、答卷与统计 `/surveys/:id/reports`、账户设置 `/settings`、平台管理 `/admin`、校园问卷广场 `/plaza`、登录 `/login`、注册 `/register`、公开填写 `/s/:id`。

### HTTP 与安全边界

- 除 `GET`、`HEAD`、`OPTIONS` 外的所有请求必须同时满足 `Origin == PUBLIC_ORIGIN` 且携带 `X-CSRF-Protection: 1`，否则返回 `403 csrf_rejected`。
- 后端未启用跨域 CORS；前端 API 客户端使用相对路径 `/api/...`、`credentials: 'same-origin'` 与 `cache: 'no-store'`，写请求自动附加 `X-CSRF-Protection: 1`。
- 所有经过统一中间件的响应都带有 `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`。
- 会话 Cookie 名称为 `session`，属性为 `HttpOnly`、`SameSite=Lax`、`Path=/`、`Max-Age=SESSION_TTL_SECONDS`，`Secure` 由 `COOKIE_SECURE` 控制；数据库只保存会话秘密的摘要。
- 限流在单个进程内存中维护固定窗口，使用每日随机盐对 IP 做 SHA-256 摘要，不记录明文 IP。认证限流和提交限流分别使用 `AUTH_REQUESTS_PER_MINUTE`、`SUBMISSIONS_PER_MINUTE`；访问口令核验另按（IP 摘要，问卷 ID）固定限制为每分钟 20 次。UTC 跨日时重新生成盐并清空旧桶，桶表最多跟踪 10000 个键，超出后回收过期或最早开始的窗口。
- 已发布版本的编译结果在进程内 `VersionCache` 中缓存。限流计数与版本缓存均为单进程状态；会话、问卷、答卷、审计记录保存在 PostgreSQL。

## 生产构建与部署边界

### 构建产物

```powershell
# 后端 Release 二进制
cargo build --release --locked -p questionnaire-api
# 产物：target/release/questionnaire-api（Windows 为 questionnaire-api.exe）

# 前端静态资源
Set-Location frontend
pnpm install --frozen-lockfile
pnpm run build
# 产物：frontend/dist/
```

`pnpm run build` 先执行 `vue-tsc --noEmit`，再执行 `vite build`，构建目标为 `es2022`。本地预览前端产物可执行 `pnpm run preview`，仍固定使用 `localhost:5173` 并代理 `/api`。

### 进程与网络拓扑

后端进程本身只启动明文 HTTP 监听，不提供 TLS 终结，也不托管前端静态文件。后端路由只包含 `/api/*`、`/health` 与 `/api/openapi.json`，其他路径统一返回 JSON `404`。因此生产部署中前端静态产物与 API 需由外部 Web 服务器或反向代理统一提供：

```text
浏览器
  │ HTTPS
  ▼
反向代理
  ├── /api/*  ──────────────► questionnaire-api（LISTEN_ADDR，默认 127.0.0.1:3000）
  ├── /health ──────────────► 同上
  └── 其余路径 ─────────────► frontend/dist/ 静态文件
                              非文件路径回退到 index.html（SPA history 路由）
                                         │
                                         ▼
                                    PostgreSQL 18
```

部署配置与代码约束如下：

- `PUBLIC_ORIGIN` 必须设置为浏览器实际访问的对外裸 origin，例如 `https://survey.example.com`；HTTPS origin 必须搭配 `COOKIE_SECURE=true`，否则配置校验失败。
- 反向代理需把请求的 `Origin`、`Cookie`、`X-CSRF-Protection` 头以及请求体转发给后端；所有写请求的 `Origin` 必须与 `PUBLIC_ORIGIN` 完全一致。
- 只有确认后端部署在可信反向代理之后时才设置 `TRUST_PROXY=true`；否则限流应使用 TCP 对端地址，避免客户端伪造 `X-Forwarded-For`。该开关只影响限流客户端地址提取，不改变 CSRF 的 `Origin` 校验。
- 非本机 HTTP 只有在 `ALLOW_INSECURE_HTTP=true` 时才允许启动，并会记录告警；默认拒绝。
- 后端每次启动都连接 `DATABASE_URL` 指向的数据库并执行迁移与结构指纹校验，因此该数据库角色需要能够访问迁移记录并完成首次/变更时的结构操作。结构指纹与 `schema.sql` 不一致且未设置 `SCHEMA_REBASELINE=1` 时服务拒绝启动。
- 后端自身的请求体上限为：业务接口默认 1 MiB；问卷创建（与 `GET /api/surveys` 列表共挂该层）与草稿保存路由 8 MiB；公开提交接口 1 MiB。反向代理层的请求体上限低于这些值时会在到达后端前拒绝请求。
- `/health` 会实际执行数据库 `ping`；后端返回 `503` 表示当前不可用，可用作就绪探针。
- 限流计数、访问口令计数与已发布版本缓存仅存在于单个进程内；多实例部署时各实例独立计数和缓存。会话与业务数据均存储在 PostgreSQL。

## 开发命令

### Rust workspace

在仓库根目录执行：

```powershell
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

`cargo test --locked --workspace` 默认不要求 PostgreSQL：`backend/src/tests/pg_integration.rs` 在未设置 `TEST_DATABASE_URL` 时直接跳过；其他后端单元测试使用断开连接的 `AppState` 或内存夹具，`logic-core` 与 `logic-wasm` 测试不访问外部服务。设置 `TEST_DATABASE_URL` 后，集成测试会在该数据库内为每个用例创建独立 `wenxu_test_<uuid>` schema，执行迁移、结构校验与测试后删除该 schema，不读取或修改公共表。

测试目录当前包括：

- `backend/src/tests/`：`config`、`error_and_http`、`security_and_router`、`auth_and_admin`、`surveys_and_submissions`、`reports`、`stats_math`（双题交叉列联与卡方精度）、`pg_integration`（PostgreSQL 集成测试）。
- `logic-core/src/tests/` 与 `logic-core/tests/`：领域规则单元测试（含 `piping` 动态文本插值）及与 `fixtures/survey-logic/` 共读的契约集成测试。
- `logic-wasm/tests/smoke.rs`：WASM 边界 JSON 信封测试。
- `frontend/tests/{contract,unit,integration}/`：前端契约（3 份）、单元（21 个模块）与集成（2 份）测试，使用同一份 `fixtures/survey-logic/` 夹具。

### 前端

在 `frontend/` 目录执行：

```powershell
pnpm install --frozen-lockfile
pnpm run dev
pnpm run test:regression
pnpm run typecheck
pnpm run format:check
pnpm run build
pnpm run preview
pnpm run wasm:build
```

各脚本定义于 `frontend/package.json`：

| 脚本 | 实际命令 |
| --- | --- |
| `dev` | `vite` |
| `preview` | `vite preview` |
| `test:regression` | `node --test` |
| `typecheck` | `vue-tsc --noEmit` |
| `build` | `vue-tsc --noEmit && vite build` |
| `format` / `format:check` | 对 `src`、`scripts`、`vite.config.ts`、`index.html`、`package.json`、`tsconfig.json`、`.prettierrc.json` 执行 Prettier |
| `wasm:build` | `wasm-pack build ../logic-wasm --target bundler --release --no-opt && node scripts/copy-wasm.mjs` |

`wasm:build` 需要 `wasm32-unknown-unknown` target 与 `wasm-pack`。脚本先在 `logic-wasm/pkg/` 生成 bundler 产物，再把 `logic_wasm.js`、`logic_wasm_bg.js`、`logic_wasm_bg.wasm`、`logic_wasm.d.ts`、`logic_wasm_bg.wasm.d.ts` 复制到 `frontend/src/wasm/pkg/`，并对生成的 `logic_wasm_bg.js` 做类型标注与兼容性替换。仓库当前直接保存了这五个生成产物，前端开发与 `node --test` 直接使用它们。

### 编译配置

- 根 `Cargo.toml`：`dev` profile 对工作区自身代码设置 `opt-level = 0`、保留调试信息，对第三方依赖设置 `opt-level = 3`；`release` profile 设置 `opt-level = 3`、`codegen-units = 1`、`lto = "fat"`、`strip = "symbols"`、`panic = "abort"`。
- `.cargo/config.toml`：将 Cargo 子进程的 `TMP` / `TEMP` 强制指向工作区内的 `target/`；为 `wasm32-unknown-unknown` 目标设置 `--cfg getrandom_backend="wasm_js"`。
- 可选开发加速：`.cargo/config.toml` 定义了 `cargo +nightly cranelift` 别名（等价于带 `-Zcodegen-backend --config .cargo/cranelift.toml` 的 build），仅在使用 nightly 与 `rustc-codegen-cranelift-preview` 组件、且显式传入 `--config .cargo/cranelift.toml` 时启用 Cranelift；默认 stable 构建、发布构建和检查仍使用 LLVM。
- `.cargo/cranelift.toml` 为 `dev` 和 `test` profile 配置 `codegen-backend = "cranelift"`，只在显式带 `--config` 时读取。