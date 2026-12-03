//! 会话的本地标记：归档 / 本地隐藏 / 置顶 / 本地命名 / 标签。
//!
//! 为什么单独一张表：`session_index` 是**整源重建**的（扫描完一个来源就删掉重插），
//! 任何用户态挂在索引行上都会被下一轮扫描抹掉。归档时刻、隐藏墓碑、置顶、改名
//! 必须活在索引之外，用 `(source_key, session_id)` 关联；标签是多对多，独立成
//! `session_tag` 表。扫描器对这里一无所知，`replace_source` 也不碰这些表。
//!
//! 归档标记只存在本工具里，不写客户端库；归档功能已撤下，旧标记不再改变列表口径。

use crate::app::db::Db;
use crate::app::error::Result;
use crate::app::sessions::preview;
use chrono::{Local, SecondsFormat};

/// 本地隐藏：远端删不掉（只有云端占位）的会话，删一次就别再出现在列表里。
pub fn hide(db: &Db, keys: &[String]) -> Result<usize> {
    let now = stamp();
    let mut changed = 0;
    for key in keys {
        let target = preview::parse_key(key)?;
        db.write(|conn| {
            conn.execute(
                "INSERT INTO session_marks(source_key, session_id, hidden_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(source_key, session_id) DO UPDATE SET hidden_at = ?3",
                rusqlite::params![target.source_key, target.session_id, now],
            )?;
            Ok(())
        })?;
        changed += 1;
    }
    Ok(changed)
}

/// 归档 / 取消归档。`on = false` 只清归档时刻，不动隐藏标记。
pub fn archive(db: &Db, keys: &[String], on: bool) -> Result<usize> {
    let now = stamp();
    let mut changed = 0;
    for key in keys {
        let target = preview::parse_key(key)?;
        db.write(|conn| {
            if on {
                conn.execute(
                    "INSERT INTO session_marks(source_key, session_id, archived_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(source_key, session_id) DO UPDATE SET archived_at = ?3",
                    rusqlite::params![target.source_key, target.session_id, now],
                )?;
            } else {
                conn.execute(
                    "UPDATE session_marks SET archived_at = NULL
                     WHERE source_key = ?1 AND session_id = ?2",
                    rusqlite::params![target.source_key, target.session_id],
                )?;
                prune_empty(conn, &target.source_key, &target.session_id);
            }
            Ok(())
        })?;
        changed += 1;
    }
    Ok(changed)
}

/// 会话被真删掉之后清掉它的标记，否则同一 session_id 再出现会带着旧状态。
pub fn forget(db: &Db, keys: &[String]) -> Result<()> {
    for key in keys {
        let target = preview::parse_key(key)?;
        db.write(|conn| {
            conn.execute(
                "DELETE FROM session_marks WHERE source_key = ?1 AND session_id = ?2",
                rusqlite::params![target.source_key, target.session_id],
            )?;
            conn.execute(
                "DELETE FROM session_tag WHERE source_key = ?1 AND session_id = ?2",
                rusqlite::params![target.source_key, target.session_id],
            )?;
            Ok(())
        })?;
    }
    Ok(())
}

/// 这个会话被归档了吗（`deleted` 优先级更高，由调用方判）。
pub fn is_archived(db: &Db, key: &str) -> Result<bool> {
    let target = preview::parse_key(key)?;
    db.read(|conn| {
        let hit: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM session_marks
                 WHERE source_key = ?1 AND session_id = ?2 AND archived_at IS NOT NULL",
                rusqlite::params![target.source_key, target.session_id],
                |row| row.get(0),
            )
            .ok();
        Ok(hit.is_some())
    })
}

// ------------------------------------------------------------------ 置顶 / 改名 / 取消隐藏 / 标签

/// 置顶 / 取消置顶。置顶只影响本工具的列表排序，客户端毫无感知。
pub fn pin(db: &Db, keys: &[String], on: bool) -> Result<usize> {
    let now = stamp();
    let mut changed = 0;
    for key in keys {
        let target = preview::parse_key(key)?;
        db.write(|conn| {
            if on {
                conn.execute(
                    "INSERT INTO session_marks(source_key, session_id, pinned_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(source_key, session_id) DO UPDATE SET pinned_at = ?3",
                    rusqlite::params![target.source_key, target.session_id, now],
                )?;
            } else {
                conn.execute(
                    "UPDATE session_marks SET pinned_at = NULL
                     WHERE source_key = ?1 AND session_id = ?2",
                    rusqlite::params![target.source_key, target.session_id],
                )?;
                prune_empty(conn, &target.source_key, &target.session_id);
            }
            Ok(())
        })?;
        changed += 1;
    }
    Ok(changed)
}

/// 本地改名。`Some(title)` 写覆盖标题（**锁定**：扫描永不覆盖它）；
/// `None` = 恢复客户端原标题（清掉覆盖）。空串视同恢复原标题。
pub fn rename(db: &Db, key: &str, title: Option<&str>) -> Result<()> {
    let target = preview::parse_key(key)?;
    let title = title.map(str::trim).filter(|s| !s.is_empty());
    db.write(|conn| {
        match title {
            Some(title) => {
                conn.execute(
                    "INSERT INTO session_marks(source_key, session_id, title_override)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(source_key, session_id) DO UPDATE SET title_override = ?3",
                    rusqlite::params![target.source_key, target.session_id, title],
                )?;
            }
            None => {
                conn.execute(
                    "UPDATE session_marks SET title_override = NULL
                     WHERE source_key = ?1 AND session_id = ?2",
                    rusqlite::params![target.source_key, target.session_id],
                )?;
                prune_empty(conn, &target.source_key, &target.session_id);
            }
        }
        Ok(())
    })
}

/// 取消本地隐藏。Trae 家族的「彻底删除」就是写墓碑（远端删不掉），
/// 这里放开的是同一个标记——确认弹窗要说清「等于恢复显示」。
pub fn unhide(db: &Db, keys: &[String]) -> Result<usize> {
    let mut changed = 0;
    for key in keys {
        let target = preview::parse_key(key)?;
        db.write(|conn| {
            conn.execute(
                "UPDATE session_marks SET hidden_at = NULL
                 WHERE source_key = ?1 AND session_id = ?2",
                rusqlite::params![target.source_key, target.session_id],
            )?;
            prune_empty(conn, &target.source_key, &target.session_id);
            Ok(())
        })?;
        changed += 1;
    }
    Ok(changed)
}

/// 全量替换一个会话的标签。空标签与重复项在写入前压掉。
pub fn tags_set(db: &Db, key: &str, tags: &[String]) -> Result<usize> {
    let target = preview::parse_key(key)?;
    // 有序去重：界面按添加顺序展示，BTreeSet 会打乱，手动去重保序
    let mut clean: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim();
        if tag.is_empty() || clean.iter().any(|t| t == tag) {
            continue;
        }
        clean.push(tag.to_string());
    }
    db.write(|conn| {
        conn.execute(
            "DELETE FROM session_tag WHERE source_key = ?1 AND session_id = ?2",
            rusqlite::params![target.source_key, target.session_id],
        )?;
        for tag in &clean {
            conn.execute(
                "INSERT OR IGNORE INTO session_tag(source_key, session_id, tag)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![target.source_key, target.session_id, tag],
            )?;
        }
        Ok(())
    })?;
    Ok(clean.len())
}

/// 读取一个会话当前挂的标签（按写入顺序）。编辑弹窗打开时用：保存是全量替换，
/// 不先取回已有标签就会把它们清空。
pub fn tags_of(db: &Db, key: &str) -> Result<Vec<String>> {
    let target = preview::parse_key(key)?;
    db.read(|conn| {
        let mut stmt = conn.prepare(
            "SELECT tag FROM session_tag
             WHERE source_key = ?1 AND session_id = ?2
             ORDER BY rowid",
        )?;
        let tags = stmt
            .query_map(
                rusqlite::params![target.source_key, target.session_id],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(tags)
    })
}

/// 两个标记都空、也没有置顶与改名的行没有存在意义。
/// 归档 / 取消隐藏 / 取消置顶 / 恢复原标题共用；标签在独立表里，不参与判断。
fn prune_empty(conn: &rusqlite::Connection, source_key: &str, session_id: &str) {
    let _ = conn.execute(
        "DELETE FROM session_marks
         WHERE source_key = ?1 AND session_id = ?2
           AND archived_at IS NULL AND hidden_at IS NULL
           AND pinned_at IS NULL AND title_override IS NULL",
        rusqlite::params![source_key, session_id],
    );
}

fn stamp() -> String {
    Local::now().to_rfc3339_opts(SecondsFormat::Secs, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(db: &Db, source: &str, sid: &str, last_at: i64, state: &str) {
        db.write(|conn| {
            conn.execute(
                "INSERT INTO session_index
                 (kind, source_key, source_label, account, session_id, title, last_at, state)
                 VALUES ('qoder', ?1, 'Qoder', '', ?2, 't', ?3, ?4)",
                rusqlite::params![source, sid, last_at, state],
            )?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn archive_and_unarchive_roundtrip() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        seed(&db, "qoder_cn", "s1", 1, "visible");
        let key = "qoder|qoder_cn||s1".to_string();
        assert!(!is_archived(&db, &key).unwrap());
        archive(&db, std::slice::from_ref(&key), true).unwrap();
        assert!(is_archived(&db, &key).unwrap());
        archive(&db, std::slice::from_ref(&key), false).unwrap();
        assert!(!is_archived(&db, &key).unwrap());
    }

    /// 置顶：unpin 之后行被修剪掉（不留空壳）。
    #[test]
    fn pin_roundtrip_and_prune() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        seed(&db, "qoder_cn", "s1", 1, "visible");
        let key = "qoder|qoder_cn||s1".to_string();
        pin(&db, std::slice::from_ref(&key), true).unwrap();
        // 置顶行存在
        let rows: i64 = db
            .read(
                |conn| Ok(conn.query_row("SELECT COUNT(*) FROM session_marks", [], |r| r.get(0))?),
            )
            .unwrap();
        assert_eq!(rows, 1);
        pin(&db, std::slice::from_ref(&key), false).unwrap();
        let rows: i64 = db
            .read(
                |conn| Ok(conn.query_row("SELECT COUNT(*) FROM session_marks", [], |r| r.get(0))?),
            )
            .unwrap();
        assert_eq!(rows, 0, "取消置顶后空壳行要被修剪");
    }

    /// 改名：写覆盖 → 扫描整源重建（replace 走的同一张索引表）不丢；
    /// 恢复原标题 → 覆盖清掉、空壳行修剪。空串视同恢复。
    #[test]
    fn rename_override_survives_rescan() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        seed(&db, "qoder_cn", "s1", 1, "visible");
        let key = "qoder|qoder_cn||s1".to_string();
        rename(&db, &key, Some("我的命名")).unwrap();
        // 模拟一轮扫描更新了这行（marks 与索引行互不相干，不该被波及）
        db.write(|conn| {
            conn.execute(
                "UPDATE session_index SET last_at = 2 WHERE session_id = 's1'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let title: String = db
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT title_override FROM session_marks
                     WHERE source_key = 'qoder_cn' AND session_id = 's1'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(title, "我的命名");
        rename(&db, &key, Some("")).unwrap();
        let rows: i64 = db
            .read(
                |conn| Ok(conn.query_row("SELECT COUNT(*) FROM session_marks", [], |r| r.get(0))?),
            )
            .unwrap();
        assert_eq!(rows, 0, "空串 = 恢复原标题，空壳行修剪");
    }

    /// 取消隐藏与标签：unhide 清墓碑；tags_set 全量替换、去重、去空。
    #[test]
    fn unhide_and_tags_replace() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        seed(&db, "qoder_cn", "s1", 1, "visible");
        let key = "qoder|qoder_cn||s1".to_string();
        hide(&db, std::slice::from_ref(&key)).unwrap();
        unhide(&db, std::slice::from_ref(&key)).unwrap();
        let rows: i64 = db
            .read(
                |conn| Ok(conn.query_row("SELECT COUNT(*) FROM session_marks", [], |r| r.get(0))?),
            )
            .unwrap();
        assert_eq!(rows, 0, "取消隐藏后空壳行被修剪");

        let tags = vec!["工作".into(), " 工作 ".into(), String::new(), "重要".into()];
        assert_eq!(tags_set(&db, &key, &tags).unwrap(), 2, "去空、去重");
        // tags_of 读回刚写的两个、按写入顺序：编辑弹窗靠它回填，避免全量替换清空已有标签
        assert_eq!(
            tags_of(&db, &key).unwrap(),
            vec!["工作".to_string(), "重要".to_string()]
        );
        let count: i64 = db
            .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM session_tag", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(count, 2);
        tags_set(&db, &key, &[]).unwrap();
        let count: i64 = db
            .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM session_tag", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(count, 0, "全量替换：传空数组即清空");
        assert!(tags_of(&db, &key).unwrap().is_empty(), "清空后读回空");
        // 没挂过标签的会话读回空数组，而不是报错
        assert!(tags_of(&db, "qoder|qoder_cn||nope").unwrap().is_empty());
    }
}
