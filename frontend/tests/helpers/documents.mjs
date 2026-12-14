//! 固定身份的问卷构造器：单元测试不依赖随机 UUID，断言可以直接引用常量。

/** @typedef {import('../../src/types.ts').Choice} Choice */
/** @typedef {import('../../src/types.ts').Question} Question */
/** @typedef {import('../../src/types.ts').SurveyDocument} SurveyDocument */
/** @typedef {Question & { type: 'single_choice'; options: Choice[] }} SingleChoiceQuestion */
/** @typedef {Question & { type: 'multiple_choice'; options: Choice[]; min_choices: number; max_choices: number }} MultipleChoiceQuestion */
/** @typedef {Question & { type: 'text'; max_length: number }} TextQuestion */
/** @typedef {Question & { type: 'textarea'; max_length: number }} TextareaQuestion */
/** @typedef {Question & { type: 'number'; integer: boolean; min: number | null; max: number | null }} NumberQuestion */
/** @typedef {Question & { type: 'rating'; min: number; max: number; min_label: string; max_label: string }} RatingQuestion */

/** 全部为合法的 v4 UUID，同一构造器多次调用复用同一身份。 */
const FIXED_IDS = Object.freeze({
  question: Object.freeze({
    single_choice: '00000000-0000-4000-8000-000000000001',
    multiple_choice: '00000000-0000-4000-8000-000000000002',
    text: '00000000-0000-4000-8000-000000000003',
    textarea: '00000000-0000-4000-8000-000000000004',
    number: '00000000-0000-4000-8000-000000000005',
    rating: '00000000-0000-4000-8000-000000000006',
  }),
  option: Object.freeze({
    a: '00000000-0000-4000-8000-000000000101',
    b: '00000000-0000-4000-8000-000000000102',
    c: '00000000-0000-4000-8000-000000000103',
    d: '00000000-0000-4000-8000-000000000104',
  }),
})

/**
 * 全部题目共用的身份、文案与必答字段；`fields` 为题型专属字段，`overrides` 最后合并。
 * @template {Question['type']} T
 * @template {object} F
 * @template {object} O
 * @param {string} id
 * @param {string} title
 * @param {T} type
 * @param {F} fields
 * @param {O} overrides
 * @returns {{ id: string; title: string; required: boolean; type: T } & F & O}
 */
function fixedQuestion(id, title, type, fields, overrides) {
  return { id, title, required: true, type, ...fields, ...overrides }
}

/**
 * @param {Partial<SingleChoiceQuestion>} [overrides]
 * @returns {SingleChoiceQuestion}
 */
export function singleChoiceQuestion(overrides = {}) {
  return fixedQuestion(
    FIXED_IDS.question.single_choice,
    '单选题',
    'single_choice',
    {
      options: [
        { id: FIXED_IDS.option.a, label: '甲' },
        { id: FIXED_IDS.option.b, label: '乙' },
      ],
    },
    overrides,
  )
}

/**
 * @param {Partial<MultipleChoiceQuestion>} [overrides]
 * @returns {MultipleChoiceQuestion}
 */
export function multipleChoiceQuestion(overrides = {}) {
  return fixedQuestion(
    FIXED_IDS.question.multiple_choice,
    '多选题',
    'multiple_choice',
    {
      options: [
        { id: FIXED_IDS.option.c, label: '丙' },
        { id: FIXED_IDS.option.d, label: '丁' },
      ],
      min_choices: 1,
      max_choices: 2,
    },
    overrides,
  )
}

/**
 * @param {Partial<TextQuestion>} [overrides]
 * @returns {TextQuestion}
 */
export function textQuestion(overrides = {}) {
  return fixedQuestion(FIXED_IDS.question.text, '单行文本', 'text', { max_length: 200 }, overrides)
}

/**
 * @param {Partial<TextareaQuestion>} [overrides]
 * @returns {TextareaQuestion}
 */
export function textareaQuestion(overrides = {}) {
  return fixedQuestion(
    FIXED_IDS.question.textarea,
    '多行文本',
    'textarea',
    {
      max_length: 1000,
    },
    overrides,
  )
}

/**
 * @param {Partial<NumberQuestion>} [overrides]
 * @returns {NumberQuestion}
 */
export function numberQuestion(overrides = {}) {
  return fixedQuestion(
    FIXED_IDS.question.number,
    '数字题',
    'number',
    {
      integer: false,
      min: null,
      max: null,
    },
    overrides,
  )
}

/**
 * @param {Partial<RatingQuestion>} [overrides]
 * @returns {RatingQuestion}
 */
export function ratingQuestion(overrides = {}) {
  return fixedQuestion(
    FIXED_IDS.question.rating,
    '评分题',
    'rating',
    {
      min: 1,
      max: 5,
      min_label: '很不满意',
      max_label: '非常满意',
    },
    overrides,
  )
}

/**
 * 最小合法问卷：只固定与逻辑无关的文案字段。
 * @param {Question[]} questions
 * @param {Partial<SurveyDocument>} [overrides]
 * @returns {SurveyDocument}
 */
export function surveyDocument(questions, overrides = {}) {
  return {
    title: '测试问卷',
    description: '用于前端领域测试。',
    purpose: '验证模块契约。',
    thank_you: '感谢参与。',
    questions,
    ...overrides,
  }
}
