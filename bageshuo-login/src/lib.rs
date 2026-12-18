//! 桌面壳共用件：WebView2 登录窗口与设备标识。GPUI 版和 Hex 壳都用这一份，
//! 登录逻辑不重复实现。
//!
//! - [`login`]：按需创建的 WebView2 登录窗口（Windows）。网关只认登录页写下的
//!   `DICT_UT` / `DICT_SESS` / `DICT_LOGIN` Cookie，窗口拿到 Cookie 后换账号资料，
//!   落盘到配置的 `login.cookies`。
//! - [`device`]：取票请求要带的 `imei`（由持久化设备 ID 派生）、系统版本与屏幕尺寸。

pub mod device;
pub mod login;
