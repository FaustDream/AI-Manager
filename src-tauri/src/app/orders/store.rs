//! 订单存储：独立的 `data/orders.db`，与 `app.db` 分开。
//!
//! 为什么单独一个库：订单表是新增业务，不动既有库的 schema 与备份链路；
//! 订单数据（含收货信息）也能被单独备份、单独清空，不影响账号与会话。
//!
//! 写入语义（与 Reflow 的 `mergeOrderLists` 对齐）：
//! - 主键 `(platform, account, order_id)`，重复抓取只更新不新增；
//! - **空值不覆盖旧值**：重新抓取时某些平台只返回部分字段，用空串覆盖会把
//!   上一次抓到的地址/时间抹掉；
//! - `order_state` 每次按最新文案重算并覆盖——退款/收货这类状态变化要能反映。

use crate::app::error::Result;
use crate::app::orders::types::{Order, OrderState, UpsertReport};
use crate::app::paths;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 平台运行态：昵称、最近一次成功抓取时间与登录标记。登录态本身在浏览器
/// profile 里，这里只存展示用元信息（`logged_in` 是登录成功的记录，不读 Cookie）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlatformState {
    pub nickname: String,
    pub last_fetch_at: i64,
    pub logged_in: bool,
}

pub struct OrderStore {
    write: Mutex<Connection>,
    read: Mutex<Connection>,
}

impl OrderStore {
    pub fn open() -> Result<Self> {
        Self::open_at(&paths::orders_db())
    }

    /// 测试用：直接指定库路径，不读全局 data_dir，用例之间互不干扰。
    pub fn open_at(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let write = open_conn(path)?;
        let read = open_conn(path)?;
        let store = Self {
            write: Mutex::new(write),
            read: Mutex::new(read),
        };
        store.bootstrap()?;
        Ok(store)
    }

    fn bootstrap(&self) -> Result<()> {
        self.write(|conn| {
            conn.execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE IF NOT EXISTS orders (
                     platform          TEXT NOT NULL,
                     account           TEXT NOT NULL,
                     order_id          TEXT NOT NULL,
                     created_at        TEXT,
                     title             TEXT NOT NULL DEFAULT '',
                     image_url         TEXT NOT NULL DEFAULT '',
                     unit_price        TEXT NOT NULL DEFAULT '',
                     paid_amount       TEXT NOT NULL DEFAULT '',
                     quantity          INTEGER,
                     status            TEXT NOT NULL DEFAULT '',
                     order_state       TEXT NOT NULL DEFAULT 'pending',
                     shop_name         TEXT NOT NULL DEFAULT '',
                     receiver_name     TEXT NOT NULL DEFAULT '',
                     receiver_address  TEXT NOT NULL DEFAULT '',
                     receiver_phone    TEXT NOT NULL DEFAULT '',
                     logistics_company TEXT NOT NULL DEFAULT '',
                     tracking_no       TEXT NOT NULL DEFAULT '',
                     paid_at           TEXT,
                     shipped_at        TEXT,
                     completed_at      TEXT,
                     extra_json        TEXT NOT NULL DEFAULT '{}',
                     updated_at        INTEGER NOT NULL DEFAULT 0,
                     PRIMARY KEY (platform, account, order_id)
                 );
                 CREATE INDEX IF NOT EXISTS idx_orders_created
                     ON orders(created_at);
                 CREATE INDEX IF NOT EXISTS idx_orders_state
                     ON orders(platform, order_state);
                 CREATE TABLE IF NOT EXISTS platform_state (
                     platform      TEXT PRIMARY KEY,
                     nickname      TEXT NOT NULL DEFAULT '',
                     last_fetch_at INTEGER NOT NULL DEFAULT 0,
                     logged_in     INTEGER NOT NULL DEFAULT 0
                 );",
            )?;
            // 老库没有 logged_in 列：加列失败（已存在）直接忽略
            let _ = conn.execute(
                "ALTER TABLE platform_state ADD COLUMN logged_in INTEGER NOT NULL DEFAULT 0",
                [],
            );
            // 昵称编码口径变更前存的旧值（`%XX` / `\uXXXX` 字面串）不会因代码更新自动重算，
            // 启动时按当前解码规则回填一次，只在解码确有变化时写库。
            let rows: Vec<(String, String)> = conn
                .prepare("SELECT platform, nickname FROM platform_state WHERE nickname <> ''")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .filter_map(std::result::Result::ok)
                .collect();
            for (platform, nickname) in rows {
                let decoded = super::session::percent_decode(&nickname);
                if decoded != nickname {
                    conn.execute(
                        "UPDATE platform_state SET nickname = ?1 WHERE platform = ?2",
                        params![decoded, platform],
                    )?;
                }
            }
            Ok(())
        })
    }

    /// 写入一批订单。新增与更新分开统计，界面能说清「抓到 N 单，其中 M 单是新的」。
    pub fn upsert(&self, orders: &[Order]) -> Result<UpsertReport> {
        if orders.is_empty() {
            return Ok(UpsertReport::default());
        }
        let now = crate::app::timeutil::now_ms();
        self.write(|conn| {
            let before: i64 = conn.query_row("SELECT COUNT(*) FROM orders", [], |row| row.get(0))?;
            let tx = conn.unchecked_transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO orders (
                         platform, account, order_id, created_at, title, image_url,
                         unit_price, paid_amount, quantity, status, order_state,
                         shop_name, receiver_name, receiver_address, receiver_phone,
                         logistics_company, tracking_no, paid_at, shipped_at,
                         completed_at, extra_json, updated_at
                     ) VALUES (
                         ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                         ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22
                     )
                     ON CONFLICT(platform, account, order_id) DO UPDATE SET
                         created_at        = COALESCE(excluded.created_at, orders.created_at),
                         title             = CASE WHEN excluded.title <> '' THEN excluded.title ELSE orders.title END,
                         image_url         = CASE WHEN excluded.image_url <> '' THEN excluded.image_url ELSE orders.image_url END,
                         unit_price        = CASE WHEN excluded.unit_price <> '' THEN excluded.unit_price ELSE orders.unit_price END,
                         paid_amount       = CASE WHEN excluded.paid_amount <> '' THEN excluded.paid_amount ELSE orders.paid_amount END,
                         quantity          = COALESCE(excluded.quantity, orders.quantity),
                         status            = CASE WHEN excluded.status <> '' THEN excluded.status ELSE orders.status END,
                         order_state       = CASE WHEN excluded.status = '' AND excluded.paid_amount = '' THEN orders.order_state ELSE excluded.order_state END,
                         shop_name         = CASE WHEN excluded.shop_name <> '' THEN excluded.shop_name ELSE orders.shop_name END,
                         receiver_name     = CASE WHEN excluded.receiver_name <> '' THEN excluded.receiver_name ELSE orders.receiver_name END,
                         receiver_address  = CASE WHEN excluded.receiver_address <> '' THEN excluded.receiver_address ELSE orders.receiver_address END,
                         receiver_phone    = CASE WHEN excluded.receiver_phone <> '' THEN excluded.receiver_phone ELSE orders.receiver_phone END,
                         logistics_company = CASE WHEN excluded.logistics_company <> '' THEN excluded.logistics_company ELSE orders.logistics_company END,
                         tracking_no       = CASE WHEN excluded.tracking_no <> '' THEN excluded.tracking_no ELSE orders.tracking_no END,
                         paid_at           = COALESCE(excluded.paid_at, orders.paid_at),
                         shipped_at        = COALESCE(excluded.shipped_at, orders.shipped_at),
                         completed_at      = COALESCE(excluded.completed_at, orders.completed_at),
                         extra_json        = CASE WHEN excluded.extra_json = '{}' THEN orders.extra_json ELSE excluded.extra_json END,
                         updated_at        = excluded.updated_at",
                )?;
                for order in orders {
                    let extra_json = serde_json::to_string(&order.extra).unwrap_or_else(|_| "{}".into());
                    stmt.execute(params![
                        order.platform,
                        order.account,
                        order.order_id,
                        order.created_at,
                        order.title,
                        order.image_url,
                        order.unit_price,
                        order.paid_amount,
                        order.quantity,
                        order.status,
                        order.order_state.as_str(),
                        order.shop_name,
                        order.receiver_name,
                        order.receiver_address,
                        order.receiver_phone,
                        order.logistics_company,
                        order.tracking_no,
                        order.paid_at,
                        order.shipped_at,
                        order.completed_at,
                        extra_json,
                        now,
                    ])?;
                }
            }
            tx.commit()?;
            let after: i64 = conn.query_row("SELECT COUNT(*) FROM orders", [], |row| row.get(0))?;
            let inserted = (after - before).max(0) as u64;
            Ok(UpsertReport {
                inserted,
                updated: orders.len() as u64 - inserted,
            })
        })
    }

    /// 全量读取（界面总览与导出都从这一份数据算，口径不会分叉）。
    pub fn all(&self) -> Result<Vec<Order>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT platform, account, order_id, created_at, title, image_url,
                        unit_price, paid_amount, quantity, status, order_state,
                        shop_name, receiver_name, receiver_address, receiver_phone,
                        logistics_company, tracking_no, paid_at, shipped_at,
                        completed_at, extra_json
                 FROM orders
                 ORDER BY COALESCE(created_at, '') DESC, platform, order_id",
            )?;
            let rows = stmt.query_map([], |row| {
                let extra_text: String = row.get(20)?;
                let extra: BTreeMap<String, String> =
                    serde_json::from_str(&extra_text).unwrap_or_default();
                Ok(Order {
                    platform: row.get(0)?,
                    account: row.get(1)?,
                    order_id: row.get(2)?,
                    created_at: row.get(3)?,
                    title: row.get(4)?,
                    image_url: row.get(5)?,
                    unit_price: row.get(6)?,
                    paid_amount: row.get(7)?,
                    quantity: row.get(8)?,
                    status: row.get(9)?,
                    order_state: OrderState::parse(&row.get::<_, String>(10)?),
                    shop_name: row.get(11)?,
                    receiver_name: row.get(12)?,
                    receiver_address: row.get(13)?,
                    receiver_phone: row.get(14)?,
                    logistics_company: row.get(15)?,
                    tracking_no: row.get(16)?,
                    paid_at: row.get(17)?,
                    shipped_at: row.get(18)?,
                    completed_at: row.get(19)?,
                    extra,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// 各平台单量（侧栏与概览用）。
    pub fn count_by_platform(&self) -> Result<Vec<(String, u64)>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT platform, COUNT(*) FROM orders GROUP BY platform ORDER BY platform",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64))
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub fn platform_state(&self, platform: &str) -> Result<PlatformState> {
        self.read(|conn| {
            let hit = conn
                .query_row(
                    "SELECT nickname, last_fetch_at, logged_in FROM platform_state WHERE platform = ?1",
                    params![platform],
                    |row| {
                        Ok(PlatformState {
                            nickname: row.get(0)?,
                            last_fetch_at: row.get(1)?,
                            logged_in: row.get::<_, i64>(2)? != 0,
                        })
                    },
                )
                .optional()?;
            Ok(hit.unwrap_or_default())
        })
    }

    pub fn set_platform_state(&self, platform: &str, state: &PlatformState) -> Result<()> {
        self.write(|conn| {
            conn.execute(
                "INSERT INTO platform_state (platform, nickname, last_fetch_at, logged_in)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(platform) DO UPDATE SET
                     nickname = excluded.nickname,
                     last_fetch_at = excluded.last_fetch_at,
                     logged_in = excluded.logged_in",
                params![
                    platform,
                    state.nickname,
                    state.last_fetch_at,
                    if state.logged_in { 1 } else { 0 }
                ],
            )?;
            Ok(())
        })
    }

    /// 清空订单（保留登录态）。返回删除行数。
    pub fn clear(&self) -> Result<u64> {
        self.write(|conn| {
            let deleted = conn.execute("DELETE FROM orders", [])? as u64;
            // 抓取时间一并归零：否则界面会显示「刚抓过」但一条订单都没有
            conn.execute("UPDATE platform_state SET last_fetch_at = 0", [])?;
            Ok(deleted)
        })
    }

    /// 删除单个平台的订单（「重新抓取」前清该平台用）。
    pub fn delete_platform(&self, platform: &str) -> Result<u64> {
        self.write(|conn| {
            let deleted =
                conn.execute("DELETE FROM orders WHERE platform = ?1", params![platform])? as u64;
            conn.execute(
                "UPDATE platform_state SET last_fetch_at = 0 WHERE platform = ?1",
                params![platform],
            )?;
            Ok(deleted)
        })
    }

    /// 每平台单量 + 最近写入时间（设置页「订单数据」）。
    pub fn cache_summary(&self) -> Result<Vec<(String, u64, i64)>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT platform, COUNT(*), COALESCE(MAX(updated_at), 0)
                 FROM orders GROUP BY platform ORDER BY platform",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    fn write<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut conn = self
            .write
            .lock()
            .map_err(|e| crate::app::error::AppError::new(
                crate::app::error::ErrorKind::Sqlite,
                format!("订单库写锁损坏：{e}"),
            ))?;
        f(&mut conn)
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = self
            .read
            .lock()
            .map_err(|e| crate::app::error::AppError::new(
                crate::app::error::ErrorKind::Sqlite,
                format!("订单库读锁损坏：{e}"),
            ))?;
        f(&conn)
    }
}

fn open_conn(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")?;
    Ok(conn)
}

/// 导出目录（不存在时创建）。导出文件是用户可见产物，放在 data/exports/orders。
pub fn export_dir() -> PathBuf {
    paths::orders_export_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn order(id: &str, amount: &str, status: &str) -> Order {
        Order {
            platform: "jd".into(),
            account: "u1".into(),
            order_id: id.into(),
            created_at: Some("2026-01-02 03:04:05".into()),
            title: format!("商品 {id}"),
            paid_amount: amount.into(),
            status: status.into(),
            order_state: crate::app::orders::state::order_state_of(status, amount),
            ..Default::default()
        }
    }

    #[test]
    fn upsert_reports_inserted_then_updated() {
        let dir = TempDir::new().unwrap();
        let store = OrderStore::open_at(&dir.path().join("orders.db")).unwrap();
        let first = store.upsert(&[order("1", "10.00", "交易成功")]).unwrap();
        assert_eq!(first.inserted, 1);
        assert_eq!(first.updated, 0);

        let second = store.upsert(&[order("1", "10.00", "交易成功")]).unwrap();
        assert_eq!(second.inserted, 0);
        assert_eq!(second.updated, 1);
        assert_eq!(store.all().unwrap().len(), 1);
    }

    #[test]
    fn upsert_keeps_old_fields_when_incoming_is_empty() {
        let dir = TempDir::new().unwrap();
        let store = OrderStore::open_at(&dir.path().join("orders.db")).unwrap();
        let mut full = order("1", "10.00", "交易成功");
        full.receiver_name = "张三".into();
        full.receiver_address = "某省某市".into();
        store.upsert(&[full]).unwrap();

        let mut sparse = order("1", "", "");
        sparse.receiver_name.clear();
        sparse.receiver_address.clear();
        store.upsert(&[sparse]).unwrap();

        let rows = store.all().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].receiver_name, "张三");
        assert_eq!(rows[0].receiver_address, "某省某市");
        // 状态按新文案重算：空文案 + 有旧实付 → 仍是 success
        assert_eq!(rows[0].order_state, OrderState::Success);
    }

    #[test]
    fn bootstrap_decodes_legacy_nicknames() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("orders.db");
        {
            let store = OrderStore::open_at(&path).unwrap();
            store
                .set_platform_state(
                    "jd",
                    &PlatformState {
                        nickname: "%E6%B5%AA%E9%B9%A4".into(),
                        last_fetch_at: 1,
                        logged_in: true,
                    },
                )
                .unwrap();
            store
                .set_platform_state(
                    "taobao",
                    &PlatformState {
                        nickname: "\\u9006\\u88AD\\u4EBA".into(),
                        last_fetch_at: 1,
                        logged_in: true,
                    },
                )
                .unwrap();
        }
        // 重新打开（模拟升级后启动）应自动按新口径解码回填
        let store = OrderStore::open_at(&path).unwrap();
        assert_eq!(store.platform_state("jd").unwrap().nickname, "浪鹤");
        assert_eq!(store.platform_state("taobao").unwrap().nickname, "逆袭人");
    }

    #[test]
    fn state_change_is_written() {
        let dir = TempDir::new().unwrap();
        let store = OrderStore::open_at(&dir.path().join("orders.db")).unwrap();
        store.upsert(&[order("1", "10.00", "待发货")]).unwrap();
        assert_eq!(store.all().unwrap()[0].order_state, OrderState::Pending);
        store.upsert(&[order("1", "10.00", "已退款")]).unwrap();
        assert_eq!(store.all().unwrap()[0].order_state, OrderState::Refunded);
    }

    #[test]
    fn clear_removes_rows_and_resets_fetch_time() {
        let dir = TempDir::new().unwrap();
        let store = OrderStore::open_at(&dir.path().join("orders.db")).unwrap();
        store.upsert(&[order("1", "10.00", "交易成功")]).unwrap();
        store
            .set_platform_state(
                "jd",
                &PlatformState {
                    nickname: "小明".into(),
                    last_fetch_at: 123,
                    logged_in: true,
                },
            )
            .unwrap();
        assert_eq!(store.clear().unwrap(), 1);
        assert!(store.all().unwrap().is_empty());
        assert_eq!(store.platform_state("jd").unwrap().last_fetch_at, 0);
    }

    #[test]
    fn extra_round_trips() {
        let dir = TempDir::new().unwrap();
        let store = OrderStore::open_at(&dir.path().join("orders.db")).unwrap();
        let mut o = order("1", "10.00", "交易成功");
        o.extra.insert("bizType".into(), "5000".into());
        store.upsert(&[o]).unwrap();
        let rows = store.all().unwrap();
        assert_eq!(rows[0].extra.get("bizType").map(String::as_str), Some("5000"));
    }
}
