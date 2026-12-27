//! 原生冒烟测试：不走 wasm 目标，直接调用与 `#[wasm_bindgen]` 导出完全相同的纯函数体。
//!
//! 本文件只守 JSON 字符串信封边界：成功值与错误值互斥、每个字符串入参的解码失败
//! 都落到 `invalid_syntax` 边界错误，以及领域错误字段（含行列）原样穿透。
//! 夹具的语义细节由 `logic-core` 的集成测试负责，这里不再重复断言。

use serde_json::{Value, json};

#[path = "../../logic-core/tests/support/mod.rs"]
mod support;

fn diamond() -> Value {
    support::flows()["documents"]["diamond"].clone()
}

fn expected_text() -> String {
    support::texts()["format_cases"][0]["expected"]
        .as_str()
        .unwrap()
        .to_string()
}

fn parse_envelope(output: &str) -> Value {
    serde_json::from_str(output).expect("信封必须是合法 JSON")
}

/// 成功信封只含 `ok`，且不得携带 `error` 键。
fn ok_envelope(output: &str) -> Value {
    let envelope = parse_envelope(output);
    assert!(
        envelope.get("error").is_none(),
        "成功信封不得包含 error：{envelope}"
    );
    let fields = envelope.as_object().expect("信封必须是对象");
    assert_eq!(fields.len(), 1, "成功信封只允许一个键：{envelope}");
    envelope["ok"].clone()
}

/// 边界解码失败信封：固定分类、根路径、无题目身份，且消息点名入参。
fn boundary_envelope(output: &str, parameter: &str) -> Value {
    let envelope = parse_envelope(output);
    assert!(
        envelope.get("ok").is_none(),
        "失败信封不得携带 ok：{envelope}"
    );
    let error = &envelope["error"];
    assert_eq!(error["code"], "invalid_syntax", "{envelope}");
    assert_eq!(error["path"], "$", "{envelope}");
    assert!(error["question_id"].is_null(), "{envelope}");
    let message = error["message"].as_str().expect("边界消息必须是字符串");
    assert!(
        message.contains(parameter),
        "边界消息必须点名参数 {parameter}：{message}"
    );
    envelope
}

/// 领域错误信封：只校验信封形状，字段由各测试按领域契约断言。
fn domain_envelope(output: &str) -> Value {
    let envelope = parse_envelope(output);
    assert!(
        envelope.get("ok").is_none(),
        "领域失败信封不得携带 ok：{envelope}"
    );
    envelope["error"].clone()
}

/// 四个导出函数成功时只返回_ok_信封
#[test]
fn four_exported_functions_return_only_ok_envelope_on_success() {
    let expected = expected_text();
    let diamond = diamond();
    let questions = diamond["questions"].to_string();
    let logic = diamond["logic"].to_string();

    // 1. 文本解析：成功值是规则包对象。
    let parsed = ok_envelope(&logic_wasm::parse_logic_text(&expected, &questions));
    assert!(parsed.is_object(), "{parsed}");

    // 2. 文本格式化：成功值是 DSL 字符串。
    let formatted = ok_envelope(&logic_wasm::format_logic_text(&logic, &questions));
    assert!(
        formatted.is_string(),
        "格式化成功值必须是字符串：{formatted}"
    );

    // 3. 文档规则预检：成功值是编译结果对象，携带变量拓扑顺序。
    let compiled = ok_envelope(&logic_wasm::compile_document_logic(&logic, &questions));
    assert!(compiled["variable_order"].is_array(), "{compiled}");

    // 4. 文本巡检：成功值携带绑定列表与可选诊断字段。
    let inspected = ok_envelope(&logic_wasm::inspect_logic_text(&expected, &questions));
    assert!(inspected["bindings"].is_array(), "{inspected}");
    assert!(inspected.get("error").is_some(), "{inspected}");
    assert!(inspected.get("error_offset").is_some(), "{inspected}");
}

/// 非法_json_与错误_dto_结构按参数名归类为边界语法错误
#[test]
fn invalid_json_and_wrong_dto_are_boundary_syntax_errors_by_parameter_name() {
    let expected = expected_text();
    let diamond = diamond();
    let questions = diamond["questions"].to_string();
    let logic = diamond["logic"].to_string();
    let syntax = "{ 非法";
    let wrong_questions = "{}";
    let wrong_logic = "[]";

    // 每个 (function, parameter) 组合保留一行；语法错误与结构错误交替覆盖。
    let cases = [
        (
            "questions_json",
            logic_wasm::parse_logic_text(&expected, syntax),
        ),
        (
            "questions_json",
            logic_wasm::inspect_logic_text(&expected, syntax),
        ),
        (
            "questions_json",
            logic_wasm::inspect_logic_text(&expected, wrong_questions),
        ),
        (
            "logic_json",
            logic_wasm::format_logic_text(wrong_logic, &questions),
        ),
        (
            "questions_json",
            logic_wasm::format_logic_text(&logic, syntax),
        ),
        (
            "logic_json",
            logic_wasm::compile_document_logic(wrong_logic, &questions),
        ),
        (
            "questions_json",
            logic_wasm::compile_document_logic(&logic, syntax),
        ),
    ];
    for (parameter, output) in cases {
        boundary_envelope(&output, parameter);
    }
}

/// 领域错误字段原样穿透信封
#[test]
fn domain_error_fields_pass_through_envelope_unchanged() {
    let diamond = diamond();
    let questions_json = diamond["questions"].to_string();
    let question_id = diamond["questions"][0]["id"].as_str().unwrap();

    // 语法错误来自文本解析，额外携带从 1 开始的行列号。
    let error = domain_envelope(&logic_wasm::parse_logic_text("@@", &questions_json));
    assert_eq!(error["code"], "invalid_syntax", "{error}");
    assert_eq!(error["path"], "$", "{error}");
    assert!(error["question_id"].is_null(), "{error}");
    assert!(
        error["line"].as_u64().is_some_and(|line| line >= 1),
        "{error}"
    );
    assert!(
        error["column"].as_u64().is_some_and(|column| column >= 1),
        "{error}"
    );

    // 文档规则错误保留规则路径与相关题目，且不携带行列。
    let logic = json!({
        "dsl_version": 1,
        "semantics_version": 1,
        "variables": [],
        "rules": [{
            "question_id": question_id,
            "visible_if": { "op": "answer", "question_id": "00000000-0000-4000-8000-000000000999" },
        }],
        "flow": null,
    })
    .to_string();
    let error = domain_envelope(&logic_wasm::compile_document_logic(&logic, &questions_json));
    assert_eq!(error["code"], "invalid_reference", "{error}");
    assert_eq!(error["path"], "$.logic.rules[0].visible_if", "{error}");
    assert_eq!(
        error["question_id"], "00000000-0000-4000-8000-000000000999",
        "{error}"
    );
    assert!(error.get("line").is_none(), "领域错误不带行列：{error}");
    assert!(error.get("column").is_none(), "领域错误不带行列：{error}");
}

/// 巡检信封在语法错误后仍返回已扫描绑定
#[test]
fn inspection_envelope_returns_scanned_bindings_after_syntax_error() {
    let diamond = diamond();
    let questions = diamond["questions"].to_string();
    let question_id = diamond["questions"][0]["id"].as_str().unwrap();
    let source =
        format!("dsl 1 semantics 1;\nbind question q = \"{question_id}\";\nlet broken = ;");
    let inspection = ok_envelope(&logic_wasm::inspect_logic_text(&source, &questions));
    let bindings = inspection["bindings"].as_array().expect("必须返回数组");
    assert_eq!(bindings.len(), 1, "{inspection}");
    assert_eq!(bindings[0]["category"], "question");
    assert_eq!(bindings[0]["alias"], "q");
    assert_eq!(bindings[0]["id"], question_id);
    assert_eq!(
        inspection["error"]["code"], "invalid_syntax",
        "{inspection}"
    );
    assert!(
        inspection["error_offset"].as_u64().is_some(),
        "错误必须带字节偏移：{inspection}"
    );
    assert!(inspection["line"].as_u64().is_some_and(|line| line >= 1));
    assert!(
        inspection["column"]
            .as_u64()
            .is_some_and(|column| column >= 1)
    );
}

/// 结束节点自定义文案穿透_wasm_解析格式化与超长诊断信封
#[test]
fn end_node_custom_message_passes_through_wasm_parse_format_and_limit_error_envelope() {
    let multi_end = support::flow_document("multi_end");
    let questions = multi_end["questions"].to_string();
    let logic = multi_end["logic"].to_string();

    let formatted = ok_envelope(&logic_wasm::format_logic_text(&logic, &questions));
    let text = formatted.as_str().expect("格式化必须返回字符串");
    assert!(
        text.contains(
            "end n4 = screen_out \"本次调研仅面向本校本科生开放，感谢研究生同学关注。\";"
        ),
        "{text}"
    );

    let reparsed = ok_envelope(&logic_wasm::parse_logic_text(text, &questions));
    assert_eq!(
        reparsed["flow"]["nodes"][2]["message"],
        "感谢参与！请凭回执号前往学生活动中心 201 领取纪念品。"
    );
    assert_eq!(
        reparsed["flow"]["nodes"][3]["message"],
        "本次调研仅面向本校本科生开放，感谢研究生同学关注。"
    );
    assert_eq!(
        reparsed["flow"]["nodes"][4]["message"],
        "本次调研仅面向校内同学开放，感谢您的支持。"
    );

    // 超长 1001 字符结束语经解析信封穿透 limit_exceeded 与精确行列。
    let overlong_text = text.replace(
        "本次调研仅面向本校本科生开放，感谢研究生同学关注。",
        &"超".repeat(1_001),
    );
    let error = domain_envelope(&logic_wasm::parse_logic_text(&overlong_text, &questions));
    assert_eq!(error["code"], "limit_exceeded", "{error}");
    assert_eq!(error["path"], "$.logic.flow.nodes[3].message", "{error}");
    assert!(error["line"].as_u64().is_some_and(|line| line >= 1));
    assert_eq!(error["column"], 21, "{error}");
}

/// 完整文档编译入口穿透动态插值成功与结束语不可用依赖错误信封
#[test]
fn compile_document_passes_through_piping_ok_and_thank_you_unavailable_dependency_envelope() {
    let piping = support::flow_document("piping");
    let compiled = ok_envelope(&logic_wasm::compile_document(&piping.to_string()));
    assert_eq!(compiled["variable_order"].as_array().unwrap().len(), 2);

    // 边界错误：非法 JSON 指向 document_json 参数。
    boundary_envelope(&logic_wasm::compile_document("{ 非法"), "document_json");

    // 领域错误：菱形流程 thank_you 引用未受保护分支题目穿透 unavailable_dependency。
    let mut diamond = diamond();
    diamond["thank_you"] = json!("得分 {{ q2 }}");
    let error = domain_envelope(&logic_wasm::compile_document(&diamond.to_string()));
    assert_eq!(error["code"], "unavailable_dependency", "{error}");
    assert_eq!(error["path"], "$.thank_you", "{error}");
    assert!(error["question_id"].is_null(), "{error}");
}

/// 完整文档入口拒绝顶层位置数组并归类为边界语法错误
#[test]
fn compile_document_rejects_top_level_positional_array_as_boundary_syntax_error() {
    let diamond = diamond();
    // 与 Document 字段顺序一致的顶层位置数组曾会被 Serde 派生静默接受。
    let positional = json!([
        diamond["logic"],
        diamond["title"],
        diamond["description"],
        diamond["purpose"],
        diamond["thank_you"],
        diamond["questions"],
    ]);
    for array in [positional.to_string(), "[]".to_string()] {
        let envelope = boundary_envelope(&logic_wasm::compile_document(&array), "document_json");
        assert_eq!(envelope["error"]["code"], "invalid_syntax", "{envelope}");
        assert_eq!(envelope["error"]["path"], "$", "{envelope}");
        assert!(envelope["error"]["question_id"].is_null(), "{envelope}");
    }
}

/// 完整文档编译在容量边界保留领域 limit_exceeded 与字段路径
#[test]
fn compile_document_capacity_boundaries_keep_limit_exceeded_and_field_paths() {
    let multi_end = support::flow_document("multi_end");
    let question_id = multi_end["questions"][0]["id"].as_str().unwrap();

    // 题目说明：恰好 1000 字符通过，1001 字符定位到具体题目路径。
    let mut description_doc = multi_end.clone();
    description_doc["questions"][0]["description"] = json!("说".repeat(1_000));
    ok_envelope(&logic_wasm::compile_document(&description_doc.to_string()));
    description_doc["questions"][0]["description"] = json!("说".repeat(1_001));
    let error = domain_envelope(&logic_wasm::compile_document(&description_doc.to_string()));
    assert_eq!(error["code"], "limit_exceeded", "{error}");
    assert_eq!(error["path"], "$.questions[0].description", "{error}");
    assert_eq!(error["question_id"], question_id, "{error}");

    // 题干说明中的空字符沿同一路径返回语法错误，而不是被容量检查跳过。
    description_doc["questions"][0]["description"] = json!("含\0空字符");
    let error = domain_envelope(&logic_wasm::compile_document(&description_doc.to_string()));
    assert_eq!(error["code"], "invalid_syntax", "{error}");
    assert_eq!(error["path"], "$.questions[0].description", "{error}");
    assert_eq!(error["question_id"], question_id, "{error}");

    // 问卷结束语：恰好 1000 字符通过，1001 字符定位到 $.thank_you。
    let mut thank_you_doc = multi_end.clone();
    thank_you_doc["thank_you"] = json!("谢".repeat(1_000));
    ok_envelope(&logic_wasm::compile_document(&thank_you_doc.to_string()));
    thank_you_doc["thank_you"] = json!("谢".repeat(1_001));
    let error = domain_envelope(&logic_wasm::compile_document(&thank_you_doc.to_string()));
    assert_eq!(error["code"], "limit_exceeded", "{error}");
    assert_eq!(error["path"], "$.thank_you", "{error}");
    assert!(error["question_id"].is_null(), "{error}");

    // 结束节点文案：恰好 1000 字符通过，1001 字符定位到该节点 message。
    let mut node_doc = multi_end.clone();
    node_doc["logic"]["flow"]["nodes"][2]["message"] = json!("完".repeat(1_000));
    ok_envelope(&logic_wasm::compile_document(&node_doc.to_string()));
    node_doc["logic"]["flow"]["nodes"][2]["message"] = json!("完".repeat(1_001));
    let error = domain_envelope(&logic_wasm::compile_document(&node_doc.to_string()));
    assert_eq!(error["code"], "limit_exceeded", "{error}");
    assert_eq!(error["path"], "$.logic.flow.nodes[2].message", "{error}");
    assert!(error["question_id"].is_null(), "{error}");

    // 题量：恰好 100 题通过，101 题定位到 $.questions。
    let questions = |count: usize| {
        (0..count)
            .map(|index| {
                json!({
                    "id": format!("00000000-0000-4000-8000-{:012}", index + 1),
                    "title": format!("题目 {}", index + 1),
                    "required": false,
                    "type": "text",
                    "max_length": 20,
                })
            })
            .collect::<Vec<_>>()
    };
    let mut capacity_doc = json!({
        "title": "题量边界",
        "description": "",
        "purpose": "验证容量边界",
        "thank_you": "",
        "questions": questions(100),
    });
    ok_envelope(&logic_wasm::compile_document(&capacity_doc.to_string()));
    capacity_doc["questions"] = json!(questions(101));
    let error = domain_envelope(&logic_wasm::compile_document(&capacity_doc.to_string()));
    assert_eq!(error["code"], "limit_exceeded", "{error}");
    assert_eq!(error["path"], "$.questions", "{error}");
    assert!(error["question_id"].is_null(), "{error}");
}

/// 矩阵量表文档穿透_wasm_编译巡检行绑定与容量超限路径信封
#[test]
fn matrix_document_passes_through_wasm_compile_inspect_row_bindings_and_limit_paths() {
    let matrix = support::flow_document("matrix");
    let questions = matrix["questions"].to_string();
    let logic = matrix["logic"].to_string();

    // 1. 完整矩阵文档编译成功并返回 2 个变量拓扑序。
    let compiled = ok_envelope(&logic_wasm::compile_document(&matrix.to_string()));
    assert_eq!(compiled["variable_order"].as_array().unwrap().len(), 2);

    // 2. 格式化与巡检保留 row 类别绑定并无诊断错误。
    let formatted = ok_envelope(&logic_wasm::format_logic_text(&logic, &questions));
    let text = formatted.as_str().expect("格式化必须返回字符串");
    assert!(
        text.contains("bind row q1_r1 = \"00000000-0000-4000-8000-000000000501\";"),
        "{text}"
    );
    let inspected = ok_envelope(&logic_wasm::inspect_logic_text(text, &questions));
    assert!(inspected["error"].is_null(), "{inspected}");
    let row_bindings: Vec<&Value> = inspected["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["category"] == "row")
        .collect();
    assert_eq!(row_bindings.len(), 4, "{inspected}");

    // 3. 矩阵分值超限与行数超限经 compile_document 精确返回 limit_exceeded 与字段路径。
    let mut bad_score = matrix.clone();
    bad_score["questions"][0]["columns"][0]["score"] = json!(10_001);
    let err = domain_envelope(&logic_wasm::compile_document(&bad_score.to_string()));
    assert_eq!(err["code"], "limit_exceeded", "{err}");
    assert_eq!(err["path"], "$.questions[0].columns[0].score", "{err}");
    assert_eq!(err["question_id"], matrix["questions"][0]["id"], "{err}");

    let mut over_rows = matrix;
    over_rows["questions"][0]["rows"] = json!(
        (0..21)
            .map(|i| json!({
                "id": format!("00000000-0000-4000-8000-{:012}", 5000 + i),
                "label": format!("子行 {}", i + 1),
            }))
            .collect::<Vec<_>>()
    );
    let err = domain_envelope(&logic_wasm::compile_document(&over_rows.to_string()));
    assert_eq!(err["code"], "limit_exceeded", "{err}");
    assert_eq!(err["path"], "$.questions[0].rows", "{err}");
    assert_eq!(err["question_id"], over_rows["questions"][0]["id"], "{err}");
}
