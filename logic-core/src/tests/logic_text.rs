//! 文本 DSL 内部不变量：字节偏移行列换算、词法预算预检与巡检诊断输出。

use crate::domain::{MatrixColumn, MatrixRow, Question, QuestionKind};
use crate::identity::Uuid;
use crate::logic::{LogicErrorCode, error};
use crate::logic_text::{
    RESERVED_WORDS, check_text_budget, inspect_logic_text, located, parse_logic_text,
};

fn 位置(source: &str, offset: usize) -> (usize, usize) {
    let 错误 = located(
        source,
        offset,
        error(LogicErrorCode::InvalidSyntax, "$", None),
    );
    (错误.line, 错误.column)
}

/// 定位按字节偏移换算行列
#[test]
fn location_converts_byte_offset_to_line_and_column() {
    // LF 与 CRLF 的行号都只统计 `\n`，列号从 1 开始。
    assert_eq!(位置("abc\ndef", 0), (1, 1));
    assert_eq!(位置("abc\ndef", 3), (1, 4));
    assert_eq!(位置("abc\ndef", 4), (2, 1));
    assert_eq!(位置("abc\ndef", 6), (2, 3));
    assert_eq!(位置("ab\r\ncd", 4), (2, 1));
    assert_eq!(位置("ab\r\ncd", 6), (2, 3));

    // 列号按 Unicode 标量计数，中文占三字节、Emoji 占四字节但都只算一列。
    assert_eq!(位置("中文😀x", 10), (1, 4));
    assert_eq!(位置("a\n中文😀", 12), (2, 4));
}

/// 文法保留字与校验表逐一一致
#[test]
fn grammar_reserved_words_match_validation_table_exactly() {
    // pest 的 reserved 与 Rust 的 RESERVED_WORDS 各维护一份；集合必须完全相同，
    // 否则只加在一侧的词会让别名校验与解析器分歧，格式化出无法解析的文本。
    let 文法 = include_str!("../logic_text.pest");
    let 行 = 文法
        .lines()
        .find(|line| line.starts_with("reserved = "))
        .expect("文法必须声明 reserved 规则");
    let 文法词: std::collections::BTreeSet<&str> = 行.split('"').skip(1).step_by(2).collect();
    let 校验词: std::collections::BTreeSet<&str> = RESERVED_WORDS.iter().copied().collect();
    assert_eq!(文法词, 校验词);

    for 保留字 in RESERVED_WORDS {
        let 源码 = format!(
            "dsl 1 semantics 1;\nbind question {保留字} = \"00000000-0000-7000-8000-000000000001\";"
        );
        let 错误 = parse_logic_text(&源码, &[]).unwrap_err();
        assert_eq!(错误.error.code, LogicErrorCode::InvalidSyntax, "{保留字}");
    }
}

/// 文本预算超限错误定位到精确行列
#[test]
fn text_budget_exceeded_error_points_to_exact_line_and_column() {
    // 字节预算：多一个字节立即拒绝并定位到首行首列。
    let 错误 = check_text_budget(&" ".repeat(1_048_577)).unwrap_err();
    assert_eq!(错误.error.code, LogicErrorCode::LimitExceeded);
    assert_eq!((错误.line, 错误.column), (1, 1));

    // 64 层括号使深度超限，必须定位到第 64 个左括号。
    let 超限 = format!("{}true{}", "(".repeat(64), ")".repeat(64));
    let 错误 = check_text_budget(&超限).unwrap_err();
    assert_eq!(错误.error.code, LogicErrorCode::LimitExceeded);
    assert_eq!((错误.line, 错误.column), (1, 64));

    // 前缀 `!` 与括号共用同一深度预算，同样定位到第 64 个字符。
    let 错误 = check_text_budget(&format!("{}true", "!".repeat(64))).unwrap_err();
    assert_eq!(错误.error.code, LogicErrorCode::LimitExceeded);
    assert_eq!((错误.line, 错误.column), (1, 64));

    // 前缀一元负号与 `!` 使用同一预算；二元减号不计入前缀深度。
    let 错误 = check_text_budget(&format!("{}true", "-".repeat(64))).unwrap_err();
    assert_eq!(错误.error.code, LogicErrorCode::LimitExceeded);
    assert_eq!((错误.line, 错误.column), (1, 64));
    assert!(
        check_text_budget(&format!("1{}", " - 1".repeat(64))).is_ok(),
        "连续的二元减号不构成前缀嵌套"
    );
}

/// 三元条件按显式end统计嵌套层
#[test]
fn ternary_condition_counts_nesting_by_explicit_end() {
    // `end` 关闭同层条件，`all` 下 63 个并列 if 不应被当成嵌套。
    let 并列 = format!(
        "all({})",
        vec!["if true then true else false end"; 63].join(", ")
    );
    assert!(
        check_text_budget(&并列).is_ok(),
        "并列条件必须由 end 逐层关闭，而不是跨逗号累加"
    );

    // 真正的嵌套仍在第 64 层被拒绝。
    let 嵌套 = |depth: usize| {
        format!(
            "{}true{}",
            "if true then ".repeat(depth),
            " else false end".repeat(depth)
        )
    };
    assert!(
        check_text_budget(&嵌套(63)).is_ok(),
        "63 层三元嵌套仍在预算内"
    );
    let 错误 = check_text_budget(&嵌套(64)).unwrap_err();
    assert_eq!(错误.error.code, LogicErrorCode::LimitExceeded);
    assert_eq!(
        (错误.line, 错误.column),
        (1, 1 + 13 * 63),
        "定位到第 64 个 if"
    );
}

/// 巡检在后续语法错误时仍返回已扫描绑定
#[test]
fn inspection_still_returns_scanned_bindings_after_later_syntax_error() {
    let source = concat!(
        "dsl 1 semantics 1;\n",
        "// 注释中的 bind 不算绑定\n",
        "bind question q = \"00000000-0000-4000-8000-000000000001\";\n",
        "bind option o = \"00000000-0000-4000-8000-000000000101\";\n",
        "let broken = ;",
    );
    let inspection = inspect_logic_text(source, &[]);
    assert_eq!(inspection.bindings.len(), 2, "注释与字符串不影响扫描");
    assert_eq!(inspection.bindings[0].category, "question");
    assert_eq!(inspection.bindings[0].alias, "q");
    assert_eq!(
        inspection.bindings[0].id,
        Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap()
    );
    assert_eq!(inspection.bindings[1].category, "option");
    let error = inspection.error.as_ref().expect("语法错误必须返回");
    assert_eq!(error.error.code, LogicErrorCode::InvalidSyntax);
    assert_eq!(inspection.line, Some(error.line));
    assert_eq!(inspection.column, Some(error.column));
    assert!(
        inspection
            .error_offset
            .is_some_and(|offset| offset <= source.len()),
        "错误偏移必须落在源码范围内"
    );

    // 完整解析成功时不携带诊断。
    let question = Question {
        id: Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap(),
        title: "文本".into(),
        description: String::new(),
        required: false,
        kind: QuestionKind::Text { max_length: 10 },
    };
    let source = concat!(
        "dsl 1 semantics 1;\n",
        "bind question q = \"00000000-0000-4000-8000-000000000001\";\n",
        "visible q = true;",
    );
    let inspection = inspect_logic_text(source, &[question]);
    assert!(inspection.error.is_none(), "合法文本不应报错");
    assert_eq!(inspection.bindings.len(), 1);
}

/// 结束节点文案解析区分空串与缺省并精确定位超长与空字符错误
#[test]
fn end_message_parsing_distinguishes_empty_from_omitted_and_locates_invalid_messages() {
    use crate::flow::{FlowNode, FlowOutcome};
    use crate::logic_text::format_logic_text;

    let questions = [Question {
        id: Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap(),
        title: "文本".into(),
        description: String::new(),
        required: false,
        kind: QuestionKind::Text { max_length: 10 },
    }];
    let header = concat!(
        "dsl 1 semantics 1;\n",
        "bind question q1 = \"00000000-0000-4000-8000-000000000001\";\n",
        "bind node p1 = \"00000000-0000-4000-8000-000000001001\";\n",
        "bind node finish = \"00000000-0000-4000-8000-000000001002\";\n",
        "entry p1;\n",
        "page p1 [q1] -> finish;\n",
    );

    // 缺省文案与显式空串在 AST 与格式化文本中严格区分。
    let omitted =
        parse_logic_text(&format!("{header}end finish = screen_out;\n"), &questions).unwrap();
    let empty = parse_logic_text(
        &format!("{header}end finish = screen_out \"\";\n"),
        &questions,
    )
    .unwrap();
    assert_ne!(omitted, empty);
    match &omitted.flow.as_ref().unwrap().nodes[1] {
        FlowNode::End {
            outcome, message, ..
        } => {
            assert_eq!(*outcome, FlowOutcome::ScreenOut);
            assert_eq!(*message, None);
        }
        _ => panic!("第二节点必须是结束节点"),
    }
    match &empty.flow.as_ref().unwrap().nodes[1] {
        FlowNode::End {
            outcome, message, ..
        } => {
            assert_eq!(*outcome, FlowOutcome::ScreenOut);
            assert_eq!(message.as_deref(), Some(""));
        }
        _ => panic!("第二节点必须是结束节点"),
    }
    let formatted_omitted = format_logic_text(&omitted, &questions).unwrap();
    assert!(formatted_omitted.ends_with("end finish = screen_out;\n"));
    let formatted_empty = format_logic_text(&empty, &questions).unwrap();
    assert!(formatted_empty.ends_with("end finish = screen_out \"\";\n"));
    assert_eq!(
        parse_logic_text(&formatted_empty, &questions).unwrap(),
        empty
    );

    // 1001 字符精准定位到第 7 行字符串起始引号列（列 25）。
    let overlong = format!(
        "{header}end finish = screen_out \"{}\";\n",
        "超".repeat(1_001)
    );
    let error = parse_logic_text(&overlong, &questions).unwrap_err();
    assert_eq!(error.error.code, LogicErrorCode::LimitExceeded);
    assert_eq!(error.error.path, "$.logic.flow.nodes[1].message");
    assert_eq!((error.line, error.column), (7, 25));

    // 含 \u0000 精准定位到字符串起始引号列。
    let nul = format!("{header}end finish = complete \"含\\u0000空字符\";\n");
    let error = parse_logic_text(&nul, &questions).unwrap_err();
    assert_eq!(error.error.code, LogicErrorCode::InvalidSyntax);
    assert_eq!(error.error.path, "$.logic.flow.nodes[1].message");
    assert_eq!((error.line, error.column), (7, 23));
}

/// 矩阵行绑定巡检与自定义行别名往返保持一致
#[test]
fn matrix_row_binding_inspection_and_custom_row_alias_round_trip() {
    use crate::logic_text::format_logic_text;

    let q1 = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
    let r1 = Uuid::parse_str("00000000-0000-4000-8000-000000000501").unwrap();
    let c1 = Uuid::parse_str("00000000-0000-4000-8000-000000000601").unwrap();
    let c2 = Uuid::parse_str("00000000-0000-4000-8000-000000000602").unwrap();
    let v1 = Uuid::parse_str("00000000-0000-4000-8000-000000002001").unwrap();
    let questions = [Question {
        id: q1,
        title: "矩阵量表".into(),
        description: String::new(),
        required: true,
        kind: QuestionKind::MatrixSingle {
            rows: vec![MatrixRow {
                id: r1,
                label: "教学准备".into(),
            }],
            columns: vec![
                MatrixColumn {
                    id: c1,
                    label: "一般".into(),
                    score: 1,
                },
                MatrixColumn {
                    id: c2,
                    label: "满意".into(),
                    score: 5,
                },
            ],
        },
    }];

    let source = format!(
        "dsl 1 semantics 1;\n\
         bind question eval = \"{q1}\";\n\
         bind row prep = \"{r1}\";\n\
         bind option good = \"{c2}\";\n\
         bind variable total = \"{v1}\";\n\
         let total: number = if row_selected(eval, prep, good) then matrix_score(eval) else row_score(eval, prep) end;\n"
    );
    let inspection = inspect_logic_text(&source, &questions);
    assert!(inspection.error.is_none(), "{:?}", inspection.error);
    assert_eq!(inspection.bindings.len(), 4);
    assert_eq!(inspection.bindings[1].category, "row");
    assert_eq!(inspection.bindings[1].alias, "prep");
    assert_eq!(inspection.bindings[1].id, r1);

    let parsed = inspection.logic.expect("合法矩阵文本必须返回规则包");
    assert_eq!(parsed.aliases.get(&r1).map(String::as_str), Some("prep"));
    let formatted = format_logic_text(&parsed, &questions).unwrap();
    assert!(formatted.contains(&format!("bind row prep = \"{r1}\";")));
    assert_eq!(parse_logic_text(&formatted, &questions).unwrap(), parsed);
}
