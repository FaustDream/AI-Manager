//! ZCode 账号库。
//!
//! 一个平台一个目录：身份（`identity`）、设置（`settings`）、账号库操作与归并（`store`）、
//! 额度（`quota`）、活动资格与领取（`claim`）、添加账号的授权登录（`oauth`）。
//! 对界面的载荷集中在 `types`。客户端文件怎么读怎么写仍在 `providers::zcode`，
//! 这里只管账号库这一侧的规则：谁是同一个号、谁能被自动任务动、什么时候能再问平台。

pub mod claim;
pub mod identity;
pub mod oauth;
pub mod quota;
pub mod settings;
pub mod store;
pub mod types;
