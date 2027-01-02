# 分发与报表前端

本模块覆盖发布后的分发物料与数据回收界面：分享链接与渠道参数、二维码编码器、二维码与海报弹窗、`/surveys/:id/reports` 报表页、逐题统计卡片、双题交叉分析面板、全屏课堂投屏舞台，以及报表 A4 打印排版。所有实现均位于 `frontend/src`，不依赖第三方二维码或图表库。

## 页面与组件关系

```
DashboardView / EditorView
  └─ QrShareModal ──► qr.ts（encodeQr / qrPathData / renderQrSvg）
         └─ format.ts（sanitizeChannel / shareLink）

ReportsView（/surveys/:id/reports）
  ├─ QuestionStats（统计概览页签，逐题卡片）
  ├─ CrossTabPanel（交叉分析页签）
  └─ PresentationOverlay（全屏投屏舞台，按需挂载）
```

| 路径 | 角色 |
| --- | --- |
| `frontend/src/views/ReportsView.vue` | 报表主页面：筛选、统计概览、交叉分析、答卷明细、打印刊头与 CSV 导出 |
| `frontend/src/components/QuestionStats.vue` | 单题统计卡片，按题型渲染分布、均值、矩阵热力表与文本分页 |
| `frontend/src/components/CrossTabPanel.vue` | 双题/矩阵子维度交叉分析、样本漏斗、列联热力矩阵、分组均值与卡方检验 |
| `frontend/src/components/PresentationOverlay.vue` | 课堂投屏全屏舞台：实时二维码、单题专注展示、防跟风遮罩与键盘控制 |
| `frontend/src/components/QrShareModal.vue` | 分享二维码与海报弹窗：链接复制、SVG 下载、PNG 海报生成 |
| `frontend/src/qr.ts` | 零依赖 ISO/IEC 18004 二维码编码器与 SVG 渲染 |
| `frontend/src/format.ts` | `sanitizeChannel`、`shareLink` 与时间/数值格式化 |
| `frontend/src/published-title.ts` | 读取已发布版本的标题供分享弹窗使用 |
| `frontend/src/types.ts` | 报表、交叉分析与统计响应类型 |
| `frontend/src/styles.css`、`frontend/src/application.css`、`frontend/src/editor.css` | 全局打印基线、报表/投屏样式与二维码海报样式 |

---

## 分享链接与渠道参数

`frontend/src/format.ts:97-122` 定义渠道清洗与链接拼接（`sanitizeChannel` 位于 97–105 行，`formatCountdown` 位于 107–117 行，`shareLink` 位于 118–122 行）：

- `sanitizeChannel(raw)`：若输入为数组，则取其中第一个字符串元素；随后以 `hasLoneSurrogate` 拒绝孤立代理项。清洗步骤为 `trim()`，丢弃空串与保留直达标记 `__direct__`，拒绝匹配 `/\p{Cc}/u` 的控制字符，按 Unicode 标量值计数校验不超过 32 个字符，返回合法渠道字符串或 `null`。
- `shareLink(id, channel?)`：以当前 `location.origin` 拼接 `/s/${encodeURIComponent(id)}`；当 `sanitizeChannel(channel)` 非空时追加 `?ch=${encodeURIComponent(clean)}`。

`frontend/src/published-title.ts` 的 `fetchPublishedTitle(surveyId)` 请求 `GET /api/surveys/{id}/published-title`，要求响应中 `title` 为字符串，否则抛出 `invalid_response`；`DashboardView` 与 `EditorView` 在打开二维码弹窗前调用它，保证分享物料标题来自已发布版本而非本地草稿。

入口分布：

- `frontend/src/views/EditorView.vue:1153-1174`（回收设置侧栏“填写链接”）：只读输入框配“二维码与海报”“复制链接”“打开填写页”操作；`openQr()`/`closeQr()`（`595-613`）使用 `qrRequest` 序号守卫丢弃过期响应，拉取已发布标题后打开 `<QrShareModal>`（`1229-1239`），传入 `survey` 的 `open_at`、`deadline`、`has_access_code`、`max_responses`、`complete_count`。
- `frontend/src/views/DashboardView.vue:145-169, 518-528`：问卷卡片通过 `openQr(survey)`（同样使用 `qrRequest` 序号守卫）打开同一弹窗；卡片另提供复制无渠道参数的 `shareLink(survey.id)`。
- 填写页 `FillView.vue` 使用 `sanitizeChannel(route.query.ch)` 读取渠道参数。

---

## 二维码编码器（qr.ts）

`frontend/src/qr.ts` 实现 Byte 模式 UTF-8、纠错等级 M、Version 1–12 的二维码编码，无 DOM 与第三方依赖：

- `MAX_QR_BYTES = 287`：Version 12 Byte 模式上限；超出时 `encodeQr` 抛出“二维码内容超出支持上限”错误。
- 内部包含 GF(256) 查表（本原多项式 `0x11d`）、Reed–Solomon 生成多项式与纠错计算、Version 1–12 分块规格表 `VERSION_SPECS`、掩模 0–7 评分（`penaltyScore` 实现 ISO/IEC 18004 7.8.3.1 四项惩罚规则）。
- 导出函数：
  - `formatInfoBits(mask)`：纠错等级 M 的 15 位 BCH 格式信息。
  - `versionInfoBits(version)`：Version 7–12 的 18 位 BCH 版本信息。
  - `encodeQr(text)`：返回 `QrMatrix { version, size, mask, modules }`，`modules[row][col]` 为 `true` 表示深色模块；自动选择最小可容纳版本并选取罚分最低掩模。
  - `qrPathData(qr, margin = 4)`：将每行连续深色模块合并为水平游程，输出单条 SVG path `d`。
  - `renderQrSvg(qrOrText, options)`：生成 `viewBox` 为 `size + margin * 2`、带 `shape-rendering="crispEdges"`、单 `<path>` 的 SVG 字符串；支持 `margin`、`darkColor`（默认 `#181715`）、`lightColor`（默认 `#fdfcfa`，传 `none` 省略背景矩形）与转义后的可选 `<title>`。

---

## 二维码与海报弹窗（QrShareModal.vue）

`frontend/src/components/QrShareModal.vue` 基于原生 `<dialog>` 封装的 `Modal`（`wide`）实现。

### Props 与状态

- Props：`surveyId`、`title`、`openAt?`、`deadline?`、`hasAccessCode?`、`maxResponses?`、`completeCount?`（当前模板与计算逻辑未引用 `completeCount`）。
- 本地状态：`channelInput`、`includeAccessCode`、`posterAccessCode`、`exporting`；预设渠道 `quickChannels = ['302教室投屏', '一食堂海报', '年级微信群']`。
- `displayTitle` 在标题为空时回退为“无标题问卷”；`cleanChannel` 实时经 `sanitizeChannel` 清洗；`channelInvalid` 在输入非空但清洗结果为空时显示校验提示。
- `targetLink = shareLink(surveyId, cleanChannel)`，输入渠道时实时附带 `?ch=`；输入框 `maxlength="32"`。
- `qrState` 捕获 `encodeQr` 异常并回退为错误文案；预览与导出共用 `QR_MARGIN = 4` 静区。预览按 `QR_PREVIEW_INNER_PX = 182` 计算整数模块边长，`qrSvgPx` 保证像素对齐。

### 海报内容

- 标题下方可显示渠道胶囊 `渠道 · {cleanChannel}`。
- 开启访问口令保护的问卷显示口令提示区域：默认海报附注“需输入课堂 / 访问口令参与填写”；勾选“在海报附注口令”并手填 4–16 位口令后，海报改为显示“访问口令：……”。手填口令仅用于本地海报，不上传或修改服务端设置。
- `posterMetaLines` 依次追加：`开放时间 · …`、`截止时间 · …`、`有效限额 · N 份（满额自动停收）`、上述口令提示；时间由 `dateTime` 格式化。
- 海报底部固定“微信 / 手机浏览器扫码参与”。

### 导出与复制

- “复制渠道链接”：调用 `navigator.clipboard.writeText(targetLink)`，失败时提示手动复制。
- “下载矢量 SVG”：调用 `renderQrSvg(matrix, { margin: 4, darkColor: '#181715', lightColor: '#fdfcfa', title })`，以 `image/svg+xml` 下载；文件名 `wenxu-{surveyId 前 8 位}[-渠道]-qr.svg`，渠道片段清洗为最多 16 个 `[\p{L}\p{N}_-]` 字符。
- “下载高清海报 PNG”：在 `<canvas>` 上以宽度 420、`scale = 3` 绘制，标题用 `wrapCanvasText` 按实测宽度换行（最多 3 行，超长以省略号截断），按标题行数、渠道胶囊、元信息行数动态计算画布高度；绘制宣纸底色与网格、双线边框、朱砂眉题“WENXU · 校园问卷邀约”、宋体标题、渠道胶囊、二维码画框与整数模块边长墨点（保持至少 4 模块静区）、底部元信息（含“口令”的行使用朱砂色）及扫码指引；通过 `canvas.toBlob` 导出并经 `downloadBlob` 保存为 `wenxu-{id 前 8 位}[-渠道]-poster.png`。导出前冻结标题、渠道与元信息，避免异步导出期间输入变化。
- 弹窗关闭通过 `Modal` 的关闭按钮、Esc（`@cancel.prevent`）或点击遮罩完成，底部另有“关闭”按钮。

样式位于 `frontend/src/editor.css:1136-1316`（`.qr-share-layout`、`.qr-poster-card`、`.qr-poster-title` 三行截断、`.qr-code-frame`、`.qr-error-box`、`.qr-preset-chip`、`.qr-modal-footer` 及响应式与 `forced-colors` 规则）。

---

## 报表主页面（ReportsView.vue）

路由 `/surveys/:id/reports` 定义于 `frontend/src/router.ts`，名称 `reports`、标题“答卷与统计”、`meta.auth: true`。

### 数据加载与筛选

- 元数据资源 `metadata` 并行调用 `GET /api/surveys/{id}` 与分页拉取全部版本 `GET /api/surveys/{id}/versions`（`page_size=100`，按 `total` 循环）。
- `selection` 保存已应用的 `version_id`、`from`、`to`、`channel`、`min_duration_seconds`，为统计、交叉分析与逐题接口共用；`appliedOutcome` 仅附加到答卷明细与 CSV 导出。页面注释与提示明确说明答卷状态不改变统计概览漏斗。
- 筛选表单（`报告筛选`）字段：发布版本（列出历史版本并标注当前）、开始时间（含）与结束时间（不含）的北京时间输入（窄屏原生 `datetime-local`，桌面 `TDatePicker`）、分发渠道（全部渠道 / `DIRECT_CHANNEL = '__direct__'` 直接访问 / 已观测具名渠道）、废卷过滤最短耗时（不过滤 / `< 5s` / `< 15s` / `< 30s` / 自定义秒数）、答卷状态（全部 / `complete` / `screen_out`）。
- `apply()` 使用 `toTimestamp` 将本地输入转成 `+08:00` 时间戳；校验结束时间晚于开始时间；自定义阈值校验为 1–86400 的整数秒；提交后将 `page` 重置为 1，仅当筛选值变化时替换 `selection`，并更新 `appliedOutcome`。
- `resetFilters()` 清空时间、渠道、状态与耗时条件，恢复当前版本并立即应用；`clearDurationFilter()` 仅清除耗时预设并应用。
- 元数据加载完成后，`watch(metadata.data)` 将版本重置为 `survey.current_version_id` 并清空其他筛选；切换版本时 `knownChannels` 清空。
- 统计资源 `statistics` 调用 `GET /api/surveys/{id}/statistics?…selection`，仅当 `version_id` 存在时请求。数据返回后写入 `liveStatistics`、`crossTabSnapshot`，并把响应中的 `channels` 合并进 `knownChannels`，避免筛选单一渠道后下拉框丢失其他选项。
- 答卷明细资源 `responses` 调用 `GET /api/surveys/{id}/responses`，携带 `selection`、`outcome`、`page`、`page_size=20`。
- `refresh()` 同时刷新统计、明细与交叉分析面板（通过 `crossTabPanel.value?.refresh()`）。

### 顶栏操作与状态

- “课堂投屏”：在 `presentationStats` 存在时打开 `PresentationOverlay`；注意页面标题、`print-masthead` 与 `PresentationOverlay` 均直接读取 `metadata.data.value.survey.draft.title`（与 `QrShareModal` 经 `fetchPublishedTitle` 获取已发布标题不同）。
- “打印 / 导出 PDF”：`printReport()` 先记录 `printedAt`（当前北京时间 `dateTime`），`nextTick` 后调用 `window.print()`。
- “刷新数据”：触发 `refresh()`。
- “查看问卷”：跳转 `/surveys/{id}/edit`。
- “导出 CSV”：下载 `GET /api/surveys/{id}/export.csv`，携带 `selection` 与 `appliedOutcome`，文件名 `survey-{id}-{version_id}.csv`；按钮文案按所选版本显示“导出 V{n} CSV”。
- 未发布问卷（无 `current_version_id`）展示空状态并引导返回编辑页。

### 打印刊头

`header.print-masthead` 在 `presentationStats` 与 `metadata.data` 就绪时渲染（屏幕态隐藏、印刷态显示），内容包含：

- 品牌标识与“WENXU · 学术级统计分析报告”；
- 版本号与题目数量；
- 问卷标题（空时回退“未命名问卷统计报告”）；
- 统计时间范围 `printPeriodLabel`（全时段 / 起始 / 截至 / 区间，标注北京时间）；
- 样本口径：总收卷、有效完成及完成率、甄别及甄别率；
- 渠道与废卷过滤说明（当前渠道或“全部渠道”；是否启用最短耗时过滤及 `excluded_fast_count` 剔除份数）；
- 报告生成时间 `printTimestamp`（`printedAt` 或当前时间，标注北京时间）。

### 三个页签

1. **统计概览**：顶部漏斗指标卡（总收卷、有效完成与完成率、甄别结束与甄别率、平均填答耗时含 `duration_summary` 的有记录份数/均值/中位/极值区间、当前版本与题数）；说明“总收卷 = 有效完成 + 甄别结束；下方逐题分布、均值与文本回答仅统计有效完成答卷”。
   - 回收趋势：按北京时间自然日展示 `DailyCount` 堆叠柱（有效完成 `is-complete` 与甄别结束 `is-screen-out` 两段，高度按 `maximum` 计算且最小 2px），柱顶显示当日总数，`title`/`aria-label` 为 `trendTitle`；无数据时提供“重置筛选”。
   - 分发渠道统计：列出 `channels`，每行展示渠道标签（空渠道显示“直接访问”并加 `is-direct`）、总计/有效/甄别与占总收卷比例、完成与甄别双色条形；点击行调用 `selectChannel` 切换筛选并应用，当前筛选渠道高亮并支持“查看全部渠道”。
   - 废卷提示：当启用最短耗时过滤且 `excluded_fast_count > 0` 时显示琥珀色提示与“取消耗时过滤”。
   - 逐题卡片：对 `questions` 逐个渲染 `QuestionStats`，传入 `surveyId`、`selection`，监听 `@receipt` 打开答卷详情。

2. **交叉分析**：仅当 `crossTabContext`（同版本统计快照，包含 `version_id` 与 `questions`）存在时渲染 `CrossTabPanel`，传入 `surveyId`、`selection`、`questions`；同版本刷新或筛选时保留已选行列题面，避免面板卸载丢失状态。该页签同时展示统计资源错误并在无快照时显示加载态。

3. **答卷明细**：展示当前版本号、回执总数、状态/渠道/耗时筛选说明；表格列为回执编号、状态徽标（有效完成 / 甄别结束）、分发渠道、填答耗时（`formatDuration`，空值“未记录”）、提交时间（北京时间）、操作“查看答卷”；使用 `Pagination` 分页。
   - 点击“查看答卷”调用 `openReceipt(receipt)` 请求 `GET /api/surveys/{id}/responses/{receipt}`，在 `Modal`（`wide`）中显示版本、提交时间、状态说明、标题、回执号、渠道、耗时，以及每题的三态结果（`skipped` 显示“规则跳过”、`unanswered` 显示“适用未答”，其余经 `answerText` 格式化）。
   - 空结果区提供“重置筛选”。

### 静默轮询与投屏挂载

- `silentRefreshStatistics()` 使用 `silentRefreshing` 防重入与 `silentRequestSeq` 丢弃过期响应，直接请求统计接口并写入 `statistics.data.value` 与 `liveStatistics`（赋值 `statistics.data.value` 会同步触发 `watch(statistics.data)` 更新 `crossTabSnapshot` 与 `knownChannels`）；失败时静默保留上次数据。
- `presentationStats = statistics.data.value ?? liveStatistics`：当资源刷新期间数据暂空时仍保留最近快照，使投屏舞台不闪烁、不卸载；打印刊头同样依赖该值。
- `PresentationOverlay` 于 `presenting && presentationStats && metadata.data` 时挂载，接收问卷标题、`statistics`、`refreshing`、开放/截止时间、限额、口令标记与 `selection`，监听 `close` 与 `refresh`。

---

## 逐题统计卡片（QuestionStats.vue）

`frontend/src/components/QuestionStats.vue` 接收 `question`、`index`、`surveyId`、`selection`，向外发出 `receipt` 事件。卡片头部显示题号、标题与 `answered_count` 份有效回答，并说明 `applicable_count`、`unanswered_count`、`skipped_count` 三态口径。

按题型渲染：

- `single_choice` / `multiple_choice`：各选项 `label`、`count`、`proportion` 百分比与条形宽度（`width()` 截断到 0–100%）；若有 `proportion_note` 则展示。
- `rating`：平均评分与评分范围，按分值列出 `distribution` 频次条（宽度以最大值归一）。
- `number`：平均值、最小值、最大值。
- `matrix_single`：
  - 概览：整题总均分（`overall_mean`，空值“暂无数据”）、量表分值区间（`columns.score` 最小–最大）、子问题维度数。
  - 各维度均分对比：支持“原序 / 按均分降序”切换（`matrixSort`；降序排序时无均值排后、同分保持原序）；显示排序序号、均分、`answered_count`，多行均值存在差异时最高分行加“均分最高”徽标与 `is-top` 条形样式；`matrixMeanWidth` 处理含负分量表与正分量表两种宽度尺度。
  - 选项分布热力明细表：列头列出各评分列及分值，行为各子维度，单元格显示占比与份数并标注热力等级（`matrixHeatLevel`：0 为无数据，其余按占比 ≤0.15/0.35/0.55/0.75/以上分为 1–5 级）；末两列为均分与有效答卷数；`title` 提供详情提示。
- `text` / `textarea`：不随统计响应返回原文，组件按题分页调用 `GET /api/surveys/{id}/questions/{question_id}/responses`（携带 `selection`、`page`、`page_size=20`），展示提交时间、纯文本回答与“查看答卷”按钮；`selection` 变化时重置回第 1 页；底部提供 `Pagination`。

---

## 交叉分析面板（CrossTabPanel.vue）

`frontend/src/components/CrossTabPanel.vue` 接收 `surveyId`、`selection`、`questions`，暴露 `refresh()`。

### 题面资格与选型

- 行题候选（`rowCandidates`）：单选、多选、含子行的矩阵量表题，以及 `max - min <= 20` 的评分题。
- 列题候选（`colCandidates`）：上述题型再加数字题。
- 同一题可作为行列两端的条件是矩阵量表题且子维度不少于 2（`canSelfCross`）；行列两端均为同一矩阵题的同一子维度时 `sameDimension` 为真，禁止查询。
- 自动同步选择：`watch(props.questions)` 在候选题面变化时修正行列题并调用 `syncSubRows()`；矩阵题展示“矩阵行题子维度 / 矩阵列题子维度”下拉框，禁用与对端相同的子维度；同一矩阵题下自动为另一端选择不同子维度。
- `canSwap` 在行列题都在对端候选集合中时允许“互换行列”，`swapQuestions()` 同时交换题 ID 与子维度 ID。
- 无可用组合时显示空状态，说明支持题型与组合要求。

### 请求与导出

- 当 `canQuery` 成立时调用 `GET /api/surveys/{id}/cross-tab`，参数包含 `selection` 的 `version_id`、`from`、`to`、`channel`、`min_duration_seconds`，以及 `row_question_id`、`col_question_id`、`row_sub_id`、`col_sub_id`。
- “导出交叉表 CSV”：下载 `GET /api/surveys/{id}/cross-tab.csv`（同上参数），文件名 `crosstab-{surveyId}-{version_id}.csv`；导出前要求 `canQuery`、已有 `data`、非加载中且非导出中；错误通过 `ErrorNotice` 展示。

### 展示区块

- **三态样本漏斗**：页面展示 `sample_summary` 中的 `complete_count`、`excluded_skipped_count`、`unanswered_either_count`、`joint_answered_count` 四项指标卡（接口另返回的 `both_applicable_count` 在界面漏斗中隐含）；漏斗条按完成数为基数计算三段宽度；底部给出恒等核验公式说明，并表明规则跳过样本严格剔除。
- **列联热力交叉矩阵**：仅 `data.columns.length > 0` 时展示。表头列出列标签与“行有效样本”列；表格行首为行标签，单元格主副文案随口径切换：
  - 口径按钮组 `metricMode`：`row` 行占比、`col` 列占比、`total` 总占比、`count` 频次（主文案为频次时副文案显示行占比，其余口径副文案显示份数）。
  - 热力等级 `cellHeatLevel` 按当前口径比例（频次模式按 `count / maxCellCount`）分 0–5 级，映射为 `is-heat-N` 类名；`cellTooltip` 汇总频次、行/列/总占比及期望频次。
  - 表尾“列合计”展示 `column_totals` 的计数与占比以及 `joint_answered_count`。
  - 若任一方为多选题则显示占比之和可能超过 100% 的提示；共同有效作答为 0 时展示零样本提示。
- **分组均值对比**：当任一行存在 `numeric_summary` 时展示，按行列出均值、`n`、样本标准差 `std_dev`、中位数与极值区间；条形宽度由 `meanScale` 计算，含负值区间时使用跨度归一，否则以列题评分上限（评分题 `max` 或矩阵最高分）与行均值最大值中较大者为上限；多行均值有差异时最高行显示“均值最高”徽标。连续数值因变量（无 `columns`）以“连续数值因变量”徽标标识。
- **Pearson 卡方独立性检验与效应量解读**：
  - 有 `chi_square` 时展示 χ²、`degrees_of_freedom`、p 值（小于 0.0001 显示 `< 0.0001`，否则四位小数）、Cramér's V 及关联强度标签（`cramersLabel`：<0.1 极弱关联、<0.3 弱关联、<0.5 中等关联、其余强关联）。
  - 显著性星号规则（`significanceOf`）：p < 0.001 为 `***` 极显著、< 0.01 为 `**` 高度显著、< 0.05 为 `*` 统计显著，否则 `ns` 未达显著水平；右上角显示对应徽标。
  - 生成中文结论句（α = 0.05 水平下是否拒绝独立性原假设及效应量）；当 `chi_square.warning` 存在时显示“Cochran 稀疏表提醒”及最小期望频次、期望频次 < 5 的单元格占比；另展示 `chi_square_note` 与显著性星号说明。
  - 无 `chi_square` 时显示 `chi_square_note` 或默认不适用说明。

---

## 课堂投屏（PresentationOverlay.vue）

`frontend/src/components/PresentationOverlay.vue` 为覆盖视口的全屏对话框（`role="dialog"`、`aria-modal="true"`），接收 `surveyId`、`title`、`statistics`、`refreshing?`、`openAt?`、`deadline?`、`maxResponses?`、`hasAccessCode?` 与 `selection`（版本、时间、渠道、最短耗时过滤），发出 `close` 与 `refresh`。

### 生命周期与轮询

- 挂载时记录 `window.scrollY` 与 `document.body.style.overflow`，锁定页面滚动并聚焦舞台；卸载时停止轮询、递增 `textRequestSeq` 丢弃在途请求、移除键盘监听并恢复滚动条样式与滚动位置。
- 常量 `POLL_INTERVAL_MS = 5000`；`autoRefresh` 默认为开，`syncPolling()` 在开启时每 5 秒发出 `refresh`，关闭或卸载时清除定时器。父页面通过 `silentRefreshStatistics` 拉取最新统计，避免整页请求态闪烁。
- `watch(props.statistics)` 更新 `lastUpdatedAt`（`zh-CN` 24 小时制时间），题目数量收缩时修正 `currentIndex`，若主观文本区处于展开状态且当前题已揭晓则重新加载文本样本。

### 键盘与交互

- 全局 `keydown`：`Escape` 关闭投屏；在输入控件内忽略其余快捷键；`ArrowLeft` / `ArrowRight` 翻题；`Space` 切换当前题揭晓/隐藏；`R` 触发立即刷新（无 Ctrl/Meta/Alt 修饰）。
- 顶部栏：左侧“退出投屏（Esc）”；中间显示版本标签、问卷标题（空时“未命名问卷”）与“第 n / N 题”进度；右侧提供“自动刷新 5s：开/关”切换（带状态圆点）、“刷新（R）”（同步中禁用）与主按钮“揭晓本题分布（Space）/ 隐藏结果防跟风（Space）”（隐藏结果时会同时折叠主观文本区）。
- 底部栏：上一题 / 下一题按钮（边界禁用），中间列出快捷键提示。
- **防跟风遮罩**：`revealedIds` 为已揭晓题目 ID 集合，默认为空；切至新题自动进入遮罩态。遮罩显示等待作答说明与本题已收到的 `answered_count`。

### 左侧栏

- 实时扫码卡片：基于 `shareLink(surveyId, cleanQrChannel)` 生成二维码 SVG（`QR_MARGIN = 4`，失败显示错误文案）；可选投屏渠道标签输入框（`maxlength="32"`，初始值取当前筛选渠道，筛选为 `__direct__` 或空时留空）；启用口令保护时显示锁定提示。
- 实时态势卡片：大字 `complete_count`；副信息显示总收卷、完成率（`formatRate`）与甄别数（仅大于 0 时显示）；当 `maxResponses != null && remainingQuota != null` 时（不额外检查 `> 0`，由数据库约束保证上限 `>= 1`），根据 `complete_count` 计算剩余名额与进度条；展示开放/截止时间与最近同步时间。

### 单题专注舞台

无题目时显示“当前版本暂无可投屏的题目”。有题目时先显示 Q 序号、题型名（`questionNames`）、有效回答份数与题目标题；未揭晓时保持遮罩；揭晓后按题型展示：

- 单选 / 多选：选项占比条与份数，及可选 `proportion_note`。
- 评分：平均评分、评分范围 KPI 卡与各分值频次条。
- 数字：平均值、最小值、最大值 KPI 卡。
- 矩阵量表：整题总均分、量表区间、维度数量；维度按均值降序排列（无均值排后）并显示排名标签、均分、有效份数及按量表区间计算的条形，首位且有均值时加 `is-top` 样式。
- 主观文本（`text` / `textarea`）：默认折叠，显示隐私说明与“展开匿名文本精选（前 10 条）/ 折叠文本回答”按钮；展开时调用 `GET /api/surveys/{id}/questions/{question_id}/responses`（携带 `selection`、`page=1`、`page_size=10`），仅提取 `value` 字段与总数 `total`，不保留 `receipt_id` 或提交时间，以“匿名回答 #n”展示；通过 `textRequestSeq` 丢弃过期响应；切换题目时强制折叠并清空样本与错误。

投屏样式位于 `frontend/src/application.css:2277` 起的 `.present-*` 区块（区块注释位于 2276 行），包含网格背景、顶部栏、双栏布局（1100px 以下缩为 260px 侧栏，820px 以下单栏并隐藏底部快捷键提示）等响应式规则。

---

## 打印与导出排版

打印样式分布在两个样式文件：

- `frontend/src/styles.css:1544-1629`：`1544-1547` 行定义 `@page { size: A4 portrait; margin: 15mm 14mm; }`；`1549-1629` 行 `@media print` 下强制浅色设计令牌（覆盖 `[data-theme='dark']`）、全局 `print-color-adjust: exact`、白底黑字与 11.5pt 正文；隐藏 `.sidebar`、`.desktop-sidebar`、`.mobile-nav-dialog`、`.topbar`、`.public-header`、`.skip-link`、`.toast`、`.toolbar`、`.no-print`，并取消 `.app` 左边距与 `.main-content` 宽度/内边距限制。
- `frontend/src/application.css:2626, 2695-2809`：`.print-masthead`（2626 行）默认 `display: none`，仅打印时显示；`2695-2809` 行 `@media print` 下隐藏报表页标题区 `.reports-screen-heading`、筛选表单 `.report-filter`、`.pagination`、`.present-overlay`、各类操作按钮、`.crosstab-controls`、口径切换组与矩阵排序切换等交互控件；刊头采用双横线、宋体标题与 2 列元信息网格；面板与表格去除阴影并固定边框与白底，`.table-container` 与 `.trend-chart` 取消溢出裁剪；对 `.stat-question`、`.crosstab-section`、`.channel-panel`、`.matrix-mean-section`、`.matrix-heat-section`、`.report-summary` 设置 `break-inside: avoid`，对标题与区块头设置 `break-after: avoid`，`thead` 设为表头重复组，`tr` 避免行内分页。

CSV 下载统一经 `frontend/src/api.ts` 的 `download(path, filename)`：使用带超时清理的 `send` 请求获取响应并转为 `Blob`（读取失败提示网络错误），再由 `downloadBlob` 创建对象 URL、触发 `<a download>` 点击并延迟 1 秒回收 URL。

---

## 依赖的后端接口

| 接口 | 调用方 | 用途 |
| --- | --- | --- |
| `GET /api/surveys/{id}/published-title` | `published-title.ts` → 分享弹窗 | 获取已发布版本标题 |
| `GET /api/surveys/{id}` | `ReportsView` | 问卷详情、当前版本、标题、开放/截止、口令标记、限额 |
| `GET /api/surveys/{id}/versions` | `ReportsView` | 版本下拉历史 |
| `GET /api/surveys/{id}/statistics` | `ReportsView` | 概览统计与逐题统计（含渠道、趋势、耗时摘要、废卷计数） |
| `GET /api/surveys/{id}/questions/{question_id}/responses` | `QuestionStats`、`PresentationOverlay` | 文本回答分页（每页 20 / 投屏每页 10） |
| `GET /api/surveys/{id}/responses` | `ReportsView` | 答卷明细分页（每页 20） |
| `GET /api/surveys/{id}/responses/{receipt}` | `ReportsView` | 单份答卷详情 |
| `GET /api/surveys/{id}/cross-tab` | `CrossTabPanel` | 交叉分析数据与卡方检验结果 |
| `GET /api/surveys/{id}/export.csv` | `ReportsView` | 答卷与统计 CSV 导出 |
| `GET /api/surveys/{id}/cross-tab.csv` | `CrossTabPanel` | 交叉表多段 CSV 导出 |

相关响应类型定义于 `frontend/src/types.ts:189-377`，包括 `ReportSelection`、`ReportFilter`、`ResponseSummary`、`ResponseDetail`、`OptionFrequency`、`MatrixRowStatistics`、`QuestionStatistics`、`TextResponse`、`DailyCount`、`ChannelCount`、`DurationSummary`、`Statistics`、`CrossTabQuery`、`CrossTabSampleSummary`、`CrossTabResponse` 等。

---

## 测试覆盖

| 测试文件 | 覆盖内容 |
| --- | --- |
| `frontend/tests/unit/qr.test.mjs` | BCH 格式/版本信息与 ISO 18004 参考值；定位图案、分隔区、时序线几何不变量；Version 1–12 边界长度选择及通过独立解码器还原 UTF-8、逐块校验 RS 伴随式；超出 `MAX_QR_BYTES` 抛错；`renderQrSvg` 单 `<path>`、`viewBox`、标题转义、自定义颜色与透明背景 |
| `frontend/tests/unit/format.test.mjs:108-151` | `shareLink` 基于 `location.origin` 拼接并转义身份、合法渠道附加 `?ch=`、拒绝空白/换行/孤立代理项/保留直达标记；`sanitizeChannel` 的去空白、数组取首字符串、32 标量上限、控制字符拦截 |
| `frontend/tests/unit/api.test.mjs:360-395` | `download` 在 409 错误响应与响应体读取失败（`376-395`）时正确抛错、不触发下载并清理超时定时器 |

仓库现有测试目录中未见针对 `ReportsView`、`QuestionStats`、`CrossTabPanel`、`PresentationOverlay`、`QrShareModal` 的组件级测试。