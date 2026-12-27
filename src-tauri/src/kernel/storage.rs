//! SQLite 存储（内核 7 项之一；§6 数据模型 / §4.10.3 卸载两模式 / 零残留）。
//!
//! 表结构以规格 §6 为准（10 张表 + 2 索引）。插件独立配置域用 `kv(ns,key,value)`：
//! `ns` 即 `plugin_id`，卸载「彻底删除」时整域清空（`wipe_namespace`），
//! 「禁用」不动配置（§4.10.3 两模式）。
//!
//! 迁移：`PRAGMA user_version` 递增，禁止破坏性改列（§6 迁移策略）。
use crate::kernel::error::KernelError;
use rusqlite::{Connection, OptionalExtension};
use std::path::{Path, PathBuf};

/// 当前 schema 版本。新增列/表时 +1，并在 [`MIGRATIONS`] 追加一步。
pub const SCHEMA_VERSION: i64 = 1;

/// v1 全量建表（§6 原样列名，供 source_item/epg/download/离线库/阅读/翻译缓存使用）。
const V1: &str = r#"
CREATE TABLE IF NOT EXISTS kv (
    ns TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
    PRIMARY KEY (ns, key));

CREATE TABLE IF NOT EXISTS source (
    id INTEGER PRIMARY KEY, name TEXT NOT NULL, plugin_id TEXT,
    source_type TEXT CHECK(source_type IN ('live','vod','series')),
    url TEXT, auth TEXT, headers TEXT, cache_expire_at INTEGER,
    plugin_opt TEXT, created_at INTEGER, updated_at INTEGER);

CREATE TABLE IF NOT EXISTS source_item (
    id INTEGER PRIMARY KEY, source_id INTEGER NOT NULL, title TEXT,
    media_type TEXT, url TEXT, thumb TEXT, category TEXT,
    need_resolve INTEGER DEFAULT 0, resolve_ref TEXT, headers TEXT,
    meta TEXT, epg_id TEXT, xtream_type TEXT, xtream_id TEXT);
CREATE INDEX IF NOT EXISTS idx_item_source ON source_item(source_id, category);

CREATE TABLE IF NOT EXISTS download_task (
    id INTEGER PRIMARY KEY, task_uuid TEXT UNIQUE, source_item_id INTEGER,
    plugin_id TEXT, title TEXT, thumb TEXT, url TEXT, headers TEXT,
    save_path TEXT, total_size INTEGER, downloaded INTEGER, speed REAL,
    status TEXT CHECK(status IN ('pending','running','paused','error')),
    error_msg TEXT, opt TEXT, created_at INTEGER, updated_at INTEGER);

CREATE TABLE IF NOT EXISTS offline_media (
    id INTEGER PRIMARY KEY, task_uuid TEXT, source_id INTEGER, source_item_id INTEGER,
    title TEXT, thumb TEXT, local_path TEXT, meta TEXT, created_at INTEGER);

CREATE TABLE IF NOT EXISTS epg (
    id INTEGER PRIMARY KEY, epg_channel_id TEXT, channel_name TEXT,
    title TEXT, description TEXT, start_ts INTEGER, stop_ts INTEGER, icon TEXT,
    UNIQUE(epg_channel_id, start_ts));
CREATE INDEX IF NOT EXISTS idx_epg_time ON epg(start_ts, stop_ts);

CREATE TABLE IF NOT EXISTS plugin_config (
    plugin_id TEXT PRIMARY KEY, config TEXT NOT NULL, updated_at INTEGER);

CREATE TABLE IF NOT EXISTS book_progress (
    book_id TEXT, chapter_id TEXT, offset INTEGER, updated_at INTEGER,
    PRIMARY KEY(book_id, chapter_id));

CREATE TABLE IF NOT EXISTS translation_cache (
    cache_key TEXT PRIMARY KEY, source TEXT, src_lang TEXT, target_lang TEXT,
    result TEXT, hint TEXT, created_at INTEGER);

CREATE TABLE IF NOT EXISTS favorite (
    id INTEGER PRIMARY KEY, item_id INTEGER, kind TEXT, note TEXT, tags TEXT,
    created_at INTEGER);

CREATE TABLE IF NOT EXISTS history (
    id INTEGER PRIMARY KEY, item_id INTEGER, kind TEXT, progress REAL, visited_at INTEGER);
"#;

/// 迁移步：第 n 步把 user_version 从 n-1 推到 n。
const MIGRATIONS: &[&str] = &[V1];

pub struct Storage {
    conn: Connection,
}

/// `epg` 的一行（§6 唯一键 `(epg_channel_id, start_ts)`）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EpgRow {
    pub channel_id: String,
    pub channel_name: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub start_ms: i64,
    pub stop_ms: i64,
    pub icon: Option<String>,
}

/// `translation_cache` 的一行（D4 单主 LRU 的落盘形态）。
/// `hint` 存产出该译文的 backend 名（"local-hymt3"/"online-openai"）；`source` 是原文。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranslationCacheRow {
    pub key: String,
    pub source: String,
    pub src_lang: String,
    pub target_lang: String,
    pub result: String,
    pub hint: String,
    pub created_at: i64,
}

impl TranslationCacheRow {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TranslationCacheRow> {
        Ok(TranslationCacheRow {
            key: r.get(0)?,
            source: r.get(1)?,
            src_lang: r.get(2)?,
            target_lang: r.get(3)?,
            result: r.get(4)?,
            hint: r.get(5)?,
            created_at: r.get(6)?,
        })
    }

    /// 给 Host 命令/壳侧回包用的 JSON（字段名与 `backend_router` 的记录一一对应）。
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "key": self.key,
            "source": self.source,
            "from": self.src_lang,
            "to": self.target_lang,
            "result": self.result,
            "backend": self.hint,
            "createdAt": self.created_at,
        })
    }
}

/// `source_item` 的一行（标准条目流转：插件输出 → 调度器校验 → 入库）。
#[derive(Debug, Clone, Default)]
pub struct SourceItemRow {
    pub source_id: i64,
    pub title: String,
    pub media_type: String,
    pub url: Option<String>,
    pub thumb: Option<String>,
    pub category: Option<String>,
    pub need_resolve: bool,
    pub resolve_ref: Option<String>,
    pub headers: Option<String>,
    pub meta: Option<String>,
    pub epg_id: Option<String>,
    pub xtream_type: Option<String>,
    pub xtream_id: Option<String>,
}

impl Storage {
    pub fn open_in_memory() -> Result<Self, KernelError> {
        let conn = Connection::open_in_memory().map_err(|e| KernelError::Storage(e.to_string()))?;
        let mut s = Self { conn };
        s.migrate()?;
        Ok(s)
    }

    /// 打开**磁盘上**的库（L1 持久化）。目录不存在时自动建；打开即迁移到最新 schema。
    ///
    /// 与 [`Self::open_in_memory`] 的唯一语义差别是落点：后者进程退出即消失，
    /// 只能做单测与「打开失败时的降级兜底」。任何要跨启动活下来的数据（用户设置、
    /// 节目单、插件配置）都必须走这里，否则就是「看起来存了、退出就没了」。
    pub fn open(path: &Path) -> Result<Self, KernelError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| KernelError::Storage(format!("create dir {}: {e}", dir.display())))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| KernelError::Storage(format!("open {}: {e}", path.display())))?;
        Self::tune(&conn)?;
        let mut s = Self { conn };
        s.migrate()?;
        Ok(s)
    }

    /// 磁盘库的连接参数。三处都不是可选项：
    ///
    /// - `journal_mode=WAL`：读不阻塞写，播放页 100ms 快照查库时不会被设置页的一次写卡住；
    /// - `synchronous=NORMAL`：WAL 下进程崩溃不丢已提交事务（掉电最多丢最后一笔），
    ///   比 FULL 少一次 fsync，对「改个主题就落盘」这种高频小写更合适；
    /// - `busy_timeout=5000`：三壳同机并存时（桌面壳 + Qt6 壳同时开着）另一进程持锁
    ///   期间等待而不是立刻 SQLITE_BUSY，否则用户看到的是「设置存不下」。
    fn tune(conn: &Connection) -> Result<(), KernelError> {
        // `PRAGMA journal_mode=WAL` 会返回一行，必须用 query_row 而不是 execute。
        let mode: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
            .map_err(|e| KernelError::Storage(format!("wal: {e}")))?;
        debug_assert_eq!(mode.to_lowercase(), "wal");
        conn.execute_batch(
            "PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000; PRAGMA foreign_keys=ON;",
        )
        .map_err(|e| KernelError::Storage(format!("pragmas: {e}")))?;
        Ok(())
    }

    /// 版本化迁移：只走未应用过的步骤，幂等（重复 open 不重复建）。
    pub fn migrate(&mut self) -> Result<i64, KernelError> {
        let mut v: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        while (v as usize) < MIGRATIONS.len() {
            let step = MIGRATIONS[v as usize];
            self.conn
                .execute_batch(step)
                .map_err(|e| KernelError::Storage(format!("migrate v{}: {e}", v + 1)))?;
            v += 1;
            self.conn
                .execute_batch(&format!("PRAGMA user_version = {v}"))
                .map_err(|e| KernelError::Storage(e.to_string()))?;
        }
        Ok(v)
    }

    pub fn schema_version(&self) -> Result<i64, KernelError> {
        self.conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 表清单（门禁核对 §6 十张表是否齐）。
    pub fn tables(&self) -> Result<Vec<String>, KernelError> {
        let mut st = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    pub fn indexes(&self) -> Result<Vec<String>, KernelError> {
        let mut st = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type='index' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    // ---- 插件独立配置域（ns = plugin_id）----
    pub fn ns_set(&self, ns: &str, key: &str, value: &str) -> Result<(), KernelError> {
        self.conn
            .execute(
                "INSERT INTO kv(ns,key,value) VALUES(?1,?2,?3)
                 ON CONFLICT(ns,key) DO UPDATE SET value=excluded.value",
                rusqlite::params![ns, key, value],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(())
    }

    /// 事务内读-改-写 `kv(ns,key)`，用于跨进程共享账本等需要串行化的场景。
    ///
    /// `BEGIN IMMEDIATE` 在事务开始时就拿写锁（配合 `busy_timeout=5000` 等待），
    /// 而不是先各读各的再写——后者在多开时会把另一进程的新值整份覆盖掉。
    /// 闭包只处理 `Option<&str> -> Result<String, KernelError>`，内核层不依赖业务结构；
    /// 返回新写入的值，闭包出错或 COMMIT 出错都由 RAII 事务回滚且保持原值不变。
    pub fn ns_consume(
        &self,
        ns: &str,
        key: &str,
        f: impl FnOnce(Option<&str>) -> Result<String, KernelError>,
    ) -> Result<String, KernelError> {
        // `Transaction` 默认 DropBehavior::Rollback：闭包失败或 `commit()` 失败时
        // Drop 都会执行 ROLLBACK，杜绝事务悬挂导致复用连接后续 BEGIN IMMEDIATE 永久失败。
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(|e| KernelError::Storage(format!("begin: {e}")))?;
        let raw = self.ns_get(ns, key)?;
        let next = f(raw.as_deref())?;
        self.ns_set(ns, key, &next)?;
        tx.commit()
            .map_err(|e| KernelError::Storage(format!("commit: {e}")))?;
        Ok(next)
    }

    pub fn ns_get(&self, ns: &str, key: &str) -> Result<Option<String>, KernelError> {
        let mut st = self
            .conn
            .prepare("SELECT value FROM kv WHERE ns=?1 AND key=?2")
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let mut rows = st
            .query(rusqlite::params![ns, key])
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        if let Ok(Some(r)) = rows.next() {
            let v: String = r.get(0).map_err(|e| KernelError::Storage(e.to_string()))?;
            return Ok(Some(v));
        }
        Ok(None)
    }

    pub fn ns_count(&self, ns: &str) -> Result<usize, KernelError> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM kv WHERE ns=?1",
                rusqlite::params![ns],
                |r| r.get::<_, i64>(0),
            )
            .map(|v| v as usize)
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 删一个键。返回 `true` = 真删掉了一行（不存在不算错：调用方多是「恢复默认」，
    /// 本来就可能是空的）。与 `wipe_namespace` 的分界：这个是清一个键，那个清整域。
    pub fn ns_del(&self, ns: &str, key: &str) -> Result<bool, KernelError> {
        let n = self
            .conn
            .execute(
                "DELETE FROM kv WHERE ns=?1 AND key=?2",
                rusqlite::params![ns, key],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(n > 0)
    }

    /// 彻底删除：清该插件独立配置域，返回清除条数（§4.10.3）。
    pub fn wipe_namespace(&self, ns: &str) -> Result<usize, KernelError> {
        self.conn
            .execute("DELETE FROM kv WHERE ns=?1", rusqlite::params![ns])
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    // ---- translation_cache 域（D4 单主 LRU 落盘；v1 表已存在，只补读写口）----
    //
    // 落盘是「缓存」不是「用户数据」：写入口只有 `translation_cache_put`/`delete`/`clear`，
    // 读取按 `created_at` 升序回放成 LRU 顺序（越新越靠队尾）。任务命名空间（D8）
    // 直接体现在 `cache_key` 的 `{task}:` 前缀上，不另加列。

    pub fn translation_cache_put(&self, row: &TranslationCacheRow) -> Result<(), KernelError> {
        self.conn
            .execute(
                "INSERT INTO translation_cache(cache_key,source,src_lang,target_lang,result,hint,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(cache_key) DO UPDATE SET
                   source=excluded.source, src_lang=excluded.src_lang, target_lang=excluded.target_lang,
                   result=excluded.result, hint=excluded.hint, created_at=excluded.created_at",
                rusqlite::params![
                    row.key, row.source, row.src_lang, row.target_lang, row.result, row.hint, row.created_at
                ],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn translation_cache_get(
        &self,
        key: &str,
    ) -> Result<Option<TranslationCacheRow>, KernelError> {
        let mut st = self
            .conn
            .prepare(
                "SELECT cache_key,source,src_lang,target_lang,result,hint,created_at
                 FROM translation_cache WHERE cache_key=?1",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let mut rows = st
            .query(rusqlite::params![key])
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        match rows.next() {
            Ok(Some(r)) => Ok(Some(
                TranslationCacheRow::from_row(r)
                    .map_err(|e| KernelError::Storage(e.to_string()))?,
            )),
            _ => Ok(None),
        }
    }

    /// 最近的 `limit` 条，返回按 `created_at` **升序**（旧→新），调用方可顺序回放成 LRU。
    /// 同毫秒并列时按 `cache_key` 稳定排序，保证回灌顺序可复现。
    pub fn translation_cache_recent(
        &self,
        limit: usize,
    ) -> Result<Vec<TranslationCacheRow>, KernelError> {
        let limit = limit.max(1) as i64;
        let mut st = self
            .conn
            .prepare(
                "SELECT cache_key,source,src_lang,target_lang,result,hint,created_at
                 FROM translation_cache ORDER BY created_at DESC, cache_key DESC LIMIT ?1",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map(rusqlite::params![limit], TranslationCacheRow::from_row)
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let mut out: Vec<TranslationCacheRow> = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        out.reverse();
        Ok(out)
    }

    pub fn translation_cache_delete(&self, key: &str) -> Result<bool, KernelError> {
        let n = self
            .conn
            .execute(
                "DELETE FROM translation_cache WHERE cache_key=?1",
                rusqlite::params![key],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(n > 0)
    }

    pub fn translation_cache_clear(&self) -> Result<usize, KernelError> {
        self.conn
            .execute("DELETE FROM translation_cache", [])
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    pub fn translation_cache_count(&self) -> Result<usize, KernelError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM translation_cache", [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|v| v as usize)
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 只保留最新 `keep` 条（按写入时间，同毫秒按 key 稳定排序），返回删掉的条数。
    /// 启动回灌后调用：库容量与内存 LRU 上限保持一致。
    pub fn translation_cache_trim(&self, keep: usize) -> Result<usize, KernelError> {
        let keep = keep.max(1) as i64;
        self.conn
            .execute(
                "DELETE FROM translation_cache WHERE cache_key NOT IN (
                    SELECT cache_key FROM translation_cache
                    ORDER BY created_at DESC, cache_key DESC LIMIT ?1)",
                rusqlite::params![keep],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    // ---- source_item 域（§4.10.1 源条目流转）----
    pub fn put_source_item(&self, row: &SourceItemRow) -> Result<i64, KernelError> {
        self.conn
            .execute(
                "INSERT INTO source_item(source_id,title,media_type,url,thumb,category,
                   need_resolve,resolve_ref,headers,meta,epg_id,xtream_type,xtream_id)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                rusqlite::params![
                    row.source_id,
                    row.title,
                    row.media_type,
                    row.url,
                    row.thumb,
                    row.category,
                    row.need_resolve as i64,
                    row.resolve_ref,
                    row.headers,
                    row.meta,
                    row.epg_id,
                    row.xtream_type,
                    row.xtream_id,
                ],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// 按源 + 分类取条目（列表页读取；虚拟滚动在上层做，不在 SQL 分页）。
    pub fn source_items(
        &self,
        source_id: i64,
        category: Option<&str>,
    ) -> Result<Vec<SourceItemRow>, KernelError> {
        let mut st = self
            .conn
            .prepare(
                "SELECT source_id,title,media_type,url,thumb,category,need_resolve,
                        resolve_ref,headers,meta,epg_id,xtream_type,xtream_id
                 FROM source_item WHERE source_id=?1 AND (?2 IS NULL OR category=?2)
                 ORDER BY id",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map(rusqlite::params![source_id, category], |r| {
                Ok(SourceItemRow {
                    source_id: r.get(0)?,
                    title: r.get(1)?,
                    media_type: r.get(2)?,
                    url: r.get(3)?,
                    thumb: r.get(4)?,
                    category: r.get(5)?,
                    need_resolve: r.get::<_, i64>(6)? != 0,
                    resolve_ref: r.get(7)?,
                    headers: r.get(8)?,
                    meta: r.get(9)?,
                    epg_id: r.get(10)?,
                    xtream_type: r.get(11)?,
                    xtream_id: r.get(12)?,
                })
            })
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    pub fn count_source_items(&self, media_type: &str) -> Result<usize, KernelError> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM source_item WHERE media_type=?1",
                rusqlite::params![media_type],
                |r| r.get::<_, i64>(0),
            )
            .map(|v| v as usize)
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    // ---- epg 域（§6 唯一键 (epg_channel_id, start_ts)；重复导入走 upsert）----
    pub fn put_epg(
        &self,
        epg_channel_id: &str,
        channel_name: Option<&str>,
        title: &str,
        description: Option<&str>,
        start_ts: i64,
        stop_ts: i64,
        icon: Option<&str>,
    ) -> Result<(), KernelError> {
        self.conn
            .execute(
                "INSERT INTO epg(epg_channel_id,channel_name,title,description,start_ts,stop_ts,icon)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(epg_channel_id,start_ts) DO UPDATE SET
                   channel_name=excluded.channel_name,title=excluded.title,
                   description=excluded.description,stop_ts=excluded.stop_ts,icon=excluded.icon",
                rusqlite::params![epg_channel_id, channel_name, title, description, start_ts, stop_ts, icon],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn count_epg(&self) -> Result<usize, KernelError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM epg", [], |r| r.get::<_, i64>(0))
            .map(|v| v as usize)
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 清空整张节目单表，返回被删的行数。频道名也存在 epg 表里，
    /// 所以一张表删完内存投影与磁盘都不会留下频道残影。
    pub fn clear_epg(&self) -> Result<usize, KernelError> {
        let n = self
            .conn
            .execute("DELETE FROM epg", [])
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(n)
    }

    /// 单事务批量 upsert（S6）。整批要么全成要么全不成——XMLTV 导入
    /// 不能留下半份节目单；唯一键 `(epg_channel_id,start_ts)` 保证重复导入幂等。
    /// 返回实际写入的行数（含覆盖更新），不是"新增行数"。
    pub fn import_epg_batch(&self, rows: &[EpgRow]) -> Result<usize, KernelError> {
        if rows.is_empty() {
            return Ok(0);
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO epg(epg_channel_id,channel_name,title,description,start_ts,stop_ts,icon)
                     VALUES(?1,?2,?3,?4,?5,?6,?7)
                     ON CONFLICT(epg_channel_id,start_ts) DO UPDATE SET
                       channel_name=excluded.channel_name,title=excluded.title,
                       description=excluded.description,stop_ts=excluded.stop_ts,icon=excluded.icon",
                )
                .map_err(|e| KernelError::Storage(e.to_string()))?;
            for row in rows {
                stmt.execute(rusqlite::params![
                    row.channel_id,
                    row.channel_name,
                    row.title,
                    row.description,
                    row.start_ms,
                    row.stop_ms,
                    row.icon,
                ])
                .map_err(|e| KernelError::Storage(e.to_string()))?;
            }
        }
        tx.commit()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(rows.len())
    }

    /// 查询与窗口 `[start_ms, stop_ms)` 相交的节目（S6 网格按日取数）。
    /// 相交而非包含：跨零点节目在两天的网格里都要出现，由上层裁剪。
    pub fn epg_range(&self, start_ms: i64, stop_ms: i64) -> Result<Vec<EpgRow>, KernelError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT epg_channel_id,channel_name,title,description,start_ts,stop_ts,icon
                 FROM epg WHERE start_ts < ?1 AND stop_ts > ?2
                 ORDER BY epg_channel_id,start_ts",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![stop_ms, start_ms], |r| {
                Ok(EpgRow {
                    channel_id: r.get(0)?,
                    channel_name: r.get(1)?,
                    title: r.get(2)?,
                    description: r.get(3)?,
                    start_ms: r.get(4)?,
                    stop_ms: r.get(5)?,
                    icon: r.get(6)?,
                })
            })
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| KernelError::Storage(e.to_string()))?);
        }
        Ok(out)
    }

    /// 全量节目单（L1 启动回灌用）。按 `(channel_id, start_ts)` 排序，与
    /// [`Self::epg_range`] 同序，回灌后 `EpgData::grid_for_day` 的输入顺序与
    /// 库里的顺序一致——否则同一份数据在「首次导入」和「重启回灌」两条路径上
    /// 会排出不同的节目块，界面上看起来像数据变了。
    pub fn all_epg(&self) -> Result<Vec<EpgRow>, KernelError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT epg_channel_id,channel_name,title,description,start_ts,stop_ts,icon
                 FROM epg ORDER BY epg_channel_id,start_ts",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(EpgRow {
                    channel_id: r.get(0)?,
                    channel_name: r.get(1)?,
                    title: r.get(2)?,
                    description: r.get(3)?,
                    start_ms: r.get(4)?,
                    stop_ms: r.get(5)?,
                    icon: r.get(6)?,
                })
            })
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| KernelError::Storage(e.to_string()))?);
        }
        Ok(out)
    }

    // ---- download_task 域（S5：下载任务持久化）----
    /// 新建/更新下载任务（按 task_uuid 唯一键 upsert）。返回行 id。
    pub fn put_download_task(&self, row: &DownloadTaskRow) -> Result<i64, KernelError> {
        self.conn
            .execute(
                "INSERT INTO download_task(task_uuid,source_item_id,plugin_id,title,thumb,url,headers,
                   save_path,total_size,downloaded,speed,status,error_msg,opt,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
                 ON CONFLICT(task_uuid) DO UPDATE SET
                   source_item_id=excluded.source_item_id, plugin_id=excluded.plugin_id,
                   title=excluded.title, thumb=excluded.thumb, url=excluded.url,
                   headers=excluded.headers, save_path=excluded.save_path,
                   total_size=excluded.total_size, downloaded=excluded.downloaded,
                   speed=excluded.speed, status=excluded.status, error_msg=excluded.error_msg,
                   opt=excluded.opt, updated_at=excluded.updated_at",
                rusqlite::params![
                    row.task_uuid,
                    row.source_item_id,
                    row.plugin_id,
                    row.title,
                    row.thumb,
                    row.url,
                    row.headers,
                    row.save_path,
                    row.total_size,
                    row.downloaded,
                    row.speed,
                    row.status,
                    row.error_msg,
                    row.opt,
                    row.created_at,
                    row.updated_at,
                ],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        self.conn
            .query_row(
                "SELECT id FROM download_task WHERE task_uuid=?1",
                rusqlite::params![row.task_uuid],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    pub fn download_task(&self, task_uuid: &str) -> Result<Option<DownloadTaskRow>, KernelError> {
        self.conn
            .query_row(
                "SELECT task_uuid,source_item_id,plugin_id,title,thumb,url,headers,save_path,
                        total_size,downloaded,speed,status,error_msg,opt,created_at,updated_at
                 FROM download_task WHERE task_uuid=?1",
                rusqlite::params![task_uuid],
                map_download_task,
            )
            .optional()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    pub fn download_tasks(&self) -> Result<Vec<DownloadTaskRow>, KernelError> {
        let mut st = self
            .conn
            .prepare(
                "SELECT task_uuid,source_item_id,plugin_id,title,thumb,url,headers,save_path,
                        total_size,downloaded,speed,status,error_msg,opt,created_at,updated_at
                 FROM download_task ORDER BY created_at, task_uuid",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map([], map_download_task)
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 进度/状态更新（鉴权头等创建时固化，不在此覆盖）。返回是否命中任务。
    pub fn update_download_progress(
        &self,
        task_uuid: &str,
        downloaded: i64,
        speed: f64,
        status: &str,
        error_msg: Option<&str>,
    ) -> Result<bool, KernelError> {
        let changed = self
            .conn
            .execute(
                "UPDATE download_task SET downloaded=?1, speed=?2, status=?3, error_msg=?4,
                        updated_at=?5 WHERE task_uuid=?6",
                rusqlite::params![downloaded, speed, status, error_msg, now_secs(), task_uuid],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(changed > 0)
    }

    pub fn remove_download_task(&self, task_uuid: &str) -> Result<bool, KernelError> {
        let n = self
            .conn
            .execute(
                "DELETE FROM download_task WHERE task_uuid=?1",
                rusqlite::params![task_uuid],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(n > 0)
    }

    // ---- offline_media 域（S5：离线库 + 文件巡检）----
    pub fn put_offline_media(&self, row: &OfflineMediaRow) -> Result<i64, KernelError> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        // 同 task_uuid 视为同一媒体，先清旧行再插（避免重复条目）。
        tx.execute(
            "DELETE FROM offline_media WHERE task_uuid=?1",
            rusqlite::params![row.task_uuid],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;
        tx.execute(
            "INSERT INTO offline_media(task_uuid,source_id,source_item_id,title,thumb,local_path,meta,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            rusqlite::params![
                row.task_uuid,
                row.source_id,
                row.source_item_id,
                row.title,
                row.thumb,
                row.local_path,
                row.meta,
                row.created_at,
            ],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;
        let id = tx.last_insert_rowid();
        tx.commit()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(id)
    }

    pub fn offline_medias(&self) -> Result<Vec<OfflineMediaRow>, KernelError> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id,task_uuid,source_id,source_item_id,title,thumb,local_path,meta,created_at
                 FROM offline_media ORDER BY created_at, id",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map([], map_offline_media)
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    pub fn remove_offline_media(&self, id: i64) -> Result<bool, KernelError> {
        let n = self
            .conn
            .execute(
                "DELETE FROM offline_media WHERE id=?1",
                rusqlite::params![id],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(n > 0)
    }

    /// 下载完成：同一事务内从 download_task 移入 offline_media（task_uuid 保留供追溯）。
    pub fn complete_download(
        &self,
        task_uuid: &str,
        local_path: &str,
        meta: Option<&str>,
    ) -> Result<i64, KernelError> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let task: DownloadTaskRow = tx
            .query_row(
                "SELECT task_uuid,source_item_id,plugin_id,title,thumb,url,headers,save_path,
                        total_size,downloaded,speed,status,error_msg,opt,created_at,updated_at
                 FROM download_task WHERE task_uuid=?1",
                rusqlite::params![task_uuid],
                map_download_task,
            )
            .optional()
            .map_err(|e| KernelError::Storage(e.to_string()))?
            .ok_or_else(|| KernelError::Storage(format!("download task not found: {task_uuid}")))?;
        let source_id: Option<i64> = match task.source_item_id {
            Some(item_id) => tx
                .query_row(
                    "SELECT source_id FROM source_item WHERE id=?1",
                    rusqlite::params![item_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| KernelError::Storage(e.to_string()))?,
            None => None,
        };
        tx.execute(
            "DELETE FROM offline_media WHERE task_uuid=?1",
            rusqlite::params![task_uuid],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;
        tx.execute(
            "INSERT INTO offline_media(task_uuid,source_id,source_item_id,title,thumb,local_path,meta,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            rusqlite::params![
                task.task_uuid,
                source_id,
                task.source_item_id,
                task.title,
                task.thumb,
                local_path,
                meta,
                now_secs(),
            ],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "DELETE FROM download_task WHERE task_uuid=?1",
            rusqlite::params![task_uuid],
        )
        .map_err(|e| KernelError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(id)
    }

    /// 离线库文件巡检：存在性、大小（meta.bytes）、孤儿引用。
    /// 文件系统通过 `probe` 注入，测试可用固定桩，不依赖真机磁盘。
    pub fn inspect_offline(&self, probe: &dyn FileProbe) -> Result<InspectionReport, KernelError> {
        let medias = self.offline_medias()?;
        let mut report = InspectionReport {
            checked: medias.len(),
            ..Default::default()
        };
        for m in &medias {
            if !probe.exists(&m.local_path) {
                report.missing.push(m.local_path.clone());
                continue;
            }
            if let Some(expected) = m.expected_bytes() {
                if let Some(actual) = probe.size(&m.local_path) {
                    if actual != expected {
                        report.size_mismatch.push(SizeMismatch {
                            path: m.local_path.clone(),
                            expected,
                            actual,
                        });
                    }
                }
            }
            if let Some(item_id) = m.source_item_id {
                let found = self
                    .conn
                    .query_row(
                        "SELECT 1 FROM source_item WHERE id=?1",
                        rusqlite::params![item_id],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(|e| KernelError::Storage(e.to_string()))?;
                if found.is_none() {
                    report
                        .orphans
                        .push(format!("offline_media#{}:source_item#{item_id}", m.id));
                }
            }
        }
        // 下载任务中指向已不存在源条目的也算孤儿（清理候选）。
        for t in self.download_tasks()? {
            if let Some(item_id) = t.source_item_id {
                let found = self
                    .conn
                    .query_row(
                        "SELECT 1 FROM source_item WHERE id=?1",
                        rusqlite::params![item_id],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(|e| KernelError::Storage(e.to_string()))?;
                if found.is_none() {
                    report.orphans.push(format!(
                        "download_task:{}:source_item#{item_id}",
                        t.task_uuid
                    ));
                }
            }
        }
        Ok(report)
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn map_download_task(r: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadTaskRow> {
    Ok(DownloadTaskRow {
        task_uuid: r.get(0)?,
        source_item_id: r.get(1)?,
        plugin_id: r.get(2)?,
        title: r.get(3)?,
        thumb: r.get(4)?,
        url: r.get(5)?,
        headers: r.get(6)?,
        save_path: r.get(7)?,
        total_size: r.get(8)?,
        downloaded: r.get(9)?,
        speed: r.get(10)?,
        status: r.get(11)?,
        error_msg: r.get(12)?,
        opt: r.get(13)?,
        created_at: r.get(14)?,
        updated_at: r.get(15)?,
    })
}

fn map_offline_media(r: &rusqlite::Row<'_>) -> rusqlite::Result<OfflineMediaRow> {
    Ok(OfflineMediaRow {
        id: r.get(0)?,
        task_uuid: r.get(1)?,
        source_id: r.get(2)?,
        source_item_id: r.get(3)?,
        title: r.get(4)?,
        thumb: r.get(5)?,
        local_path: r.get(6)?,
        meta: r.get(7)?,
        created_at: r.get(8)?,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadTaskRow {
    pub task_uuid: String,
    pub source_item_id: Option<i64>,
    pub plugin_id: String,
    pub title: String,
    pub thumb: Option<String>,
    pub url: String,
    /// 鉴权头/Cookie（JSON 文本），随任务持久化，重试自动携带。
    pub headers: Option<String>,
    pub save_path: String,
    pub total_size: Option<i64>,
    pub downloaded: i64,
    pub speed: f64,
    /// pending / running / paused / error（§6 CHECK 约束；完成即移入离线库）。
    pub status: String,
    pub error_msg: Option<String>,
    pub opt: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl DownloadTaskRow {
    pub fn new(task_uuid: impl Into<String>, plugin_id: impl Into<String>) -> Self {
        let ts = now_secs();
        Self {
            task_uuid: task_uuid.into(),
            source_item_id: None,
            plugin_id: plugin_id.into(),
            title: String::new(),
            thumb: None,
            url: String::new(),
            headers: None,
            save_path: String::new(),
            total_size: None,
            downloaded: 0,
            speed: 0.0,
            status: "pending".into(),
            error_msg: None,
            opt: None,
            created_at: ts,
            updated_at: ts,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OfflineMediaRow {
    pub id: i64,
    pub task_uuid: String,
    pub source_id: Option<i64>,
    pub source_item_id: Option<i64>,
    pub title: String,
    pub thumb: Option<String>,
    pub local_path: String,
    /// JSON 文本；`bytes` 字段记录预期大小供巡检核对。
    pub meta: Option<String>,
    pub created_at: i64,
}

impl OfflineMediaRow {
    pub fn expected_bytes(&self) -> Option<u64> {
        let meta = self.meta.as_ref()?;
        let v: serde_json::Value = serde_json::from_str(meta).ok()?;
        v.get("bytes").and_then(|b| b.as_u64())
    }
}

/// 文件存在性/大小探测缝：壳体用真实 fs，测试用固定桩（D0 × §4.10.1）。
pub trait FileProbe {
    fn exists(&self, path: &str) -> bool;
    fn size(&self, path: &str) -> Option<u64>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RealFileProbe;

impl FileProbe for RealFileProbe {
    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }
    fn size(&self, path: &str) -> Option<u64> {
        std::fs::metadata(path).ok().map(|m| m.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeMismatch {
    pub path: String,
    pub expected: u64,
    pub actual: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InspectionReport {
    pub checked: usize,
    pub missing: Vec<String>,
    pub size_mismatch: Vec<SizeMismatch>,
    pub orphans: Vec<String>,
}

// ── 磁盘落点（L1） ────────────────────────────────────────────────────────

/// 数据根目录：`FLUXHUB_DATA_DIR` > `%LOCALAPPDATA%\fluxhub`（Windows）
/// > `XDG_DATA_HOME/fluxhub` > `~/.local/share/fluxhub` > `<tmp>/fluxhub-data`。
///
/// 为什么不复用 `shell::crash::state_dir()`（`~/.local/state`）：那是**状态**
/// （崩溃记录、会话现场，清掉不影响用户意图），这是**数据**（设置、节目单，
/// 用户会认为「我配过的东西应该在」）。XDG 把两者分开正是为这个区别；混在一起
/// 会让「清理应用状态」顺手把用户设置删了。`FLUXHUB_DATA_DIR` 与 state 那套
/// 同名同义，测试可以整目录注入，不碰真实用户目录。
pub fn data_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("FLUXHUB_DATA_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    #[cfg(windows)]
    if let Some(v) = std::env::var_os("LOCALAPPDATA") {
        if !v.is_empty() {
            return PathBuf::from(v).join("fluxhub");
        }
    }
    if let Some(v) = std::env::var_os("XDG_DATA_HOME") {
        if !v.is_empty() {
            return PathBuf::from(v).join("fluxhub");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".local/share/fluxhub");
        }
    }
    std::env::temp_dir().join("fluxhub-data")
}

/// 默认库文件。三壳共用同一个文件名，装在同一台机器上就是同一个库。
pub fn default_db_path() -> PathBuf {
    data_dir().join("fluxhub.db")
}

#[cfg(test)]
mod s5_tests {
    use super::*;
    use std::collections::HashMap;

    struct StubProbe {
        files: HashMap<String, u64>,
    }
    impl FileProbe for StubProbe {
        fn exists(&self, path: &str) -> bool {
            self.files.contains_key(path)
        }
        fn size(&self, path: &str) -> Option<u64> {
            self.files.get(path).copied()
        }
    }

    #[test]
    fn download_task_upsert_and_progress() {
        let s = Storage::open_in_memory().unwrap();
        let mut row = DownloadTaskRow::new("fh-0001", "com.acme.mdm");
        row.title = "A.mp4".into();
        row.url = "https://x/a.mp4".into();
        row.headers = Some(r#"{"Cookie":"sid=1"}"#.into());
        row.total_size = Some(1000);
        assert!(s.put_download_task(&row).unwrap() > 0);
        assert_eq!(s.download_tasks().unwrap().len(), 1);
        assert!(s
            .update_download_progress("fh-0001", 500, 42.0, "running", None)
            .unwrap());
        let got = s.download_task("fh-0001").unwrap().unwrap();
        assert_eq!(got.downloaded, 500);
        assert_eq!(got.status, "running");
        assert_eq!(got.headers, row.headers);
        // upsert 不新增行
        row.title = "A2.mp4".into();
        s.put_download_task(&row).unwrap();
        assert_eq!(s.download_tasks().unwrap().len(), 1);
        assert_eq!(s.download_task("fh-0001").unwrap().unwrap().title, "A2.mp4");
        assert!(s.remove_download_task("fh-0001").unwrap());
        assert!(s.download_tasks().unwrap().is_empty());
    }

    #[test]
    fn complete_moves_task_to_library() {
        let s = Storage::open_in_memory().unwrap();
        let mut row = DownloadTaskRow::new("fh-0002", "com.acme.fluxdown");
        row.title = "B.mkv".into();
        s.put_download_task(&row).unwrap();
        let id = s
            .complete_download("fh-0002", "/media/b.mkv", Some(r#"{"bytes":2048}"#))
            .unwrap();
        assert!(id > 0);
        assert!(
            s.download_tasks().unwrap().is_empty(),
            "完成后任务应离开 download_task"
        );
        let media = s.offline_medias().unwrap();
        assert_eq!(media.len(), 1);
        assert_eq!(media[0].task_uuid, "fh-0002");
        assert_eq!(media[0].expected_bytes(), Some(2048));
        assert!(
            s.complete_download("fh-0002", "/x", None).is_err(),
            "重复完成应失败"
        );
    }

    #[test]
    fn inspection_covers_missing_size_and_orphan() {
        let s = Storage::open_in_memory().unwrap();
        // 孤儿源条目引用：source_item_id=999 但无对应 source_item
        let mut t = DownloadTaskRow::new("fh-0003", "com.acme.mdm");
        t.source_item_id = Some(999);
        s.put_download_task(&t).unwrap();
        let mut ok = OfflineMediaRow {
            id: 0,
            task_uuid: "fh-0004".into(),
            source_id: None,
            source_item_id: None,
            title: "ok".into(),
            thumb: None,
            local_path: "/media/ok.mp4".into(),
            meta: Some(r#"{"bytes":100}"#.into()),
            created_at: now_secs(),
        };
        s.put_offline_media(&ok).unwrap();
        ok.task_uuid = "fh-0005".into();
        ok.local_path = "/media/gone.mp4".into();
        s.put_offline_media(&ok).unwrap();
        ok.task_uuid = "fh-0006".into();
        ok.local_path = "/media/short.mp4".into();
        s.put_offline_media(&ok).unwrap();

        let probe = StubProbe {
            files: HashMap::from([
                ("/media/ok.mp4".to_string(), 100),
                ("/media/short.mp4".to_string(), 80),
            ]),
        };
        let r = s.inspect_offline(&probe).unwrap();
        assert_eq!(r.checked, 3);
        assert_eq!(r.missing, vec!["/media/gone.mp4"]);
        assert_eq!(r.size_mismatch.len(), 1);
        assert_eq!(r.size_mismatch[0].expected, 100);
        assert_eq!(r.size_mismatch[0].actual, 80);
        assert!(
            r.orphans.iter().any(|o| o.contains("fh-0003")),
            "任务孤儿引用应被报出"
        );
    }

    fn epg_row(ch: &str, start: i64, stop: i64, title: &str) -> EpgRow {
        EpgRow {
            channel_id: ch.into(),
            channel_name: Some(format!("频道{ch}")),
            title: title.into(),
            description: None,
            start_ms: start,
            stop_ms: stop,
            icon: None,
        }
    }

    #[test]
    fn s6_import_epg_batch_is_idempotent() {
        let s = Storage::open_in_memory().unwrap();
        let rows = vec![
            epg_row("c1", 1000, 2000, "甲"),
            epg_row("c1", 2000, 3000, "乙"),
            epg_row("c2", 1000, 2000, "丙"),
        ];
        assert_eq!(s.import_epg_batch(&rows).unwrap(), 3);
        assert_eq!(s.count_epg().unwrap(), 3);
        // 同唯一键再导一次：行数不变，内容被覆盖。
        let mut overwrite = rows.clone();
        overwrite[0].title = "甲(修订)".into();
        assert_eq!(s.import_epg_batch(&overwrite).unwrap(), 3);
        assert_eq!(s.count_epg().unwrap(), 3);
        let found = s.epg_range(999, 2001).unwrap();
        let hit = found
            .iter()
            .find(|r| r.channel_id == "c1" && r.start_ms == 1000)
            .unwrap();
        assert_eq!(hit.title, "甲(修订)");
    }

    #[test]
    fn s6_import_epg_batch_empty_is_noop() {
        let s = Storage::open_in_memory().unwrap();
        assert_eq!(s.import_epg_batch(&[]).unwrap(), 0);
        assert_eq!(s.count_epg().unwrap(), 0);
    }

    #[test]
    fn s6_clear_epg_removes_all_rows() {
        let s = Storage::open_in_memory().unwrap();
        s.import_epg_batch(&[
            EpgRow {
                channel_id: "c1".into(),
                channel_name: Some("一".into()),
                title: "A".into(),
                description: None,
                start_ms: 1000,
                stop_ms: 2000,
                icon: None,
            },
            EpgRow {
                channel_id: "c2".into(),
                channel_name: Some("二".into()),
                title: "B".into(),
                description: None,
                start_ms: 1000,
                stop_ms: 2000,
                icon: None,
            },
        ])
        .unwrap();
        assert_eq!(s.count_epg().unwrap(), 2);
        assert_eq!(s.clear_epg().unwrap(), 2);
        assert_eq!(s.count_epg().unwrap(), 0);
        assert_eq!(s.clear_epg().unwrap(), 0, "重复清空应为 0，不能报错");
    }

    #[test]
    fn s6_epg_range_uses_half_open_intersection() {
        let s = Storage::open_in_memory().unwrap();
        s.import_epg_batch(&[
            epg_row("c1", 0, 10, "窗口前结束"),
            epg_row("c1", 10, 20, "正好相接"),
            epg_row("c1", 15, 30, "相交"),
            epg_row("c1", 20, 40, "窗口后开始"),
        ])
        .unwrap();
        let hit = s.epg_range(10, 20).unwrap();
        let titles: Vec<_> = hit.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, vec!["正好相接", "相交"]);
        assert!(!titles.contains(&"窗口前结束"));
        assert!(!titles.contains(&"窗口后开始"));
    }

    #[test]
    fn s6_epg_range_keeps_midnight_spanning_rows() {
        let s = Storage::open_in_memory().unwrap();
        let day = 1_000_000;
        s.import_epg_batch(&[epg_row("c1", day - 1000, day + 1000, "跨零点")])
            .unwrap();
        assert_eq!(s.epg_range(day, day + 86_400_000).unwrap().len(), 1);
        assert_eq!(s.epg_range(day - 86_400_000, day).unwrap().len(), 1);
        assert!(s
            .epg_range(day + 86_400_000, day + 2 * 86_400_000)
            .unwrap()
            .is_empty());
    }
}

// ============================================================================
// S8 阅读进度独立域（§6 已存在的 book_progress 表 / WBS S8「进度独立存储」）
//
// 只追加，不重排上面的代码：另起一个 `impl Storage` 块与独立测试模块。
// 阅读进度是独立域，绝不写 history（播放历史）/ epg（节目单）；门禁会核对表名
// 与 SQL，并确认写入 book_progress 后另外两张表仍为空。
// ============================================================================

/// 阅读进度专属表名（§6 原样列名；与 `plugins::s8_reader::BOOK_PROGRESS_TABLE` 对齐）。
pub const BOOK_PROGRESS_TABLE: &str = "book_progress";

/// 一条阅读进度：书籍 + 章节 + 偏移 + 更新时间，主键等价 `(book_id, chapter_id)`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookProgressRow {
    pub book_id: String,
    pub chapter_id: String,
    pub offset: i64,
    pub updated_at: i64,
}

impl BookProgressRow {
    pub fn new(
        book_id: impl Into<String>,
        chapter_id: impl Into<String>,
        offset: i64,
        updated_at: i64,
    ) -> Self {
        Self {
            book_id: book_id.into(),
            chapter_id: chapter_id.into(),
            offset,
            updated_at,
        }
    }
}

fn map_book_progress(r: &rusqlite::Row<'_>) -> rusqlite::Result<BookProgressRow> {
    Ok(BookProgressRow {
        book_id: r.get(0)?,
        chapter_id: r.get(1)?,
        offset: r.get(2)?,
        updated_at: r.get(3)?,
    })
}

impl Storage {
    /// 保存 / 覆盖一章进度（按主键 upsert，不新增重复行）。只写 `book_progress` 表。
    pub fn book_progress_save(&self, row: &BookProgressRow) -> Result<(), KernelError> {
        self.conn
            .execute(
                "INSERT INTO book_progress(book_id, chapter_id, \"offset\", updated_at)
                 VALUES(?1,?2,?3,?4)
                 ON CONFLICT(book_id, chapter_id) DO UPDATE SET
                   \"offset\"=excluded.\"offset\", updated_at=excluded.updated_at",
                rusqlite::params![row.book_id, row.chapter_id, row.offset, row.updated_at],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(())
    }

    /// 读取指定章节进度；从未读过返回 `None`（不伪造默认值）。
    pub fn book_progress_load(
        &self,
        book_id: &str,
        chapter_id: &str,
    ) -> Result<Option<BookProgressRow>, KernelError> {
        self.conn
            .query_row(
                "SELECT book_id, chapter_id, \"offset\", updated_at
                 FROM book_progress WHERE book_id=?1 AND chapter_id=?2",
                rusqlite::params![book_id, chapter_id],
                map_book_progress,
            )
            .optional()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 一本书最近阅读的章节（`updated_at` 最大者；并列按 chapter_id 兜底，确定性唯一）。
    pub fn book_progress_latest(
        &self,
        book_id: &str,
    ) -> Result<Option<BookProgressRow>, KernelError> {
        self.conn
            .query_row(
                "SELECT book_id, chapter_id, \"offset\", updated_at
                 FROM book_progress WHERE book_id=?1
                 ORDER BY updated_at DESC, chapter_id DESC LIMIT 1",
                rusqlite::params![book_id],
                map_book_progress,
            )
            .optional()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 一本书的全部章节进度（按 chapter_id 排序，避免迭代序跳动）。
    pub fn book_progress_all(&self, book_id: &str) -> Result<Vec<BookProgressRow>, KernelError> {
        let mut st = self
            .conn
            .prepare(
                "SELECT book_id, chapter_id, \"offset\", updated_at
                 FROM book_progress WHERE book_id=?1 ORDER BY chapter_id",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map(rusqlite::params![book_id], map_book_progress)
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    pub fn book_progress_count(&self) -> Result<usize, KernelError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM book_progress", [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|v| v as usize)
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 跨书最近阅读（P3a R1）：每本书取最近一章（`updated_at` 最大；并列按
    /// `chapter_id` 最大兜底，与 `book_progress_latest` 同口径），按 `updated_at`
    /// 倒序取前 `limit` 条。**只读**，不写 history / epg，也不写 kv。
    pub fn book_progress_recent(&self, limit: usize) -> Result<Vec<BookProgressRow>, KernelError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut st = self
            .conn
            .prepare(
                "SELECT b.book_id, b.chapter_id, b.\"offset\", b.updated_at
                 FROM book_progress b
                 WHERE b.updated_at = (
                         SELECT MAX(x.updated_at) FROM book_progress x WHERE x.book_id = b.book_id
                     )
                   AND b.chapter_id = (
                         SELECT MAX(y.chapter_id) FROM book_progress y
                         WHERE y.book_id = b.book_id AND y.updated_at = b.updated_at
                     )
                 ORDER BY b.updated_at DESC, b.book_id ASC
                 LIMIT ?1",
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map(rusqlite::params![limit as i64], map_book_progress)
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }
}

#[cfg(test)]
mod s8_book_progress_tests {
    use super::*;

    #[test]
    fn progress_upsert_load_latest_and_isolation() {
        let s = Storage::open_in_memory().unwrap();
        assert_eq!(BOOK_PROGRESS_TABLE, "book_progress");
        assert_ne!(BOOK_PROGRESS_TABLE, "history", "阅读进度不得与播放历史同表");
        assert_ne!(BOOK_PROGRESS_TABLE, "epg", "阅读进度不得与 EPG 同表");

        s.book_progress_save(&BookProgressRow::new("b1", "ch-1", 120, 1000))
            .unwrap();
        s.book_progress_save(&BookProgressRow::new("b1", "ch-2", 60, 2000))
            .unwrap();
        s.book_progress_save(&BookProgressRow::new("b2", "ch-1", 10, 3000))
            .unwrap();
        assert_eq!(s.book_progress_count().unwrap(), 3);
        // 同主键后写覆盖，不新增行
        s.book_progress_save(&BookProgressRow::new("b1", "ch-1", 260, 4000))
            .unwrap();
        assert_eq!(s.book_progress_count().unwrap(), 3);
        assert_eq!(
            s.book_progress_load("b1", "ch-1").unwrap().unwrap().offset,
            260
        );
        assert!(s.book_progress_load("b1", "ch-999").unwrap().is_none());
        assert_eq!(
            s.book_progress_latest("b1").unwrap().unwrap().chapter_id,
            "ch-1"
        );
        assert_eq!(s.book_progress_all("b1").unwrap().len(), 2);

        // 独立域硬断言：写阅读进度不能污染播放历史 / EPG 域。
        let history: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))
            .unwrap();
        assert_eq!(history, 0, "history 是播放历史，阅读进度绝不写入");
        assert_eq!(s.count_epg().unwrap(), 0, "EPG 域不受阅读进度影响");
        assert_eq!(
            s.ns_count("s8.reader.book_progress").unwrap(),
            0,
            "独立表，不借道 kv 配置域"
        );
    }

    #[test]
    fn recent_returns_latest_chapter_per_book_in_desc_order_and_clamps() {
        let s = Storage::open_in_memory().unwrap();
        assert!(s.book_progress_recent(8).unwrap().is_empty(), "空表不伪造行");
        s.book_progress_save(&BookProgressRow::new("b1", "ch-1", 120, 1000))
            .unwrap();
        s.book_progress_save(&BookProgressRow::new("b1", "ch-2", 60, 2000))
            .unwrap();
        s.book_progress_save(&BookProgressRow::new("b2", "ch-1", 10, 3000))
            .unwrap();
        s.book_progress_save(&BookProgressRow::new("b3", "ch-9", 7, 2000))
            .unwrap();
        let all = s.book_progress_recent(8).unwrap();
        // 每本书只出一条（取最近章）；b2(3000) 最新，b1/b3(2000) 并列按 book_id 升序
        let picked: Vec<(&str, &str, i64)> = all
            .iter()
            .map(|r| (r.book_id.as_str(), r.chapter_id.as_str(), r.offset))
            .collect();
        assert_eq!(
            picked,
            vec![("b2", "ch-1", 10), ("b1", "ch-2", 60), ("b3", "ch-9", 7)]
        );
        // limit 截断 + 0 条
        assert_eq!(s.book_progress_recent(2).unwrap().len(), 2);
        assert_eq!(s.book_progress_recent(2).unwrap()[0].book_id, "b2");
        assert!(s.book_progress_recent(0).unwrap().is_empty());
        // 只读：行数不变
        assert_eq!(s.book_progress_count().unwrap(), 4);
    }
}

/// 进程级全局状态的测试锁。
///
/// 两样东西是**整进程共享**的，而 `cargo test` 默认多线程并行：
/// - `FLUXHUB_DATA_DIR` 之类的环境变量（`set_var` 是进程级的，不是线程级的）；
/// - `host_api` 里的库单例（`storage_init` / `ensure_db` / `storage_shutdown`）。
///
/// 不加这把锁就会出现「我明明关库了，别人又建回来」这种随机失败——真机上不会发生
/// （一个进程只有一个壳、顺序调用），所以这种失败纯粹是测试自己制造的假象，
/// 但它会掩盖真 bug。凡是碰上面两样之一的测试，开头一律先拿这把锁。
#[cfg(test)]
pub(crate) mod test_env {
    use std::sync::{Mutex, MutexGuard};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// 中毒不影响使用：这里保护的是环境变量与单例，不是被破坏的数据结构。
    pub(crate) fn lock() -> MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// L1 持久化：磁盘库的落盘、跨连接可见性、目录回落顺序。
/// 这几条不碰真实用户目录（一律走临时目录 + 唯一子目录），跑测试不会污染环境。
#[cfg(test)]
mod l1_tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let uniq = format!(
            "fluxhub-l1-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        std::env::temp_dir().join(uniq)
    }

    #[test]
    fn open_creates_dir_and_persists_across_connections() {
        let dir = scratch("persist");
        let path = dir.join("nested/fluxhub.db");
        {
            let s = Storage::open(&path).unwrap();
            s.ns_set("app.settings", "v1", r#"{"v":1}"#).unwrap();
        } // 连接关闭 = 一次进程退出
        assert!(path.exists(), "库文件必须真的落在磁盘上");

        let again = Storage::open(&path).unwrap();
        assert_eq!(
            again.ns_get("app.settings", "v1").unwrap().as_deref(),
            Some(r#"{"v":1}"#),
            "新连接必须读到上一个连接写的值"
        );
        assert_eq!(again.schema_version().unwrap(), SCHEMA_VERSION);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn disk_db_reports_wal_mode() {
        let dir = scratch("wal");
        let path = dir.join("fluxhub.db");
        let s = Storage::open(&path).unwrap();
        let mode: String = s
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal", "磁盘库必须开 WAL，读不被写阻塞");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn data_dir_prefers_explicit_override() {
        // 只测「显式覆盖最先命中」这一条：其余分支依赖用户环境，不能在不改环境的
        // 前提下断言，硬测等于把开发机的 HOME 写进测试。
        let _env = crate::kernel::storage::test_env::lock();
        let key = "FLUXHUB_DATA_DIR";
        let prev = std::env::var_os(key);
        std::env::set_var(key, "/tmp/fluxhub-l1-override");
        assert_eq!(data_dir(), PathBuf::from("/tmp/fluxhub-l1-override"));
        assert_eq!(
            default_db_path(),
            PathBuf::from("/tmp/fluxhub-l1-override/fluxhub.db")
        );
        match prev {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }

    #[test]
    fn epg_survives_reopen() {
        let dir = scratch("epg");
        let path = dir.join("fluxhub.db");
        {
            let s = Storage::open(&path).unwrap();
            s.import_epg_batch(&[EpgRow {
                channel_id: "cctv1".into(),
                channel_name: Some("CCTV-1".into()),
                title: "新闻30分".into(),
                description: None,
                start_ms: 1_000,
                stop_ms: 2_000,
                icon: None,
            }])
            .unwrap();
        }
        let again = Storage::open(&path).unwrap();
        let rows = again.all_epg().unwrap();
        assert_eq!(
            rows.len(),
            1,
            "节目单必须跨连接存在（这就是 L1 要修的那个坑）"
        );
        assert_eq!(rows[0].title, "新闻30分");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ns_consume_serializes_two_connections_and_never_overwrites() {
        let dir = scratch("ns-consume");
        let path = dir.join("fluxhub.db");
        let a = Storage::open(&path).unwrap();
        let b = Storage::open(&path).unwrap();
        let cap = 100u64;
        let mut allowed = 0u64;
        for i in 0..120 {
            let db = if i % 2 == 0 { &a } else { &b };
            let mut granted = false;
            db.ns_consume("ai_usage", "2026-12-23", |raw| {
                let mut requests = 0u64;
                let mut blocked = 0u64;
                if let Some(text) = raw {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
                        requests = v.get("requests").and_then(serde_json::Value::as_u64).unwrap_or(0);
                        blocked = v.get("blocked").and_then(serde_json::Value::as_u64).unwrap_or(0);
                    }
                }
                if requests < cap {
                    requests += 1;
                    granted = true;
                } else {
                    blocked += 1;
                }
                Ok(serde_json::json!({ "requests": requests, "blocked": blocked }).to_string())
            })
            .unwrap();
            if granted {
                allowed += 1;
            }
        }
        assert_eq!(allowed, cap, "两连接交替消费 120 次，最多只允许 100 次");
        let final_raw = a.ns_get("ai_usage", "2026-12-23").unwrap().unwrap();
        let final_value: serde_json::Value = serde_json::from_str(&final_raw).unwrap();
        assert_eq!(final_value["requests"], cap, "不得出现相互覆盖导致少记");
        assert_eq!(final_value["blocked"], 20);
        assert_eq!(
            b.ns_get("ai_usage", "2026-12-23").unwrap().as_deref(),
            Some(final_raw.as_str()),
            "另一连接必须读到同一份实时账"
        );
        // 闭包失败必须回滚，原值不变。
        assert!(a
            .ns_consume("ai_usage", "2026-12-23", |_| Err(KernelError::Storage("boom".into())))
            .is_err());
        assert_eq!(
            a.ns_get("ai_usage", "2026-12-23").unwrap().as_deref(),
            Some(final_raw.as_str())
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ns_consume_commit_failure_rolls_back_and_keeps_connection_usable() {
        let dir = scratch("ns-consume-commit");
        let path = dir.join("fluxhub.db");
        let s = Storage::open(&path).unwrap();
        s.ns_set("ai_usage", "2026-12-23", r#"{"requests":7}"#).unwrap();
        // 延迟外键：INSERT 当下成功，COMMIT 时才报 FOREIGN KEY constraint failed，
        // 精确命中 COMMIT 失败路径（而不是语句失败路径）。
        s.conn
            .execute_batch(
                "CREATE TABLE fk_parent(id INTEGER PRIMARY KEY);
                 CREATE TABLE fk_child(id INTEGER PRIMARY KEY,
                   pid INTEGER REFERENCES fk_parent(id) DEFERRABLE INITIALLY DEFERRED);",
            )
            .unwrap();
        let err = s
            .ns_consume("ai_usage", "2026-12-23", |_| {
                s.conn
                    .execute("INSERT INTO fk_child(pid) VALUES(999)", [])
                    .map_err(|e| KernelError::Storage(e.to_string()))?;
                Ok(r#"{"requests":8}"#.into())
            })
            .unwrap_err();
        assert!(err.to_string().contains("commit"), "{err}");
        assert_eq!(
            s.ns_get("ai_usage", "2026-12-23").unwrap().as_deref(),
            Some(r#"{"requests":7}"#),
            "COMMIT 失败必须回滚，原值不变"
        );
        // 事务不得悬挂：同一连接上后续 BEGIN IMMEDIATE 与 ns_consume 必须仍可正常执行。
        s.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        s.conn.execute_batch("ROLLBACK").unwrap();
        let next = s
            .ns_consume("ai_usage", "2026-12-23", |raw| {
                let mut n = raw
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
                    .and_then(|v| v.get("requests").and_then(serde_json::Value::as_u64))
                    .unwrap_or(0);
                n += 1;
                Ok(serde_json::json!({ "requests": n }).to_string())
            })
            .unwrap();
        assert_eq!(next, r#"{"requests":8}"#, "COMMIT 失败后账本仍可继续消费");
        std::fs::remove_dir_all(&dir).ok();
    }
}

// ============================================================================
// L2 插件配置域（§6 已有的 `plugin_config` 表）
//
// 为什么落这张表、而不是 `kv(ns = plugin_id)`：
// - 这张表从 v1 就在 schema 里，但全仓没人写（`plugin_config` 一直是空表）；
//   再开一条 `kv` 路等于让「插件配置」有两个家，卸载时少删一处就留残留。
// - 一个插件一行（`plugin_id` 主键）+ `updated_at`，「有没有配过、什么时候配的」
//   一次查询就能答；`kv` 要么挤成一个大 key，要么按字段散成多行。
// `kv(ns = plugin_id)` 仍然保留给插件自己的缓存类命名空间（与 `wipe_namespace`
// 的卸载语义并存），两者在 [`crate::kernel::Registry::uninstall`] 里一起清。
// ============================================================================

/// 插件配置表名（§6 原样列名）。
pub const PLUGIN_CONFIG_TABLE: &str = "plugin_config";

/// 一个插件的整份配置：JSON 原文 + 最后写入时间。
///
/// 存原文而不是拆列：配置的形状由插件自己定（`config_schema` 是数据），
/// 内核只负责「原样存取」，拆成列就意味着内核要跟着每个插件改表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginConfigRow {
    pub plugin_id: String,
    pub config: String,
    pub updated_at: i64,
}

impl PluginConfigRow {
    pub fn new(plugin_id: impl Into<String>, config: impl Into<String>, updated_at: i64) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            config: config.into(),
            updated_at,
        }
    }
}

fn map_plugin_config(r: &rusqlite::Row<'_>) -> rusqlite::Result<PluginConfigRow> {
    Ok(PluginConfigRow {
        plugin_id: r.get(0)?,
        config: r.get(1)?,
        updated_at: r.get(2)?,
    })
}

impl Storage {
    /// 保存 / 覆盖一个插件的配置（`plugin_id` 主键 upsert）。只写 `plugin_config` 表。
    pub fn plugin_config_save(
        &self,
        plugin_id: &str,
        config: &str,
        updated_at: i64,
    ) -> Result<(), KernelError> {
        self.conn
            .execute(
                "INSERT INTO plugin_config(plugin_id, config, updated_at) VALUES(?1,?2,?3)
                 ON CONFLICT(plugin_id) DO UPDATE SET
                   config=excluded.config, updated_at=excluded.updated_at",
                rusqlite::params![plugin_id, config, updated_at],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(())
    }

    /// 读一个插件的配置；从未配过返回 `None`（不伪造空对象，调用方自己决定默认值）。
    pub fn plugin_config_load(
        &self,
        plugin_id: &str,
    ) -> Result<Option<PluginConfigRow>, KernelError> {
        self.conn
            .query_row(
                "SELECT plugin_id, config, updated_at FROM plugin_config WHERE plugin_id=?1",
                rusqlite::params![plugin_id],
                map_plugin_config,
            )
            .optional()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 全部插件配置（按 `plugin_id` 排序，避免迭代序随写入顺序跳动）。
    pub fn plugin_config_all(&self) -> Result<Vec<PluginConfigRow>, KernelError> {
        let mut st = self
            .conn
            .prepare("SELECT plugin_id, config, updated_at FROM plugin_config ORDER BY plugin_id")
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        let rows = st
            .query_map([], map_plugin_config)
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// 删一个插件的配置。返回 `true` = 真删掉了一行（不存在不算错，卸载要幂等）。
    pub fn plugin_config_delete(&self, plugin_id: &str) -> Result<bool, KernelError> {
        let n = self
            .conn
            .execute(
                "DELETE FROM plugin_config WHERE plugin_id=?1",
                rusqlite::params![plugin_id],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        Ok(n > 0)
    }

    /// 配过配置的插件数（诊断用；卸载后的残留判定也用它）。
    pub fn plugin_config_count(&self) -> Result<usize, KernelError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM plugin_config", [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|v| v as usize)
            .map_err(|e| KernelError::Storage(e.to_string()))
    }

    /// config.json 恢复：一次事务写入多行。导入要么全部生效，要么一行都不动——
    /// 逐行 `plugin_config_save` 在中途失败时会留半份备份，用户很难判断该重试还是回滚。
    pub fn plugin_config_upsert_many(&self, rows: &[PluginConfigRow]) -> Result<(), KernelError> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        for row in rows {
            tx.execute(
                "INSERT INTO plugin_config(plugin_id, config, updated_at) VALUES(?1,?2,?3)
                 ON CONFLICT(plugin_id) DO UPDATE SET
                   config=excluded.config, updated_at=excluded.updated_at",
                rusqlite::params![row.plugin_id, row.config, row.updated_at],
            )
            .map_err(|e| KernelError::Storage(e.to_string()))?;
        }
        tx.commit().map_err(|e| KernelError::Storage(e.to_string()))
    }
}

#[cfg(test)]
mod plugin_config_tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let uniq = format!(
            "fluxhub-l2-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        std::env::temp_dir().join(uniq)
    }

    #[test]
    fn upsert_load_delete_and_count() {
        let s = Storage::open_in_memory().unwrap();
        assert_eq!(PLUGIN_CONFIG_TABLE, "plugin_config");
        assert_eq!(s.plugin_config_count().unwrap(), 0);
        assert!(s.plugin_config_load("com.acme.a").unwrap().is_none());

        s.plugin_config_save("com.acme.a", r#"{"size":18}"#, 1000)
            .unwrap();
        s.plugin_config_save("com.acme.b", r#"{"mode":"auto"}"#, 2000)
            .unwrap();
        assert_eq!(s.plugin_config_count().unwrap(), 2);

        // 同主键后写覆盖，不新增行
        s.plugin_config_save("com.acme.b", r#"{"mode":"manual"}"#, 3000)
            .unwrap();
        assert_eq!(s.plugin_config_count().unwrap(), 2);
        let b = s.plugin_config_load("com.acme.b").unwrap().unwrap();
        assert_eq!(b.config, r#"{"mode":"manual"}"#);
        assert_eq!(b.updated_at, 3000);

        // 列表按 id 排序（与写入顺序无关）
        let ids: Vec<String> = s
            .plugin_config_all()
            .unwrap()
            .into_iter()
            .map(|r| r.plugin_id)
            .collect();
        assert_eq!(ids, ["com.acme.a", "com.acme.b"]);

        assert!(s.plugin_config_delete("com.acme.a").unwrap());
        assert!(
            !s.plugin_config_delete("com.acme.a").unwrap(),
            "重复删除不该报错"
        );
        assert_eq!(s.plugin_config_count().unwrap(), 1);
    }

    #[test]
    fn config_is_isolated_from_settings_and_reader_domains() {
        let s = Storage::open_in_memory().unwrap();
        s.ns_set("app.settings", "v1", r#"{"v":1}"#).unwrap();
        s.plugin_config_save("com.acme.a", r#"{"x":1}"#, 10)
            .unwrap();

        // 插件配置不写设置域、不写 kv 域、不写阅读进度
        assert_eq!(
            s.ns_count("com.acme.a").unwrap(),
            0,
            "配置走独立表，不借道 kv"
        );
        assert_eq!(s.book_progress_count().unwrap(), 0);
        assert_eq!(
            s.plugin_config_load("app.settings").unwrap(),
            None,
            "设置域不是插件"
        );
        // 删插件配置不动设置
        s.plugin_config_delete("com.acme.a").unwrap();
        assert!(s.ns_get("app.settings", "v1").unwrap().is_some());
    }

    #[test]
    fn config_survives_reopen() {
        let dir = scratch("persist");
        let path = dir.join("fluxhub.db");
        {
            let s = Storage::open(&path).unwrap();
            s.plugin_config_save("com.acme.a", r#"{"size":20}"#, 1234)
                .unwrap();
        } // 连接关闭 = 一次进程退出
        let again = Storage::open(&path).unwrap();
        let row = again
            .plugin_config_load("com.acme.a")
            .unwrap()
            .expect("插件配置必须跨进程存在");
        assert_eq!(row.config, r#"{"size":20}"#);
        assert_eq!(row.updated_at, 1234);
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod translation_cache_tests {
    use super::*;

    fn row(key: &str, text: &str, created_at: i64) -> TranslationCacheRow {
        TranslationCacheRow {
            key: key.into(),
            source: format!("src-{key}"),
            src_lang: "en".into(),
            target_lang: "zh".into(),
            result: text.into(),
            hint: "local-hymt3".into(),
            created_at,
        }
    }

    #[test]
    fn put_get_and_upsert_roundtrip() {
        let s = Storage::open_in_memory().unwrap();
        assert_eq!(s.translation_cache_count().unwrap(), 0);
        s.translation_cache_put(&row("k1", "你好", 100)).unwrap();
        assert_eq!(
            s.translation_cache_get("k1").unwrap().unwrap().result,
            "你好"
        );
        // 同键覆盖：结果与时间更新，不新增行
        s.translation_cache_put(&row("k1", "您好", 200)).unwrap();
        assert_eq!(s.translation_cache_count().unwrap(), 1);
        let got = s.translation_cache_get("k1").unwrap().unwrap();
        assert_eq!((got.result.as_str(), got.created_at), ("您好", 200));
        assert!(s.translation_cache_get("missing").unwrap().is_none());
    }

    #[test]
    fn recent_returns_oldest_first_with_limit_and_task_prefix_intact() {
        let s = Storage::open_in_memory().unwrap();
        for (i, k) in ["mt-a", "summary:b", "mt-c", "epg:d"].iter().enumerate() {
            s.translation_cache_put(&row(k, &format!("v{i}"), 10 + i as i64))
                .unwrap();
        }
        let all: Vec<String> = s
            .translation_cache_recent(10)
            .unwrap()
            .into_iter()
            .map(|r| r.key)
            .collect();
        assert_eq!(
            all,
            ["mt-a", "summary:b", "mt-c", "epg:d"],
            "旧→新，键前缀原样保留"
        );
        let last2: Vec<String> = s
            .translation_cache_recent(2)
            .unwrap()
            .into_iter()
            .map(|r| r.key)
            .collect();
        assert_eq!(last2, ["mt-c", "epg:d"], "只取最新 N 条并仍按旧→新");
    }

    #[test]
    fn trim_keeps_newest_entries_only() {
        let s = Storage::open_in_memory().unwrap();
        for i in 0..5 {
            s.translation_cache_put(&row(&format!("k{i}"), &format!("v{i}"), i))
                .unwrap();
        }
        assert_eq!(s.translation_cache_trim(3).unwrap(), 2);
        assert_eq!(s.translation_cache_count().unwrap(), 3);
        let keys: Vec<String> = s
            .translation_cache_recent(10)
            .unwrap()
            .into_iter()
            .map(|r| r.key)
            .collect();
        assert_eq!(
            keys,
            ["k2", "k3", "k4"],
            "只保留最新 keep 条，顺序仍为旧→新"
        );
        assert_eq!(s.translation_cache_trim(10).unwrap(), 0, "未超限时零删除");
    }

    #[test]
    fn delete_clear_and_persist_across_reopen() {
        let dir = std::env::temp_dir().join(format!("fluxhub-tr-cache-{}", std::process::id()));
        let path = dir.join("fluxhub.db");
        {
            let s = Storage::open(&path).unwrap();
            s.translation_cache_put(&row("k1", "一", 1)).unwrap();
            s.translation_cache_put(&row("k2", "二", 2)).unwrap();
            assert!(s.translation_cache_delete("k1").unwrap());
            assert!(!s.translation_cache_delete("k1").unwrap());
            assert_eq!(s.translation_cache_count().unwrap(), 1);
        }
        {
            let again = Storage::open(&path).unwrap();
            let got = again
                .translation_cache_get("k2")
                .unwrap()
                .expect("译文缓存必须跨进程存在");
            assert_eq!(
                (got.result.as_str(), got.hint.as_str()),
                ("二", "local-hymt3")
            );
            assert_eq!(again.translation_cache_clear().unwrap(), 1);
            assert_eq!(again.translation_cache_count().unwrap(), 0);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
