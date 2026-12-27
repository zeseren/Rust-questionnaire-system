# 动态问卷调查系统需求与架构规格说明

本文档定义「问序（Wenxu）」动态问卷调查系统的完整需求规格、技术架构、业务规则、数据与隐私边界、非功能性指标及验收标准。

快速启动与部署指南见 [README](../README.md)，代码导读见 [后端开发指南](backend-guide.md) 与 [前端开发指南](frontend-guide.md)，规则与流程语义见 [DSL 与流程引擎规范](survey-dsl-plan.md)。

---

## 1. 项目定位与核心技术决策

### 1.1 系统目标

面向课程教学反馈、社团活动报名与一般研究调研，构建前后端分离的 Web 动态问卷系统：发布者自主编纂题面与跳题规则、发布不可变版本并管理回收生命周期；受访者通过公开链接在桌面或移动设备上分步作答；发布者查看分版本三态统计并导出安全 CSV；平台管理员治理用户与违规问卷并留存审计轨迹。

### 1.2 核心技术栈与架构决策

| 维度 | 选型与架构决策 |
| --- | --- |
| 后端运行时与框架 | Rust（stable ≥ 1.94，2024 edition）、Axum 0.8、Tokio 1.53；严格三层架构（HTTP 边界 → 业务用例 → 数据访问） |
| 数据库与持久化 | PostgreSQL 18；常规 CRUD 与事务锁使用 SeaORM 2.0，统计快照查询使用共享连接池上的 SQLx 0.9；唯一 DDL 位于 `backend/src/schema.sql` |
| 领域规则引擎 | `logic-core`（`questionnaire-logic`）纯 Rust 单一真源；后端直接引用，前端经 `logic-wasm` JSON 字符串信封调用入库 WASM 产物 |
| 前端工程与状态 | Vue 3.5 + TypeScript 5.9 + Vite 8 + Vue Router + Pinia；包管理器固定为 pnpm（`frontend/pnpm-lock.yaml`） |
| 视觉体系与组件 | **Editorial Craft（纸本与松烟墨）** 视觉规范（宣纸浅色 `#f5f2eb` / 玄墨深色 `#121210`、中文衬线阶梯、等宽 `tabular-nums` 数据、朱砂印泥点睛）；按需引入 Element Plus 搜索选择器与懒加载 CodeMirror 6 文本 DSL 控制台 |
| 认证与安全 | HttpOnly + SameSite=Lax Cookie Session（数据库仅存 SHA-256 摘要）；Argon2id 密码哈希；写请求强制同源 `Origin` + `X-CSRF-Protection: 1`；单实例固定窗口限流 |
| 接口文档 | 基于 `utoipa` 6.0 + `utoipa-axum` 0.3 从 handler 注解单一来源自动生成 `/api/openapi.json` |

---

## 2. 角色权限矩阵

发布者与受访者是同一套普通注册账号在不同业务场景下的身份，不设互斥角色。

| 业务能力 | 未登录访客 | 普通注册用户（`user`） | 平台管理员（`admin`） |
| --- | --- | --- | --- |
| 浏览校园问卷广场（`/plaza`） | 允许（只读已发布版本公开目录） | 允许 | 允许 |
| 填写公开匿名问卷（`anonymous`） | 允许（满足回收条件时） | 允许（仍按匿名处理，不关联账号） | 允许（仍按匿名处理） |
| 填写登录限次问卷（`login_once`） | 需先登录 | 允许（每账号跨版本限交一次） | 允许（每账号跨版本限交一次） |
| 创建、编辑、发布和管理问卷 | 禁止 | 仅限本人创建的问卷 | 仅限本人创建的问卷（不越权编辑他人问卷） |
| 查看答卷详情、分版本统计、导出 CSV | 禁止 | 仅限本人创建的问卷 | 仅限本人创建的问卷（治理接口不暴露他人答卷） |
| 禁用/启用账号、下架/恢复问卷、查看审计 | 禁止 | 禁止 | 允许（必填原因，同事务写入审计表） |

---

## 3. 核心功能需求（FR）

| 编号 | 模块 | 功能与业务约束 |
| --- | --- | --- |
| **FR-01** | 账号与认证 | 用户名与密码注册、登录、退出；查看当前账号资料；修改密码后在同一事务内撤销该账号全部设备的已有 Session |
| **FR-02** | 问卷管理 | 创建草稿、分页查询本人问卷（按标题子串与状态筛选）、整卷复制为新草稿（重写全部配置 UUID）；未发布草稿可彻底删除，已发布问卷仅允许归档 |
| **FR-03** | 问卷与规则编纂 | 编辑标题、说明、收集目的、结束语；增删、复制与排序七类题型（含矩阵量表题 `matrix_single` 及可选「题目补充说明 `description`」），内置五套大学校园规则模板（课程评教、活动报名、学术调研、轻量测评、校园生活）；通过可视化构建器或文本 DSL 配置计算变量、题目显隐（`visible_if`）、动态必填（`required_if`）、自定义约束（`validate`）、矩阵行原语（`bind row`、`row_answered`/`row_answer`/`row_selected`/`row_score`/`matrix_score`）、前向页面分支流程（`flow`）及各 `end` 节点自定义结束语（支持 `complete` / `screen_out` 各自独立文案）；在题干、说明与结束语中支持动态文本插值（`{{alias}}` / `{{q1_r1}}` 矩阵子行 / `{{alias \| "默认文案"}}` / `\{{` 转义）及编纂插入辅助与静态前向/合流支配校验；通过零依赖 SVG DAG 流程图实现可视化流程、文本 DSL 与试填预览三处联动；基于 `revision` 乐观锁保存草稿 |
| **FR-04** | 预览与版本发布 | 未保存草稿在编辑器内直接内存试填（可切换桌面/手机视口，含矩阵窄屏手风琴折叠）；服务端 `GET /api/surveys/{id}/preview` 仅保留为发布前对已保存草稿的校验（修订号与可发布性），不设独立的保存草稿预览页面；发布前执行完整结构、规则与流程拓扑校验（含 `screen_out` 节点问卷正式允许发布）；发布生成不可变版本快照，同内容重复发布幂等返回 `200 OK` |
| **FR-05** | 回收生命周期、广场收录与分发 | 首次发布前设定填写模式（`anonymous` 或 `login_once`），发布后模式冻结；支持校园问卷广场公开收录（`is_public`）与五大校园分类（`course_feedback`/`event_signup`/`academic_research`/`campus_life`/`self_assessment`，开启公开收录前必选分类），通过免登录只读 `GET /api/public/plaza` 与 `/plaza` 页面仅展示回收中、未下架、未过期且未满额问卷的已发布版本投影（支持分类、标题子串与最新/即将截止/名额紧俏排序，绝不暴露草稿或发布者身份）；支持定时开放（`open_at`，须早于 `deadline`）、截止时间（`deadline`）、有效回收份数上限（`max_responses`，仅统计 `complete` 样本，满额自动关闭）与可选访问口令门禁（4–16 位 ASCII 字母或数字，服务端仅存按问卷加域的 SHA-256 摘要，绝不回显明文）；支持手动关闭、显式恢复回收（已满额须先扩容或清空上限）、不可撤销归档，以及纯前端零依赖生成带 `?ch=` 渠道参数的矢量 SVG 二维码与纸墨高清海报 PNG |
| **FR-06** | 受访者在线填写 | 公开元信息接口 `/meta` 免登录免口令返回标题、说明、收集目的、隐私提示、`open_at`、`server_now`、剩余名额与口令标志；未到 `open_at` 时按 `server_now` 校准倒计时并自动解锁（提前访问题面返回 `409 not_yet_open`）；启用口令门禁时通过内存会话与 `X-Survey-Access-Code` 头无 Cookie 核验并受独立限流保护；清洗并冻结 `?ch=` 渠道标签，并基于 `performance.now()` 与 `visibilitychange` 统计页面活跃填答耗时（跨刷新累加暂存、首次提交冻结 `duration_ms`）；按 WASM `FlowSession` 驱动作答、Piping 动态题干/说明/结束语纯文本安全渲染（零 `v-html`）与终点核对，展示服务端 `SubmissionReceipt.message` |
| **FR-07** | 幂等与并发防超发提交 | 服务端在 `surveys` 行级 `FOR UPDATE` 排他锁事务内按历史版本规则从入口重建有效路径，拒绝路径外、重复、越界答案、非法渠道或越界 `duration_ms`（`0..=604_800_000`）；`complete` 与 `screen_out` 均持久化回执与 `duration_ms` 并共享 `login_once` 唯一约束；仅 `complete` 原子递增 `surveys.complete_count` 并在达到 `max_responses` 时同事务自动置为 `closed`；基于 UUIDv4/UUIDv7 `idempotency_key` 实现同载荷幂等重放（可跨越满额、口令变更、关闭与版本切换）与异载荷 `409` 冲突拒绝 |
| **FR-08** | 答卷明细查看 | 发布者按版本、`[from, to)` 时间区间、分发渠道（`channel`，含 `__direct__` 匹配无渠道直达样本）、最短填答耗时废卷过滤（`min_duration_seconds`）与流程终点（`outcome`：`complete` / `screen_out`）分页查看答卷列表及单份详情（附原版本题面、渠道标记、单份耗时与每题 `answered` / `unanswered` / `skipped` 状态） |
| **FR-09** | 分版本统计、交叉分析与课堂投屏 | 按版本、时间区间、渠道与最短耗时废卷过滤（展示 `excluded_fast_count` 秒填排除提示与有效完成样本 `duration_summary` 平均/中位/区间耗时）统计总收卷、有效完成数/有效完成率、甄别结束数/甄别率、北京时间分日完成/甄别双序列趋势、分发渠道分布、每题三态计数、选择题选项占比、评分稀疏分布与均值、数字题均值/最值、矩阵量表各子行分布热力表与均分/整题总均分及文本回答分页列表；支持双题与矩阵子行（`row_sub_id` / `col_sub_id`，含同矩阵不同子行互交）交叉列联分析（`GET /api/surveys/{id}/cross-tab`）：严格剔除任一题被规则跳过样本、输出热力矩阵（行/列/总占比与频次）、数字/评分/矩阵量表分值分组均值（Welford 均值/样本标准差/中位数/极值）及纯 Rust 零外部依赖 Pearson χ² 独立性检验（精确 p 值、Cramér's V、Cochran 预警与多选/数字题禁卡方说明）；支持全屏课堂投屏实时统计舞台（`PresentationOverlay.vue`，扫码二维码、5 秒静默轮询、防跟风默认遮罩、`Space`/`←`/`→`/`R`/`Esc` 快捷键，主观文本默认折叠且永不暴露回执号） |
| **FR-10** | 安全 CSV 与 A4 打印报告导出 | 导出选定版本、时间区间、渠道、最短耗时过滤与 `outcome` 筛选范围内的答卷 UTF-8 CSV（固定前缀含 `receipt_id`、`outcome`、`channel`、`duration_ms`、`version_id`、`version_number`、`submitted_at`，矩阵量表按 `标题 - 子行 [题ID:行ID]` 展开各子行与分值列，规则版本附每题状态列，多选存 JSON 数组）以及双题/子行交叉分析多段 UTF-8 BOM CSV（`GET /api/surveys/{id}/cross-tab.csv`）；所有单元格统一前置 `'` 防护电子表格公式注入；前端统计页提供 `@media print` A4 打印 / 导出 PDF 排版（隐藏交互导航与按钮、输出专属刊头、保留热力底纹与避免图表跨页截断） |
| **FR-11** | 平台治理与审计 | 管理员分页查看用户、问卷元数据（及已发布题面）与审计记录；禁用/启用用户或下架/恢复问卷必须填写原因并同事务写入 `audits` 表 |
| **FR-12** | 隐私与知情提示 | 发布前强制要求填写收集目的；填写页明示匿名或登录限次规则；匿名模式绝不解析 Cookie 或记录账号 ID；日志与回执不泄露答案正文或秘密 |

### 3.1 七类题型与容量边界

| 题型 / 字段 | 结构与校验约束 | 容量上限 |
| --- | --- | --- |
| 单选题（`single_choice`） | 至少 2 个选项；有效答案为属于该题的单个选项 UUID | 每题最多 50 个选项；选项文字 ≤ 500 字符 |
| 多选题（`multiple_choice`） | 至少 2 个选项，`1 <= min_choices <= max_choices <= 选项数` | 无重复合法选项 UUID 数组 |
| 单行文本（`text`） | 禁止包含换行符；纯空白视为未回答 | `max_length` 默认且最高 `200` 个 Unicode 标量 |
| 多行文本（`textarea`） | 允许换行；纯空白视为未回答 | `max_length` 默认且最高 `1000` 个 Unicode 标量 |
| 数字题（`number`） | 有限双精度 `f64`，可选 `integer = true` 与闭区间 `[min, max]` | `-0.0` 归一为 `0.0`，`1` 与 `1.0` 等价 |
| 评分题（`rating`） | 整数闭区间 `[min, max]`（`min <= max`），可选两端文字说明 | 端点说明 ≤ 100 字符 |
| 矩阵量表题（`matrix_single`） | 至少 1 个子行与 2 个量表列；每列含整数分值 `score`（`-10000..=10000`）；答案为 `{ "<row_id>": "<col_id>" }` 映射（必填时所有子行均须作答，选填时支持部分或全部留空） | 每题最多 20 行、10 列；行文字 ≤ 500 字符，列文字 ≤ 200 字符 |
| 问卷文档级容量 | 标题 ≤ 200，题目标题 ≤ 500，题目补充说明 ≤ 1000，问卷说明/收集目的各 ≤ 5000，结束语 ≤ 1000 | 每卷最多 100 题、100 个变量、100 组规则、256 个流程节点；单次请求体 ≤ `1 MiB`；填答耗时 `0..=604_800_000` 毫秒；最短耗时过滤 `0..=86_400` 秒 |

---

## 4. 关键业务规则（BR）

- **BR-01（可回收条件）**：新答卷入库必须同时满足：问卷状态为 `collecting`、已到 `open_at`（未到返回 `409 not_yet_open`）、未到 `deadline`（已到返回 `409 deadline_passed`）、有效份数未达 `max_responses`（已满返回 `409 quota_reached`）、未归档、`taken_down == false`、发布者账号未禁用、启用口令时通过 `X-Survey-Access-Code` 核验（失败返回 `403 invalid_access_code`）、提交 `version_id == current_version_id`。到期或满额后自动视为 `closed`，延长截止时间或调高/清空 `max_responses` 后仍需显式调用 `resume` 才恢复回收；`open_at > now` 不改变数据库 `status`。
- **BR-02（固定锁序与无锁读路径）**：认证与用户治理写操作锁 `users`（`FOR NO KEY UPDATE`）；问卷发布者写操作、管理员下架与公开提交统一对目标 `surveys` 行加 `FOR UPDATE` 排他锁（绝不反向先锁 `surveys` 再锁 `users`），以此确保 `max_responses` 并发零超发且先 `INSERT INTO responses` 再累加 `complete_count`；公开读元信息/题面、分页列表、统计与 CSV 导出走无锁只读查询或 `RepeatableRead + ReadOnly` 快照。
- **BR-03（治理与业务状态正交）**：管理员解除下架（`taken_down = false`）或启用账号，绝不自动恢复已关闭、已到期、已满额或已归档的问卷；发布者恢复回收也无法绕过 `taken_down` 或已满额限制。
- **BR-04（版本不可变与复制隔离）**：每次发布生成不可变 `versions` 记录；复制问卷通过 `renew_ids` 生成全新题目、选项、变量与节点 UUID，不继承历史版本、答卷、有效计数、口令或限次记录。
- **BR-05（幂等重放与跨版本限次）**：
  - 匿名幂等键作用域为 `(survey_id, "anonymous", key_hash)`；登录限次幂等键作用域为 `(survey_id, respondent_id, key_hash)`；`channel` 与 `duration_ms` 均纳入 `payload_hash` 计算。
  - 登录限次由数据库部分唯一索引 `responses_once_per_account(survey_id, respondent_id)` 强制保证，同一账号跨所有发布版本最多成功提交一次（`complete` 与 `screen_out` 共享该约束）。
- **BR-06（三态统计与交叉分析恒等式）**：提交时按所属版本的 `FlowEvaluator` 重建路径并持久化 `outcome` 与 `question_states`，总收卷 `total_count = complete_count + screen_out_count`；各题三态统计仅纳入 `outcome = complete` 样本，严格满足 `applicable_count = answered_count + unanswered_count` 与 `complete_count = applicable_count + skipped_count`；双题交叉分析严格满足 `complete_count = joint_answered_count + unanswered_either_count + excluded_skipped_count`。

---

## 5. 非功能需求（NFR）与验收标准（AC）

1. **安全与协议一致性（NFR-01 ~ NFR-04 / AC-01 ~ AC-02, AC-13）**：
   - 服务端严格执行归属与角色校验；越权访问他人问卷管理接口统一返回 `404 not_found`。
   - 非读请求强制校验 `Origin == PUBLIC_ORIGIN` 与 `X-CSRF-Protection: 1`；所有响应携带 `Cache-Control: no-store` 与 `X-Content-Type-Options: nosniff`。
   - 内部 500 错误通过 `#[track_caller]` 记录位置并生成 16 位十六进制 `X-Error-Id`，绝不向外泄露数据库表结构或 SQL 文本。
2. **响应式与可用性（NFR-05 ~ NFR-07 / AC-03 ~ AC-04）**：
   - 采用 Editorial Craft（纸本与松烟墨）视觉体系，支持宣纸浅色、玄墨深色与跟随系统。
   - 受访者填写页在 `375px` 窄屏视口下无横向滚动条（`scrollWidth == clientWidth`）；所有交互控件具备可访问名称与键盘焦点指示。
3. **数据一致性与可恢复性（NFR-10 ~ NFR-12 / AC-05 ~ AC-12）**：
   - 并发提交、关闭、改密、禁用与版本发布在真实 PostgreSQL 18 事务与唯一约束下保持严格一致，无半成品答卷残留。
   - 支持通过 `pg_dump -Fc` 与 `pg_restore --exit-on-error` 备份并恢复至独立空库，恢复后版本关系与统计结果完全一致。

---

## 6. 验证覆盖总结

| 验证层级 | 覆盖范围与执行方式 |
| --- | --- |
| Rust 领域、WASM 与真实 DB 测试 | `cargo test --locked --workspace`：`logic-core/src/tests/{identity,domain,logic,logic_document,flow,piping,logic_text}.rs` 模块化单元测试、`logic-core/tests/{domain,logic,flow,logic_text}.rs` 领域契约集成测试（与 `fixtures/survey-logic/` 共读人工预期）、`logic-wasm/tests/smoke.rs` WASM JSON 信封边界测试，以及 `backend/src/tests/{config,error_and_http,security_and_router,auth_and_admin,surveys_and_submissions,stats_math,reports}.rs` 模块化单元与 HTTP 边界测试（无需数据库）；另有由 `TEST_DATABASE_URL` 门控的 `backend/src/tests/pg_integration.rs`，验证真实 PostgreSQL 18 迁移、字面标题筛选、`duration_ms` 约束、`login_once` + `screen_out` 唯一约束及高并发抢名额零超发 |
| 前端回归与类型/构建检查 | `pnpm run test:regression` 递归执行 `frontend/tests/{contract,unit,integration}/`：`contract/` 共读 `fixtures/survey-logic/` 并加载真实入库 WASM；`unit/` 覆盖 20 个模块（`value-contract`、`numbers`、`json`、`format`、`logic-errors`、`answers`、`documents`、`condition-builder`、`flow-tools`、`flow-graph`、`editor-logic`、`survey-templates`、`logic-text-tools`、`api`、`resource`、`stores`、`router`、`wasm-envelope`、`uuid`、`qr`）；`integration/` 覆盖 `editor-workflow`、`flow-inputs`；共享 `frontend/tests/helpers/{fixtures,documents,browser}.mjs` 夹具缓存、固定身份构造器与浏览器环境桩。另有 `pnpm run build`（`vue-tsc --noEmit` + Vite 生产打包）与 `pnpm run format:check` |
| 真实服务与浏览器端到端验证 | 基于 PostgreSQL 18 实例、Rust API 与 Chromium 浏览器完成注册登录、四工作区编纂、可视化与文本 DSL 切换、草稿预览、分步填写与幂等提交、三态统计与 CSV 导出、管理员治理审计，以及浅色/深色主题与 `375px` 移动视口渲染验证 |
