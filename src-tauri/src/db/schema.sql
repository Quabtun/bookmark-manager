-- =============================================================================
-- 书签管理器 SQLite Schema（v1）
--
-- 约定：
--   * 时间一律 Unix 毫秒（INTEGER），与前端 Date.now() 同源；
--   * 布尔一律 INTEGER 0/1；
--   * 结构化但稀疏的字段（geo / whois）存 JSON 文本，读写两侧透明；
--   * `extra` 保存前端传入的未知字段，保证往返无损（绝不静默丢键）；
--   * 所有 DDL 幂等，可重复执行。
-- =============================================================================

CREATE TABLE IF NOT EXISTS categories (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL DEFAULT '',
    icon        TEXT NOT NULL DEFAULT '',
    color       TEXT NOT NULL DEFAULT '',
    parent_id   TEXT REFERENCES categories(id) ON DELETE SET NULL,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    tags        TEXT NOT NULL DEFAULT '[]',   -- JSON 数组，保留分类预设标签语义
    manual      INTEGER NOT NULL DEFAULT 0,
    origin      TEXT,
    created_at  INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0,
    extra       TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS idx_categories_parent ON categories(parent_id);
CREATE INDEX IF NOT EXISTS idx_categories_order  ON categories(sort_order);

CREATE TABLE IF NOT EXISTS bookmarks (
    id                      TEXT PRIMARY KEY,
    url                     TEXT NOT NULL,
    title                   TEXT NOT NULL DEFAULT '',
    description             TEXT NOT NULL DEFAULT '',
    icon                    TEXT,                       -- favicon 文件名 / data url
    category_id             TEXT REFERENCES categories(id) ON DELETE SET NULL,
    manual_category_id      TEXT,
    manual_set              INTEGER NOT NULL DEFAULT 0,
    auto_category_suggested TEXT,
    notes                   TEXT NOT NULL DEFAULT '',
    preview_hash            TEXT,
    status                  TEXT NOT NULL DEFAULT 'unknown',
    status_checked_at       INTEGER,
    geo                     TEXT,                       -- JSON
    whois                   TEXT,                       -- JSON
    open_count              INTEGER NOT NULL DEFAULT 0,
    last_opened_at          INTEGER,
    screenshot              TEXT,
    recycled                INTEGER NOT NULL DEFAULT 0,
    recycled_at             TEXT,                       -- ISO 字符串（与前端一致）
    read_status             TEXT,
    archived                INTEGER NOT NULL DEFAULT 0,
    pinned                  INTEGER NOT NULL DEFAULT 0,
    sort_order              INTEGER NOT NULL DEFAULT 0,
    created_at              INTEGER NOT NULL DEFAULT 0,
    added_at                INTEGER NOT NULL DEFAULT 0,
    updated_at              INTEGER NOT NULL DEFAULT 0,
    extra                   TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS idx_bookmarks_category ON bookmarks(category_id);
CREATE INDEX IF NOT EXISTS idx_bookmarks_status   ON bookmarks(status);
CREATE INDEX IF NOT EXISTS idx_bookmarks_flags    ON bookmarks(recycled, archived);
CREATE INDEX IF NOT EXISTS idx_bookmarks_added    ON bookmarks(added_at DESC);
CREATE INDEX IF NOT EXISTS idx_bookmarks_pinned   ON bookmarks(pinned DESC, sort_order ASC, added_at DESC);
CREATE INDEX IF NOT EXISTS idx_bookmarks_url      ON bookmarks(url);

CREATE TABLE IF NOT EXISTS tags (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS bookmark_tags (
    bookmark_id TEXT NOT NULL REFERENCES bookmarks(id) ON DELETE CASCADE,
    tag_id      INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (bookmark_id, tag_id)
);

CREATE INDEX IF NOT EXISTS idx_bookmark_tags_tag ON bookmark_tags(tag_id);

-- -----------------------------------------------------------------------------
-- FTS5：trigram 分词器，天然支持中文子串检索（无需额外分词服务）。
-- 独立表（非 external content）：tags / pinyin 是聚合列，无法用触发器同步，
-- 统一由 DAL 在同一事务内维护，保证与主表强一致。
-- -----------------------------------------------------------------------------
CREATE VIRTUAL TABLE IF NOT EXISTS bookmark_fts USING fts5(
    bookmark_id UNINDEXED,
    title,
    url,
    description,
    notes,
    tags,
    pinyin,
    tokenize = 'trigram'
);

-- 通用 KV：settings / 凭证 / Cookie / 分类环境 / 布局状态等文档型数据。
CREATE TABLE IF NOT EXISTS kv (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at INTEGER NOT NULL DEFAULT 0
);

-- 分类映射快照（自动分类前存档 / 手动存档）。
CREATE TABLE IF NOT EXISTS snapshots (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL DEFAULT '',
    kind       TEXT NOT NULL DEFAULT 'manual',
    count      INTEGER NOT NULL DEFAULT 0,
    mapping    TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_snapshots_created ON snapshots(created_at DESC);

-- -----------------------------------------------------------------------------
-- 后台作业：任务与逐条断点。
-- 逐条持久化是「暂停 / 取消 / 断点续传」的基础：每个 item 完成即落库，
-- 重启后只需重新调度 status = 'pending' 的条目。
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS jobs (
    id          TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,                 -- favicon | preview | validate | geo
    status      TEXT NOT NULL,                 -- pending|running|paused|canceled|completed|failed
    total       INTEGER NOT NULL DEFAULT 0,
    done        INTEGER NOT NULL DEFAULT 0,
    failed      INTEGER NOT NULL DEFAULT 0,
    skipped     INTEGER NOT NULL DEFAULT 0,
    concurrency INTEGER NOT NULL DEFAULT 6,
    error       TEXT,
    created_at  INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_jobs_created ON jobs(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_jobs_status  ON jobs(status);

-- 任务日志：持久化最近 100 条，重启后 paused / completed 任务仍可查看真实历史。
CREATE TABLE IF NOT EXISTS job_logs (
    job_id  TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    seq     INTEGER NOT NULL,
    ts      INTEGER NOT NULL DEFAULT 0,
    level   TEXT NOT NULL DEFAULT 'info',
    message TEXT NOT NULL DEFAULT '',
    PRIMARY KEY(job_id, seq)
);

CREATE INDEX IF NOT EXISTS idx_job_logs_job ON job_logs(job_id, seq);

CREATE TABLE IF NOT EXISTS job_items (
    job_id      TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    item_key    TEXT NOT NULL,
    bookmark_id TEXT,
    url         TEXT NOT NULL DEFAULT '',
    status      TEXT NOT NULL DEFAULT 'pending', -- pending|running|done|failed|skipped|canceled
    result      TEXT,
    attempts    INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (job_id, item_key)
);

CREATE INDEX IF NOT EXISTS idx_job_items_pending ON job_items(job_id, status);

-- -----------------------------------------------------------------------------
-- 离线正文归档（Reader Mode）。
-- 正文由 Rust 侧抓取并做可读性提取，前端只消费纯文本；FTS 独立索引正文。
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS article_contents (
    bookmark_id TEXT PRIMARY KEY REFERENCES bookmarks(id) ON DELETE CASCADE,
    url         TEXT NOT NULL DEFAULT '',
    title       TEXT NOT NULL DEFAULT '',
    excerpt     TEXT NOT NULL DEFAULT '',
    content     TEXT NOT NULL DEFAULT '',
    word_count  INTEGER NOT NULL DEFAULT 0,
    fetched_at  INTEGER NOT NULL DEFAULT 0,
    extra       TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS idx_article_fetched ON article_contents(fetched_at DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS article_fts USING fts5(
    bookmark_id UNINDEXED,
    title,
    content,
    tokenize = 'trigram'
);

-- -----------------------------------------------------------------------------
-- 私密保险箱：锁定时把书签整行加密后移出主表（日常不可见），解锁时事务恢复。
-- payload 为 AES-256-GCM 密文（密钥由主密码 PBKDF2 派生，不落盘）。
-- -----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS vault_items (
    bookmark_id TEXT PRIMARY KEY,
    category_id TEXT,
    payload     TEXT NOT NULL,
    created_at  INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_vault_category ON vault_items(category_id);


