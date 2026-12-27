//! 动态文本插值（Piping）内部不变量：模板语法、别名解析、前向限制、支配集安全与纯文本格式化。

use std::collections::BTreeMap;

use serde_json::json;

use crate::domain::{
    Answer, Choice, Document, DocumentLogic, FlowBranch, FlowDefinition, FlowEvent, FlowNode,
    FlowOutcome, FlowSession, LogicErrorCode, LogicValueType, MatrixColumn, MatrixRow, Question,
    QuestionKind, rewrite_piping_aliases,
};
use crate::logic_document::ComputedVariable;
use crate::tests::support::{id, 版本};

fn 单选题(value: u128, title: &str, options: &[(u128, &str)]) -> Question {
    Question {
        id: id(value),
        title: title.into(),
        description: String::new(),
        required: false,
        kind: QuestionKind::SingleChoice {
            options: options
                .iter()
                .map(|(oid, label)| Choice {
                    id: id(*oid),
                    label: (*label).into(),
                })
                .collect(),
        },
    }
}

fn 多选题(value: u128, title: &str, options: &[(u128, &str)]) -> Question {
    Question {
        id: id(value),
        title: title.into(),
        description: String::new(),
        required: false,
        kind: QuestionKind::MultipleChoice {
            options: options
                .iter()
                .map(|(oid, label)| Choice {
                    id: id(*oid),
                    label: (*label).into(),
                })
                .collect(),
            min_choices: 1,
            max_choices: options.len(),
        },
    }
}

fn 数字题(value: u128, title: &str) -> Question {
    Question {
        id: id(value),
        title: title.into(),
        description: String::new(),
        required: false,
        kind: QuestionKind::Number {
            integer: false,
            min: None,
            max: None,
        },
    }
}

fn 文本题(value: u128, title: &str, description: &str) -> Question {
    Question {
        id: id(value),
        title: title.into(),
        description: description.into(),
        required: false,
        kind: QuestionKind::Text { max_length: 200 },
    }
}

fn 文档(questions: Vec<Question>, thank_you: &str, logic: Option<DocumentLogic>) -> Document {
    Document {
        logic,
        title: "插值测试问卷".into(),
        description: String::new(),
        purpose: "验证动态文本插值契约".into(),
        thank_you: thank_you.into(),
        questions,
    }
}

fn 菱形问卷() -> Document {
    let questions = vec![
        单选题(1, "入口", &[(101, "理工科"), (102, "人文科")]),
        数字题(2, "实验分"),
        文本题(3, "阅读笔记", ""),
        文本题(4, "汇总意见", ""),
    ];
    let logic = DocumentLogic {
        dsl_version: 版本(),
        semantics_version: 版本(),
        variables: vec![
            ComputedVariable {
                id: id(2001),
                value_type: LogicValueType::Number,
                expression: json!({"op": "answer", "question_id": id(2)}),
            },
            ComputedVariable {
                id: id(2002),
                value_type: LogicValueType::Number,
                expression: json!({
                    "op": "coalesce",
                    "value": {"op": "answer", "question_id": id(2)},
                    "fallback": {"op": "number", "value": "0"}
                }),
            },
        ],
        rules: Vec::new(),
        flow: Some(FlowDefinition {
            entry: id(1001),
            nodes: vec![
                FlowNode::Page {
                    id: id(1001),
                    question_ids: vec![id(1)],
                    next: id(1002),
                },
                FlowNode::Branch {
                    id: id(1002),
                    branches: vec![FlowBranch {
                        when: json!({
                            "op": "selected",
                            "question_id": id(1),
                            "option_id": id(101)
                        }),
                        target: id(1003),
                    }],
                    otherwise: id(1004),
                },
                FlowNode::Page {
                    id: id(1003),
                    question_ids: vec![id(2)],
                    next: id(1005),
                },
                FlowNode::Page {
                    id: id(1004),
                    question_ids: vec![id(3)],
                    next: id(1005),
                },
                FlowNode::Page {
                    id: id(1005),
                    question_ids: vec![id(4)],
                    next: id(1006),
                },
                FlowNode::End {
                    id: id(1006),
                    outcome: FlowOutcome::Complete,
                    message: None,
                },
            ],
        }),
        aliases: BTreeMap::from([
            (id(2001), "raw_score".into()),
            (id(2002), "safe_score".into()),
        ]),
    };
    文档(questions, "完成", Some(logic))
}

/// 模板语法错误返回精确路径与题目定位
#[test]
fn piping_syntax_errors_report_exact_paths_and_question_ids() {
    let invalid_templates = [
        "{{ q1",
        "{{ }}",
        "{{ 123 }}",
        "{{ q1 q2 }}",
        "{{ q1 | 未加引号 }}",
        "{{ q1 | \"未闭合 }}",
        "{{ q1 | \"非法转义\\x\" }}",
        "{{ q1 | \"含\\u0000空字符\" }}",
        "{{ q1 | \"ok\" extra }}",
    ];

    for bad in invalid_templates {
        let mut doc = 文档(
            vec![文本题(1, "首题", ""), 文本题(2, bad, "")],
            "完成",
            None,
        );
        let err = doc.compile_logic().unwrap_err();
        assert_eq!(err.code, LogicErrorCode::InvalidSyntax, "{bad}");
        assert_eq!(err.path, "$.questions[1].title", "{bad}");
        assert_eq!(err.question_id, Some(id(2)), "{bad}");

        doc.questions[1].title = "正常标题".into();
        doc.questions[1].description = bad.into();
        let err = doc.compile_logic().unwrap_err();
        assert_eq!(err.code, LogicErrorCode::InvalidSyntax, "{bad}");
        assert_eq!(err.path, "$.questions[1].description", "{bad}");
        assert_eq!(err.question_id, Some(id(2)), "{bad}");

        doc.questions[1].description.clear();
        doc.thank_you = bad.into();
        let err = doc.compile_logic().unwrap_err();
        assert_eq!(err.code, LogicErrorCode::InvalidSyntax, "{bad}");
        assert_eq!(err.path, "$.thank_you", "{bad}");
        assert_eq!(err.question_id, None, "{bad}");
    }

    // 结束节点自定义文案语法错误精确落到节点 message 路径。
    let mut diamond = 菱形问卷();
    if let FlowNode::End { message, .. } =
        &mut diamond.logic.as_mut().unwrap().flow.as_mut().unwrap().nodes[5]
    {
        *message = Some("总分 {{ q1".into());
    }
    let err = diamond.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::InvalidSyntax);
    assert_eq!(err.path, "$.logic.flow.nodes[5].message");
    assert_eq!(err.question_id, None);
}

/// 别名解析只允许指向题目或计算变量并拒绝选项节点与未知名称
#[test]
fn piping_alias_resolution_accepts_questions_and_variables_and_rejects_options_nodes_and_unknown() {
    // 无 logic 文档同样支持默认位置别名 q1，拒绝选项名与未知名称。
    let valid_plain = 文档(
        vec![
            单选题(1, "学院", &[(101, "甲"), (102, "乙")]),
            文本题(2, "你选择了 {{ q1 }}", ""),
        ],
        "感谢 {{ q1 }}",
        None,
    );
    assert!(valid_plain.compile_logic().unwrap().is_none());

    for bad in ["{{ q1_o1 }}", "{{ unknown }}", "{{ v1 }}"] {
        let doc = 文档(
            vec![
                单选题(1, "学院", &[(101, "甲"), (102, "乙")]),
                文本题(2, bad, ""),
            ],
            "完成",
            None,
        );
        let err = doc.compile_logic().unwrap_err();
        assert_eq!(err.code, LogicErrorCode::InvalidReference, "{bad}");
        assert_eq!(err.path, "$.questions[1].title", "{bad}");
        assert_eq!(err.question_id, Some(id(2)), "{bad}");
    }

    // 有 logic 文档拒绝节点别名与选项别名。
    for bad in ["{{ n1 }}", "{{ q1_o1 }}", "{{ missing_var }}"] {
        let mut diamond = 菱形问卷();
        diamond.questions[3].title = bad.into();
        let err = diamond.compile_logic().unwrap_err();
        assert_eq!(err.code, LogicErrorCode::InvalidReference, "{bad}");
        assert_eq!(err.path, "$.questions[3].title", "{bad}");
        assert_eq!(err.question_id, Some(id(4)), "{bad}");
    }
}

/// 前向引用拒绝自身后续题与间接变量且不因兜底放行
#[test]
fn piping_forward_reference_rejects_self_future_and_indirect_variable_even_with_fallback() {
    // 自引用（含兜底）必须拒绝。
    let self_ref = 文档(
        vec![文本题(1, "自引 {{ q1 | \"默认\" }}", "")],
        "完成",
        None,
    );
    let err = self_ref.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::ForwardReference);
    assert_eq!(err.path, "$.questions[0].title");
    assert_eq!(err.question_id, Some(id(1)));

    // 说明引用后续题必须拒绝。
    let future_desc = 文档(
        vec![文本题(1, "首题", "后题 {{ q2 }}"), 文本题(2, "次题", "")],
        "完成",
        None,
    );
    let err = future_desc.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::ForwardReference);
    assert_eq!(err.path, "$.questions[0].description");
    assert_eq!(err.question_id, Some(id(1)));

    // 通过变量间接引用当前题或后续题必须拒绝；不依赖任何题目的常量变量允许在首题引用。
    let mut diamond = 菱形问卷();
    diamond.questions[1].title = "间接自引 {{ safe_score }}".into();
    let err = diamond.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::ForwardReference);
    assert_eq!(err.path, "$.questions[1].title");
    assert_eq!(err.question_id, Some(id(2)));

    let const_doc = 文档(
        vec![文本题(1, "常数 {{ tag }}", "")],
        "完成",
        Some(DocumentLogic {
            dsl_version: 版本(),
            semantics_version: 版本(),
            variables: vec![ComputedVariable {
                id: id(2001),
                value_type: LogicValueType::Text,
                expression: json!({"op": "text", "value": "2026秋季"}),
            }],
            rules: Vec::new(),
            flow: None,
            aliases: BTreeMap::from([(id(2001), "tag".into())]),
        }),
    );
    const_doc
        .compile_logic()
        .expect("无题目依赖的常量变量可在首题引用");
}

/// 支配节点合流安全检查覆盖合流题干计算变量结束节点与多终点交集
#[test]
fn piping_dominance_checks_merge_pages_end_nodes_and_thank_you_intersection() {
    // 1. 合流页 q4 直接引用左分支 q2 未加兜底 -> UnavailableDependency。
    let mut doc = 菱形问卷();
    doc.questions[3].title = "实验分 {{ q2 }}".into();
    let err = doc.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::UnavailableDependency);
    assert_eq!(err.path, "$.questions[3].title");
    assert_eq!(err.question_id, Some(id(4)));

    // 2. 加兜底文案放行。
    doc.questions[3].title = "实验分 {{ q2 | \"未参加\" }}".into();
    doc.compile_logic().expect("带兜底文案的跨分支引用应通过");

    // 3. 引用未 coalesce 保护的变量 -> UnavailableDependency；引用已 coalesce 保护的变量 -> 放行。
    doc.questions[3].title = "原始分 {{ raw_score }}".into();
    let err = doc.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::UnavailableDependency);
    assert_eq!(err.path, "$.questions[3].title");
    assert_eq!(err.question_id, Some(id(4)));

    doc.questions[3].title = "安全分 {{ safe_score }}".into();
    doc.compile_logic()
        .expect("变量本身已 coalesce 兜底时合流直接引用应放行");

    // 4. 结束节点自定义文案引用非支配题目 -> UnavailableDependency。
    let mut end_doc = 菱形问卷();
    if let FlowNode::End { message, .. } =
        &mut end_doc.logic.as_mut().unwrap().flow.as_mut().unwrap().nodes[5]
    {
        *message = Some("实验分 {{ q2 }}".into());
    }
    let err = end_doc.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::UnavailableDependency);
    assert_eq!(err.path, "$.logic.flow.nodes[5].message");
    assert_eq!(err.question_id, None);

    // 5. 多 Complete 终点交集：早终点只经 q1，晚终点经 q1 -> q2。
    let mut multi_complete = 文档(
        vec![
            单选题(1, "是否继续", &[(101, "是"), (102, "否")]),
            数字题(2, "分数"),
        ],
        "感谢 {{ q1 }}，得分 {{ q2 }}",
        Some(DocumentLogic {
            dsl_version: 版本(),
            semantics_version: 版本(),
            variables: Vec::new(),
            rules: Vec::new(),
            flow: Some(FlowDefinition {
                entry: id(1001),
                nodes: vec![
                    FlowNode::Page {
                        id: id(1001),
                        question_ids: vec![id(1)],
                        next: id(1002),
                    },
                    FlowNode::Branch {
                        id: id(1002),
                        branches: vec![FlowBranch {
                            when: json!({
                                "op": "selected",
                                "question_id": id(1),
                                "option_id": id(101)
                            }),
                            target: id(1003),
                        }],
                        otherwise: id(1004),
                    },
                    FlowNode::Page {
                        id: id(1003),
                        question_ids: vec![id(2)],
                        next: id(1005),
                    },
                    FlowNode::End {
                        id: id(1004),
                        outcome: FlowOutcome::Complete,
                        message: None,
                    },
                    FlowNode::End {
                        id: id(1005),
                        outcome: FlowOutcome::Complete,
                        message: None,
                    },
                ],
            }),
            aliases: BTreeMap::new(),
        }),
    );
    // 两个 Complete 终点均回退 thank_you：交集仅含 page(q1)，引用 q2 必须报错。
    let err = multi_complete.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::UnavailableDependency);
    assert_eq!(err.path, "$.thank_you");
    assert_eq!(err.question_id, None);

    // 给早终点配置专属文案后，仅晚终点回退 thank_you，q2 落入其支配集而放行。
    if let FlowNode::End { message, .. } = &mut multi_complete
        .logic
        .as_mut()
        .unwrap()
        .flow
        .as_mut()
        .unwrap()
        .nodes[3]
    {
        *message = Some("感谢 {{ q1 }} 提前完成".into());
    }
    multi_complete
        .compile_logic()
        .expect("仅剩晚终点回退 thank_you 时 q2 在支配集中应通过");
}

/// 单字段和全部题面累计展开均须受限，未达预算仍可正常访问。
#[test]
fn piping_bounds_single_fields_and_total_rendered_bytes() {
    let label = "校".repeat(500);
    let source = 多选题(1, "课程", &[(101, &label), (102, &label)]);
    let answers = || {
        vec![Answer {
            question_id: id(1),
            value: json!([id(101), id(102)]),
        }]
    };
    // 43 次展开为 129129 字节，44 次为 132132 字节。
    let mut doc = 文档(vec![source], &"{{q1}}".repeat(43), None);
    let evaluate = |doc: &Document| {
        crate::domain::FlowEvaluator::new(doc)
            .unwrap()
            .evaluate_answers(answers())
    };
    assert_eq!(evaluate(&doc).unwrap().end_message.unwrap().len(), 129_129);
    doc.thank_you.push_str("{{q1}}");
    let err = evaluate(&doc).unwrap_err();
    assert_eq!(err.code, LogicErrorCode::LimitExceeded);
    assert_eq!(err.path, "$.thank_you");
    doc.thank_you.clear();
    for index in 2..=9 {
        doc.questions.push(文本题(index, &"{{q1}}".repeat(43), ""));
    }
    let err = evaluate(&doc).unwrap_err();
    assert_eq!(err.code, LogicErrorCode::LimitExceeded);
    assert_eq!(err.path, "$.questions[8].title");
    assert_eq!(err.question_id, Some(id(9)));
}

/// 运行时错误保留变量的精确路径，失败前进不得修改历史；缺失值仍走兜底。
#[test]
fn piping_distinguishes_missing_values_from_arithmetic_errors() {
    let logic = DocumentLogic {
        dsl_version: 版本(),
        semantics_version: 版本(),
        rules: Vec::new(),
        flow: None,
        aliases: BTreeMap::new(),
        variables: vec![ComputedVariable {
            id: id(2001),
            value_type: LogicValueType::Number,
            expression: json!({"op":"arithmetic", "operator":"divide", "left":{"op":"number","value":"1"}, "right":{"op":"answer","question_id":id(1)}}),
        }],
    };
    let doc = 文档(vec![数字题(1, "除数")], "{{v1 | \"未作答\"}}", Some(logic));
    let mut session = FlowSession::new(&doc).unwrap();
    assert_eq!(
        session
            .evaluate_answers(vec![])
            .unwrap()
            .end_message
            .as_deref(),
        Some("未作答")
    );
    for value in [0.0, 1e-310] {
        session
            .dispatch(FlowEvent::Change {
                question_id: id(1),
                value: json!(value),
            })
            .unwrap();
        let failure = session.dispatch(FlowEvent::Next).unwrap_err();
        assert_eq!(failure.code, LogicErrorCode::ArithmeticError);
        assert!(failure.path.starts_with("$.logic.variables[0]"));
        assert_eq!(session.snapshot().outcome, None);
        let submit = session
            .evaluate_answers(vec![Answer {
                question_id: id(1),
                value: json!(value),
            }])
            .unwrap_err();
        assert_eq!(submit.path, failure.path);
        assert_eq!(submit.code, failure.code);
    }
}

/// 题面计算失败时不泄露模板，停在能改答的页面并允许改正后继续。
#[test]
fn failed_question_piping_blocks_navigation_until_corrected() {
    let mut doc = 菱形问卷();
    doc.questions[3].title = "倒数 {{safe_score}}".into();
    doc.logic.as_mut().unwrap().variables[1].expression = json!({
        "op":"arithmetic", "operator":"divide", "left":{"op":"number","value":"1"},
        "right":{"op":"coalesce","value":{"op":"answer", "question_id": id(2)},"fallback":{"op":"number","value":"1"}}
    });
    let mut session = FlowSession::new(&doc).unwrap();
    session
        .dispatch(FlowEvent::Change {
            question_id: id(1),
            value: json!(id(101)),
        })
        .unwrap();
    session.dispatch(FlowEvent::Next).unwrap();
    session
        .dispatch(FlowEvent::Change {
            question_id: id(2),
            value: json!(0),
        })
        .unwrap();
    let before = session.snapshot().current_node;
    assert_eq!(session.snapshot().rendered_titles[&id(4)], "");
    let err = session.dispatch(FlowEvent::Next).unwrap_err();
    assert_eq!(err.code, LogicErrorCode::ArithmeticError);
    assert_eq!(err.question_id, Some(id(4)));
    assert_eq!(session.snapshot().current_node, before);
    session
        .dispatch(FlowEvent::Change {
            question_id: id(2),
            value: json!(2),
        })
        .unwrap();
    session.dispatch(FlowEvent::Next).unwrap();
    assert_eq!(session.snapshot().rendered_titles[&id(4)], "倒数 0.5");
}

/// 节点模板展开为空时继续渲染问卷结束语，空结果不暴露模板源码。
#[test]
fn empty_rendered_messages_fall_back_without_exposing_templates() {
    let mut doc = 文档(vec![文本题(1, "姓名", "")], "{{q1}}", None);
    let mut session = FlowSession::new(&doc).unwrap();
    session.dispatch(FlowEvent::Next).unwrap();
    assert_eq!(session.snapshot().rendered_end_message, None);
    assert_eq!(session.evaluate_answers(vec![]).unwrap().end_message, None);
    doc.thank_you = "感谢 {{ q1 | \"同学\" }}".into();
    doc.logic = Some(DocumentLogic {
        dsl_version: 版本(),
        semantics_version: 版本(),
        rules: Vec::new(),
        variables: Vec::new(),
        aliases: BTreeMap::new(),
        flow: Some(FlowDefinition {
            entry: id(11),
            nodes: vec![
                FlowNode::Page {
                    id: id(11),
                    question_ids: vec![id(1)],
                    next: id(12),
                },
                FlowNode::End {
                    id: id(12),
                    outcome: FlowOutcome::Complete,
                    message: Some("{{q1}}".into()),
                },
            ],
        }),
    });
    let mut session = FlowSession::new(&doc).unwrap();
    session.dispatch(FlowEvent::Next).unwrap();
    assert_eq!(session.snapshot().rendered_end_message, Some("感谢 同学"));
    assert_eq!(
        session
            .evaluate_answers(vec![])
            .unwrap()
            .end_message
            .as_deref(),
        Some("感谢 同学")
    );
    session.dispatch(FlowEvent::Previous).unwrap();
    assert_eq!(session.snapshot().rendered_end_message, None);
}

/// 运行时纯文本格式化覆盖六类题型布尔变量转义与防二次插值
#[test]
fn piping_runtime_formatting_covers_all_types_escape_and_no_double_interpolation() {
    // 故意令多选选项 UUID 逆序于显示顺序，验证按显示顺序拼接。
    let doc = 文档(
        vec![
            单选题(1, "学院", &[(101, "信息学院"), (102, "经管学院")]),
            多选题(2, "设施", &[(203, "食堂"), (201, "图书馆"), (202, "操场")]),
            数字题(3, "分数"),
            文本题(4, "自由文本", ""),
            文本题(
                5,
                "学院={{ q1 }}|多选={{ q2 | \"无\" }}|数={{ q3 | \"空\" }}|文={{ q4 }}|布尔={{ passed }}|变量选={{ v_choice }}|变量多={{ v_choices }}",
                "字面 \\{{ 不解析 }} | 兜底={{ q3 | \"包含 }} 和 \\\"引号\\\"\" }}",
            ),
        ],
        "结束：{{ q1 }}={{ q3 | \"0\" }}",
        Some(DocumentLogic {
            dsl_version: 版本(),
            semantics_version: 版本(),
            variables: vec![
                ComputedVariable {
                    id: id(2001),
                    value_type: LogicValueType::Boolean,
                    expression: json!({
                        "op": "compare",
                        "comparison": "ge",
                        "left": {"op": "answer", "question_id": id(3)},
                        "right": {"op": "number", "value": "60"}
                    }),
                },
                ComputedVariable {
                    id: id(2002),
                    value_type: LogicValueType::Choice,
                    expression: json!({"op": "answer", "question_id": id(1)}),
                },
                ComputedVariable {
                    id: id(2003),
                    value_type: LogicValueType::Choices,
                    expression: json!({"op": "answer", "question_id": id(2)}),
                },
            ],
            rules: Vec::new(),
            flow: None,
            aliases: BTreeMap::from([
                (id(2001), "passed".into()),
                (id(2002), "v_choice".into()),
                (id(2003), "v_choices".into()),
            ]),
        }),
    );

    let mut session = FlowSession::new(&doc).unwrap();
    // 初始快照：仅 q5 有模板，q1..q4 保持稀疏不写入 rendered_titles / rendered_descriptions。
    let initial = session.snapshot();
    assert_eq!(initial.rendered_titles.len(), 1);
    assert_eq!(initial.rendered_descriptions.len(), 1);
    assert!(!initial.rendered_titles.contains_key(&id(1)));
    assert_eq!(
        initial.rendered_titles[&id(5)],
        "学院=|多选=无|数=空|文=|布尔=|变量选=|变量多="
    );
    assert_eq!(
        initial.rendered_descriptions[&id(5)],
        "字面 {{ 不解析 }} | 兜底=包含 }} 和 \"引号\""
    );
    assert_eq!(initial.rendered_end_message, None);

    // 填写答案：多选按 UUID 倒序传入，负零测试 canonical_zero，文本含 `{{ q1 }}` 防二次插值。
    session
        .dispatch(FlowEvent::Change {
            question_id: id(1),
            value: json!(id(101).to_string()),
        })
        .unwrap();
    session
        .dispatch(FlowEvent::Change {
            question_id: id(2),
            value: json!([id(202).to_string(), id(203).to_string()]),
        })
        .unwrap();
    session
        .dispatch(FlowEvent::Change {
            question_id: id(3),
            value: json!(-0.0),
        })
        .unwrap();
    session
        .dispatch(FlowEvent::Change {
            question_id: id(4),
            value: json!("{{ q1 }}"),
        })
        .unwrap();

    let mid = session.snapshot();
    assert_eq!(
        mid.rendered_titles[&id(5)],
        "学院=信息学院|多选=食堂、操场|数=0|文={{ q1 }}|布尔=否|变量选=信息学院|变量多=食堂、操场"
    );

    // 改为 88.0（整数不带 .0）和 88.5（小数保留）并进入终点。
    session
        .dispatch(FlowEvent::Change {
            question_id: id(3),
            value: json!(88.0),
        })
        .unwrap();
    assert!(session.snapshot().rendered_titles[&id(5)].contains("|数=88|"));
    assert!(session.snapshot().rendered_titles[&id(5)].contains("|布尔=是|"));

    session
        .dispatch(FlowEvent::Change {
            question_id: id(3),
            value: json!(88.5),
        })
        .unwrap();
    assert!(session.snapshot().rendered_titles[&id(5)].contains("|数=88.5|"));

    session.dispatch(FlowEvent::Next).unwrap();
    let end = session.snapshot();
    assert_eq!(end.outcome, Some(FlowOutcome::Complete));
    assert_eq!(end.rendered_end_message, Some("结束：信息学院=88.5"));
}

/// 复制问卷重写身份后默认别名与自定义别名插值无需改写模板仍保持有效
#[test]
fn piping_survives_document_renew_ids_with_default_and_custom_aliases() {
    let mut doc = 菱形问卷();
    doc.questions[3].title = "来自 {{ q1 }}，安全分 {{ safe_score }}".into();
    doc.thank_you = "感谢 {{ q1 }}，总分 {{ safe_score }}".into();
    doc.renew_ids();

    let q1 = doc.questions[0].id;
    let q2 = doc.questions[1].id;
    let q4 = doc.questions[3].id;
    let opt1 = doc.questions[0].kind.options().unwrap()[0].id;

    let evaluator = crate::domain::FlowEvaluator::new(&doc).expect("复制重写身份后必须可编译");
    let evaluated = evaluator
        .evaluate_answers(vec![
            Answer {
                question_id: q1,
                value: json!(opt1.to_string()),
            },
            Answer {
                question_id: q2,
                value: json!(95),
            },
        ])
        .unwrap();
    assert_eq!(
        evaluated.end_message.as_deref(),
        Some("感谢 理工科，总分 95")
    );

    let mut session = FlowSession::new(&doc).unwrap();
    session
        .dispatch(FlowEvent::Change {
            question_id: q1,
            value: json!(opt1.to_string()),
        })
        .unwrap();
    session.dispatch(FlowEvent::Next).unwrap();
    session
        .dispatch(FlowEvent::Change {
            question_id: q2,
            value: json!(95),
        })
        .unwrap();
    session.dispatch(FlowEvent::Next).unwrap();
    assert_eq!(
        session.snapshot().rendered_titles[&q4],
        "来自 理工科，安全分 95"
    );
}

/// 矩阵子行插值支持默认与自定义别名且遵守前向限制字节限额与身份重写
#[test]
fn matrix_subrow_piping_supports_aliases_dominance_budget_rewriting_and_renew_ids() {
    let matrix = Question {
        id: id(1),
        title: "课程评价".into(),
        description: String::new(),
        required: false,
        kind: QuestionKind::MatrixSingle {
            rows: vec![
                MatrixRow {
                    id: id(501),
                    label: "教学准备".into(),
                },
                MatrixRow {
                    id: id(502),
                    label: "作业反馈".into(),
                },
            ],
            columns: vec![
                MatrixColumn {
                    id: id(601),
                    label: "不满意".into(),
                    score: 1,
                },
                MatrixColumn {
                    id: id(602),
                    label: "非常满意".into(),
                    score: 5,
                },
            ],
        },
    };

    // 无 logic 文档默认支持 {{ q1_r1 }} 与 {{ q1_r2 | "未评价" }}，同时拒绝整题 {{ q1 }}。
    let mut plain = 文档(
        vec![
            matrix.clone(),
            文本题(
                2,
                "准备={{ q1_r1 }}，反馈={{ q1_r2 | \"未评价\" }}",
                "自定义前验证",
            ),
        ],
        "结束：{{ q1_r1 | \"空\" }}",
        None,
    );
    let mut session = FlowSession::new(&plain).unwrap();
    assert_eq!(
        session.snapshot().rendered_titles[&id(2)],
        "准备=，反馈=未评价"
    );
    session
        .dispatch(FlowEvent::Change {
            question_id: id(1),
            value: json!({id(501).to_string(): id(602).to_string()}),
        })
        .unwrap();
    assert_eq!(
        session.snapshot().rendered_titles[&id(2)],
        "准备=非常满意，反馈=未评价"
    );
    session.dispatch(FlowEvent::Next).unwrap();
    assert_eq!(
        session.snapshot().rendered_end_message,
        Some("结束：非常满意")
    );

    // 直接引用矩阵整题 {{ q1 }} 报 InvalidReference。
    plain.questions[1].title = "整题 {{ q1 }}".into();
    let err = plain.compile_logic().unwrap_err();
    assert_eq!(err.code, LogicErrorCode::InvalidReference);
    assert_eq!(err.path, "$.questions[1].title");

    // 结构编辑别名改写同步更新矩阵子行占位符，保留兜底与转义。
    let rewritten = rewrite_piping_aliases(
        r#"\{{ q1_r1 }} {{ q1_r1 }} {{ q1_r2 | "q1_r1" }} {{ q1_r2 | "默认" }}"#,
        &BTreeMap::from([
            ("q1_r1".into(), "q2_r1".into()),
            ("q1_r2".into(), "q2_r2".into()),
        ]),
    );
    assert_eq!(
        rewritten,
        r#"\{{ q1_r1 }} {{ q2_r1 }} {{ q2_r2 | "q1_r1" }} {{ q2_r2 | "默认" }}"#
    );

    // 带自定义行别名与 choice 变量（row_answer）的文档在 renew_ids 后插值继续生效。
    let mut custom = 文档(
        vec![matrix, 文本题(2, "准备={{ prep }}，变量={{ picked }}", "")],
        "总分 {{ total }}，评价 {{ prep }}",
        Some(DocumentLogic {
            dsl_version: 版本(),
            semantics_version: 版本(),
            variables: vec![
                ComputedVariable {
                    id: id(2001),
                    value_type: LogicValueType::Number,
                    expression: json!({"op": "matrix_score", "question_id": id(1)}),
                },
                ComputedVariable {
                    id: id(2002),
                    value_type: LogicValueType::Choice,
                    expression: json!({
                        "op": "row_answer",
                        "question_id": id(1),
                        "row_id": id(501)
                    }),
                },
            ],
            rules: Vec::new(),
            flow: None,
            aliases: BTreeMap::from([
                (id(501), "prep".into()),
                (id(2001), "total".into()),
                (id(2002), "picked".into()),
            ]),
        }),
    );
    custom.renew_ids();
    let new_q1 = custom.questions[0].id;
    let new_q2 = custom.questions[1].id;
    let QuestionKind::MatrixSingle { rows, columns } = &custom.questions[0].kind else {
        panic!("首题必须是矩阵题");
    };
    let mut renewed_session = FlowSession::new(&custom).unwrap();
    renewed_session
        .dispatch(FlowEvent::Change {
            question_id: new_q1,
            value: json!({rows[0].id.to_string(): columns[1].id.to_string()}),
        })
        .unwrap();
    assert_eq!(
        renewed_session.snapshot().rendered_titles[&new_q2],
        "准备=非常满意，变量=非常满意"
    );
    renewed_session.dispatch(FlowEvent::Next).unwrap();
    assert_eq!(
        renewed_session.snapshot().rendered_end_message,
        Some("总分 5，评价 非常满意")
    );

    // 矩阵子行插值同样遵守单字段 FIELD_BYTES（128 KiB）展开预算：
    // 列标题 200 个四字节标量 = 800 字节；163 次展开 130_400 字节通过，164 次 131_200 字节超限。
    let long_col = "😀".repeat(200);
    let mut budget_doc = 文档(
        vec![Question {
            id: id(1),
            title: "长列矩阵".into(),
            description: String::new(),
            required: false,
            kind: QuestionKind::MatrixSingle {
                rows: vec![MatrixRow {
                    id: id(501),
                    label: "行".into(),
                }],
                columns: vec![
                    MatrixColumn {
                        id: id(601),
                        label: long_col,
                        score: 1,
                    },
                    MatrixColumn {
                        id: id(602),
                        label: "短".into(),
                        score: 2,
                    },
                ],
            },
        }],
        &"{{r}}".repeat(163),
        Some(DocumentLogic {
            dsl_version: 版本(),
            semantics_version: 版本(),
            variables: Vec::new(),
            rules: Vec::new(),
            flow: None,
            aliases: BTreeMap::from([(id(501), "r".into())]),
        }),
    );
    let submit = || {
        vec![Answer {
            question_id: id(1),
            value: json!({id(501).to_string(): id(601).to_string()}),
        }]
    };
    let ok = crate::domain::FlowEvaluator::new(&budget_doc)
        .unwrap()
        .evaluate_answers(submit())
        .unwrap();
    assert_eq!(ok.end_message.unwrap().len(), 130_400);

    budget_doc.thank_you.push_str("{{r}}");
    let err = crate::domain::FlowEvaluator::new(&budget_doc)
        .unwrap()
        .evaluate_answers(submit())
        .unwrap_err();
    assert_eq!(err.code, LogicErrorCode::LimitExceeded);
    assert_eq!(err.path, "$.thank_you");
}
