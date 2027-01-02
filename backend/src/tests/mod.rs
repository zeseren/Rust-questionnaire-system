//! 后端单元测试，按生产模块的职责边界拆分。
//!
//! | 模块 | 覆盖的边界 |
//! | --- | --- |
//! | `config` | 环境变量解析、默认值与启动期安全检查 |
//! | `error_and_http` | 错误码、响应头与提取器拒绝 |
//! | `security_and_router` | CSRF、固定窗口限流、路由与统一响应头 |
//! | `auth_and_admin` | 账号凭据、Cookie 解析与管理员治理校验 |
//! | `surveys_and_submissions` | 状态机、回收资格与公开提交契约 |
//! | `reports` | 时间范围、持久化三态、统计聚合、耗时过滤与 CSV |
//! | `stats_math` | 双题交叉列联表、三态剔除、分组数值与 Pearson 卡方精度 |
//! | `pg_integration` | `TEST_DATABASE_URL` 门控的 PostgreSQL 隔离 schema 契约与 HTTP 提交并发 |
//!
//! 除 `pg_integration` 在设置 `TEST_DATABASE_URL` 时连接真实 PostgreSQL 并为每个用例
//! 创建独立 UUID schema 外，其余用例纯内存运行，不需要 PostgreSQL；需要协议层行为时用
//! `support::send_raw_http` 走真实的 TCP 与 `axum::serve`。

mod auth_and_admin;
mod config;
mod error_and_http;
mod pg_integration;
mod reports;
mod security_and_router;
mod stats_math;
pub(super) mod support;
mod surveys_and_submissions;
