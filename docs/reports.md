# 报表服务与导出数据

本模块提供发布者对本人问卷答卷、统计结果与导出文件的读取能力。HTTP 路由、筛选解析、持久化数据读取、统计汇总和 CSV 编码集中在 [`backend/src/reports.rs`](../backend/src/reports.rs)；双题交叉列联分析、分组数值统计、Pearson 卡方检验及相关概率计算集中在 [`backend/src/stats_math.rs`](../backend/src/stats_math.rs)。

除单条答卷详情按答卷绑定的发布版本读取外，列表、统计、导出和交叉分析都围绕一次请求选定的一个发布版本工作。统计与导出直接读取 `responses` 表中已持久化的 `answers`、`question_states`、`outcome`、`channel`、`duration_ms` 与 `submitted_at`，不按规则重新计算整份答卷。

## 模块组成与数据来源

| 文件 | 职责 |
| --- | --- |
| [`backend/src/reports.rs`](../backend/src/reports.rs) | 路由注册、查询参数校验、版本与归属校验、答卷读取、基于 `ReportRow` 特征的零分配统计汇总（按是否含规则切换列投影）、两类 CSV 编码与公式注入防护 |
| [`backend/src/stats_math.rs`](../backend/src/stats_math.rs) | 双题交叉分析纯数学引擎：`CrossTabPlan` 预检与预建索引、三态一致性校验与样本归类、列联表与占比、分组数值摘要、Pearson 卡方、Cramér's V 与卡方尾概率 |
| [`backend/src/entities.rs`](../backend/src/entities.rs) | `responses` 与 `versions` 等 SeaORM 实体；`Outcome` 取值为 `complete` 或 `screen_out` |
| [`backend/src/schema.sql`](../backend/src/schema.sql) | `responses` 表约束与 `(survey_id, version_id, ...)` 四条查询索引（时间、结果、部分渠道、耗时） |
| [`backend/src/repository.rs`](../backend/src/repository.rs) | 问卷归属校验 `owned_survey_meta` 与发布版本加载、缓存 `load_version`（写入 `AppState.versions` 有界 LRU `VersionCache`，缓存 `PreparedDocument`） |

`responses` 记录包含 `survey_id`、`version_id`、规范化答案对象 `answers`、每题三态对象 `question_states`、流程终点 `outcome`、可选渠道 `channel`、可选耗时 `duration_ms` 与 `submitted_at`。数据库约束要求 `outcome` 只能是 `complete` 或 `screen_out`，`answers` 与 `question_states` 必须是 JSON 对象，`channel` 非空时长度受限（`varchar(32)`）且去空白后非空、不能包含控制字符，`duration_ms` 非空时范围为 `0..=604800000` 毫秒。对应查询索引为 `responses_version_time`、`responses_version_outcome_time`、`responses_version_channel_time`（`WHERE channel IS NOT NULL` 部分索引）与 `responses_version_duration_time`。

报表接口显式投影所需列，不返回 `respondent_id`、`scope`、`key_hash` 或 `payload_hash`。单条答卷详情只选择答卷 ID、版本、提交时间、答案、题状态、流程终点、渠道与耗时字段。

发布版本由 `load_version` 从 `versions.document` 加载并缓存为不可变文档。报表读取版本时使用该发布快照中的题目、选项、矩阵子行和量表列配置，不使用当前草稿。

## 公共筛选、版本选择与分页

### 版本选择

- `version_id` 显式传入时优先使用该版本；省略时使用问卷的 `current_version_id`。
- 未发布且没有当前版本、同时未显式指定版本时，返回 `409`，错误码 `not_published`，消息为“问卷尚未发布，没有可查看的答卷版本”。
- 指定的版本不属于当前问卷，或版本不存在时，返回 `404`。
- 答卷列表只查询 `versions` 表的版本编号与 ID；其他报表与详情需要版本题面和选项配置，会加载完整发布版本。

### 通用筛选字段

`ReportFilter` 定义在 [`backend/src/reports.rs`](../backend/src/reports.rs)，由答卷列表、文本答案分页、统计、答卷导出和交叉分析共用。

| 参数 | 解析与作用 |
| --- | --- |
| `version_id` | 可选 UUID；显式优先，否则使用当前发布版本；未发布时可能返回 `409 not_published` |
| `from` | 可选 RFC3339 时间，必须携带 `Z` 或时区偏移；换算为 UTC 后作为闭区间起点，即 `submitted_at >= from` |
| `to` | 可选 RFC3339 时间，必须携带 `Z` 或时区偏移；换算为 UTC 后作为开区间终点，即 `submitted_at < to` |
| `channel` | 省略或空串不过滤；`__direct__` 匹配 `channel IS NULL`；其他值先执行渠道标签校验，再按字面精确匹配 |
| `outcome` | `complete` 或 `screen_out`；只作用于答卷列表与答卷 CSV 导出，统计、文本答案分页与交叉分析不使用该筛选 |
| `min_duration_seconds` | 可选十进制整数，范围 `0..=86400`；缺省或 `0` 不过滤，正数换算为毫秒后要求 `duration_ms >= 阈值 * 1000`，自然排除 `NULL` 和过短样本 |
| 分页参数 | `page` 缺省为 1 且至少为 1；`page_size` 缺省为 20 且在 `1..=100` 内；用于答卷列表与文本答案分页 |

时间参数两端都可省略；两端同时提供时必须满足 `from < to`，否则返回 `422 validation_failed`。所有返回给客户端的时间、报表选择信息及自然日趋势都使用固定时区 `Asia/Shanghai (+08:00)`，不依赖服务器操作系统的本地时区。

渠道筛选的具名部分复用 [`backend/src/submissions.rs`](../backend/src/submissions.rs) 的 `validate_channel`：长度为 1 至 32 个 Unicode 标量值，首尾不能有空白，不能包含控制字符，不能等于保留字 `__direct__`。不满足时返回 `422 validation_failed`。

`min_duration_seconds` 与分页参数通过 `optional_decimal` 解析，同时接受数字和十进制字符串；查询串格式错误由 `ApiQuery` 拒绝为 `400 invalid_query`，超出业务范围则由业务校验拒绝为 `422 validation_failed`。

### 分页与排序

答卷列表和文本答案分页都按 `submitted_at ASC, id ASC` 排序，总数与当前页数据分别查询。分页响应统一包含 `items`、`total`、`page`、`page_size`。答卷列表的分页响应还通过 `#[serde(flatten)]` 展开版本选择字段。

### 认证、归属与通用响应头

本模块的所有路由均为 `GET`，并要求 `AuthUser` 登录态；路由标注使用 `cookieAuth`。每个入口都先通过 `owned_survey_meta` 校验问卷归当前用户所有，管理员同样只能读取自己拥有的问卷。访问其他用户问卷、未知问卷、未知版本、未知题目或未知回执均返回 `404`。

全局 `security::guard` 为响应补充 `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`。CSV 响应另外设置 `Content-Type: text/csv; charset=utf-8` 与 `Content-Disposition: attachment`。

## 接口一览

| 方法与路径 | 数据范围 | 主要返回 |
| --- | --- | --- |
| `GET /api/surveys/{id}/responses` | 指定版本、时间、渠道、流程终点、最短耗时筛选后的答卷；支持分页 | `ResponsePage`，每条含回执、时间、流程终点、渠道、耗时 |
| `GET /api/surveys/{id}/responses/{receipt_id}` | 指定回执，必须属于该问卷 | `ResponseDetail`，含该答卷绑定的版本题面、答案、三态与元数据 |
| `GET /api/surveys/{id}/questions/{question_id}/responses` | 指定版本下 `outcome = complete` 且答案对象包含该题键的样本；支持分页 | `Page<TextResponse>`，只返回文本正文 |
| `GET /api/surveys/{id}/statistics` | 指定版本、时间、渠道、最短耗时筛选后的全部正式提交，包含 `complete` 与 `screen_out` | `StatisticsResponse`：总数、比率、耗时摘要、日趋势、渠道分布与逐题统计 |
| `GET /api/surveys/{id}/export.csv` | 与答卷列表相同的版本、时间、渠道、流程终点、最短耗时筛选 | UTF-8 BOM 答卷明细 CSV |
| `GET /api/surveys/{id}/cross-tab` | 指定版本下 `outcome = complete` 且满足时间、渠道、最短耗时筛选的样本 | `CrossTabResponse`：样本三态、列联表、分组数值统计、卡方检验 |
| `GET /api/surveys/{id}/cross-tab.csv` | 与 `cross-tab` 完全一致的统计范围 | UTF-8 BOM 交叉分析多段 CSV |

## 答卷列表、详情与文本答案分页

### 答卷列表

`list_responses` 解析分页、时间、最短耗时与渠道过滤后，解析版本并查询 `responses`。查询条件依次固定为：

- `survey_id` 等于当前问卷；
- `version_id` 等于选定版本；
- 可选的 `submitted_at >= from` 与 `submitted_at < to`；
- 可选的渠道匹配：全部、`channel IS NULL` 或精确等于具名渠道；
- 可选的 `outcome`；
- 可选的最短耗时条件 `duration_ms >= min_duration_ms`。

列表只投影 `id`、`submitted_at`、`outcome`、`channel`、`duration_ms`，不读取答案与三态 JSON。返回字段：

- `receipt_id`：答卷 UUID；
- `submitted_at`：转换为 `+08:00` 的 RFC3339 时间；
- `outcome`：`complete` 或 `screen_out`；
- `channel`：无渠道时为 `null`；
- `duration_ms`：未上报时为 `null`。

响应同时展开 `ReportSelection`：`version_id`、`version_number`、`timezone`、`from`、`to`。`from` 和 `to` 都转换为 `+08:00` 后返回；未提供时为 `null`。

`filter.outcome` 只限制列表本身；它不会改变列表所选版本，也不会重新计算任何统计比例。

### 单条答卷详情

`response_detail` 先校验问卷归属，再按 `receipt_id` 与 `survey_id` 加载单条答卷，只投影以下字段：`id`、`version_id`、`submitted_at`、`answers`、`question_states`、`outcome`、`channel`、`duration_ms`。随后通过 `repository::load_version` 根据答卷绑定的 `version_id` 加载对应发布版本（`version.prepared.document_arc()`）；若因外键不变量破坏而缺失该版本，返回 `500` 内部错误（`response version is missing`）。

详情不检查当前问卷是否仍处于发布、回收、关闭或归档状态，也不以当前发布版本替换历史版本。返回内容包括：

- `receipt_id`、`version_id`、`version_number`；
- `submitted_at` 与 `timezone`；
- `document`：该答卷提交时绑定的不可变发布版本题面；
- `answers`：题目 UUID 到规范化答案值的映射；未回答的可选题没有对应键；
- `question_states`：题目 UUID 到 `AnswerState` 的映射，取值为 `answered`、`unanswered` 或 `skipped`；
- `outcome`、`channel`、`duration_ms`。

详情的答案和三态直接反序列化自持久化 JSON，不重新执行规则或流程。

### 文本答案分页

`question_responses` 是文本答案的独立分页入口，不把文本正文放进统计响应。

处理步骤：

1. 校验分页、时间与最短耗时过滤；
2. 校验问卷归属并解析版本；
3. 加载版本，在发布文档中查找 `question_id`；不存在返回 `404`，存在但不是 `text` 或 `textarea` 返回 `422`；
4. 解析渠道筛选参数，构造答卷查询时固定 `outcome = Some(Outcome::Complete)`，并附加时间、渠道、最短耗时过滤（忽略请求传入的 `filter.outcome`）；
5. 在 PostgreSQL 中追加 `"responses"."answers" ? $1` 条件，要求 `answers` JSON 对象包含以题目 UUID 为键的字段；
6. 统计总数，按 `submitted_at ASC, id ASC` 分页仅读取三列：`id`、`submitted_at` 以及 JSONB 单键投影 `"responses"."answers" -> $1 AS answer`（不把整份 `answers` JSON 搬回内存）；
7. 校验该值为字符串后，构造 `TextResponse { receipt_id, submitted_at, value }`。

该接口返回 `Page<TextResponse>`，不包含 `ReportSelection`。正文保持原始文本，不判断情感或有效性。若持久化答案不是对象，或对应题目的值不是字符串，返回 `500` 内部错误，不回显答案内容。

## 统计接口与计算口径

`statistics` 不应用 `filter.outcome`，因此统计响应始终保留筛选范围内的完整完成与甄别漏斗。请求应用 `version_id`、`from`、`to`、`channel` 与 `min_duration_seconds`；统计入口先读取时间、耗时和渠道参数，校验归属并解析版本，然后执行两类查询：

1. 在启用最短耗时过滤时，统计“因耗时不足被排除”的数量 `excluded_fast_count`：使用同样的版本、时间和渠道范围，不应用耗时过滤，也不应用 `outcome`，条件为 `duration_ms IS NULL OR duration_ms < min_duration_ms`。
2. 按发布版本是否含逻辑（`with_states = document.logic.is_some()`）选择最小列投影，按 `submitted_at ASC, id ASC` 排序：
   - 有规则版本投影 `STORED_COLUMNS`（7 列：`id`、`submitted_at`、`answers`、`question_states`、`outcome`、`channel`、`duration_ms`）至 `StoredResponseRow`；
   - 无规则版本投影 `PLAIN_STORED_COLUMNS`（6 列，**不拉取也不解析 `question_states`**）至 `PlainStoredRow`。

两类行均实现 `ReportRow` 特征，在同一个 `spawn_blocking` 任务中直接借用 JSONB 对象完成 `summarize_report` 汇总，避免整行重建 `BTreeMap` 及重复切换阻塞线程。未启用最短耗时过滤时，`excluded_fast_count` 为 `0`。

### 总数、完成数与比率

`summarize_report` 遍历筛选后的全部正式提交行：

- `complete_count`：`outcome = complete` 的行数；
- `screen_out_count`：`outcome = screen_out` 的行数；
- `total_count = complete_count + screen_out_count`；
- 当 `total_count > 0` 时：
  - `completion_rate = complete_count / total_count`；
  - `screen_out_rate = screen_out_count / total_count`；
- 当 `total_count = 0` 时，两个比率均为 `null`。

### 上海自然日趋势

趋势按 `submitted_at` 换算至 `Asia/Shanghai (+08:00)` 后的自然日聚合，覆盖全部正式提交，包含筛选结束样本。

- 仅在存在提交的日期输出 `DailyCount`；无提交的日期省略，前端可按缺失日期补零。
- 每个 `DailyCount` 包含：
  - `date`；
  - `count`：该日总提交数；
  - `complete_count`：该日完成数；
  - `screen_out_count`：该日甄别结束数。
- 输出按日期升序排列。

### 渠道分布

渠道按 `channel` 分组，`None` 表示未携带渠道参数的直达样本。每个 `ChannelCount` 包含：

- `channel`；
- `total_count`；
- `complete_count`；
- `screen_out_count`。

结果按 `total_count` 降序排列；总数相同时按渠道值升序排列。渠道维度同样覆盖完成与筛选结束的全部正式提交。

### 填答耗时摘要

`duration_summary` 只统计 `outcome = complete` 且 `duration_ms` 非空的样本，不统计 `screen_out`，也不把 `null` 当作 0。字段为：

- `count`：有效耗时样本数；
- `mean_ms`：算术均值；无有效值时 `null`；
- `median_ms`：奇数个取中间值，偶数个取中间两项平均值；无有效值时 `null`；
- `min_ms`、`max_ms`：最小、最大值；无有效值时 `null`。

求和使用 `i128` 累加后除以样本数，避免毫秒整数求和溢出。

### 逐题三态计数

每道题只统计 `outcome = complete` 的答卷，`screen_out` 不进入任何题目分母。`summarize_complete_question` 为每道题计算：

- `answered_count`：答案对象中存在该题键的完成答卷数；
- `skipped_count`：持久化 `question_states` 中该题为 `skipped` 的完成答卷数；
- `applicable_count = complete_count - skipped_count`；
- `unanswered_count = applicable_count - answered_count`。

因此满足：

- `applicable_count + skipped_count = complete_count`；
- `unanswered_count = applicable_count - answered_count`。

`observe_row` 按行是否显式携带三态表（`row.has_states()`）处理：

- 有规则生产行（`StoredResponseRow`）与单元测试夹具（`SnapshotRow`）的 `has_states()` 为 `true`：严格校验持久化 `(state, answer)` 一致性，仅允许 `(Skipped, None)`、`(Unanswered, None)`、`(Answered, Some(value))`；任何缺失状态键、非法状态字符串或矛盾组合（例如 `(Skipped, Some(_))`、`(Answered, None)`）都直接返回 `500` 内部错误。
- 无规则生产行（`PlainStoredRow`）的 `has_states()` 为 `false`：直接按 `answers` 对象中是否存在该题键区分已答与未答，不计入 `skipped_count`。

`QuestionStatistics` 包含 `question_id`、`title`、上述四个计数以及按题型展开的统计字段。

### 七种题型的统计输出

`QuestionStatisticsData` 使用 `type` 字段区分七种题型，序列化名称为 `single_choice`、`multiple_choice`、`text`、`textarea`、`number`、`rating`、`matrix_single`。统计按发布文档中的题目顺序输出。

| 题型 | 返回内容与口径 |
| --- | --- |
| `single_choice` | `options`：按题目选项顺序返回每个选项的 `option_id`、`label`、`count`、`proportion`。`count` 为选择该选项的完成答卷数，`proportion = count / answered_count`；`answered_count = 0` 时为 `null` |
| `multiple_choice` | 与单选相同的 `options` 和占比口径，额外包含固定说明 `proportion_note`：“各选项频次除以本题有效回答数，占比合计可以超过 100%”。答案必须是非空选项 UUID 数组且不含重复选项（空数组、重复项或未知选项均返回 `500`）；每选择一个选项计一次，占比之和可超过 1 |
| `text` | 仅返回 `{ "type": "text" }`；统计时校验已存答案值必须是字符串（否则返回 `500`），正文不内联，需通过文本答案分页接口读取 |
| `textarea` | 仅返回 `{ "type": "textarea" }`；同样校验已存答案值必须是字符串，正文不内联 |
| `number` | `mean`、`min`、`max`。缺失不参与；合法 `0` 参与。`answered_count = 0` 时三个值均为 `null`。均值使用 `update_mean` 的增量公式 `mean += value / n - mean / n`（先各自除以 `n` 再相减，防止大数中间总和溢出且保证重复同值不发生舍入漂移） |
| `rating` | `min`、`max` 为发布配置；`distribution` 只返回实际出现过的评分分值，按分值升序；`mean` 为有效回答的算术均值，无回答时为 `null` |
| `matrix_single` | `columns` 返回量表列 `option_id`、`label`、`score`；`rows` 按子行返回 `row_id`、`label`、`answered_count`、`unanswered_count`、`options`、`mean`；`overall_mean` 为所有非空子行均值的算术平均，无有效回答时为 `null` |

矩阵题的细节：

- 整题 `answered_count` 只要求答案对象存在，按完成答卷计数。
- 每个子行的 `answered_count` 是该子行在答案对象中出现的次数；`unanswered_count = applicable_count - 子行已答数`，使用 `checked_sub`，若出现 `子行已答数 > applicable_count` 的损坏数据直接返回 `500`。
- 每个子行选项的 `proportion = 该选项频次 / 该子行已答数`；子行已答数为 0 时为 `null`。
- 子行 `mean = Σ(量表列分值 × 该列频次) / 子行已答数`，分子使用 `i128` 累加防止溢出；没有子行回答时为 `null`。
- `overall_mean` 只对 `mean` 非空的子行求算术平均，不把空子行当作 0。
- 已存矩阵答案不是对象、包含未知子行键或未知量表列值时，返回 `500` 内部错误，不回显原始答案。

数字题与评分题的答案值在汇总时要求可解析为 `f64`；评分题在存储中为整数（规范化 JSON 中可能保存为 `0.0`），统计时按分值转为整数键并保留均值。

## CSV 编码与公式注入防护

两类 CSV 都由 `csv::Writer` 编码，记录终止符固定为 CRLF。两个导出入口都会在响应体最前写入 UTF-8 BOM `EF BB BF`，内部编码函数本身不写 BOM。响应头均为：

- `Content-Type: text/csv; charset=utf-8`
- `Content-Disposition: attachment; filename="..."`

所有写入 CSV 的字段都经过 `write_cell`，其内部先调用 `formula_safe`：

1. 从字段开头跳过空白、控制字符以及以下不可见格式字符：
   - `U+00AD`；
   - `U+061C`；
   - `U+180E`；
   - `U+200B` 至 `U+200F`；
   - `U+202A` 至 `U+202E`；
   - `U+2060` 至 `U+206F`；
   - `U+FEFF`。
2. 如果剩余内容以 `=`、`+`、`-`、`@` 开头，则在整个原字段前加一个单引号 `'`。
3. 不删除原字段内容；普通文本原样返回。

该规则同时应用于表头、题目标题、选项或矩阵标签、渠道名、过滤说明文本、状态文本与数据单元格。由于所有格式化后的数字单元格也经过同一写入路径，带负号的数值文本同样按前缀规则处理。

## 答卷明细 CSV

`GET /api/surveys/{id}/export.csv` 使用与答卷列表一致的版本、时间、渠道、`outcome` 和最短耗时过滤，包含 `complete` 与 `screen_out` 样本（除非传入 `outcome` 筛选）。

### 分批读取与响应组装

1. 校验时间、最短耗时、渠道、归属和版本，加载发布版本文档。
2. 写入 UTF-8 BOM，再写入一次表头。
3. 以 `(submitted_at, id)` 为键集游标，通过 `fetch_export_batch` 每批最多读取 `EXPORT_BATCH_ROWS = 500` 行：
   - 查询条件为 `submitted_at ASC, id ASC`；
   - 存在游标时，附加 `submitted_at > last_time OR (submitted_at = last_time AND id > last_id)`，避免同一时间点的记录被跳过或重复；
   - 按 `with_states = document.logic.is_some()` 区分 `ExportBatch::WithStates`（投影 `STORED_COLUMNS` 7 列）与 `ExportBatch::Plain`（投影 `PLAIN_STORED_COLUMNS` 6 列，不查询 `question_states`）。
4. 每批在 `spawn_blocking` 任务中直接借用 JSONB 对象并调用 `encode_csv_rows`，批次编码结果追加到响应字节缓冲区（`encode_csv_header` 复用 `header_buf`，`encode_csv_rows` 复用 `id_buf`、`question_key_buf`、`duration_buf`、`json_buf`）。
5. 当某批返回行数少于 500 时结束循环。

因此数据库读取和单批编码是有界的，但所有批次编码后的 CSV 仍先拼装在内存 `Vec<u8>` 中，随后一次性作为响应体返回。文件名固定为 `survey-{survey_id}-{version_id}.csv`，不使用问卷标题。

### 表头

固定前缀列为：

```text
receipt_id,outcome,channel,duration_ms,version_id,version_number,submitted_at (Asia/Shanghai +08:00)
```

随后按发布文档中的题目顺序追加题目列：

- 普通题目：`"{题目标题} [{题目 UUID}]"`；
- 矩阵单选题：按矩阵子行展开为多列，列名为 `"{题目标题} · {子行标签} [{题目 UUID}:{子行 UUID}]"`；
- 当发布文档包含 `logic` 字段（`document.logic.is_some()`，包括空规则对象）时，在每道题后追加一个状态列：
  - 普通题目为 `"状态 [{题目 UUID}]"`；
  - 矩阵题在所有子行列之后追加一个状态列 `"状态 [{题目 UUID}]"`。

### 数据行

每行固定前缀字段依次为：

| 列 | 内容 |
| --- | --- |
| `receipt_id` | 回执 UUID，小写带连字符 |
| `outcome` | `complete` 或 `screen_out` |
| `channel` | 渠道标签；无渠道时为空字符串 |
| `duration_ms` | 耗时毫秒数；未上报时为空字符串 |
| `version_id` | 选定版本的 UUID |
| `version_number` | 选定版本的整数编号 |
| `submitted_at (Asia/Shanghai +08:00)` | 转换为 `+08:00` 的 RFC3339 时间，使用自动精度（保留必要的秒以下小数位） |

题目列按以下规则输出：

- 普通题目答案缺失时留空；
- 答案是字符串时直接写入字符串值，包括单选选项 UUID、文本正文；
- 非字符串答案序列化为 JSON 文本后写入，例如多选答案保持 JSON 数组 `["uuid", ...]`，数字题写入 JSON 数字文本，评分题写入整数文本；多选不用逗号拼接，以保留集合边界；
- 矩阵题答案缺失时每个子行列留空；
- 矩阵题答案对象存在时，对每个矩阵子行按键查找：子行缺失则留空，值为字符串时写入量表列 UUID，答案不是对象或子行值不是字符串则返回 `500`；
- 非矩阵题的 CSV 编码不再重复校验 JSON 值是否匹配具体题型，而是直接写字符串或通过 `serde_json::to_writer` 输出 JSON 文本。

带状态列时，读取该答卷的 `question_states` 中对应题目的状态，映射为：

- `answered` → `已答`；
- `unanswered` → `适用未答`；
- `skipped` → `规则跳过`。

若启用状态列但持久化的 `question_states` 缺少该题状态，编码返回 `500`。

## 双题交叉分析接口

`GET /api/surveys/{id}/cross-tab` 与 `GET /api/surveys/{id}/cross-tab.csv` 共用 `load_cross_tab`。查询参数在通用 `ReportFilter` 基础上增加：

- `row_question_id`：分组行题 UUID，必填；
- `col_question_id`：统计列题 UUID，必填；
- `row_sub_id`：行题为矩阵题时指定子行 UUID；
- `col_sub_id`：列题为矩阵题时指定子行 UUID。

交叉分析不使用 `filter.outcome`，固定只读取 `outcome = complete` 的答卷，并应用版本、时间、渠道和最短耗时筛选。

### 题目类型与边界校验（`CrossTabPlan::parse`）

`load_cross_tab` 在查询答卷前调用 `CrossTabPlan::parse`，一次性校验两题是否属于选定发布版本、题型及矩阵子行约束，并预建桶下标 `HashMap<String, usize>` 与题目元信息。未知题目返回 `404`，类型或组合非法返回 `422 validation_failed`。

| 位置 | 允许的题型 | 约束 |
| --- | --- | --- |
| 分组行题 | 单选题、多选题、矩阵单选的子行、评分题 | 题必须存在于发布版本；矩阵题必须提供存在的 `row_sub_id`；非矩阵题不能提供子行 ID；评分题要求 `0 <= max - min <= 20`；数字题、文本题、多行文本题不可作为行题 |
| 统计列题 | 单选题、多选题、矩阵单选的子行、评分题、数字题 | 矩阵题必须提供存在的 `col_sub_id`；非矩阵题不能提供子行 ID；评分题要求 `0 <= max - min <= 20`；文本题、多行文本题不可作为列题 |

同一题目自身交叉时：

- 非矩阵题不允许行题与列题为同一道题（返回 `422`：“行题与列题不能为同一道题”）；
- 矩阵题允许同一矩阵题的不同子行互相交叉；
- 矩阵题不允许同一题同一子行自交叉（返回 `422`：“同一矩阵题不能对同一个子行自身进行交叉分析”）。

题目元信息 `CrossTabQuestionMeta` 包含 `question_id`、`title`、`type`、`multiple`。矩阵题使用子行时，标题拼接为 `"{题目标题} · {子行标签}"`；`multiple` 仅在多选题时为 `true`。评分题作为离散轴时生成 `min..=max` 的全部评分桶，键为分数字符串，标签为 `"{分数} 分"`。

### 样本三态与恒等式

`load_cross_tab` 按发布版本是否含逻辑（`with_states = version.prepared.document().logic.is_some()`）选择最小列投影：

- 无规则版本：仅投影 `response::Column::Answers` 单列（`into_tuple::<Value>()`），不读取 `question_states`，直接按行/列题答案键是否存在构造 `AnswerState::Answered` 或 `AnswerState::Unanswered`；
- 有规则版本：投影 `answers` 与 `question_states` 两列（`CrossTabStoredRow`），通过 `parse_stored_answer_state` 严格解析对应题目的三态；持久化结构非对象、缺少状态键或状态值非法一律返回 `500`。

每条 `CrossTabSample` 的 `row_state` 与 `col_state` 均为强类型 `AnswerState`（非 `Option`）。`CrossTabPlan::compute` 对每条完成样本依次执行：

1. 调用 `check_sample_axis` 严格校验 `(state, answer)` 一致性：仅允许 `(Skipped, None)`、`(Unanswered, None)`、`(Answered, Some(value))`，任何矛盾（例如已答但无值、跳过但有值）一律返回 `500`；
2. 行题或列题任一为 `Skipped`：计入 `excluded_skipped_count`，不进入任何未答或占比分母；
3. 任一为 `Unanswered`：计入 `unanswered_either_count`；
4. 两者均为 `Answered` 时，调用行/列 `AxisSpec::extract` 提取桶下标与可选数值；
5. 若任一轴返回 `AxisExtract::UnansweredSubRow`（矩阵题整体已答但当前指定子行未作答）：计入 `unanswered_either_count`；
6. 其余样本计入 `joint_answered_count`，并更新行合计、列合计、列联矩阵及分组数值。

最终满足：

- `complete_count = joint_answered_count + unanswered_either_count + excluded_skipped_count`；
- `both_applicable_count = complete_count - excluded_skipped_count`；
- `both_applicable_count = unanswered_either_count + joint_answered_count`。

`complete_count` 是传入交叉分析的所有完成样本数；所有占比、期望频数和卡方计算都只使用 `joint_answered_count` 或具体行、列合计。全部样本被跳过或双题均未同时作答时，列联表计数为 0，卡方结果为 `None` 并附带说明。

### 轴类型与答案提取

`AxisSpec` 按题型实现以下提取规则：

- 单选题：每个选项一个桶；答案必须是匹配选项 UUID 的字符串；未匹配或非字符串返回 `500`；
- 多选题：每个选项一个桶；答案必须是非空字符串数组且不含重复选项（空数组、重复项、非字符串或未知选项均返回 `500`）；
- 矩阵题子行：以指定子行为键，在答案对象中查找其列 UUID；桶对应矩阵列，同时返回该列的 `score`；对象缺少该子行时返回 `AxisExtract::UnansweredSubRow`；答案非对象、未知列或非字符串返回 `500`；
- 评分题：创建 `min..=max` 的桶；答案必须是有限且为整数的评分值，范围必须在配置区间内；同时返回评分数值；
- 数字题：仅作为数值列题使用，没有离散桶；答案必须是有限 `f64`，否则返回 `500`。

行题不能使用 `NumericOnly`；列题为数字题时列联表部分为空，但仍按行分组计算数值统计。

### 列联表、占比与期望频数

对于离散列轴，`CrossTabRow` 按行桶顺序输出，行内 `cells` 按列桶顺序输出。每个 `CrossTabCell` 包含：

- `col_key`：列桶键（选项 UUID、量表列 UUID 或评分字符串）；
- `count`：命中该单元格的样本数；
- `row_proportion = count / row_answered_count`，行合计为 0 时为 `null`；
- `col_proportion = count / col_total_count`，列合计为 0 时为 `null`；
- `total_proportion = count / joint_answered_count`，联合作答数为 0 时为 `null`；
- `expected_count`：仅当行轴和列轴均不是多选题（且列有离散桶）且 `joint_answered_count > 0` 时返回 `row_total * col_total / joint_answered_count`，否则为 `null`。

`CrossTabColumnTotal` 按列桶输出 `col_key`、`count`、`proportion = count / joint_answered_count`。

多选题作为任一行或列轴时，样本可以同时命中多个桶：

- 行合计是该行桶被选中的联合样本数，每个联合样本对同一个行桶最多贡献 1；
- 列合计同理；
- 单元格计数、行占比、列占比和总占比按上述公式仍成立，但同一行内多个列占比或同一列内多个行占比之和可能超过 1；
- 期望频数不计算，返回 `null`。

### 分组数值统计

当列题为矩阵题子行、评分题或数字题时，`track_numeric` 为真：

- 对每个行桶收集联合样本中该列对应的数值；
- 每个 `CrossTabRow` 的 `numeric_summary` 为对应分组的 `CrossTabNumericSummary`；
- 列题为数字题时，不生成任何列桶和单元格，`cells` 为空，`columns` 与 `column_totals` 为空；
- 行题为多选题且列题为数值列题时，同一答案数值会进入该样本选中的每个行桶。

`CrossTabNumericSummary` 包含 `count`、`mean`、`std_dev`、`median`、`min`、`max`。空组返回 `count = 0` 且其余字段为 `null`；样本数小于 2 时 `std_dev` 为 `null`；其余情况下标准差采用样本标准差，分母为 `n - 1`。

`numeric_summary` 的实现方式：

1. 使用 `f64::total_cmp` 排序后取最值与中位数；
2. 偶数个样本时用 `f64::midpoint` 计算中间两项的平均值；
3. 以中位样本为中心；若任意 `value - center` 非有限，退回中心 `0.0`；
4. 以所有样本相对中心的最大绝对偏差为 `scale` 归一化，先求归一化均值，再计算样本方差与标准差；
5. 若真实标准差超出 `f64` 可表示范围，`std_dev` 返回 `None`。

该实现避免大偏置、大数量级和异号极值下的求和溢出与灾难性抵消。

### Pearson 卡方独立性检验

`CrossTabPlan::compute` 根据轴类型和样本情况决定是否计算卡方：

1. 行题或列题为多选题：不计算，`chi_square = null`，说明为“包含多选题（选项不互斥），不适用 Pearson 卡方独立性检验”；
2. 列题为数字题（无离散列桶）：不计算，`chi_square = null`，说明列出数字题不适用卡方且已计算分组数值统计；
3. `joint_answered_count = 0`：不计算，说明当前无同时作答两题的有效样本；
4. 其余情况调用 `pearson_chi_square_from_counts`：成功返回 `CrossTabChiSquare`，失败返回 `None` 和失败原因。

`pearson_chi_square_from_counts` 的步骤：

- 计算行合计与列合计，剔除合计为 0 的空行与空列；
- 若总频数为 0，返回无同时作答样本的错误说明；
- 若有效非零行数或列数小于 2，返回“有效非零行列不足（当前为 R×C），Pearson 卡方检验至少需要 2×2 的有效列联表”；
- 对有效子矩阵计算每个单元格期望频数 `E = 行合计 × 列合计 / N`；
- 计算 `chi2 = Σ (O - E)^2 / E`；
- 自由度 `df = (r_eff - 1) × (c_eff - 1)`；
- 计算上尾概率 `p_value = P(χ² >= chi2)`；
- 计算 Cramér's V：`sqrt(max(chi2 / (N × min(r_eff - 1, c_eff - 1)), 0))`，并限制在 `0..=1`；
- 记录所有有效单元格中的最小期望频数 `min_expected`；
- 计算期望频数小于 5 的有效单元格占比 `low_expected_ratio`。

Cochran 近似提示按以下条件生成：

- 存在期望频数小于 1 的单元格，且期望频数小于 5 的单元格严格超过 20%：同时提示两个条件；
- 仅存在期望频数小于 1 的单元格；
- 仅超过 20% 的单元格期望频数小于 5；
- 两个条件都不满足时，`warning = null`。

20% 阈值使用整数判断 `low_expected_cells * 5 > total_eff_cells`，避免浮点边界误差。提示文本中的“建议合并稀疏分类或扩大样本量”是固定返回文案，用于说明统计近似条件。

### 卡方上尾概率实现

`chi_square_p_value`、`ln_gamma` 与 `regularized_gamma_q` 构成零外部统计依赖的卡方尾概率实现：

- `chi_square_p_value`：
  - 自由度 0 或卡方值非有限时返回 `0.0`；
  - 卡方值小于等于 0 时返回 `1.0`；
  - 否则计算正则化上不完全伽马函数 `Q(df / 2, chi2 / 2)`。
- `ln_gamma`：
  - 使用 Lanczos 近似，参数 `g = 7`，9 个系数；
  - `z < 0.5` 时使用反射公式 `ln(π) - ln(sin(πz)) - lnΓ(1-z)`。
- `regularized_gamma_q(a, x)`：
  - `a <= 0` 或 `x` 非有限时返回 `0.0`；
  - `x <= 0` 时返回 `1.0`；
  - `x < a + 1` 时用幂级数求下不完全伽马 `P(a, x)`，再返回 `1 - P` 并夹取到 `0..=1`；
  - `x >= a + 1` 时使用改进 Lentz 连分式直接求 `Q(a, x)`；
  - 最大迭代 1000 次，收敛阈值 `1e-15`，最小分母保护 `1e-300`；
  - 当指数前因子对数小于 `-745` 时返回 `0.0`，避免下溢。

### 交叉分析响应结构

`CrossTabResponse` 包含展开的 `ReportSelection` 与以下字段：

- `sample_summary`：`complete_count`、`excluded_skipped_count`、`both_applicable_count`、`unanswered_either_count`、`joint_answered_count`；
- `row_question`、`col_question`：题目元信息；
- `columns`：列桶定义 `key`、`label`；
- `rows`：每个行桶的 `key`、`label`、`row_answered_count`、`cells`、`numeric_summary`；
- `column_totals`：每个列桶的 `col_key`、`count`、`proportion`；
- `chi_square`：成功时为 `value`、`degrees_of_freedom`、`p_value`、`cramers_v`、`min_expected`、`low_expected_ratio`、`warning`；
- `chi_square_note`：卡方不可计算时的说明。

## 交叉分析 CSV

`GET /api/surveys/{id}/cross-tab.csv` 复用 `load_cross_tab` 的响应，再在阻塞任务中调用 `encode_cross_tab_csv`。编码器使用 `flexible(true)` 的 CSV writer，允许不同段落的列数不同；所有单元格继续经 `formula_safe` 处理。文件名固定为 `crosstab-{survey_id}-{version_id}.csv`。

CSV 依次包含四个部分：

### 1. 样本三态与过滤说明

首行为 `样本三态与过滤说明`，随后以“字段名、值”两列输出：

- `发布版本`：`v{version_number} ({version_id})`；
- `展示时区`：`Asia/Shanghai (+08:00)`；
- `时间范围`：
  - 无起止时间：`全部时间`；
  - 仅有开始：`{from} 起`；
  - 仅有结束：`{to} 之前`；
  - 两端都有：`{from} ~ {to}`；时间均为 `+08:00` 的 RFC3339；
- `渠道筛选`：`全部渠道`、`无渠道直达` 或具体渠道名；
- `最短填答耗时过滤`：`>= N 秒`（正整数）或 `不限制`；
- `分组行题`：`{题目标题} [{题目 UUID}]`；矩阵子行标题已包含子行标签；
- `统计列题`：同上；
- `有效完成样本数 (complete_count)`；
- `规则跳过剔除数 (excluded_skipped_count)`；
- `双题均适用样本数 (both_applicable_count)`；
- `任一题未答样本数 (unanswered_either_count)`；
- `双题均已答样本数 (joint_answered_count)`。

### 2. 列联频次与行/列占比

仅当 `result.columns` 非空时输出。先写空行，再写标题 `列联频次与行/列占比`。表头为：

- `行选项`、`行有效样本数`；
- 每个列桶依次输出五列：
  - `"{列标签} (频次)"`；
  - `"{列标签} (行占比)"`；
  - `"{列标签} (列占比)"`；
  - `"{列标签} (总占比)"`；
  - `"{列标签} (期望频数)"`。

每个行桶输出频次、百分比（两位小数，`{:.2}%`）和期望频数（四位小数，`{:.4}`）；空值留空。随后输出一行 `列合计`：首列为该标签，第二列为 `joint_answered_count`，各列对应列合计频次、两个空占比列、总占比、空期望频数列。

### 3. 分组数值统计

仅当至少一个行桶包含 `numeric_summary` 时输出。先写空行，再写标题 `分组数值统计`。表头为：

`行选项`、`有效样本数`、`均值`、`样本标准差`、`中位数`、`最小值`、`最大值`。

只为 `numeric_summary` 非空的行输出，数值字段统一格式化为四位小数，空值留空。

### 4. Pearson 卡方独立性检验摘要

始终输出。先写空行，再写标题 `Pearson 卡方独立性检验摘要`。

若 `chi_square` 存在，逐行输出：

- `卡方统计量 (chi2)`：六位小数；
- `自由度 (df)`：整数；
- `显著性水平 (p_value)`：六位小数；
- `效应量 (Cramer's V)`：六位小数，空值留空；
- `最小期望频数`：四位小数；
- `期望频数 < 5 占比`：两位百分比；
- `Cochran 近似提示`：`warning`，为空时写入 `满足 Cochran 近似条件`。

若 `chi_square` 为 `null`，输出：

- `检验状态`：`不适用或未计算`；
- `说明`：`chi_square_note`，为空则留空。

## 错误、空数据与损坏数据

| HTTP 状态或情况 | 触发条件 |
| --- | --- |
| `400 invalid_query` / `400 invalid_path` | 路径或查询参数反序列化失败，例如非 UUID、非整数分页参数 |
| `401` | 未登录或账号不可用 |
| `404 not_found` | 当前用户不拥有问卷；版本、题目、回执不存在或不属于该问卷 |
| `409 not_published` | 省略 `version_id` 且问卷没有当前发布版本 |
| `422 validation_failed` | 时间格式无时区、`from >= to`、`min_duration_seconds > 86400`、非法渠道、分页越界、非文本题调用文本答案接口、交叉分析题型不支持或矩阵子行约束不满足 |
| `500` | 数据库错误、CSV 编码错误、持久化 JSON 无法解码、已存答案与发布题型不一致、已存状态非法等 |

空数据时：

- 统计返回 `total_count = 0`、各计数为 0、两个比率为 `null`、`duration_summary` 各项为 `null` 或 0、`trend` 与 `channels` 为空，各题返回零计数与空分布或 `null` 均值；
- 答卷导出只包含 BOM 与表头；
- 交叉分析返回全零样本汇总，列联表各单元格计数为 0、占比为 `null`，卡方为 `null` 并附带说明；
- 交叉分析 CSV 仍输出四段结构，其中无列桶或无分组数值时省略对应段落。

损坏已存数据统一使用内部错误，不把答案正文拼入诊断消息。`reports.rs` 与 `stats_math.rs` 中的 `invalid_stored_answer` 均返回消息“已保存答案与发布题型不一致”。

## 测试

相关测试位于 [`backend/src/tests/reports.rs`](../backend/src/tests/reports.rs) 与 [`backend/src/tests/stats_math.rs`](../backend/src/tests/stats_math.rs)。按 [`backend/src/tests/mod.rs`](../backend/src/tests/mod.rs) 的说明，除显式连接 PostgreSQL 的 `pg_integration` 外，其余用例在内存中运行；需要协议层行为时通过真实 TCP 与 `axum::serve` 发送请求。

`tests/reports.rs` 覆盖的主要行为包括：

- 时间范围缺省、RFC3339 时区换算、开始时间必须早于结束时间；
- 版本选择优先显式参数、省略时回退当前版本、未发布返回 `409`；
- 统计区分 `complete` 与 `screen_out`，题目统计只使用完成样本；
- 单选、多选、文本、数字、评分与矩阵题的计数、占比、均值、分布和总体均分；
- 空统计、三态恒等式 `applicable + skipped = complete`；
- 损坏答案与三态不一致（缺失三态键、状态与答案矛盾、多选空数组/重复项）返回 `500` 且不回显正文；
- `update_mean` 在异号大数、重复同值与双 `f64::MAX` 下不溢出且不漂移；
- `min_duration_seconds` 查询串抽取、范围校验与毫秒换算；
- 耗时摘要只统计完成样本的非空耗时，奇数与偶数中位数处理；
- 渠道筛选解析、非法渠道拒绝、渠道统计排序与 `null` 直达渠道；
- 答卷 CSV 的固定列、六类基础题与矩阵子行展开、规则状态列、多选 JSON 数组、空值留空；
- CSV 表头与数据行拆分、批次不含重复表头；
- 公式注入防护覆盖常见前缀、BOM 与前导不可见字符；
- 交叉分析查询矩阵子行参数解析与交叉分析 CSV 的过滤说明、列联表、分组数值和卡方摘要；
- 交叉分析 JSON 与 CSV 路由出现在 OpenAPI 文档中。

`tests/stats_math.rs` 覆盖的主要行为包括：

- Lanczos `ln_gamma` 与精确恒等式；
- 卡方上尾概率对照经典统计表，覆盖多种自由度及幂级数、连分式分支；
- 经典 2×2 列联表的卡方值、自由度、p 值、Cramér's V 与期望频数；
- 零边缘行列剔除与不足 2×2 时的说明；
- Cochran 警告在 20% 与期望频数小于 1 的边界行为；
- 三态跳过样本剔除、恒等式与全跳过空表；
- 多选题禁用卡方及中文说明；
- 评分列题与数字列题的分组均值、样本标准差、中位数和最值；
- 大偏置、极端数量级、异号极值与标准差溢出处理；
- 行题、列题、矩阵子行及自身交叉的边界校验；
- 损坏已存答案、三态与答案矛盾、多选空数组及重复选项返回内部错误且不泄露值；
- 同一矩阵题不同子行交叉的列联卡方与李克特分值分组均值。

另有相关断言分布在 [`backend/src/tests/pg_integration.rs`](../backend/src/tests/pg_integration.rs)（`duration_ms` 约束与 `>=`、`IS NULL OR <` 过滤口径）和 [`backend/src/tests/security_and_router.rs`](../backend/src/tests/security_and_router.rs)（OpenAPI 中报表路由及方法声明）。