//! 订单归集的模块出口：平台元信息与共享常量。

pub mod adapters;
pub mod export;
pub mod fetch;
pub mod login;
pub mod session;
pub mod state;
pub mod store;
pub mod types;
pub mod util;

/// 平台元信息。id 与 Reflow 适配器 id 一致（也是订单表里的 `platform`）。
pub struct PlatformMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub home_url: &'static str,
    /// 登录页（弹窗内网页登录 / 二维码提取用）
    pub login_url: &'static str,
}

/// 注册顺序即界面侧栏顺序：闲鱼 → 京东 → 淘宝 → 拼多多。
pub const PLATFORMS: &[PlatformMeta] = &[
    PlatformMeta {
        id: "xianyu",
        name: "闲鱼",
        home_url: "https://www.goofish.com/bought",
        login_url: "https://passport.goofish.com/mini_login.htm?lang=zh_cn&appName=xianyu&appEntrance=web&styleType=vertical",
    },
    PlatformMeta {
        id: "jd",
        name: "京东",
        home_url: "https://order.jd.com/center/list.action",
        login_url: "https://passport.jd.com/new/login.aspx",
    },
    PlatformMeta {
        id: "taobao",
        name: "淘宝",
        home_url: "https://buyertrade.taobao.com/trade/itemlist/list_bought_items.htm",
        login_url: "https://login.taobao.com/member/login.jhtml",
    },
    PlatformMeta {
        id: "pdd",
        name: "拼多多",
        home_url: "https://mobile.yangkeduo.com/orders.html",
        login_url: "https://mobile.yangkeduo.com/login.html",
    },
];

pub fn platform_meta(id: &str) -> Option<&'static PlatformMeta> {
    PLATFORMS.iter().find(|p| p.id == id)
}

/// 未知 id 原样返回，界面不会出现空白平台名。
pub fn platform_name(id: &str) -> &str {
    platform_meta(id).map(|p| p.name).unwrap_or(id)
}

pub fn is_known_platform(id: &str) -> bool {
    platform_meta(id).is_some()
}
