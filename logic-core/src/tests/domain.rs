//! 领域模型内部不变量：Unicode 字符长度、草稿数值边界与六类题型答案规范化。

use serde_json::{Number, Value, json};
use uuid::Uuid;

use crate::domain::{
    Document, MAX_MATRIX_COLUMNS, MAX_MATRIX_ROWS, MAX_MATRIX_SCORE, MatrixColumn, MatrixRow,
    Question, QuestionKind, ValidationError, check_input_length,
};
use crate::tests::support::{id, 数字题, 选项};

fn 问卷(questions: Vec<Question>) -> Document {
    Document {
        questions,
        ..Document::default()
    }
}

fn 题目(value: u128, kind: QuestionKind) -> Question {
    Question {
        id: id(value),
        title: format!("题目 {value}"),
        description: String::new(),
        required: false,
        kind,
    }
}

fn 数值(answer: Result<Option<Value>, ValidationError>) -> f64 {
    answer
        .expect("答案应通过规范化")
        .expect("应有规范化答案")
        .as_f64()
        .expect("规范化答案应为 JSON 数字")
}

/// 长度检查按_unicode_标量计数并携带题目定位
#[test]
fn length_check_counts_unicode_scalars_and_reports_question_location() {
    assert!(
        check_input_length("abcde", 5, None, "文本").is_ok(),
        "精确等于上限应通过"
    );
    let 错误 = check_input_length("abcdef", 5, None, "文本").unwrap_err();
    assert_eq!(错误.question_id, None);
    assert_eq!(错误.message, "文本最多允许 5 个 Unicode 字符");

    // 中文与四字节 Emoji 都只占一个 Unicode 标量，不按 UTF-8 字节数计算。
    assert!(
        check_input_length("中", 1, None, "文本").is_ok(),
        "三字节字符仍只算一个标量"
    );
    assert!(
        check_input_length("😀", 1, None, "文本").is_ok(),
        "四字节字符仍只算一个标量"
    );
    let 错误 = check_input_length("中文", 1, Some(id(7)), "题目标题").unwrap_err();
    assert_eq!(错误.question_id, Some(id(7)));
    assert_eq!(错误.message, "题目标题最多允许 1 个 Unicode 字符");

    // U+0000 即使没有超长也必须拒绝。
    let 错误 = check_input_length("a\0b", 10, Some(id(8)), "调查说明").unwrap_err();
    assert_eq!(错误.question_id, Some(id(8)));
    assert_eq!(错误.message, "调查说明不能包含 U+0000 空字符");
}

/// 草稿校验拒绝非有限数值边界
#[test]
fn draft_validation_rejects_non_finite_numeric_bounds() {
    for (min, max, 说明) in [
        (Some(f64::INFINITY), None, "正无穷下界"),
        (Some(f64::NEG_INFINITY), None, "负无穷下界"),
        (None, Some(f64::NAN), "NaN 上界"),
    ] {
        let document = 问卷(vec![数字题(1, false, min, max)]);
        let 错误 = document.validate_draft_fields().unwrap_err();
        assert_eq!(错误.question_id, Some(id(1)), "{说明}");
        assert_eq!(错误.message, "数值上下界必须是有限数值", "{说明}");
    }

    let document = 问卷(vec![数字题(1, true, Some(-1.0), Some(1.0))]);
    assert!(
        document.validate_draft_fields().is_ok(),
        "有限闭区间应通过草稿校验"
    );
}

/// 单选答案必须是本题选项的标准_uuid
#[test]
fn single_choice_answer_must_be_standard_uuid_of_own_option() {
    let 题 = 题目(
        1,
        QuestionKind::SingleChoice {
            options: vec![选项(101), 选项(102)],
        },
    );
    assert_eq!(题.normalize_answer(None).unwrap(), None);
    assert_eq!(题.normalize_answer(Some(&Value::Null)).unwrap(), None);
    assert_eq!(
        题.normalize_answer(Some(&json!(id(101).to_string())))
            .unwrap(),
        Some(Value::String(id(101).to_string()))
    );
    assert_eq!(
        题.normalize_answer(Some(&json!(id(102).to_string().to_uppercase())))
            .unwrap(),
        Some(Value::String(id(102).to_string())),
        "大写十六进制归一为小写身份"
    );

    for (值, 消息) in [
        (json!(101), "选项 ID 必须是合法的 UUID 字符串"),
        (json!("not-a-uuid"), "选项 ID 必须是合法的 UUID 字符串"),
        (
            json!(Uuid::nil().to_string()),
            "选项 ID 必须是合法的 UUID 字符串",
        ),
        (
            json!("00000000-0000-4000-8000-00000000010A"),
            "选项不属于此版本的当前题目",
        ),
        (json!(id(999).to_string()), "选项不属于此版本的当前题目"),
    ] {
        let 错误 = 题.normalize_answer(Some(&值)).unwrap_err();
        assert_eq!(错误.question_id, Some(id(1)));
        assert_eq!(错误.message, 消息, "{值}");
    }
}

/// 多选答案校验数量归属重复并排序归一
#[test]
fn multi_choice_answer_validates_count_ownership_duplicates_and_sorts() {
    let 题 = 题目(
        1,
        QuestionKind::MultipleChoice {
            options: vec![选项(101), 选项(102), 选项(103)],
            min_choices: 2,
            max_choices: 2,
        },
    );
    assert_eq!(
        题.normalize_answer(Some(&json!([]))).unwrap(),
        None,
        "空数组视为未回答"
    );

    let 少于 = 题
        .normalize_answer(Some(&json!([id(101).to_string()])))
        .unwrap_err();
    assert_eq!(少于.message, "请选择 2 到 2 个选项");
    let 多于 = 题
        .normalize_answer(Some(&json!([
            id(101).to_string(),
            id(102).to_string(),
            id(103).to_string()
        ])))
        .unwrap_err();
    assert_eq!(多于.message, "请选择 2 到 2 个选项");
    let 重复 = 题
        .normalize_answer(Some(&json!([id(101).to_string(), id(101).to_string()])))
        .unwrap_err();
    assert_eq!(重复.message, "多选答案不能包含重复选项");

    assert_eq!(
        题.normalize_answer(Some(&json!([id(102).to_string(), id(101).to_string()])))
            .unwrap(),
        Some(json!([id(101).to_string(), id(102).to_string()])),
        "多选结果按选项身份排序"
    );

    let 非数组 = 题
        .normalize_answer(Some(&json!(id(101).to_string())))
        .unwrap_err();
    assert_eq!(非数组.message, "多选答案必须是选项 ID 数组");
    let 外来 = 题
        .normalize_answer(Some(&json!([id(101).to_string(), id(999).to_string()])))
        .unwrap_err();
    assert_eq!(外来.message, "选项不属于此版本的当前题目");
    let 非法身份 = 题
        .normalize_answer(Some(&json!([id(101).to_string(), "not-a-uuid"])))
        .unwrap_err();
    assert_eq!(非法身份.message, "选项 ID 必须是合法的 UUID 字符串");
}

/// 单行文本拒绝七种换行并保留非空白原文
#[test]
fn single_line_text_rejects_seven_line_breaks_and_keeps_non_blank_text() {
    let 题 = 题目(1, QuestionKind::Text { max_length: 5 });
    assert_eq!(题.normalize_answer(Some(&json!("   "))).unwrap(), None);
    assert_eq!(
        题.normalize_answer(Some(&json!(" 原文 "))).unwrap(),
        Some(json!(" 原文 ")),
        "非空白文本不修剪"
    );

    let 非字符串 = 题.normalize_answer(Some(&json!(1))).unwrap_err();
    assert_eq!(非字符串.message, "文本答案必须是字符串");

    for 换行 in [
        '\n', '\r', '\u{000b}', '\u{000c}', '\u{0085}', '\u{2028}', '\u{2029}',
    ] {
        let 文本 = format!("前{换行}后");
        let 错误 = 题.normalize_answer(Some(&json!(文本))).unwrap_err();
        assert_eq!(
            错误.message, "单行文本不能包含换行字符",
            "换行符 U+{:04X} 应被拦截",
            换行 as u32
        );
    }

    assert_eq!(
        题.normalize_answer(Some(&json!("abcde"))).unwrap(),
        Some(json!("abcde")),
        "精确等于最大长度应通过"
    );
    let 超长 = 题.normalize_answer(Some(&json!("abcdef"))).unwrap_err();
    assert_eq!(超长.message, "文本答案最多允许 5 个 Unicode 字符");
}

/// 多行文本允许换行但拒绝空字符
#[test]
fn multi_line_text_allows_line_breaks_but_rejects_null_characters() {
    let 题 = 题目(1, QuestionKind::Textarea { max_length: 10 });
    assert_eq!(
        题.normalize_answer(Some(&json!("第一行\n第二行"))).unwrap(),
        Some(json!("第一行\n第二行"))
    );
    let 空字符 = 题.normalize_answer(Some(&json!("a\0b"))).unwrap_err();
    assert_eq!(空字符.message, "文本答案不能包含 U+0000 空字符");
    assert_eq!(
        题.normalize_answer(Some(&json!(" \n\t "))).unwrap(),
        None,
        "纯空白视为未回答"
    );
}

/// 数字答案校验有限性整数性闭区间与负零
#[test]
fn number_answer_validates_finiteness_integer_closed_range_and_negative_zero() {
    let 整数题 = 数字题(1, true, None, None);
    assert_eq!(数值(整数题.normalize_answer(Some(&json!(2)))), 2.0);
    assert_eq!(
        数值(整数题.normalize_answer(Some(&json!(2.0)))),
        2.0,
        "整数题接受 2.0 这种数学意义上的整数"
    );
    let 非整数 = 整数题.normalize_answer(Some(&json!(2.5))).unwrap_err();
    assert_eq!(非整数.message, "此题只接受整数");
    let 非数字 = 整数题.normalize_answer(Some(&json!("2"))).unwrap_err();
    assert_eq!(
        非数字.message,
        "答案必须是有限的 JSON 数字（例如 3 或 -1.5）"
    );

    let 区间题 = 数字题(2, false, Some(-1.5), Some(2.5));
    assert_eq!(
        数值(区间题.normalize_answer(Some(&json!(-1.5)))),
        -1.5,
        "闭区间下界应通过"
    );
    assert_eq!(
        数值(区间题.normalize_answer(Some(&json!(2.5)))),
        2.5,
        "闭区间上界应通过"
    );
    let 低于 = 区间题.normalize_answer(Some(&json!(-1.6))).unwrap_err();
    assert_eq!(低于.message, "数值必须在 -1.5 到 2.5 之间");
    let 高于 = 区间题.normalize_answer(Some(&json!(2.6))).unwrap_err();
    assert_eq!(高于.message, "数值必须在 -1.5 到 2.5 之间");

    // 单边区间只报告实际存在的一侧，不能暗示不存在的边界。
    let 下界题 = 数字题(3, false, Some(0.5), None);
    assert_eq!(
        下界题
            .normalize_answer(Some(&json!(0.4)))
            .unwrap_err()
            .message,
        "数值不能小于 0.5"
    );
    let 上界题 = 数字题(4, false, None, Some(10.0));
    assert_eq!(
        上界题
            .normalize_answer(Some(&json!(10.5)))
            .unwrap_err()
            .message,
        "数值不能大于 10"
    );

    let 负零 =
        数值(区间题.normalize_answer(Some(&Value::Number(Number::from_f64(-0.0).unwrap()))));
    assert_eq!(负零.to_bits(), 0.0_f64.to_bits(), "负零归一为正零");
}

/// 评分答案必须是区间内整数
#[test]
fn rating_answer_must_be_integer_within_range() {
    let 题 = 题目(
        1,
        QuestionKind::Rating {
            min: 1,
            max: 5,
            min_label: "很差".into(),
            max_label: "很好".into(),
        },
    );
    assert_eq!(数值(题.normalize_answer(Some(&json!(1)))), 1.0);
    assert_eq!(数值(题.normalize_answer(Some(&json!(5)))), 5.0);
    for 值 in [json!(0), json!(6), json!(2.5)] {
        let 错误 = 题.normalize_answer(Some(&值)).unwrap_err();
        assert_eq!(错误.message, "评分必须是 1 到 5 之间的整数", "{值}");
    }
    let 非数字 = 题.normalize_answer(Some(&json!("3"))).unwrap_err();
    assert_eq!(
        非数字.message,
        "答案必须是有限的 JSON 数字（例如 3 或 -1.5）"
    );
}

/// 矩阵单选草稿与发布校验覆盖容量边界分值范围与整卷全局身份唯一性
#[test]
fn matrix_single_draft_and_publish_validation_enforce_bounds_and_global_identity_uniqueness() {
    let make_rows = |count: usize, base: u128| {
        (0..count)
            .map(|i| MatrixRow {
                id: id(base + i as u128),
                label: format!("子项 {}", i + 1),
            })
            .collect::<Vec<_>>()
    };
    let make_cols = |count: usize, base: u128| {
        (0..count)
            .map(|i| MatrixColumn {
                id: id(base + i as u128),
                label: format!("等级 {}", i + 1),
                score: i as i32 + 1,
            })
            .collect::<Vec<_>>()
    };

    // 恰好达到 20 行 × 10 列与 ±10_000 分值边界均通过草稿与发布校验。
    let mut boundary_cols = make_cols(MAX_MATRIX_COLUMNS, 200);
    boundary_cols[0].score = -MAX_MATRIX_SCORE;
    boundary_cols[1].score = MAX_MATRIX_SCORE;
    let mut boundary_doc = Document {
        title: "矩阵问卷".into(),
        purpose: "教学评价".into(),
        questions: vec![题目(
            1,
            QuestionKind::MatrixSingle {
                rows: make_rows(MAX_MATRIX_ROWS, 100),
                columns: boundary_cols,
            },
        )],
        ..Document::default()
    };
    boundary_doc
        .validate_draft()
        .expect("矩阵容量与分值边界应通过草稿校验");
    boundary_doc
        .validate_publish()
        .expect("矩阵容量与分值边界应通过发布校验");

    // 超过 20 行或 10 列在草稿期即拦截。
    let over_rows = 问卷(vec![题目(
        1,
        QuestionKind::MatrixSingle {
            rows: make_rows(MAX_MATRIX_ROWS + 1, 100),
            columns: make_cols(2, 200),
        },
    )]);
    assert_eq!(
        over_rows.validate_draft().unwrap_err().message,
        format!("每道矩阵题最多允许 {MAX_MATRIX_ROWS} 个子行")
    );
    let over_cols = 问卷(vec![题目(
        1,
        QuestionKind::MatrixSingle {
            rows: make_rows(1, 100),
            columns: make_cols(MAX_MATRIX_COLUMNS + 1, 200),
        },
    )]);
    assert_eq!(
        over_cols.validate_draft().unwrap_err().message,
        format!("每道矩阵题最多允许 {MAX_MATRIX_COLUMNS} 个量表列")
    );

    // 列分值越界与标签超长/含空字符在草稿期即拦截。
    for bad_score in [MAX_MATRIX_SCORE + 1, -MAX_MATRIX_SCORE - 1, i32::MIN] {
        let mut cols = make_cols(2, 200);
        cols[0].score = bad_score;
        let doc = 问卷(vec![题目(
            1,
            QuestionKind::MatrixSingle {
                rows: make_rows(1, 100),
                columns: cols,
            },
        )]);
        assert_eq!(
            doc.validate_draft().unwrap_err().message,
            format!("矩阵列分值必须在 -{MAX_MATRIX_SCORE} 到 {MAX_MATRIX_SCORE} 之间")
        );
    }

    let mut long_row = make_rows(1, 100);
    long_row[0].label = "行".repeat(501);
    assert_eq!(
        问卷(vec![题目(
            1,
            QuestionKind::MatrixSingle {
                rows: long_row,
                columns: make_cols(2, 200),
            },
        )])
        .validate_draft()
        .unwrap_err()
        .message,
        "矩阵子行标题最多允许 500 个 Unicode 字符"
    );

    let mut long_col = make_cols(2, 200);
    long_col[0].label = "列".repeat(201);
    assert_eq!(
        问卷(vec![题目(
            1,
            QuestionKind::MatrixSingle {
                rows: make_rows(1, 100),
                columns: long_col,
            },
        )])
        .validate_draft()
        .unwrap_err()
        .message,
        "矩阵列标题最多允许 200 个 Unicode 字符"
    );

    let mut nul_col = make_cols(2, 200);
    nul_col[0].label = "非\0法".into();
    assert_eq!(
        问卷(vec![题目(
            1,
            QuestionKind::MatrixSingle {
                rows: make_rows(1, 100),
                columns: nul_col,
            },
        )])
        .validate_draft()
        .unwrap_err()
        .message,
        "矩阵列标题不能包含 U+0000 空字符"
    );

    // 矩阵行/列身份不得与题目、选择题选项或彼此重复，也不得为 Nil。
    let mut row_col_collision = make_cols(2, 200);
    row_col_collision[0].id = id(100);
    assert_eq!(
        问卷(vec![题目(
            1,
            QuestionKind::MatrixSingle {
                rows: make_rows(1, 100),
                columns: row_col_collision,
            },
        )])
        .validate_draft()
        .unwrap_err()
        .message,
        "矩阵列 ID 不能为空或在问卷中重复"
    );
    let option_row_collision = 问卷(vec![
        题目(
            1,
            QuestionKind::SingleChoice {
                options: vec![选项(100), 选项(101)],
            },
        ),
        题目(
            2,
            QuestionKind::MatrixSingle {
                rows: make_rows(1, 100),
                columns: make_cols(2, 200),
            },
        ),
    ]);
    assert_eq!(
        option_row_collision.validate_draft().unwrap_err().message,
        "矩阵子行 ID 不能为空或在问卷中重复"
    );

    // 发布期要求至少 1 行、至少 2 列且所有行列标题非纯空白。
    boundary_doc.questions = vec![题目(
        1,
        QuestionKind::MatrixSingle {
            rows: Vec::new(),
            columns: make_cols(2, 200),
        },
    )];
    boundary_doc.validate_draft().expect("草稿允许暂空矩阵行");
    assert_eq!(
        boundary_doc.validate_publish().unwrap_err().message,
        "矩阵题至少需要一个子行"
    );

    boundary_doc.questions = vec![题目(
        1,
        QuestionKind::MatrixSingle {
            rows: make_rows(1, 100),
            columns: make_cols(1, 200),
        },
    )];
    assert_eq!(
        boundary_doc.validate_publish().unwrap_err().message,
        "矩阵题至少需要两个量表列"
    );

    let mut blank_row = make_rows(1, 100);
    blank_row[0].label = " \u{3000} ".into();
    boundary_doc.questions = vec![题目(
        1,
        QuestionKind::MatrixSingle {
            rows: blank_row,
            columns: make_cols(2, 200),
        },
    )];
    assert_eq!(
        boundary_doc.validate_publish().unwrap_err().message,
        "发布前请填写所有矩阵子行标题"
    );

    let mut blank_col = make_cols(2, 200);
    blank_col[1].label = "\t".into();
    boundary_doc.questions = vec![题目(
        1,
        QuestionKind::MatrixSingle {
            rows: make_rows(1, 100),
            columns: blank_col,
        },
    )];
    assert_eq!(
        boundary_doc.validate_publish().unwrap_err().message,
        "发布前请填写所有矩阵列标题"
    );
}

/// 矩阵单选答案规范化归一空对象与大小写并按子行排序
#[test]
fn matrix_single_answer_normalization_handles_empty_case_sorting_and_invalid_entries() {
    let 题 = 题目(
        1,
        QuestionKind::MatrixSingle {
            rows: vec![
                MatrixRow {
                    id: id(501),
                    label: "教学准备".into(),
                },
                MatrixRow {
                    id: id(502),
                    label: "课堂互动".into(),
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
    );

    assert_eq!(题.normalize_answer(None).unwrap(), None);
    assert_eq!(题.normalize_answer(Some(&Value::Null)).unwrap(), None);
    assert_eq!(题.normalize_answer(Some(&json!({}))).unwrap(), None);
    assert_eq!(
        题.normalize_answer(Some(&json!({
            id(501).to_string(): null,
            id(502).to_string(): null
        })))
        .unwrap(),
        None,
        "全 null 值对象归一为未作答"
    );

    // 乱序且大写十六进制键/值归一为按 row.id 升序的小写标准 UUID。
    let normalized = 题
        .normalize_answer(Some(&json!({
            id(502).to_string().to_uppercase(): id(601).to_string().to_uppercase(),
            id(501).to_string(): id(602).to_string()
        })))
        .unwrap()
        .expect("应返回规范化对象");
    assert_eq!(
        serde_json::to_string(&normalized).unwrap(),
        format!(
            "{{\"{}\":\"{}\",\"{}\":\"{}\"}}",
            id(501),
            id(602),
            id(502),
            id(601)
        )
    );

    // 非对象、未知子行、未知列、非字符串列与大小写重复子行均拒绝。
    for (值, 消息) in [
        (json!([]), "矩阵答案必须是 JSON 对象"),
        (
            json!({"not-a-uuid": id(601).to_string()}),
            "矩阵子行 ID 必须是合法的 UUID 字符串",
        ),
        (
            json!({id(999).to_string(): id(601).to_string()}),
            "矩阵子行不属于此版本的当前题目",
        ),
        (
            json!({id(501).to_string(): 601}),
            "选项 ID 必须是合法的 UUID 字符串",
        ),
        (
            json!({id(501).to_string(): id(999).to_string()}),
            "选项不属于此版本的当前题目",
        ),
    ] {
        let 错误 = 题.normalize_answer(Some(&值)).unwrap_err();
        assert_eq!(错误.question_id, Some(id(1)));
        assert_eq!(错误.message, 消息, "{值}");
    }
}
