# 公开填写与正式提交

公开填写模块由 [`backend/src/submissions.rs`](../backend/src/submissions.rs) 实现，对外提供公开元信息、公开题面和正式提交三个接口；数据访问与行锁由 [`backend/src/repository.rs`](../backend/src/repository.rs) 提供，答卷与幂等记录落库结构定义在 [`backend/src/schema.sql`](../backend/src/schema.sql)。路由在 [`backend/src/lib.rs`](../backend/src/lib.rs) 中并入全局 Router，所有响应经过 [`backend/src/security.rs`](../backend/src/security.rs) 的统一请求闸门。

相关模块的边界：

- 题目答案的题型校验与规范化位于 [`logic-core/src/domain.rs`](../logic-core/src/domain.rs)，详见 [`domain.md`](domain.md)。
- 规则、流程重建、题目三态与结束语渲染位于 [`logic-core/src/flow.rs`](../logic-core/src/flow.rs) 与 [`logic-core/src/piping.rs`](../logic-core/src/piping.rs)，详见 [`flow.md`](flow.md) 和 [`survey-dsl-plan.md`](survey-dsl-plan.md)。
- 会话认证、CSRF 与限流设计详见 [`auth.md`](auth.md)；答卷统计、列表和导出消费 `responses` 表的方式详见 [`reports.md`](reports.md)。
- 前端填写页调用这些接口的方式详见 [`fill.md`](fill.md)。

## 1. 接口与路由

`submissions::router()` 注册三个 `OpenApiRouter` 路由，并统一挂载 `DefaultBodyLimit::max(domain::MAX_SUBMISSION_BYTES)`，其值为 `1024 * 1024` 字节（1 MiB）。

| 方法与路径 | Handler | 请求体与认证 | 成功响应 |
| --- | --- | --- | --- |
| `GET /api/public/surveys/{id}/meta` | `public_survey_meta` | 无请求体；不解释 Cookie，不校验访问口令 | `200 PublicSurveyMeta` |
| `GET /api/public/surveys/{id}` | `public_survey` | 可选会话 Cookie、可选 `X-Survey-Access-Code` | `200 PublicSurvey` |
| `POST /api/public/surveys/{id}/responses` | `submit` | JSON `SubmitRequest`；可选会话 Cookie、`X-Survey-Access-Code`、`X-Expected-Account` | 首次成功 `201 SubmissionReceipt`；合法重试 `200 SubmissionReceipt` |

路径参数通过 `ApiPath<Uuid>` 解析，格式非法返回 `400 invalid_path`。提交请求体通过 `ApiJson<SubmitRequest>` 解析，JSON 格式或字段类型错误返回 `400 invalid_json`，超过大小上限返回 `413 body_too_large`。后端响应统一为 JSON，错误体由 [`backend/src/error.rs`](../backend/src/error.rs) 定义为：

```json
{
  "error": {
    "code": "错误码",
    "message": "可展示的中文说明",
    "question_id": null
  }
}
```

题目级校验错误会填充 `question_id`；内部错误只返回通用 `internal_error` 文案，并通过 `x-error-id` 响应头与日志关联，不暴露数据库细节。

### 1.1 全局写请求检查

在进入上述 Handler 前，[`backend/src/security.rs`](../backend/src/security.rs) 的 `guard` 对所有非 `GET/HEAD/OPTIONS` 请求执行：

1. 检查 `Origin` 精确等于配置的 `PUBLIC_ORIGIN`，且 `X-CSRF-Protection` 精确等于 `1`；不满足返回 `403 csrf_rejected`。CSRF 拒绝不消耗限流配额。
2. 对 `POST /api/public/surveys/{id}/responses` 消耗公开提交固定窗口限流桶；桶键为（当日加盐客户端 IP 摘要，问卷 ID），窗口 60 秒，上限取自 `SUBMISSIONS_PER_MINUTE`，默认 600，配置要求大于 0。路径中的问卷 ID 无法解析时使用 `Uuid::nil()` 哨兵桶，之后仍由路径提取器返回 `400 invalid_path`。
3. 所有响应（包括安全中间件自身产生的错误）附带 `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`。

客户端 IP 默认取 TCP 对端地址；仅当 `TRUST_PROXY=true` 时读取最后一条 `X-Forwarded-For` 的最右有效项，失败则回退 `X-Real-IP`，再不成功则使用对端地址。`Limits` 中的桶映射上限为 10,000 项，达到上限时先移除过期窗口，再淘汰最早开始的窗口；跨 UTC 自然日重新生成盐并清空所有限流桶。

访问口令校验另有一个独立桶，按（加盐 IP 摘要，问卷 ID）限制每分钟 20 次，详见下文“访问口令门禁”。

## 2. 公开读取

三个公开接口共用 `load_public_survey` 读取问卷元数据与当前发布版本，然后根据接口职责追加不同检查。读取题面与元信息不开启数据库事务，也不使用行锁；问卷元数据、发布者禁用状态、已发布版本和登录限次是否已提交分别直接查询。所有时间比较使用 `repository::now_micros()` 生成的 UTC 微秒时间。

### 2.1 共用加载流程

`load_public_survey` 的执行顺序如下：

1. 查询 `surveys` 的元数据列，不读取 `draft` JSONB。行不存在返回 `404 not_found`。
2. 读取发布者 `users.disabled`。发布者被禁用返回 `409 publisher_disabled`，文案为“发布者账号暂不可用，问卷暂停接受填写”。发布者记录缺失时返回 `500 internal_error`。
3. 调用 `repository::ensure_collecting` 检查回收资格，判断顺序固定：
   - `taken_down = true` → `409 taken_down`
   - 状态为 `unpublished` → `404 not_found`
   - 状态为 `archived` → `409 archived`
   - 已到截止时间 `deadline <= now` → `409 deadline_passed`
   - 配置了 `max_responses` 且 `complete_count >= max_responses` → `409 quota_reached`
   - 状态为 `closed` → `409 collection_closed`
   - 仅 `collecting` 且未触发上述条件时通过。
4. 取 `current_version_id`；正常由数据库约束保证已发布问卷存在该值，缺失时返回 `500 internal_error`。通过 `repository::load_version` 按（问卷 ID，版本 ID）加载并编译已发布题面，版本缺失返回 `500 internal_error`。

`ensure_collecting` 对 `open_at` 不做检查，因此 `/meta` 在“尚未到开放时间”时仍可返回 200。

### 2.2 `GET /api/public/surveys/{id}/meta`

该接口只读取元信息，不返回题面、发布版本 ID、发布者信息、口令摘要或答卷：

- 不调用 `ensure_open`，不校验访问口令，不解释 Cookie，不检查 `login_once` 是否已经提交。
- 因此 `open_at > now` 时正常返回 200，响应中带 `server_now` 供前端校准倒计时；已关闭、已到期、满额、下架、发布者禁用时仍按 `load_public_survey` 的冲突错误拒绝。未发布问卷返回 404。
- `title`、`description`、`purpose` 取自当前发布版本的不可变 `Document`，不是可编辑草稿。
- `remaining_responses` 仅在配置 `max_responses` 时返回 `max(0, max_responses - complete_count)`；未设上限时返回 `null`。
- `requires_access_code` 只返回布尔值（`access_code_hash.is_some()`），不返回摘要或明文。
- `mode` 取问卷当前模式；模式为空时按 `anonymous` 处理（数据库约束同时要求非未发布问卷必须设置模式）。

响应字段：`survey_id`、`title`、`description`、`purpose`、`mode`、`open_at`、`server_now`、`deadline`、`max_responses`、`remaining_responses`、`requires_access_code`、`privacy`。

### 2.3 `GET /api/public/surveys/{id}`

该接口在共用加载之后依次执行：

1. `ensure_open`：当 `open_at` 存在且 `now < open_at` 时返回 `409 not_yet_open`，避免提前读到题目内容。
2. 访问口令门禁：问卷配置了 `access_code_hash` 时先占用口令限流配额，再校验 `X-Survey-Access-Code`；详见下文。
3. 当填写模式为 `login_once` 时，使用 `auth::authenticate` 校验会话 Cookie 有效、会话未过期且账号未被禁用，失败返回 `401 unauthorized`；随后查询该账号是否已有本问卷任何版本的答卷，有则返回 `409 already_submitted`。
4. 当填写模式为 `anonymous` 或 `mode` 为空时，完全不解释 Cookie，即使请求携带登录 Cookie 也不会产生匿名之外的关联。

（注：OpenAPI 注解中 `409` 说明泛述了“填写模式已变”，但 `read_public_survey` 实际只可能返回 `publisher_disabled`、`taken_down`、`archived`、`deadline_passed`、`quota_reached`、`collection_closed`、`not_yet_open`、`already_submitted`。）

响应字段：`survey_id`、`version_id`、`version_number`、`mode`、`open_at`、`deadline`、`max_responses`、`remaining_responses`、`document`、`privacy`。其中 `document` 是当前发布版本的已编译题面，包含题目、规则和流程等发布内容，不包含发布者草稿、发布者账号或口令信息。

### 2.4 隐私提示

`PrivacyNotice` 按填写模式返回四个固定文案字段：

- `mode_notice`：`anonymous` 与 `login_once` 使用不同文案。匿名模式说明即使已登录也不关联账号、不承诺按自然人限次；登录限次模式说明同一账号跨版本最多提交一次，平台保留内部账号关联用于限次，不能称为完全匿名，发布者页面及导出不提供账号信息。
- `data_visibility`：说明答卷、统计和导出仅向本问卷发布者开放，管理员治理接口不提供他人答卷，并区分数据库运维权限与业务角色。
- `sensitive_data_notice`：提示只提交调查所需的非敏感信息，不要填写密码、证件号码等。
- `public_link_notice`：说明公开链接不是保密访问控制，系统不采集设备指纹或地理位置。

### 2.5 访问口令门禁

访问口令只通过请求头 `X-Survey-Access-Code` 传递，不写入数据库、Cookie 或日志：

- 问卷创建/更新时，后端用 `SHA256(survey_id 的原始 UUID 字节 + ":" + code)` 计算十六进制摘要并保存到 `surveys.access_code_hash`；数据库要求 nullable 或长度恰为 64。
- 校验时要求请求头恰好存在一个可转为可见 ASCII 文本（`HeaderValue::to_str`）的值；缺失、重复或包含非可见 ASCII 字节时均返回 `403 invalid_access_code`。
- 比较使用常量时间字节比较，比较对象是请求头口令计算出的摘要与数据库摘要。
- 当问卷未配置口令时，`enforce_access_code_gate` 直接通过，既不要求请求头也不消耗口令限流配额。
- 配置口令时，先消耗每分钟 20 次的（客户端 IP 摘要，问卷 ID）口令桶，再校验口令；即使携带正确口令，第 21 次请求也会先返回 `429 rate_limited`，无法绕过已耗尽的守卫。
- 该门禁用于 `GET /api/public/surveys/{id}` 和首次提交；`/meta`、以及成功记录的幂等重放不执行该门禁。

## 3. 正式提交请求契约

`POST /api/public/surveys/{id}/responses` 接收 `SubmitRequest`，结构体使用 `#[serde(deny_unknown_fields)]`，传入多余字段时 JSON 解析失败并返回 `400 invalid_json`。`SubmitRequest` 不实现 `Debug`，避免排错时输出答案或提交秘密。

| 字段 | 类型 | 约束与说明 |
| --- | --- | --- |
| `version_id` | UUID | 必填；必须是本问卷已发布的版本。首次提交还必须是当前版本；成功记录重放必须是原提交版本 |
| `idempotency_key` | UUID | 必填；仅接受 RFC 4122 变体的 UUIDv4 或 UUIDv7，其他版本、Nil 或非 RFC 变体返回 `422 validation_failed` |
| `answers` | `Vec<Answer>` | 必填数组；每项包含 `question_id`（UUID）和 `value`（题型相关的 JSON 值，`null` 表示未回答）。使用数组接收以便领域层识别重复题目 |
| `channel` | `Option<String>`，默认省略 | 可选分发渠道；长度 1—32 个 Unicode 标量值、首尾不能有空白、不能含控制字符，且不能等于报表筛选保留字 `__direct__`，否则 `422 validation_failed` |
| `duration_ms` | `Option<i64>`，默认省略 | 可选填答耗时（毫秒），范围 `0..=604_800_000`（最多 7 天），越界返回 `422 validation_failed` |

在取得问卷行锁之前，提交入口先校验 `idempotency_key`、`channel`、`duration_ms`，并计算：

```text
key_hash = hex(SHA256(idempotency_key.as_bytes()))
```

`as_bytes()` 取 16 字节原始 UUID 值，文本大小写与连字符格式不会改变 `key_hash`。数据库只保存 `key_hash`，不保存原始幂等秘密。

### 3.1 回执结构

成功提交和成功重放都返回 `SubmissionReceipt`：

```json
{
  "status": "submitted",
  "receipt_id": "<UUID>",
  "outcome": "complete",
  "message": "感谢填写，您的答卷已提交"
}
```

- `status` 是单值枚举 `SubmissionStatus::Submitted`，序列化为 `"submitted"`。
- `receipt_id` 是新答卷的 `responses.id`，使用 `Uuid::now_v7()` 生成；重放返回原 `receipt_id`。
- `outcome` 为流程终点：`complete` 或 `screen_out`。两者都是正式成功记录。
- `message` 为最终展示结束语：优先取领域层 `evaluate_submission` 返回的已插值非空节点结束语；正常完成且节点无文案时，领域层会尝试渲染问卷级 `thank_you`；两者都不存在或渲染为空时，`resolve_end_message` 使用系统默认文案：
  - `complete`：`感谢填写，您的答卷已提交`
  - `screen_out`：`感谢您的参与，根据您的回答本次调查已结束`

`responses` 表没有存储 `message` 列；回执中的结束语在每次响应时根据不可变发布版本和提交答案重新求值得到。

## 4. 正式提交流程与事务

`submit_response` 的完整执行顺序如下。除明确标注“锁外”或“独立连接”的步骤外，数据库操作都在同一个事务中完成。

1. **锁外请求检查**：校验幂等键、渠道、耗时，计算 `key_hash`。
2. **开启事务并锁定问卷行**：`lock_public_survey` 调用 `state.db.begin()`，以 `SELECT ... FOR UPDATE`（`LockType::Update`）读取 `surveys` 的 16 个元数据列，不读取 `draft`。问卷不存在返回 `404 not_found`。若模式为 `login_once`，在同一事务内调用 `auth::authenticate` 验证 Cookie，失败返回 `401 unauthorized`；`anonymous` 或模式为空时 `respondent_id` 为 `None`，不解释 Cookie。随后在同一事务内读取发布者的 `users.disabled`。
3. **核对预期账号**：`X-Expected-Account` 可省略。提供时只能出现一次，且必须是与认证得到的 `respondent_id` 一致的 UUID。重复（即使值相同）、格式非法或账号不一致均返回 `409 account_changed`。该头不覆盖认证结果，也不能让匿名提交取得账号作用域。
4. **查询历史幂等记录**：在事务中按 `(survey_id, scope, key_hash)` 查询 `responses`。`scope` 由 `submission_scope` 生成：匿名固定为 `"anonymous"`，登录账号为 `respondent_id.to_string()`。若找到历史记录但记录中的 `version_id` 与本次请求不同，立即返回 `409 idempotency_conflict`。
5. **确定提交时间**：在取得行锁后调用 `repository::now_micros()` 得到 `submitted_at`；后续可用性判断、落库时间与自动关闭更新时间都使用这一时刻。
6. **仅首次提交执行可用性检查**：
   - `ensure_available` 先拒绝发布者禁用（`409 publisher_disabled`），再调用 `ensure_collecting` 检查下架、未发布、归档、截止、满额和已关闭，最后调用 `ensure_open` 检查定时开放（`409 not_yet_open`）。
   - 执行访问口令门禁：配置口令时消耗口令桶并校验 `X-Survey-Access-Code`。
   - 当 `respondent_id` 存在时，查询同一问卷下该账号是否已有任何 `responses` 记录，有则返回 `409 already_submitted`。
7. **加载请求版本**：在当前事务中通过 `repository::load_version` 加载属于该问卷的 `version_id`。版本不存在或不属于该问卷返回 `422 validation_failed`。首次提交时还要求 `version_id == current_version_id`，否则返回 `409 version_changed`；历史版本只允许用于已有成功记录的幂等重放。
8. **重建并校验提交**：调用发布版本已编译计划上的 `evaluate_submission(request.answers)`，一次性得到：
   - 规范化答案 `answers`（`BTreeMap<question_id, value>`）
   - 全题三态 `question_states`（每题 `answered`、`unanswered` 或 `skipped`）
   - 从入口重建的流程路径 `path`（不落库）
   - 最终 `outcome`
   - 渲染后的节点或问卷级 `end_message`
   未知题目、重复题目、重复选项、不适用答案、类型或范围错误、缺失必填答案、未决分支或动态插值错误都会转为 `422 validation_failed`，带题目 ID 的错误同时返回 `question_id`。该过程不接受客户端历史或预先计算的可信路径。
9. **计算规范化载荷摘要**：`submission_payload_hash` 将 `version_id`、规范化 `answers`、`channel`、`duration_ms` 按固定结构流式序列化为 JSON 并计算 SHA-256 十六进制摘要 `payload_hash`。答案顺序、多选选项顺序等不影响规范化后的摘要；版本、渠道、耗时或规范化答案变化都会改变摘要。
10. **处理重放**：如果第 4 步已找到历史记录，则比较原 `payload_hash` 与本次 `payload_hash`：
    - 一致：返回 `200`，回执使用原 `receipt_id`、原 `outcome` 和本次求值得到的 `message`，提交事务后返回。
    - 不一致：返回 `409 idempotency_conflict`。
11. **首次写入答卷**：使用 `Uuid::now_v7()` 生成 `receipt_id`，向 `responses` 插入一条记录，包含完整规范化答案、三态、终点、渠道、耗时、幂等哈希和提交时间。这里不使用 upsert，插入失败不会覆盖已有记录。
12. **更新配额并提交事务**：插入成功后，若 `outcome == complete`，调用 `next_quota_state` 将 `complete_count` 加一；当配置了 `max_responses` 且新计数达到或超过上限时，同事务将 `surveys.status` 置为 `closed` 并写入 `updated_at = submitted_at`。`screen_out` 不改变 `complete_count`，也不触发自动关闭。随后提交事务并返回 `201` 与新回执。
13. **唯一约束冲突重判**：如果插入返回 PostgreSQL 唯一约束冲突，事务回滚（此时尚未更新 `complete_count`），随后改由连接池上的独立查询按 `(survey_id, scope, key_hash)` 重新查找：
    - 找到历史记录且载荷摘要一致：返回 `200` 原回执。
    - 找到历史记录但载荷摘要不同：返回 `409 idempotency_conflict`。
    - 未找到同幂等键记录：返回 `409 already_submitted`，用于同一账号在并发或跨版本提交时被账号唯一索引拦截的情况。
    其他数据库错误转为 `500 internal_error`，未成功提交的请求不会占用填写次数。

### 4.1 成功重放的语义边界

成功记录的合法重放具有以下行为：

- 仍会先取得问卷行锁，并在 `login_once` 模式下重新验证会话身份；`anonymous` 模式仍不解释 Cookie。
- 仍会执行 `X-Expected-Account` 核对、历史版本归属检查和答案求值；格式非法、答案非法或预期账号不一致仍会被拒绝。
- 跳过首次提交的可用性检查与访问口令门禁，因此原载荷在以下情况仍可返回 `200`：问卷关闭、满额、到达截止时间、下架、发布者禁用、口令变更、发布新版本切换当前版本。代码对 `screen_out` 的重放与 `complete` 的重放采用相同规则。
- 新的首次提交不能使用历史版本；如果问卷已切换到新版本，旧版本首次提交返回 `409 version_changed`。未知版本始终返回 `422 validation_failed`。
- 同一 `(survey_id, scope, key_hash)` 一旦存在记录，更换 `version_id` 会在可用性和答案校验之前返回 `409 idempotency_conflict`；版本相同但规范化答案、渠道或耗时变化，也会返回该错误。

### 4.2 并发与配额

- `surveys` 元数据行上的 `FOR UPDATE` 排他锁使同一问卷的首次提交、重放与其他持有同一行锁的写路径串行化。所有者问卷写路径通过 `repository::lock_owned_survey_meta` / `begin_owned_survey_write` 获取相同行锁；管理员下架与恢复通过 `repository::lock_survey_meta` 获取相同行锁。所有者关闭、归档、恢复、修改回收设置、发布版本等路径都先取得问卷元数据行锁。
- 因此 `complete_count` 的读取、检查与递增在同一问卷行锁内完成。真实 PostgreSQL 测试中，20 个并发 `complete` 提交在 `max_responses = 5` 时恰好 5 个返回 `201`、15 个返回 `409 quota_reached`，落库 `complete_count = 5`、状态为 `closed`。
- 事务内插入 `responses` 后再更新 `surveys`；如果任一后续步骤失败，整个事务回滚，不会留下半份答卷或错误增加计数。
- 两条数据库唯一约束共同作为最后防线：
  - `UNIQUE (survey_id, scope, key_hash)` 保证同一作用域内同一幂等键只能成功一次。
  - 部分唯一索引 `responses_once_per_account ON responses(survey_id, respondent_id) WHERE respondent_id IS NOT NULL` 保证登录限次模式下同一账号在同一问卷下跨发布版本、跨 `complete`/`screen_out` 最多只有一条正式记录。匿名答卷的 `respondent_id` 为 `NULL`，不参与该索引限次。
- 并发冲突处理依赖插入唯一约束失败后的回滚重查；如果并发事务已成功提交，会按重放或 `already_submitted` 返回，而不会返回数据库原始错误。

## 5. 持久化模型

`responses` 表在 [`backend/src/schema.sql`](../backend/src/schema.sql) 中定义，一条记录同时保存完整答案、三态、流程终点、幂等指纹和可选分发信息：

| 列 | 类型与约束 | 含义 |
| --- | --- | --- |
| `id` | `uuid PRIMARY KEY` | 答卷与回执 ID，当前由 `Uuid::now_v7()` 生成 |
| `survey_id` | `uuid NOT NULL REFERENCES surveys(id)` | 所属问卷 |
| `version_id` | `uuid NOT NULL` | 提交所用发布版本 |
| `respondent_id` | `uuid REFERENCES users(id)` | 登录限次模式下的填写账号；匿名模式为 `NULL` |
| `scope` | `text NOT NULL` | 幂等作用域：`anonymous` 或账号 UUID 字符串 |
| `key_hash` | `text NOT NULL` | `idempotency_key` 原始字节的 SHA-256 十六进制摘要 |
| `payload_hash` | `text NOT NULL` | 规范化版本、答案、渠道、耗时的 SHA-256 十六进制摘要 |
| `answers` | `jsonb NOT NULL CHECK (jsonb_typeof(answers) = 'object')` | 规范化后的已答有效答案，键为题目 UUID 字符串 |
| `outcome` | `text NOT NULL CHECK (outcome IN ('complete', 'screen_out'))` | 流程终点 |
| `question_states` | `jsonb NOT NULL CHECK (jsonb_typeof(question_states) = 'object')` | 所有题目的三态，值为 `answered`、`unanswered` 或 `skipped` |
| `channel` | `varchar(32)`，可空，检查非空去空白且无控制字符 | 可选分发渠道；`NULL` 表示无渠道直达样本 |
| `duration_ms` | `bigint`，可空，检查 `0..=604800000` | 可选填答耗时（毫秒） |
| `submitted_at` | `timestamptz NOT NULL` | 服务端在取得问卷行锁后记录的提交时间，微秒精度 |

其他表级约束：

- `FOREIGN KEY (survey_id, version_id) REFERENCES versions(survey_id, id)`：版本必须属于该问卷，不能引用其他问卷的版本。
- `UNIQUE (survey_id, scope, key_hash)`：同问卷同作用域的幂等唯一性。
- 检查约束：`respondent_id IS NULL AND scope = 'anonymous'` 或 `respondent_id IS NOT NULL AND scope = respondent_id::text`，确保作用域与账号列一致。
- `responses_once_per_account` 部分唯一索引：`WHERE respondent_id IS NOT NULL` 时按 `(survey_id, respondent_id)` 唯一。

索引：

- `responses_version_time (survey_id, version_id, submitted_at, id)`
- `responses_version_outcome_time (survey_id, version_id, outcome, submitted_at, id)`
- `responses_version_channel_time (survey_id, version_id, channel, submitted_at, id) WHERE channel IS NOT NULL`
- `responses_version_duration_time (survey_id, version_id, duration_ms, submitted_at, id)`

报表和导出按版本、时间、结果、渠道和最短耗时筛选这些列；`reports.rs` 中的 `ChannelFilter` 将 `__direct__` 解释为 `channel IS NULL`，提交接口因此禁止渠道标签使用 `__direct__`，并通过 `submissions::validate_channel` 对具名渠道做同样的长度、空白和控制字符校验。数据库层另外通过 `channel` 列约束、`duration_ms` 上下界和 JSONB 对象检查兜底；应用层校验与数据库检查在真实 PostgreSQL 测试中分别覆盖。

发布版本表 `versions` 通过 `(survey_id, id)` 唯一约束和 `surveys.current_version_id` 外键关联当前版本；已发布版本由发布流程写入新行，不修改既有版本内容。因此使用旧版本 ID 进行成功重放时，仍可加载原版本并重建答案与结束语。数据库结构指纹由 [`backend/src/migration.rs`](../backend/src/migration.rs) 在启动和迁移时校验，要求库结构与编译期 `schema.sql` 一致。

## 6. `repository.rs` 共享能力

[`backend/src/repository.rs`](../backend/src/repository.rs) 为公开读取、提交和其他问卷写路径提供以下共享逻辑：

- `now_micros()`：将当前时间截断到 PostgreSQL `timestamptz` 的微秒精度，公开读取与提交使用同一时间基准。
- `survey_meta_columns()` 与 `SurveyMetaRow`：定义 `surveys` 的 16 个元数据列投影（不包含 `draft`），供公开读取、行锁查询和其他模块复用，避免整份草稿 JSONB 被搬进内存。
- `VersionCache`：`Mutex<Vec<((survey_id, version_id), Arc<PublishedVersion>)>>`，容量 256，命中时移到队尾，超限淘汰最久未使用条目。键包含问卷 ID，不能通过缓存命中绕过版本归属检查。缓存的 `PublishedVersion` 持有已编译的 `PreparedDocument`，发布版本不可变，可跨请求共享。
- `load_version(db, cache, survey_id, version_id)`：先查缓存；未命中时按 `id` 和 `survey_id` 查询 `versions` 的 `id`、`number`、`document`，反序列化为 `Document` 后调用 `PreparedDocument::new` 编译，并写入缓存。版本不存在或不属于该问卷时返回 `None`。
- `ensure_collecting(...)`：新提交和公开读取共用的回收资格判断，错误顺序见上文；不检查 `open_at`，供 `/meta` 在未开放时仍能返回元信息。
- `remaining_responses(max_responses, complete_count)`：未设上限返回 `None`，设有上限返回 `max(0, max_responses - complete_count)`。
- `lock_survey_meta` / `lock_owned_survey_meta`：以 `FOR UPDATE` 锁定问卷元数据行的管理员路径与所有者路径；`begin_owned_survey_write` 在其上开启事务、取时间并调用 `expire_survey`。
- `expire_survey`：当问卷处于 `collecting` 且已经到期或达到 `max_responses` 时，将状态物化为 `closed` 并更新 `updated_at`；只写状态与更新时间，不重写草稿。该物化由所有者写路径触发；提交接口本身在资格检查阶段直接返回对应冲突错误，并在新的 `complete` 达到上限时负责自动关闭。

公开读取路径不使用 `lock_survey_meta` 或事务；提交事务中的 `lock_public_survey` 直接使用同一组元数据列并加 `FOR UPDATE`，从而与其他问卷写路径保持相同的行锁对象与锁顺序。

## 7. 调用方与测试

### 7.1 调用方

后端内部调用：

- [`backend/src/lib.rs`](../backend/src/lib.rs)：将 `submissions::router()` 合并进主路由，并统一应用全局 `DefaultBodyLimit` 和 `security::guard`。
- [`backend/src/security.rs`](../backend/src/security.rs)：提交 POST 的固定窗口限流桶、访问口令限流与校验、客户端 IP 解析。
- [`backend/src/auth.rs`](../backend/src/auth.rs)：`authenticate` 在公开读取和提交事务内检查会话有效性与账号禁用状态；`hash_secret_bytes` 计算幂等键摘要。
- [`backend/src/surveys.rs`](../backend/src/surveys.rs)：发布版本、回收设置、关闭、恢复、归档等写路径与提交共享 `FOR UPDATE` 问卷行锁（只读复制 `copy_survey` 与版本列表 `list_versions` 使用 `RepeatableRead + ReadOnly` 快照，不加行锁）；访问口令格式校验 `validate_access_code` 在此模块提供（摘要计算与常量时间核验在 `security.rs`）。
- [`backend/src/admin.rs`](../backend/src/admin.rs)：管理员下架/恢复使用同一 `survey_meta_columns` 与 `FOR UPDATE` 问卷行锁。
- [`backend/src/reports.rs`](../backend/src/reports.rs)：从 `responses` 表读取列表、明细、统计、交叉表和导出；渠道筛选复用 `submissions::validate_channel`。

前端调用：

- [`frontend/src/views/FillView.vue`](../frontend/src/views/FillView.vue) 先请求 `/api/public/surveys/{id}/meta`，再请求 `/api/public/surveys/{id}` 获取题面，最后向 `/api/public/surveys/{id}/responses` 发送提交载荷。
- [`frontend/src/pending-submission.ts`](../frontend/src/pending-submission.ts) 按匿名固定 `anonymous`、登录限次按账号作用域冻结未决提交，保存 `idempotency_key`、`version_id`、`answers`、可选 `channel` 与 `duration_ms`；访问口令只保留在内存。
- [`frontend/src/api.ts`](../frontend/src/api.ts) 为写请求附加 `X-CSRF-Protection: 1`，按需发送 `X-Expected-Account`（仅登录限次冻结账号）与 `X-Survey-Access-Code`，并对网络错误与响应正文不完整返回未确认状态。
- [`frontend/src/types.ts`](../frontend/src/types.ts) 声明了与后端一致的 `PublicSurvey`、`PublicSurveyMeta`、`Submission`（别名 `SubmitRequest`）、`Receipt` 等类型。

### 7.2 测试覆盖

[`backend/src/tests/surveys_and_submissions.rs`](../backend/src/tests/surveys_and_submissions.rs) 是纯内存测试和契约测试，包含：

- 问卷状态在截止时间与满额边界的 `SurveyStatus::effective` 物化。
- 实体枚举与 `schema.sql` 中 CHECK 约束值的对齐，包括 `Outcome` 的 `complete` / `screen_out`。
- `ensure_collecting` 对未发布、归档、下架、到期、满额、关闭等状态的具体错误码，以及 `ensure_open` 的 `not_yet_open`。
- 幂等键仅接受 UUIDv4/UUIDv7 RFC 4122 变体；载荷摘要只依赖版本、规范化答案、渠道和耗时；同载荷重放复用回执、改载荷返回 `idempotency_conflict`。
- `X-Expected-Account` 的跨账号、匿名冒充、格式非法拒绝，以及匿名和登录作用域的稳定性。
- 访问口令请求头的缺失、错误、重复校验，门禁先限流后校验及 20 次/分钟边界。
- 渠道长度、首尾空白、控制字符、超长和报表保留字 `__direct__` 校验。
- `PrivacyNotice` 按模式变化且不宣称完全匿名；`PublicSurveyMeta` 字段集合与不泄露题面、版本、口令摘要的断言。
- 配额递进只计 `complete` 且达上限触发自动关闭；最终结束语优先消费领域层文案、仅在缺失时回退默认文案。

[`backend/src/tests/pg_integration.rs`](../backend/src/tests/pg_integration.rs) 在设置 `TEST_DATABASE_URL` 时运行，未设置时测试直接返回；每个用例使用独立 UUID schema 并执行迁移和结构指纹校验。与提交相关的覆盖包括：

- `real_postgresql_migration_and_contract`：`responses` 复合外键、`login_once` 的 `complete` 与 `screen_out` 共享 `(survey_id, respondent_id)` 唯一约束，以及并发提交恰好一条成功；`question_states` 以 JSON 对象持久化，非对象被 CHECK 拒绝。
- `real_postgresql_concurrent_quota_prevents_oversubscription`：通过真实 HTTP 管理路由发布包含 `complete` 与 `screen_out` 两条终点的版本；`screen_out` 返回 `201`、正式落库但不增加 `complete_count`、不减少 `remaining_responses`；20 个并发 `complete` 请求在 `max_responses = 5` 时恰好 5 个成功、15 个 `quota_reached`，问卷自动置为 `closed`；关闭后重放原 `screen_out` 与 `complete` 载荷均返回 `200` 和完全相同的原回执，且不新增答卷；同时验证渠道控制字符 CHECK、耗时 `0..=604800000` 边界 CHECK 与耗时过滤口径。
- 另有 `real_postgresql_plaza_filtering_sorting_isolation_and_governance_loop` 覆盖广场筛选排序与管理员下架/恢复闭环。

[`backend/src/tests/security_and_router.rs`](../backend/src/tests/security_and_router.rs) 覆盖：方法与 CSRF 边界、CSRF 失败不占限流配额、认证与提交限流桶相互独立、提交桶按问卷独立计数、`TRUST_PROXY` 下转发头分桶、60 秒窗口重置与桶容量淘汰、以及 OpenAPI 文档包含三个公开填写路径。