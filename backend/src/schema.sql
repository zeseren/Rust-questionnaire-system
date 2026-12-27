CREATE TABLE users (
    id uuid PRIMARY KEY,
    username varchar(32) NOT NULL UNIQUE,
    password_hash text NOT NULL,
    role text NOT NULL CHECK (role IN ('user', 'admin')),
    disabled boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL
);
CREATE INDEX users_created ON users(created_at DESC, id DESC);
CREATE TABLE sessions (
    id_hash text PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX sessions_user ON sessions(user_id);
CREATE INDEX sessions_expiry ON sessions(expires_at);

CREATE TABLE surveys (
    id uuid PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES users(id),
    status text NOT NULL CHECK (status IN ('unpublished', 'collecting', 'closed', 'archived')),
    mode text CHECK (mode IN ('anonymous', 'login_once')),
    open_at timestamptz,
    deadline timestamptz,
    max_responses integer CHECK (max_responses IS NULL OR (max_responses >= 1 AND max_responses <= 1000000)),
    complete_count integer NOT NULL DEFAULT 0 CHECK (complete_count >= 0),
    access_code_hash text CHECK (access_code_hash IS NULL OR char_length(access_code_hash) = 64),
    is_public boolean NOT NULL DEFAULT false,
    category text CHECK (category IN ('course_feedback', 'event_signup', 'academic_research', 'campus_life', 'self_assessment')),
    taken_down boolean NOT NULL DEFAULT false,
    draft jsonb NOT NULL CHECK (jsonb_typeof(draft) = 'object'),
    revision bigint NOT NULL CHECK (revision > 0),
    current_version_id uuid,
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL,
    CHECK (open_at IS NULL OR deadline IS NULL OR open_at < deadline),
    CHECK (NOT is_public OR category IS NOT NULL),
    CHECK ((status = 'unpublished' AND current_version_id IS NULL)
        OR (status <> 'unpublished' AND current_version_id IS NOT NULL AND mode IS NOT NULL))
);
CREATE INDEX surveys_owner_created ON surveys(owner_id, created_at DESC, id DESC);
CREATE INDEX surveys_owner_updated ON surveys(owner_id, updated_at DESC, id DESC);
CREATE INDEX surveys_created ON surveys(created_at DESC, id DESC);
-- 校园问卷广场专属部分索引：只索引公开收录、未下架且处于回收态的活跃问卷
CREATE INDEX surveys_plaza ON surveys(category, updated_at DESC, id DESC)
    WHERE is_public = true AND taken_down = false AND status = 'collecting';
CREATE TABLE versions (
    id uuid PRIMARY KEY,
    survey_id uuid NOT NULL REFERENCES surveys(id),
    number integer NOT NULL CHECK (number > 0),
    document jsonb NOT NULL CHECK (jsonb_typeof(document) = 'object'),
    published_at timestamptz NOT NULL,
    UNIQUE (survey_id, number),
    UNIQUE (survey_id, id)
);
ALTER TABLE surveys ADD CONSTRAINT survey_current_version
    FOREIGN KEY (id, current_version_id) REFERENCES versions(survey_id, id);

-- 一条记录包含整份已校验答案及成功幂等记录，写入天然原子，不会留下半份答卷。
CREATE TABLE responses (
    id uuid PRIMARY KEY,
    survey_id uuid NOT NULL REFERENCES surveys(id),
    version_id uuid NOT NULL,
    respondent_id uuid REFERENCES users(id),
    scope text NOT NULL,
    key_hash text NOT NULL,
    payload_hash text NOT NULL,
    answers jsonb NOT NULL CHECK (jsonb_typeof(answers) = 'object'),
    outcome text NOT NULL CHECK (outcome IN ('complete', 'screen_out')),
    question_states jsonb NOT NULL CHECK (jsonb_typeof(question_states) = 'object'),
    channel varchar(32) CHECK (channel IS NULL OR (char_length(btrim(channel)) > 0 AND channel !~ '[[:cntrl:]]')),
    duration_ms bigint CHECK (duration_ms IS NULL OR (duration_ms >= 0 AND duration_ms <= 604800000)),
    submitted_at timestamptz NOT NULL,
    FOREIGN KEY (survey_id, version_id) REFERENCES versions(survey_id, id),
    UNIQUE (survey_id, scope, key_hash),
    CHECK ((respondent_id IS NULL AND scope = 'anonymous')
        OR (respondent_id IS NOT NULL AND scope = respondent_id::text))
);
-- NULL 不参与限次；匿名模式不假装能够识别同一自然人。
CREATE UNIQUE INDEX responses_once_per_account ON responses(survey_id, respondent_id)
    WHERE respondent_id IS NOT NULL;
CREATE INDEX responses_version_time ON responses(survey_id, version_id, submitted_at, id);
CREATE INDEX responses_version_outcome_time ON responses(survey_id, version_id, outcome, submitted_at, id);
CREATE INDEX responses_version_channel_time ON responses(survey_id, version_id, channel, submitted_at, id)
    WHERE channel IS NOT NULL;
CREATE INDEX responses_version_duration_time ON responses(survey_id, version_id, duration_ms, submitted_at, id);

CREATE TABLE audits (
    id uuid PRIMARY KEY,
    actor_id uuid NOT NULL REFERENCES users(id),
    action text NOT NULL CHECK (action IN ('disable_user', 'enable_user', 'take_down', 'restore_survey')),
    target_id uuid NOT NULL,
    reason varchar(500) NOT NULL CHECK (char_length(btrim(reason)) > 0),
    created_at timestamptz NOT NULL
);
CREATE INDEX audits_created ON audits(created_at DESC, id DESC);
