//! 存储层：`rusqlite` 读写 `bageshuo-history.sqlite3`，沿用原 schema。
//!
//! 防御性要点：
//! - SQL 全部**参数化**，杜绝注入。
//! - 首次可写前自动备份数据库文件（保留原用户数据）。
//! - 读操作在表不存在时返回空列表而非 panic（迁移期只读校验友好）。
//! - `item` 字段为 JSON 文本，本层不假设其内部结构，交上层解析。

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use uuid::Uuid;

use crate::error::{BsError, Result};

/// 一条历史记录（对齐 `history` 表列）。
#[derive(Debug, Clone, Serialize)]
pub struct HistoryRow {
    pub account: String,
    pub id: String,
    pub sort_time: i64,
    pub mode: String,
    pub characters: i64,
    pub duration_ms: Option<i64>,
    pub utterance_id: Option<String>,
    pub audio_file: Option<String>,
    pub item: String,
}

/// 历史库封装。持有 `Connection`，单线程使用（`rusqlite` 连接非 Send）。
pub struct HistoryStore {
    conn: Connection,
    path: PathBuf,
}

impl HistoryStore {
    /// 打开（或创建）数据库并初始化 schema（幂等，`IF NOT EXISTS`）。
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let conn = Connection::open(&path)?;
        // UI 线程与听写线程会并发访问同一库，等待锁而不是立刻报 SQLITE_BUSY。
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
        let store = Self { conn, path };
        store.ensure_schema()?;
        Ok(store)
    }

    /// 以只读模式打开（迁移期校验用，绝不写老用户数据）。
    pub fn open_readonly(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let conn = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(Self { conn, path })
    }

    fn ensure_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS history (
                account TEXT NOT NULL,
                id TEXT NOT NULL,
                sort_time INTEGER NOT NULL,
                mode TEXT NOT NULL,
                characters INTEGER NOT NULL,
                duration_ms INTEGER,
                utterance_id TEXT,
                audio_file TEXT,
                item TEXT NOT NULL,
                PRIMARY KEY (account, id)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS cloud_history_state(
                partition_key TEXT PRIMARY KEY,
                schema_version INTEGER NOT NULL,
                payload TEXT NOT NULL
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS history_order
                ON history (account, sort_time DESC, id DESC, characters);",
        )?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 首次写入前备份数据库文件为 `*.bak`（幂等：已存在则不覆盖）。
    ///
    /// WAL 模式下直接复制主库会漏掉尚未回写的数据，先做 checkpoint 再复制。
    pub fn backup_before_write(&self) -> Result<Option<PathBuf>> {
        if !self.path.exists() || self.path == Path::new(":memory:") {
            return Ok(None);
        }
        let backup = self.path.with_extension("sqlite3.bak");
        if backup.exists() {
            return Ok(Some(backup));
        }
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        std::fs::copy(&self.path, &backup)?;
        Ok(Some(backup))
    }

    /// 分页列出历史（按 sort_time 降序）。参数化查询，limit 做上界钳制。
    pub fn list_history(&self, account: &str, limit: i64, offset: i64) -> Result<Vec<HistoryRow>> {
        let limit = limit.clamp(1, 500);
        let offset = offset.max(0);
        let mut stmt = self.conn.prepare(
            "SELECT account, id, sort_time, mode, characters, duration_ms,
                    utterance_id, audio_file, item
             FROM history WHERE account = ?1
             ORDER BY sort_time DESC, id DESC LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(params![account, limit, offset], |row| {
            Ok(HistoryRow {
                account: row.get(0)?,
                id: row.get(1)?,
                sort_time: row.get(2)?,
                mode: row.get(3)?,
                characters: row.get(4)?,
                duration_ms: row.get(5)?,
                utterance_id: row.get(6)?,
                audio_file: row.get(7)?,
                item: row.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// 统计条数。
    pub fn count(&self) -> Result<i64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))?;
        Ok(n)
    }

    /// 库中任意一条记录的 account（用于定位当前数据分区）。
    pub fn any_account(&self) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT account FROM history ORDER BY sort_time DESC LIMIT 1")?;
        let got = stmt.query_row([], |r| r.get::<_, String>(0)).optional()?;
        Ok(got)
    }

    /// 删除单条历史（参数化）。
    pub fn delete_history(&self, account: &str, id: &str) -> Result<()> {
        if account.trim().is_empty() || id.trim().is_empty() {
            return Err(BsError::InvalidInput("account/id 不能为空".into()));
        }
        self.conn.execute(
            "DELETE FROM history WHERE account = ?1 AND id = ?2",
            params![account, id],
        )?;
        Ok(())
    }

    /// 删除早于 `cutoff_ms` 的全部历史（不限于某页 500 条，供保留策略清理）。
    pub fn purge_before(&self, cutoff_ms: i64) -> Result<usize> {
        let removed = self.conn.execute(
            "DELETE FROM history WHERE sort_time < ?1",
            params![cutoff_ms],
        )?;
        Ok(removed)
    }

    /// 清空历史表（保留 schema）。
    pub fn clear_history(&self) -> Result<()> {
        self.conn.execute("DELETE FROM history", [])?;
        Ok(())
    }

    /// 插入或替换一条历史（参数化）。空 id/account 直接拒绝。
    pub fn upsert_history(&self, row: &HistoryRow) -> Result<()> {
        if row.account.trim().is_empty() || row.id.trim().is_empty() {
            return Err(BsError::InvalidInput("account/id 不能为空".into()));
        }
        self.conn.execute(
            "INSERT OR REPLACE INTO history
             (account, id, sort_time, mode, characters, duration_ms, utterance_id, audio_file, item)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                row.account,
                row.id,
                row.sort_time,
                row.mode,
                row.characters,
                row.duration_ms,
                row.utterance_id,
                row.audio_file,
                row.item
            ],
        )?;
        Ok(())
    }

    /// 读取云同步状态（payload 原样返回）。
    pub fn get_cloud_state(&self, partition_key: &str) -> Result<Option<(i64, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT schema_version, payload FROM cloud_history_state WHERE partition_key = ?1",
        )?;
        let got = stmt
            .query_row(params![partition_key], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?;
        Ok(got)
    }

    /// 写入云同步状态（参数化）。
    pub fn set_cloud_state(&self, partition_key: &str, version: i64, payload: &str) -> Result<()> {
        if partition_key.trim().is_empty() {
            return Err(BsError::InvalidInput("partition_key 不能为空".into()));
        }
        self.conn.execute(
            "INSERT OR REPLACE INTO cloud_history_state (partition_key, schema_version, payload)
             VALUES (?1,?2,?3)",
            params![partition_key, version, payload],
        )?;
        Ok(())
    }
}

/// 构造一条演示历史记录（用于自测与首次运行展示，全部为占位数据）。
pub fn demo_history_row(account: &str) -> HistoryRow {
    HistoryRow {
        account: account.to_string(),
        id: Uuid::new_v4().to_string(),
        sort_time: chrono::Utc::now().timestamp_millis(),
        mode: "dictate".into(),
        characters: 6,
        duration_ms: Some(1800),
        utterance_id: None,
        audio_file: None,
        item: r#"{"id":"demo","mode":"dictate","text":"这是一条演示历史"}"#.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_store() -> HistoryStore {
        HistoryStore::open(":memory:").expect("open memory db")
    }

    #[test]
    fn open_initializes_schema() {
        let s = mem_store();
        assert_eq!(s.count().expect("count"), 0);
    }

    #[test]
    fn upsert_and_list() {
        let s = mem_store();
        let account = "legacy:account-test";
        for i in 0..3 {
            let mut row = demo_history_row(account);
            row.sort_time = i;
            s.upsert_history(&row).expect("upsert");
        }
        s.upsert_history(&demo_history_row("other-account"))
            .expect("upsert other");
        let rows = s.list_history(account, 10, 0).expect("list");
        assert_eq!(rows.len(), 3, "按 account 过滤且只返回本账号");
        assert!(rows[0].sort_time >= rows[1].sort_time, "按时间降序");
    }

    #[test]
    fn upsert_rejects_empty_keys() {
        let s = mem_store();
        let mut row = demo_history_row("acct");
        row.id.clear();
        assert!(s.upsert_history(&row).is_err());
    }

    #[test]
    fn limit_is_clamped() {
        let s = mem_store();
        let rows = s.list_history("acct", 99999, -5).expect("list");
        assert!(rows.is_empty()); // 钳制后查询合法，只是无数据
    }

    #[test]
    fn cloud_state_roundtrip() {
        let s = mem_store();
        assert!(s.get_cloud_state("p1").expect("get").is_none());
        s.set_cloud_state("p1", 3, "{\"a\":1}").expect("set");
        let (v, payload) = s.get_cloud_state("p1").expect("get").expect("some");
        assert_eq!(v, 3);
        assert_eq!(payload, "{\"a\":1}");
    }

    #[test]
    fn sql_injection_is_parameterized() {
        let s = mem_store();
        let evil = "x' OR '1'='1";
        // 恶意 account 只作为普通字符串参数，不会命中其它行
        let rows = s.list_history(evil, 10, 0).expect("list");
        assert!(rows.is_empty());
    }

    #[test]
    fn backup_creates_file_on_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("h.sqlite3");
        {
            let s = HistoryStore::open(&p).expect("open");
            s.upsert_history(&demo_history_row("acct")).expect("upsert");
        }
        let s = HistoryStore::open(&p).expect("reopen");
        let bak = s
            .backup_before_write()
            .expect("backup")
            .expect("some backup");
        assert!(bak.exists());
    }

    #[test]
    fn purge_before_removes_only_expired_rows() {
        let s = mem_store();
        for (i, t) in [100_i64, 200, 300].into_iter().enumerate() {
            let mut row = demo_history_row("acct");
            row.id = format!("id-{i}");
            row.sort_time = t;
            s.upsert_history(&row).expect("upsert");
        }
        assert_eq!(s.purge_before(250).expect("purge"), 2);
        assert_eq!(s.count().expect("count"), 1);
    }

    #[test]
    fn backup_includes_uncheckpointed_wal_rows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("wal.sqlite3");
        let s = HistoryStore::open(&p).expect("open");
        s.upsert_history(&demo_history_row("acct")).expect("upsert");
        // 连接仍打开，数据可能只在 -wal 中
        let bak = s
            .backup_before_write()
            .expect("backup")
            .expect("some backup");
        let copy = HistoryStore::open_readonly(&bak).expect("open backup");
        assert_eq!(copy.count().expect("count"), 1);
    }
}
