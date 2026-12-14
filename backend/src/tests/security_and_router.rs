//! 请求闸门与路由装配：CSRF、固定窗口限流桶、开放文档、fallback 与统一响应头。

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::http::{StatusCode, header};
use uuid::Uuid;

use crate::{
    AppState,
    security::{self, Window, admit_at},
    tests::support::{error_json, raw_request, send_raw_http, test_config, test_state},
};

const 同源: [(&str, &str); 2] = [
    ("origin", "http://localhost:3000"),
    ("x-csrf-protection", "1"),
];

/// 构造最小合法的原始 HTTP 请求；空体不发送 `Content-Length`。
fn 报文(方法: &str, 路径: &str, 体: &str) -> String {
    let mut 报文 = format!("{方法} {路径} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if !体.is_empty() {
        报文.push_str(&format!("Content-Length: {}\r\n", 体.len()));
    }
    报文.push_str("\r\n");
    报文.push_str(体);
    报文
}

/// 带转发头的登录请求，用于验证代理信任下的分桶。
fn 转发请求(转发: &str) -> axum::extract::Request {
    raw_request(
        "POST",
        "/api/auth/login",
        &[
            ("origin", "http://localhost:3000"),
            ("x-csrf-protection", "1"),
            ("x-forwarded-for", 转发),
        ],
    )
}

/// 安全方法免于_csrf_与限流
#[tokio::test]
async fn safe_methods_bypass_csrf_and_rate_limiting() {
    let state = test_state();
    // 连续 9 次安全请求远超认证配额，仍必须全部通过。
    for _ in 0..3 {
        for 方法 in ["GET", "HEAD", "OPTIONS"] {
            assert!(
                security::check(&state, &raw_request(方法, "/api/auth/login", &[])).is_ok(),
                "{方法} 不接受浏览器表单跨站提交，必须免检"
            );
        }
    }
    // 安全方法不占用配额：认证桶仍可完整用满 2 次，第 3 次才限流。
    for _ in 0..2 {
        assert!(
            security::check(&state, &raw_request("POST", "/api/auth/login", &同源)).is_ok(),
            "安全请求之后认证配额必须仍然完整可用"
        );
    }
    let error = security::check(&state, &raw_request("POST", "/api/auth/login", &同源))
        .expect_err("第 3 次必须限流");
    assert_eq!(error_json(error).await.0, StatusCode::TOO_MANY_REQUESTS);
}

/// 写方法必须携带同源来源与防护头
#[tokio::test]
async fn write_methods_require_same_origin_and_protection_header() {
    let state = test_state();
    // 4 种拒绝原因都在 POST 上覆盖，其余写方法只验证同样受保护且能通过。
    for (说明, 头) in [
        ("缺少 Origin", &[("x-csrf-protection", "1")][..]),
        (
            "Origin 不同源",
            &[
                ("origin", "http://localhost:4000"),
                ("x-csrf-protection", "1"),
            ][..],
        ),
        ("缺少防护头", &[("origin", "http://localhost:3000")][..]),
        (
            "防护头不是 1",
            &[
                ("origin", "http://localhost:3000"),
                ("x-csrf-protection", "true"),
            ][..],
        ),
    ] {
        let error = security::check(&state, &raw_request("POST", "/api/surveys", 头))
            .expect_err("非法写请求必须拒绝");
        let (状态, _, body) = error_json(error).await;
        assert_eq!(状态, StatusCode::FORBIDDEN, "POST：{说明}");
        assert_eq!(body["error"]["code"], "csrf_rejected", "POST：{说明}");
    }
    let error = security::check(
        &state,
        &raw_request("POST", "/api/surveys", &[("x-csrf-protection", "1")]),
    )
    .expect_err("缺少 Origin 必须拒绝");
    let (_, _, body) = error_json(error).await;
    assert_eq!(
        body["error"]["message"],
        "写请求必须来自配置的同源站点并携带 X-CSRF-Protection: 1"
    );

    for 方法 in ["PUT", "PATCH", "DELETE"] {
        assert!(
            security::check(&state, &raw_request(方法, "/api/surveys", &同源)).is_ok(),
            "{方法} 同源请求必须通过"
        );
        let error = security::check(
            &state,
            &raw_request(方法, "/api/surveys", &[("origin", "http://localhost:3000")]),
        )
        .expect_err("缺少防护头的写请求必须拒绝");
        assert_eq!(
            error_json(error).await.0,
            StatusCode::FORBIDDEN,
            "{方法} 必须同样受 CSRF 保护"
        );
    }
}

/// csrf_失败不占用限流配额
#[tokio::test]
async fn csrf_failure_does_not_consume_rate_limit_quota() {
    let state = test_state();
    let error = security::check(&state, &raw_request("POST", "/api/auth/login", &[]))
        .expect_err("缺少来源头的写请求必须被 CSRF 拒绝");
    let (状态, _, body) = error_json(error).await;
    assert_eq!(状态, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "csrf_rejected");

    // 被拒绝的请求不占配额：完整 2 次仍然通过，第 3 次才限流。
    for _ in 0..2 {
        assert!(
            security::check(&state, &raw_request("POST", "/api/auth/login", &同源)).is_ok(),
            "上限内的同源请求必须通过"
        );
    }
    let error = security::check(&state, &raw_request("POST", "/api/auth/login", &同源))
        .expect_err("第 3 次必须限流");
    let (状态, _, body) = error_json(error).await;
    assert_eq!(状态, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "rate_limited");
    assert_eq!(body["error"]["message"], "请求过于频繁，请稍后重试");
}

/// 认证与提交使用互不干扰的限流桶
#[tokio::test]
async fn auth_and_submission_use_independent_rate_limit_buckets() {
    let state = test_state();
    let 提交路径 = format!("/api/public/surveys/{}/responses", Uuid::new_v4());
    for _ in 0..2 {
        assert!(security::check(&state, &raw_request("POST", "/api/auth/login", &同源)).is_ok());
    }
    for _ in 0..3 {
        assert!(
            security::check(&state, &raw_request("POST", &提交路径, &同源)).is_ok(),
            "提交桶上限为 3，不受认证桶用尽影响"
        );
    }
    let 认证超限 = security::check(&state, &raw_request("POST", "/api/auth/login", &同源))
        .expect_err("认证桶第 3 次必须限流");
    let 提交超限 = security::check(&state, &raw_request("POST", &提交路径, &同源))
        .expect_err("提交桶第 4 次必须限流");
    for 错误 in [认证超限, 提交超限] {
        assert_eq!(
            error_json(错误).await.0,
            StatusCode::TOO_MANY_REQUESTS,
            "两个桶各自独立计数"
        );
    }
    // 其余认证入口共用同一个桶：桶满后任一入口都必须限流。
    let error = security::check(&state, &raw_request("POST", "/api/auth/register", &同源))
        .expect_err("认证桶满后所有认证入口都必须限流");
    assert_eq!(error_json(error).await.0, StatusCode::TOO_MANY_REQUESTS);
    // 退出登录与改密不消耗认证配额：即使桶已满也不能被锁死，否则用户无法自救。
    for (方法, 路径) in [("POST", "/api/auth/logout"), ("PUT", "/api/auth/password")] {
        assert!(
            security::check(&state, &raw_request(方法, 路径, &同源)).is_ok(),
            "{路径} 不受认证限流影响"
        );
    }
}

/// 信任代理时按转发头分桶
/// 信任代理时按转发头区分客户端；认证桶对每个 IP 独立计数。
#[tokio::test]
async fn trusted_proxy_buckets_by_forwarded_header() {
    let mut config = test_config();
    config.trust_proxy = true;
    let state = AppState {
        config: Arc::new(config),
        ..test_state()
    };

    for _ in 0..2 {
        security::check(&state, &转发请求("203.0.113.7")).expect("同一客户端在配额内必须通过");
    }
    let error =
        security::check(&state, &转发请求("203.0.113.7")).expect_err("同一客户端超出配额必须限流");
    assert_eq!(error_json(error).await.0, StatusCode::TOO_MANY_REQUESTS);
    security::check(&state, &转发请求("203.0.113.8")).expect("不同客户端必须使用各自的分桶");
    security::check(
        &state,
        &raw_request(
            "POST",
            "/api/auth/login",
            &[
                ("origin", "http://localhost:3000"),
                ("x-csrf-protection", "1"),
                ("x-real-ip", "198.51.100.7"),
            ],
        ),
    )
    .expect("缺少 X-Forwarded-For 时回退到 X-Real-IP");
    // 最右侧的有效转发地址生效：左侧是客户端可追加伪造的内容，右侧才是可信代理写入的地址。
    security::check(&state, &转发请求("203.0.113.7, 203.0.113.9"))
        .expect("最右侧有效转发地址决定分桶");
    security::check(&state, &转发请求("198.51.100.1, 203.0.113.9"))
        .expect("同一最右侧转发地址共享分桶");
    let error = security::check(&state, &转发请求("203.0.113.1, 203.0.113.9"))
        .expect_err("同一最右侧转发地址的第三次请求必须限流");
    assert_eq!(error_json(error).await.0, StatusCode::TOO_MANY_REQUESTS);

    // 追加式代理写的是最后一条同名头；客户端自带的同名头不能参与分桶。
    let 多行头 = |最后一条: &str| {
        raw_request(
            "POST",
            "/api/auth/login",
            &[
                ("origin", "http://localhost:3000"),
                ("x-csrf-protection", "1"),
                ("x-forwarded-for", "203.0.113.210"),
                ("x-forwarded-for", 最后一条),
            ],
        )
    };
    security::check(&state, &多行头("203.0.113.220")).expect("按最后一条转发头分桶");
    security::check(&state, &多行头("203.0.113.220")).expect("同一最后一条转发头共享分桶");
    let error =
        security::check(&state, &多行头("203.0.113.220")).expect_err("第一条同名头不能改变分桶");
    assert_eq!(error_json(error).await.0, StatusCode::TOO_MANY_REQUESTS);

    // 最右项不可解析时不得向左回退到客户端可伪造的地址，而是落到对端哨兵桶。
    for 左侧 in ["203.0.113.230", "203.0.113.231"] {
        security::check(&state, &转发请求(&format!("{左侧}, not-an-ip")))
            .expect("最右项非法时按对端地址分桶");
    }
    let error = security::check(&state, &转发请求("203.0.113.232, not-an-ip"))
        .expect_err("最右项非法时不得回退到左侧地址");
    assert_eq!(error_json(error).await.0, StatusCode::TOO_MANY_REQUESTS);
}

/// 未信任代理时忽略转发头
/// 未信任代理时忽略转发头，所有请求落在一个哨兵桶，客户端无法伪造 IP 绕过。
#[tokio::test]
async fn untrusted_proxy_ignores_forwarded_header() {
    let state = test_state();
    security::check(&state, &转发请求("203.0.113.1")).expect("第一次请求在配额内");
    security::check(&state, &转发请求("203.0.113.2")).expect("伪造不同 IP 不产生新桶");
    let error = security::check(&state, &转发请求("203.0.113.3"))
        .expect_err("共用哨兵桶的第 3 次请求必须限流");
    assert_eq!(error_json(error).await.0, StatusCode::TOO_MANY_REQUESTS);
}

/// 提交桶按问卷独立计数
#[tokio::test]
async fn submission_buckets_count_independently_per_survey() {
    let state = test_state();
    let 路径 = |id: Uuid| format!("/api/public/surveys/{id}/responses");
    let 第一份 = 路径(Uuid::new_v4());
    let 第二份 = 路径(Uuid::new_v4());
    for _ in 0..3 {
        security::check(&state, &raw_request("POST", &第一份, &同源)).expect("第一份问卷配额内");
    }
    for _ in 0..3 {
        security::check(&state, &raw_request("POST", &第二份, &同源))
            .expect("第二份问卷拥有独立配额");
    }
    assert_eq!(
        error_json(
            security::check(&state, &raw_request("POST", &第一份, &同源))
                .expect_err("第一份问卷超出配额")
        )
        .await
        .0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// 普通写路径不进入任何限流桶
#[test]
fn plain_write_paths_enter_no_rate_limit_bucket() {
    let state = test_state();
    // 4 轮已超过提交桶上限 3：普通写路径若被计数，这里必然出现 429。
    for _ in 0..4 {
        assert!(security::check(&state, &raw_request("POST", "/api/surveys", &同源)).is_ok());
        assert!(
            security::check(
                &state,
                &raw_request("PUT", "/api/surveys/anything/draft", &同源)
            )
            .is_ok()
        );
    }
}

/// 限流窗口满六十秒后重置
#[tokio::test]
async fn rate_limit_window_resets_after_sixty_seconds() {
    let 基准 = Instant::now();
    let window = Mutex::new(Window {
        started: 基准,
        count: 1,
    });
    let 未到重置 =
        admit_at(&window, 1, 基准 + Duration::from_secs(59)).expect_err("未满 60 秒必须继续限流");
    let (状态, _, body) = error_json(未到重置).await;
    assert_eq!(状态, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "rate_limited");

    admit_at(&window, 1, 基准 + Duration::from_secs(60)).expect("满 60 秒必须重置并放行本次请求");
    let 再次超限 = admit_at(&window, 1, 基准 + Duration::from_secs(61))
        .expect_err("新窗口内的第 2 次必须限流");
    assert_eq!(error_json(再次超限).await.0, StatusCode::TOO_MANY_REQUESTS);
}

/// 活跃桶达到上限时淘汰最早窗口
#[tokio::test]
async fn evicts_oldest_window_when_active_buckets_hit_limit() {
    let 基准 = Instant::now();
    let buckets = Mutex::new(std::collections::HashMap::new());
    // 三个键都在同一窗口内活跃，`retain` 一条也删不掉；started 递增表示最旧的是 0。
    for (偏移, key) in [0_u32, 1, 2].into_iter().enumerate() {
        security::admit_bucket(&buckets, 3, key, 1, 基准 + Duration::from_secs(偏移 as u64))
            .expect("常规请求必须放行");
    }
    assert_eq!(buckets.lock().expect("加锁成功").len(), 3);
    security::admit_bucket(&buckets, 3, 99, 1, 基准 + Duration::from_secs(3))
        .expect("淘汰最早窗口后仍必须放行本次请求");
    // 已存在的键即使桶已满也按自己的窗口计数，新键涌入不能把它重置。
    let 超限 = security::admit_bucket(&buckets, 3, 2, 1, 基准 + Duration::from_secs(4))
        .expect_err("超过上限的旧键必须继续被拒绝");
    assert_eq!(error_json(超限).await.0, StatusCode::TOO_MANY_REQUESTS);
    let 剩余 = buckets.lock().expect("加锁成功");
    assert_eq!(剩余.len(), 3, "容量必须保持不变");
    assert!(!剩余.contains_key(&0), "最旧的窗口必须被淘汰");
    assert!(剩余.contains_key(&99), "新键必须插入");
}

/// 互斥锁中毒后限流仍可恢复
#[tokio::test]
async fn rate_limiting_recovers_after_mutex_poisoning() {
    let state = test_state();
    let 中毒 = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = state.limits.auth.lock().expect("首次加锁成功");
        panic!("模拟持锁线程崩溃");
    }));
    assert!(中毒.is_err(), "测试必须真的制造中毒状态");
    assert!(state.limits.auth.is_poisoned());

    for _ in 0..2 {
        assert!(
            security::check(&state, &raw_request("POST", "/api/auth/login", &同源)).is_ok(),
            "中毒后必须继续用仍完整的计数工作"
        );
    }
    let error = security::check(&state, &raw_request("POST", "/api/auth/login", &同源))
        .expect_err("恢复后的计数仍然是同一个窗口");
    let (状态, _, body) = error_json(error).await;
    assert_eq!(状态, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "rate_limited");
}

fn 路由() -> axum::Router {
    crate::router(test_state())
}

/// 开放文档包含完整路由表与_cookie_认证方案
#[tokio::test]
async fn openapi_document_contains_full_route_table_and_cookie_auth_scheme() {
    let (状态, _, 文档) = send_raw_http(路由(), &报文("GET", "/api/openapi.json", "")).await;
    assert_eq!(状态, StatusCode::OK);
    assert_eq!(文档["info"]["title"], "问卷调查系统 API");
    let paths = 文档["paths"].as_object().expect("文档必须包含路径表");
    for 路径 in [
        "/health",
        "/api/auth/register",
        "/api/auth/login",
        "/api/auth/logout",
        "/api/auth/me",
        "/api/auth/password",
        "/api/surveys",
        "/api/surveys/counts",
        "/api/surveys/{id}",
        "/api/surveys/{id}/published-title",
        "/api/surveys/{id}/draft",
        "/api/surveys/{id}/preview",
        "/api/surveys/{id}/copy",
        "/api/surveys/{id}/publish",
        "/api/surveys/{id}/collection",
        "/api/surveys/{id}/close",
        "/api/surveys/{id}/resume",
        "/api/surveys/{id}/archive",
        "/api/surveys/{id}/versions",
        "/api/public/surveys/{id}",
        "/api/public/surveys/{id}/meta",
        "/api/public/surveys/{id}/responses",
        "/api/surveys/{id}/responses",
        "/api/surveys/{id}/responses/{receipt_id}",
        "/api/surveys/{id}/questions/{question_id}/responses",
        "/api/surveys/{id}/statistics",
        "/api/surveys/{id}/export.csv",
        "/api/admin/users",
        "/api/admin/users/{id}",
        "/api/admin/surveys",
        "/api/admin/surveys/{id}",
        "/api/admin/audits",
    ] {
        assert!(paths.contains_key(路径), "开放文档缺少路由：{路径}");
    }
    // 抽样确认路径下声明的 HTTP 方法，防止文档与路由装配漂移。
    for (路径, 方法) in [
        ("/api/auth/login", "post"),
        ("/api/auth/register", "post"),
        ("/api/surveys", "get"),
        ("/api/surveys", "post"),
        ("/api/surveys/{id}", "get"),
        ("/api/surveys/{id}", "delete"),
        ("/api/surveys/{id}/collection", "patch"),
        ("/api/surveys/{id}/export.csv", "get"),
        ("/api/admin/users/{id}", "patch"),
        ("/health", "get"),
    ] {
        let 项 = paths
            .get(路径)
            .unwrap_or_else(|| panic!("开放文档缺少路由：{路径}"));
        assert!(项.get(方法).is_some(), "{路径} 必须声明 {方法} 操作");
    }
    let 方案 = &文档["components"]["securitySchemes"]["cookieAuth"];
    assert_eq!(方案["name"], "session", "认证方案必须指向 session Cookie");
    assert_eq!(方案["in"], "cookie");
}

/// 未知路径返回四百零四_not_found
#[tokio::test]
async fn unknown_path_returns_404_not_found() {
    let (状态, _, body) = send_raw_http(路由(), &报文("GET", "/api/does-not-exist", "")).await;
    assert_eq!(状态, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
}

/// 已知路径的错误方法返回四百零五
#[tokio::test]
async fn wrong_method_on_known_path_returns_405() {
    let (状态, _, body) = send_raw_http(路由(), &报文("GET", "/api/auth/login", "")).await;
    assert_eq!(状态, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(body["error"]["code"], "method_not_allowed");
    assert_eq!(body["error"]["message"], "不支持此请求方法");
}

/// 数据库未连接时健康检查返回五百零三
#[tokio::test]
async fn health_check_returns_503_when_database_disconnected() {
    let (状态, _, body) = send_raw_http(路由(), &报文("GET", "/health", "")).await;
    assert_eq!(状态, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "not_ready");
    assert_eq!(body["error"]["message"], "数据库尚未就绪");
}

/// 所有响应都带统一安全响应头且不开放_cors
#[tokio::test]
async fn all_responses_carry_uniform_security_headers_and_no_cors() {
    let 匿名登录 = 报文("POST", "/api/auth/login", "{}");
    for (说明, 请求) in [
        ("开放文档", 报文("GET", "/api/openapi.json", "")),
        ("跨站写请求", 匿名登录),
        ("未知路径", 报文("GET", "/api/nope", "")),
        ("方法不匹配", 报文("GET", "/api/auth/login", "")),
        ("健康检查", 报文("GET", "/health", "")),
    ] {
        let (_, 头, _) = send_raw_http(路由(), &请求).await;
        assert_eq!(头[header::CACHE_CONTROL], "no-store", "{说明}必须禁止缓存");
        assert_eq!(
            头["x-content-type-options"], "nosniff",
            "{说明}必须禁止类型嗅探"
        );
        assert!(
            !头.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN),
            "{说明}不能开放 CORS"
        );
    }
}

/// 访问口令限流桶按客户端与问卷独立计数且固定每分钟二十次、第二十一次拒绝
#[tokio::test]
async fn access_code_rate_limit_enforces_twenty_per_minute_per_client_and_survey() {
    assert_eq!(security::ACCESS_CODE_ATTEMPTS_PER_MINUTE, 20);
    let limits = security::Limits::new();
    let 问卷甲 = Uuid::new_v4();
    let 问卷乙 = Uuid::new_v4();
    let 客户端甲 = Some("203.0.113.10".parse().expect("合法 IP"));
    let 客户端乙 = Some("203.0.113.11".parse().expect("合法 IP"));
    let 基准 = Instant::now();

    for 次数 in 0..20 {
        security::admit_access_code_at(&limits, 客户端甲, 问卷甲, 基准)
            .unwrap_or_else(|_| panic!("第 {} 次口令尝试应在配额内", 次数 + 1));
    }
    let 超限 = security::admit_access_code_at(&limits, 客户端甲, 问卷甲, 基准)
        .expect_err("第 21 次口令尝试必须限流");
    let (状态, _, body) = error_json(超限).await;
    assert_eq!(状态, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "rate_limited");

    security::admit_access_code_at(&limits, 客户端甲, 问卷乙, 基准)
        .expect("不同问卷拥有独立口令限流桶");
    security::admit_access_code_at(&limits, 客户端乙, 问卷甲, 基准)
        .expect("不同客户端拥有独立口令限流桶");

    security::admit_access_code_at(&limits, 客户端甲, 问卷甲, 基准 + Duration::from_secs(60))
        .expect("满 60 秒后口令限流窗口必须重置");
}

/// 访问口令哈希按问卷编号加域并常量时间核验
#[test]
fn access_code_hash_is_survey_scoped_and_verified() {
    let 问卷甲 = Uuid::now_v7();
    let 问卷乙 = Uuid::now_v7();
    let 摘要甲 = security::hash_access_code(问卷甲, "CS2401");
    let 摘要乙 = security::hash_access_code(问卷乙, "CS2401");
    assert_eq!(摘要甲.len(), 64, "SHA-256 十六进制摘要长度必须为 64");
    assert_ne!(摘要甲, 摘要乙, "不同问卷的相同口令不能产生相同摘要");
    assert!(security::verify_access_code(问卷甲, "CS2401", &摘要甲));
    assert!(!security::verify_access_code(问卷甲, "cs2401", &摘要甲));
    assert!(!security::verify_access_code(问卷乙, "CS2401", &摘要甲));
    assert!(!security::verify_access_code(问卷甲, "WRONG1", &摘要甲));
}
