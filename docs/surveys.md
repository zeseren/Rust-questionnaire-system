# 发布者问卷管理

本文档描述发布者本人问卷管理模块的当前实现：包括 HTTP 接口、业务状态机、持久化结构与并发写入规则。对应代码位于 [backend/src/surveys.rs](../backend/src/surveys.rs)、共享数据访问层 [backend/src/repository.rs](../backend/src/repository.rs) 和数据库结构 [backend/src/schema.sql](../backend/src/schema.sql)，测试位于 [backend/src/tests/surveys_and_submissions.rs](../backend/src/tests/surveys_and_submissions.rs)、[backend/src/tests/pg_integration.rs](../backend/src/tests/pg_integration.rs)。

## 模块组成与路由挂载

`surveys::router()`（[surveys.rs:221-238](../backend/src/surveys.rs#L221-L238)）创建 `OpenApiRouter<AppState>` 并登记以下 15 个接口。它由 [lib.rs:140-148](../backend/src/lib.rs#L140-L148) 合并进总路由，同时生成 OpenAPI 文档。所有接口的响应都以 `AuthUser` 认证主体作为操作者，查询和写入均限定 `owner_id` 为当前用户；非本人问卷按不存在处理，返回 `404 not_found`。

| 方法与路径 | Handler | 请求体 / 参数 | 主要响应 |
| --- | --- | --- | --- |
| `POST /api/surveys` | `create` | `{ document }` | `201 SurveyDetail` |
| `GET /api/surveys` | `list` | `title`、`status`、`page`、`page_size` | `200 Page<SurveySummary>` |
| `GET /api/surveys/counts` | `counts` | 无 | `200 SurveyCounts` |
| `GET /api/surveys/{id}` | `detail` | 路径 `id` | `200 SurveyDetail` |
| `PUT /api/surveys/{id}/draft` | `save_draft` | `{ revision, document }` | `200 SurveyDetail` |
| `GET /api/surveys/{id}/preview` | `preview` | 路径 `id` | `200 SurveyPreview` |
| `POST /api/surveys/{id}/copy` | `copy` | 路径 `id` | `201 SurveyDetail` |
| `DELETE /api/surveys/{id}` | `delete` | 路径 `id` | `204` |
| `POST /api/surveys/{id}/publish` | `publish` | `{ revision }` | `201 PublishedSurvey` 或 `200 PublishedSurvey`（内容未变的幂等重放） |
| `PATCH /api/surveys/{id}/collection` | `collection` | `CollectionSettings` | `200 SurveyDetail` |
| `POST /api/surveys/{id}/close` | `close` | 无 | `200 SurveyDetail` |
| `POST /api/surveys/{id}/resume` | `resume` | 无 | `200 SurveyDetail` |
| `POST /api/surveys/{id}/archive` | `archive` | 无 | `200 SurveyDetail` |
| `GET /api/surveys/{id}/published-title` | `published_title` | 路径 `id` | `200 { title }` |
| `GET /api/surveys/{id}/versions` | `versions` | `page`、`page_size` | `200 Page<VersionSummary>` |

请求体限制按路由分组设置：`list, create` 路由组与 `save_draft` 通过 `DefaultBodyLimit::max(crate::MAX_DRAFT_BYTES)` 放宽到 8 MiB（`MAX_DRAFT_BYTES = 8 * 1024 * 1024`，见 [lib.rs:55](../backend/src/lib.rs#L55)）；其余问卷管理接口沿用全局 1 MiB 默认限制（`DEFAULT_BODY_LIMIT`，见 [lib.rs:58](../backend/src/lib.rs#L58) 与 [lib.rs:174-180](../backend/src/lib.rs#L174-L180)）。写请求由全局 `security::guard` 中间件执行 Origin 与 `X-CSRF-Protection` 检查。

请求体结构体均标注 `#[serde(deny_unknown_fields)]`：`CreateSurvey`（`document`）、`SaveDraft`（`revision` 最小 1，`document`）、`PublishSurvey`（`revision` 最小 1）、`CollectionSettings`（见下文）。

## 持久化模型

### `surveys` 表

一行对应一份问卷及其可编辑草稿，列定义见 [schema.sql:18-40](../backend/src/schema.sql#L18-L40)：

| 列 | 类型与约束 |
| --- | --- |
| `id` | `uuid PRIMARY KEY`；新建时由 `Uuid::now_v7()` 生成 |
| `owner_id` | `uuid NOT NULL REFERENCES users(id)` |
| `status` | `text`，`CHECK IN ('unpublished', 'collecting', 'closed', 'archived')` |
| `mode` | `text`，可空，`CHECK IN ('anonymous', 'login_once')` |
| `open_at` / `deadline` | `timestamptz`，可空；两者同时非空时 `CHECK open_at < deadline` |
| `max_responses` | `integer`，可空，`CHECK 1..=1000000` |
| `complete_count` | `integer NOT NULL DEFAULT 0 CHECK >= 0` |
| `access_code_hash` | `text`，可空，长度必须为 64 |
| `is_public` | `boolean NOT NULL DEFAULT false`；`CHECK (NOT is_public OR category IS NOT NULL)` |
| `category` | `text`，可空，`CHECK IN ('course_feedback','event_signup','academic_research','campus_life','self_assessment')` |
| `taken_down` | `boolean NOT NULL DEFAULT false`，由管理员治理接口写入 |
| `draft` | `jsonb NOT NULL`，`CHECK jsonb_typeof(draft) = 'object'` |
| `revision` | `bigint NOT NULL CHECK > 0`，创建时为 1，保存草稿成功后加一 |
| `current_version_id` | `uuid`，可空，指向当前发布版本 |
| `created_at` / `updated_at` | `timestamptz NOT NULL` |

表级约束保证状态与版本一致：

```sql
CHECK ((status = 'unpublished' AND current_version_id IS NULL)
    OR (status <> 'unpublished' AND current_version_id IS NOT NULL AND mode IS NOT NULL))
```

`current_version_id` 通过复合外键 `(id, current_version_id) REFERENCES versions(survey_id, id)` 绑定到属于本问卷的发布版本（[schema.sql:56-57](../backend/src/schema.sql#L56-L57)）。

索引包括 `(owner_id, created_at DESC, id DESC)`、`(owner_id, updated_at DESC, id DESC)`、`(created_at DESC, id DESC)`，以及校园广场专用的部分索引（[schema.sql:45-46](../backend/src/schema.sql#L45-L46)）：

```sql
CREATE INDEX surveys_plaza ON surveys(category, updated_at DESC, id DESC)
    WHERE is_public = true AND taken_down = false AND status = 'collecting';
```

### `versions` 表

已发布版本不可变，位于 [schema.sql:47-55](../backend/src/schema.sql#L47-L55)：`id`、`survey_id REFERENCES surveys(id)`、`number > 0`、`document jsonb`（对象检查）、`published_at`；`UNIQUE (survey_id, number)`、`UNIQUE (survey_id, id)`。发布时将草稿 JSONB 原样复制到版本行，草稿与发布版本彼此独立。

### 实体映射与结构校验

[entities.rs:175-225](../backend/src/entities.rs#L175-L225) 定义 `survey`、`version` SeaORM 实体；枚举 `SurveyStatus`、`FillingMode`、`CampusCategory` 通过 `DeriveActiveEnum` 与数据库文本值一对一映射（[entities.rs:11-78](../backend/src/entities.rs#L11-L78)）。`Document` 是 `questionnaire_logic::domain::Document`，序列化形式即 `draft` / `version.document` 的 JSONB。

数据库结构由 [migration.rs](../backend/src/migration.rs) 唯一管理：启动时执行 `InitialSchema`（直接执行 `schema.sql`），将去注释、去空行的 `schema.sql` SHA-256 指纹写入 `schema_meta` 表，每次启动调用 `verify_schema` 比对；不一致且未设置 `SCHEMA_REBASELINE=1` 时启动失败。

### 访问口令摘要

`CollectionSettings.access_code` 非空值经 `security::hash_access_code(survey_id, code)` 计算：对 `survey_id` 的 16 字节、`:`、口令 UTF-8 字节做 SHA-256，取 64 位小写十六进制写入 `access_code_hash`（[security.rs:208-215](../backend/src/security.rs#L208-L215)）。口令明文与摘要均不出现在任何管理响应中，`SurveyDetail` 与 `SurveySummary` 只返回 `has_access_code: bool`。提交校验使用常量时间比较（`verify_access_code`）。

### 时间精度与时钟

`repository::now_micros()` 将 `Utc::now()` 截断到微秒（[repository.rs:36-39](../backend/src/repository.rs#L36-L39)），与 PostgreSQL `timestamptz` 精度一致，所有写操作的时间戳和比较时刻均取自该函数。`CollectionSettings` 的 `open_at` / `deadline` 在反序列化时也通过 `deserialize_collection_time` 截断到微秒，使窗口校验与落库读回保持一致（[surveys.rs:106-116](../backend/src/surveys.rs#L106-L116)）。

## 业务状态机

### 状态与有效状态

`SurveyStatus` 有四个值：`unpublished`、`collecting`、`closed`、`archived`（[entities.rs:11-46](../backend/src/entities.rs#L11-L46)）。持久化的 `status` 列与读取时计算的“有效状态”通过 `SurveyStatus::effective()` 区分：

- 当持久状态为 `collecting`，且满足“`deadline` 非空且 `<= now`”或“`max_responses` 非空且 `complete_count >= max_responses`”任一条时，有效状态为 `closed`。
- 其他情况下有效状态等于持久状态；`open_at` 未到不影响有效状态，仍为 `collecting`（由公开填写边界另行拦截）。

`effective` 被用于：`SurveyDetail` 构造（`survey_detail`，[surveys.rs:1391-1415](../backend/src/surveys.rs#L1391-L1415)）、列表行映射（[surveys.rs:835-860](../backend/src/surveys.rs#L835-L860)）、管理员列表、到期物化等。列表筛选与首页计数使用等价 SQL 条件：

- `effective_status_condition(status, now)`（[surveys.rs:755-792](../backend/src/surveys.rs#L755-L792)）：`collecting` 需要满足未到期且未满额；`closed` 包括 `status = 'closed'` 以及已到期或满额的 `collecting`；`unpublished`、`archived` 按原值匹配。本人列表与管理员列表共用该函数。
- `COUNTS_SQL`（[surveys.rs:315-327](../backend/src/surveys.rs#L315-L327)）：单条聚合 SQL，使用 `count(*) FILTER (WHERE ...)` 一次返回 `unpublished`、`collecting`、`closed`、`archived` 四类数量；`collecting` 且已到期/满额的问卷计入 `closed`。查询参数 `$1` 为 `owner_id`，`$2` 为读取时刻。

### 状态写入与物化

所有面向所有者的写路径（保存草稿、发布、回收设置、关闭、恢复、归档）统一经 `repository::begin_owned_survey_write`（[repository.rs:283-293](../backend/src/repository.rs#L283-L293)）：

1. 开启事务；
2. `lock_owned_survey_meta` 以 `FOR UPDATE` 锁定 `owner_id = 当前用户 AND id = ?` 的问卷元数据行（仅投影 16 个元数据列，不含 `draft`）；不存在或非本人返回 `404 not_found`，且不会锁定他人的行；
3. 取锁内时刻 `now_micros()`；
4. 调用 `expire_survey`：若有效状态与持久状态不同，将 `status` 写为 `closed` 并更新 `updated_at`（不修改 `revision`、不重写草稿列）。

调用方随后在同一事务内做完检查和写入，由各自函数提交。`expire_survey`（[repository.rs:251-278](../backend/src/repository.rs#L251-L278)）只会把 `collecting` 物化为 `closed`，不会把 `closed` 改成其他状态。

行锁查询的单一实现是 `lock_survey_meta_by`（[repository.rs:230-248](../backend/src/repository.rs#L230-L248)）：`lock_survey_meta` 不带归属过滤（管理员治理路径使用），`lock_owned_survey_meta` 带 `owner_id` 过滤。只读查询 `owned_survey`、`owned_survey_meta` 同样按 `owner_id` 限定；`load_survey_draft` 只投影已锁定问卷的 `draft` 单列；只读复制 `copy_survey` 与版本列表 `list_versions` 使用 `RepeatableRead + ReadOnly` 快照，不加行锁。

### 动作与状态转移

`CollectionAction` 定义三个动作：`Close`、`Resume`、`Archive`（[surveys.rs:1154-1159](../backend/src/surveys.rs#L1154-L1159)）。纯函数 `next_collection_status(action, current, deadline, max_responses, complete_count, now)`（[surveys.rs:1242-1276](../backend/src/surveys.rs#L1242-L1276)）按如下顺序裁决：

| 当前状态 | `Close` | `Resume` | `Archive` |
| --- | --- | --- | --- |
| `unpublished` | `409 survey_not_published` | `409 survey_not_published` | `409 survey_not_published` |
| `collecting` | `closed` | `409 survey_not_closed` | `archived` |
| `closed` | `closed`（幂等，不写库） | 校验后 `collecting` | `archived` |
| `archived` | `409 survey_archived` | `409 survey_archived` | `archived`（幂等，不写库） |

`Resume` 额外要求：

- `ensure_future_deadline(deadline, now)`：若 `deadline` 非空且 `<= now`，返回 `409 deadline_expired`；
- `ensure_quota_remaining(max_responses, complete_count)`：若设置了上限且 `complete_count >= max_responses`，返回 `409 quota_reached`。

`change_status`（[surveys.rs:1161-1193](../backend/src/surveys.rs#L1161-L1193)）在锁内先物化到期，再计算目标状态；目标与当前不同时才写入 `status` 与 `updated_at`。恢复回收不会清除 `taken_down`，归档也不会改变当前版本或历史数据。

### 发布的影响

发布不进入 `next_collection_status`，而在 `publish_survey` 中单独处理（[surveys.rs:974-1067](../backend/src/surveys.rs#L974-L1067)）：

- 首次发布（`current_version_id IS NULL`）：要求已选定 `mode`（否则 `409 mode_required`）且 `deadline` 为空或晚于当前时刻（否则 `409 deadline_expired`），成功后状态置为 `collecting`。
- 后续发布：不改变（已物化后的）状态；`closed` 不会被发布操作重新打开，`archived` 在编辑检查处被拒绝。
- 归档是终态：`ensure_editable` 对 `archived` 返回 `409 survey_archived`；归档问卷仍可查询详情、版本、预览、复制、公开标题与报表。

### 删除规则

`delete_survey`（[surveys.rs:953-972](../backend/src/surveys.rs#L953-L972)）锁定本人问卷元数据行后：

- `unpublished`：执行 `DELETE` 物理删除，返回 `204`；
- `archived`：`409 survey_archived`（“已归档问卷不可删除”）；
- `collecting` 与 `closed`：`409 survey_published`（“发布过的问卷不能删除，请使用归档”）。

## 写路径细节

### 创建与保存草稿

- `create_survey`（[surveys.rs:688-701](../backend/src/surveys.rs#L688-L701)）：先调用 `Document::validate_draft()`（容量、字段长度、稳定 ID、数值有限性等草稿基础约束；允许空文档、空题目），再在事务中 `insert_draft` 插入一行：`status = unpublished`、`revision = 1`、`complete_count = 0`、`is_public = false`、`taken_down = false`、`mode`/`open_at`/`deadline`/`max_responses`/`access_code_hash`/`category`/`current_version_id` 均为 `None`，`created_at = updated_at = now`，`id = Uuid::now_v7()`。使用 `exec_without_returning`，响应直接由请求文档与新建元数据构造，返回 `201`。
- `save_survey_draft`（[surveys.rs:862-895](../backend/src/surveys.rs#L862-L895)）：先 `validate_draft()`（422），再进入 `begin_owned_survey_write`，检查 `ensure_editable`（归档 409）与 `ensure_revision`（`meta.revision != input.revision` 时 `409 revision_conflict`：“草稿已在其他窗口修改，请重新读取后核对内容”），将 `draft` 整体写入、`revision + 1`（溢出返回内部错误）、`updated_at = now`；不读取旧草稿，响应复用请求文档。
- 修订号只用于草稿的乐观并发控制；发布、关闭、恢复、归档、回收设置修改均不递增 `revision`。

### 预览与复制

- `preview`（[surveys.rs:419-436](../backend/src/surveys.rs#L419-L436)）：用 `owned_survey` 读取当前记录，反序列化 `draft`，调用 `validate_publish().err()`；返回 `survey_id`、`revision`、`document`、`mode`、`publishable`、`validation_error`。即使校验失败也返回 `200`。
- `copy_survey`（[surveys.rs:897-951](../backend/src/surveys.rs#L897-L951)）：开启 `RepeatableRead + ReadOnly` 只读事务（**绝不加 `FOR UPDATE` 行锁**，避免阻塞并发提交），按 `owner_id` 投影来源问卷的 `status` 与 `current_version_id`。来源为 `archived` 时直接从 `versions` 读取 `current_version_id` 对应的 `document` JSONB 并反序列化，否则直接从 `surveys` 读取 `draft` JSONB 并反序列化；提交只读事务后调用 `document.renew_ids()` 为所有题目、选项、矩阵子行与量表列生成新的 UUIDv7 并重写规则引用，随后取 `now_micros()` 并直接调用 `insert_draft(&state.db, owner_id, &document, now)` 创建新问卷（不再次调用 `validate_draft()`；`revision = 1`、`unpublished`、所有回收设置与口令清空）。不复制发布版本、答卷、限次资格与管理员下架标志。返回 `201`。

### 发布

`publish_survey(state, owner_id, id, revision)`（[surveys.rs:974-1067](../backend/src/surveys.rs#L974-L1067)）按顺序执行：

1. `begin_owned_survey_write`（锁行、物化到期）。
2. `ensure_editable`（归档 409）、`ensure_revision`（修订冲突 409）、`mode` 必须已设置（`409 mode_required`）。
3. 只读取 `draft` 列；若存在 `current_version_id`，按主键直接查询当前版本行并比较 `current.document == draft`（JSON 值相等）。相等时视为幂等重放：不新增版本，提交事务后直接返回 `200`，`version` 为当前版本，`is_current: true`。该判断在校验前执行，因此历史版本未改动的内容即使当前配置不再满足发布校验或已过截止，仍可重放。注意重放返回的 `SurveyDetail.status` 按读取时刻物化。若内容不同，则取 `previous_number = current.number`（因行锁下严格递增更新 `current_version_id`，当前版本号即为最大版本号）；无当前版本时 `previous_number = 0`。
4. `Document::deserialize(&draft)?.prepare_publish()?`：执行草稿字段校验、规则与流程编译、发布完整性校验（非空标题/目的/题目、选项与题型配置及单次提交体积边界等）；`ValidationError` 转为 `422 validation_failed`，带 `question_id` 时附加在错误体中。
5. 若为首次发布（`current_version_id IS NULL`），调用 `ensure_future_deadline(record.deadline, now)`；截止已到返回 `409 deadline_expired`。
6. 计算版本号：`previous_number.checked_add(1)`，溢出返回内部错误。
7. 生成新版本 `id = Uuid::now_v7()`，以 `exec_without_returning` 插入 `versions`（`document` 为草稿 JSONB 副本，`published_at = now`）；以 `update_without_returning` 更新 `surveys` 的 `status`（首次发布为 `collecting`，后续沿用已物化状态）、`current_version_id`、`updated_at`；返回 `201 PublishedSurvey`。
8. 响应中的 `survey.draft` 使用 `prepared.into_document()`，与 `draft` 列内容一致。

### 回收设置

`PATCH /api/surveys/{id}/collection` 的请求体 `CollectionSettings`（[surveys.rs:68-94](../backend/src/surveys.rs#L68-L94)）：

| 字段 | 类型 | 语义 |
| --- | --- | --- |
| `mode` | `Option<FillingMode>` | 省略保留原值；非空替换；不能清空 |
| `is_public` | `Option<bool>` | 省略保留原值；`false` 关闭公开收录 |
| `category` | `Option<Option<CampusCategory>>` | 三态：省略保留、`null` 清空、非空替换 |
| `open_at` | `Option<Option<DateTime<Utc>>>` | 同上，RFC 3339，截断到微秒 |
| `deadline` | `Option<Option<DateTime<Utc>>>` | 同上 |
| `max_responses` | `Option<Option<i32>>` | 同上，`1..=1000000` |
| `access_code` | `Option<Option<String>>` | 同上，4..=16 位 ASCII 字母或数字；`null` 清除口令 |

三态字段通过 `deserialize_tri_state` 实现（普通 `Option` 无法区分省略与 `null`），见 [surveys.rs:97-103](../backend/src/surveys.rs#L97-L103)。

`update_collection`（[surveys.rs:1069-1152](../backend/src/surveys.rs#L1069-L1152)）的校验与写入顺序：

1. 请求体中出现 `max_responses`（含 `Some(None)`）时调用 `validate_max_responses`；`access_code` 为非空字符串时调用 `validate_access_code`。不合法返回 `422 validation_failed`。
2. `begin_owned_survey_write`：锁行并先按旧 `deadline` / `max_responses` 物化可能存在的到期/满额，再合并新配置。该顺序保证“延后截止”或“提高上限”不会抹掉此前已关闭的事实。
3. `ensure_editable`（归档 409）。
4. `validate_mode_change(current_version_id, current_mode, input.mode)`：一旦存在发布版本（`current_version_id IS NOT NULL`），只能重复原模式；传入不同模式返回 `409 mode_frozen`。未发布前可自由设定。
5. 合并新旧值后校验：`validate_collection_window(open_at, deadline)` 要求两者同时存在时 `open_at < deadline`；`validate_public_listing(is_public, category)` 要求 `is_public = true` 时 `category` 非空。均返回 `422 validation_failed`。
6. 若请求中没有任何字段（全部省略），不写库、不推进 `updated_at`，直接返回当前详情。否则只更新出现的列（`mode`、`is_public`、`category`、`open_at`、`deadline`、`max_responses`、`access_code_hash`），并写入 `updated_at = now`；`access_code` 非空时写 `hash_access_code(id, code)`，`null` 写 `NULL`。
7. 仅当请求出现 `deadline` 或 `max_responses` 时再次调用 `expire_survey`：新截止时间已到或新上限 `<= complete_count` 会把 `collecting` 置为 `closed`；`closed` 不会因此变为 `collecting`，恢复需显式调用 `/resume`。
8. 读取 `draft` 列反序列化后与元数据一起构造 `SurveyDetail` 返回。

### 元数据与聚合查询

- `list_surveys`（[surveys.rs:794-860](../backend/src/surveys.rs#L794-L860)）：先经 `Pagination::bounds()` 校验分页（默认 `page = 1`、`page_size = 20`，`page ∈ [1, ∞)`、`page_size ∈ [1, 100]`，偏移量溢出返回 422，见 [http.rs:111-130](../backend/src/http.rs#L111-L130)）。`title` 筛选调用 `repository::title_contains(title)`，SQL 为 `strpos(lower("surveys"."draft" ->> 'title'), lower($1)) > 0`，参数绑定、按字面子串匹配（`%`、`_` 不是通配符）；`status` 筛选使用 `effective_status_condition`。先对筛选条件做 `count`，再以 `select_only` 投影元数据列并用 `column_as(repository::title_column(), "title")`（`draft ->> 'title'`）只取标题，避免把整份草稿读入内存；按 `updated_at DESC, id DESC` 排序；行映射时再用 `effective` 计算 `status`。
- `count_surveys`（[surveys.rs:329-349](../backend/src/surveys.rs#L329-L349)）：执行 `COUNTS_SQL`，将 `i64` 转为 `u64`，负值视为内部错误。
- `detail`（[surveys.rs:363-376](../backend/src/surveys.rs#L363-L376)）：`owned_survey` 读取完整行，反序列化 `draft`，用 `now_micros()` 物化状态后返回 `SurveyDetail`。`SurveyDetail` 字段为 `id`、`status`、`mode`、`is_public`、`category`、`open_at`、`deadline`、`max_responses`、`complete_count`、`has_access_code`、`taken_down`、`revision`、`current_version_id`、`draft`、`created_at`、`updated_at`；不包含 `owner_id`、口令明文/摘要、答卷或分享链接字段（分享链接由前端按 `/s/{id}` 拼接）。`SurveySummary` 除不含 `draft` 外字段相同，并额外提取 `title`。
- `published_title`（[surveys.rs:638-656](../backend/src/surveys.rs#L638-L656)）：原生 SQL 连接 `surveys` 与 `versions`（`v.survey_id = s.id AND v.id = s.current_version_id`），按 `s.id = $1 AND s.owner_id = $2` 过滤，返回 `v.document ->> 'title'`；问卷未发布或不属于当前用户返回 `404`。关闭或尚未开放的已发布问卷同样可读取该标题。
- `list_versions`（[surveys.rs:1195-1237](../backend/src/surveys.rs#L1195-L1237)）：在 `RepeatableRead`、`ReadOnly` 事务中先 `owned_survey_meta` 取 `id` 与 `current_version_id`，再查询版本总数和分页行（只取 `id`、`number`、`published_at`），按 `number DESC` 排序，逐行计算 `is_current = (current_version_id == Some(row.id))`。归档问卷仍可查询。

## 共享数据访问与版本缓存

[repository.rs](../backend/src/repository.rs) 提供问卷模块与其它模块共用的能力：

- `SurveyMetaRow`（[repository.rs:43-82](../backend/src/repository.rs#L43-L82)）与 `survey_meta_columns()`（16 列，[repository.rs:86-104](../backend/src/repository.rs#L86-L104)）：元数据投影及列清单，供锁行查询与只读公开查询共用，避免包含约 1 MiB 的 `draft` 列。
- `PublishedVersion` 与 `VersionCache`（[repository.rs:107-151](../backend/src/repository.rs#L107-L151)）：已发布版本经 `PreparedDocument::new` 编译后的共享结构（`id`、`number`、`prepared`）。进程内 LRU 缓存上限 256 条，键为 `(survey_id, version_id)`，以 `Mutex<Vec<...>>` 实现，命中移到队尾、超限淘汰最旧条目，锁中毒时恢复到内部值。缓存键包含问卷 ID，`load_version`（[repository.rs:164-198](../backend/src/repository.rs#L164-L198)）仍以 `version_id` 和 `survey_id` 双条件查库，保证版本属于该问卷；命中缓存不访问数据库。`load_version` 不存在或不属于该问卷时返回 `None`。
- `now_micros()`、`title_column()`、`title_contains()`：上述时间与标题表达式。
- `load_survey_draft(tx, id)`：接收 `&DatabaseTransaction`，只读取并返回已锁定问卷的 `draft` 单列投影，缺失视为内部不一致。
- `lock_survey_meta` / `lock_owned_survey_meta` / `lock_survey_meta_by`、`expire_survey`、`begin_owned_survey_write`：行锁与到期物化。
- `owned_survey`、`owned_survey_meta`：按归属的普通读取；后者只投影 `id` 与 `current_version_id`。
- `remaining_responses(max_responses, complete_count)`：无上限返回 `None`，否则返回 `max(0, max - complete)`（[repository.rs:328-330](../backend/src/repository.rs#L328-L330)）。
- `ensure_collecting(status, deadline, max_responses, complete_count, taken_down, now)`（[repository.rs:336-361](../backend/src/repository.rs#L336-L361)）：公开读取与提交的回收资格检查。按顺序判定：`taken_down` → `409 taken_down`；`unpublished` → `404 not_found`；`archived` → `409 archived`；`deadline <= now` → `409 deadline_passed`；`complete_count >= max_responses` → `409 quota_reached`；`status = closed` → `409 collection_closed`。不拦截尚未到达的 `open_at`，该检查由 `submissions.rs` 的 `ensure_open` 负责；成功重试不调用 `ensure_collecting`。

## 跨模块协作

- **公开填写**（[submissions.rs](../backend/src/submissions.rs)）：读取当前发布版本时使用 `survey_meta_columns()` 投影并调用 `ensure_collecting`；登录限次模式按 `mode` 决定是否解释 Cookie。正式提交在锁定的问卷元数据行（`lock_public_survey`，`FOR UPDATE`）内插入 `responses`，仅当 `outcome = complete` 时通过 `next_quota_state` 更新 `complete_count`；达到 `max_responses` 时同一事务将 `status` 置为 `closed`、更新 `updated_at`。题面来自 `versions` 中的当前版本（经 `load_version` 编译并缓存），而非 `draft`。
- **校园问卷广场**（[plaza.rs](../backend/src/plaza.rs)）：查询条件为 `s.is_public = true AND s.status = 'collecting' AND s.taken_down = false AND u.disabled = false AND (s.deadline IS NULL OR s.deadline > $1) AND (s.max_responses IS NULL OR s.complete_count < s.max_responses)`（数据库 CHECK 已保证公开时 `category` 与已发布时 `mode` 非空，SQL 不再冗余判断），并连接当前发布版本读取公开标题与说明；使用 `remaining_responses` 计算剩余名额。
- **管理员治理**（[admin.rs](../backend/src/admin.rs)）：管理员列表使用 `title_contains` 与 `surveys::effective_status_condition` 保持筛选语义一致；`PATCH /api/admin/surveys/{id}` 通过 `lock_survey_meta` 锁定问卷行后只修改 `taken_down` 与 `updated_at` 并写入 `audits` 记录，不改变回收状态；`taken_down` 由公开可见性检查与提交拦截。
- **报表**（[reports.rs](../backend/src/reports.rs)）：按 `survey_id`、`version_id` 读取 `responses` 与历史 `versions` 文档，统计有效完成样本与筛选结束样本；不依赖 `draft`。
- **前端消费**：[frontend/src/survey-actions.ts](../frontend/src/survey-actions.ts) 统一封装 `deleteSurvey`（`DELETE /api/surveys/{id}`）与 `transitionSurvey`（`POST /api/surveys/{id}/{close|resume|archive}`）；[frontend/src/published-title.ts](../frontend/src/published-title.ts) 的 `fetchPublishedTitle` 调用 `GET /api/surveys/{id}/published-title` 供分享海报读取已发布标题。
- **领域校验**（[logic-core/src/domain.rs](../logic-core/src/domain.rs)）：`Document::validate_draft`（草稿字段与容量校验）、`Document::validate_publish`（发布完整性校验）、`Document::prepare_publish`（校验并一次编译规则/流程/题目索引为 `PreparedDocument`）、`Document::renew_ids`（复制时重生成全部稳定 ID 并重写规则引用）。

## 校验规则与错误码

| 位置 | 条件 | 结果 |
| --- | --- | --- |
| `create`、`save_draft` | `Document::validate_draft()` 失败 | `422 validation_failed`（含 `question_id` 时填入） |
| 所有按 ID 的操作 | 问卷不存在或 `owner_id` 不匹配 | `404 not_found` |
| `save_draft`、`publish` | `revision != meta.revision` | `409 revision_conflict` |
| `save_draft`、`publish`、`collection` | `status = archived` | `409 survey_archived` |
| `publish` | `mode` 为空 | `409 mode_required` |
| `publish` | 首次发布且 `deadline <= now` | `409 deadline_expired` |
| `publish` | `prepare_publish()` 校验失败 | `422 validation_failed` |
| `collection` | 已有发布版本且传入不同 `mode` | `409 mode_frozen` |
| `collection` | `open_at >= deadline`（两者均非空） | `422 validation_failed` |
| `collection` | `is_public = true` 且 `category` 为空 | `422 validation_failed` |
| `collection` | `max_responses` 不在 `1..=1_000_000` | `422 validation_failed` |
| `collection` | `access_code` 非 4..=16 位 ASCII 字母数字 | `422 validation_failed` |
| `close` / `resume` / `archive` | `unpublished` | `409 survey_not_published` |
| `close` / `resume` / `archive` | `archived`（`archive` 对 `archived` 幂等返回 200） | `409 survey_archived` |
| `resume` | 当前为 `collecting` | `409 survey_not_closed` |
| `resume` | `deadline <= now` | `409 deadline_expired` |
| `resume` | `complete_count >= max_responses` | `409 quota_reached` |
| `delete` | `archived` / 已发布（`collecting` 或 `closed`） | `409 survey_archived` / `409 survey_published` |
| `list` | `page = 0`、`page_size` 不在 `1..=100` 或页码溢出 | `422 validation_failed` |
| `list` | `status` 不是合法枚举值或查询参数格式错误 | `400 invalid_query`（`http` 提取层） |
| `create`、`save_draft` | 请求体超过 8 MiB | `413 body_too_large` |

上述业务冲突错误统一由 `AppError::conflict(code, message)` 产生，校验错误为 `AppError::validation(message)`，数据库与序列化异常经 `From<DbErr>` / `From<serde_json::Error>` 转为 `500 internal_error`，响应头携带 `x-error-id`（[error.rs](../backend/src/error.rs)）。

## 测试覆盖

### 纯函数与管理 DTO 测试

[backend/src/tests/surveys_and_submissions.rs](../backend/src/tests/surveys_and_submissions.rs) 覆盖：

- `survey_status_materializes_at_deadline_boundary`：`SurveyStatus::effective` 在无限制、未到期未满额、满额、超额、恰好到达与已过截止时间、`closed`/`unpublished`/`archived` 等组合下的映射。
- `entity_enums_align_with_database_checks_and_serialized_values`：直接解析 `schema.sql` 中 `status`、`mode`、`role`、`action`、`outcome`、`category` 的 `CHECK` 集合，与枚举的数据库值和 serde 序列化值比对。
- `collection_settings_deadline_distinguishes_omitted_cleared_and_set`：`CollectionSettings` 各字段省略、显式 `null`、设定值的反序列化结果，以及未知 `mode` 被拒绝。
- `collection_settings_truncates_submicrosecond_timestamps_to_microseconds_before_validation`：亚微秒 `open_at` / `deadline` 截断后相等，触发窗口校验 `422`。
- `archived_survey_cannot_be_edited_or_published`、`revision_must_match_the_value_read`、`resume_and_first_publish_require_future_deadline`：`ensure_editable`、`ensure_revision`、`ensure_future_deadline` 的通过与冲突码。
- `admin_detail_omits_share_url_and_materializes_status_at_read_time`：`survey_detail` 不含 `share_url`、`access_code`、`access_code_hash`，设置口令时只返回 `has_access_code = true`，并在详情中按读取时刻把到期/满额物化为 `closed`。
- `status_transition_matrix_covers_three_actions_and_four_states`：`next_collection_status` 覆盖三个动作与四个状态的合法转移、幂等关闭/归档以及未发布、已归档、恢复回收中、满额恢复等冲突。
- `filling_mode_freezes_after_first_publish`：`validate_mode_change` 在未发布、原模式重复、省略模式与发布后改模式下的行为。
- `list_filters_accept_title_status_and_pagination`：`SurveyFilters` 的查询参数解析与非法状态拒绝。
- `collection_window_quota_and_access_code_validation_rejects_invalid_inputs`：`validate_collection_window`、`validate_max_responses`、`validate_access_code`、`ensure_quota_remaining` 的边界值。

同文件还包含 `ensure_collecting`（新提交资格与各状态错误码）、公开提交相关函数测试以及校园问卷广场契约测试。

### 真实 PostgreSQL 集成测试

[backend/src/tests/pg_integration.rs](../backend/src/tests/pg_integration.rs)：

- `real_postgresql_migration_and_contract`：执行迁移后在独立测试库验证标题子串按字面匹配（`strpos(lower(draft ->> 'title'), lower($2)) > 0`，`%` 不作为通配符）、`COUNTS_SQL` 口径（未发布、收集中、到期/满额/手动关闭均计入 `closed`、归档，四类计数和为总数）、`login_once` 下 `complete`/`screen_out` 共享唯一约束与并发互斥，以及 `question_states` JSON 对象 CHECK 约束。
- `real_postgresql_concurrent_quota_prevents_oversubscription`：经 HTTP 走通创建草稿 → `PATCH /api/surveys/{id}/collection` 设置模式/截止/上限 → 首次发布 → 修改草稿 → `GET /api/surveys/{id}/published-title` 仍返回发布版本标题（而非新草稿标题）；直接验证数据库约束拒绝 `open_at >= deadline`、`max_responses = 0` 和长度不为 64 的 `access_code_hash`；验证 `screen_out` 不占名额，20 个并发 `complete` 抢 5 名额不超发并自动关闭，关闭接口幂等，关闭后原提交载荷重放仍返回原回执且不新增答卷；最后验证 `channel` 控制字符 CHECK 与 `duration_ms` 越界 CHECK 及耗时过滤口径。
- `real_postgresql_plaza_filtering_sorting_isolation_and_governance_loop`：验证 `is_public = true` 且无分类及未知分类被 CHECK 拒绝、`PATCH /api/surveys/{id}/collection` 强制先选分类、广场筛选/排序/草稿隔离/过期与满额及禁用发布者自动隐藏、管理员列表字段展示与下架/恢复对广场的实时生效。

[migration.rs](../backend/src/migration.rs) 中的单元测试覆盖 `schema.sql` 指纹忽略注释与空行、随结构变化以及 `SCHEMA_REBASELINE` 环境变量只接受显式布尔值。