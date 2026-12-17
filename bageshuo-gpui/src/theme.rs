//! 设计令牌：颜色取自原版 CSS / 截图像素采样，尺寸取自 1000×700 基准窗口。
// 部分令牌与快捷函数预留给后续浮层/托盘/新页面使用。
#![allow(dead_code)]

use gpui::prelude::*;
use gpui::{px, rgb, Div, FontWeight, IntoElement, Pixels, Rgba, SharedString};

/// 窗口画布（侧栏底色）。
pub fn canvas() -> Rgba {
    rgb(0xf3f4f5)
}
/// 主内容卡片底色。
pub fn surface() -> Rgba {
    rgb(0xffffff)
}
/// 主文字。
pub fn ink() -> Rgba {
    rgb(0x1a1c1f)
}
/// 次级文字。
pub fn ink2() -> Rgba {
    rgb(0x3b3c40)
}
/// 正文文字（略浅）。
pub fn body_text() -> Rgba {
    rgb(0x2c2e33)
}
/// 弱化文字。
pub fn muted() -> Rgba {
    rgb(0x969799)
}
/// 分隔线。
pub fn hairline() -> Rgba {
    rgb(0xe7eaee)
}
/// 行内分隔线（更浅）。
pub fn divider() -> Rgba {
    rgb(0xf0f1f2)
}
/// 分段控件底色。
pub fn seg_bg() -> Rgba {
    rgb(0xf2f3f5)
}
/// 标签底色。
pub fn chip() -> Rgba {
    rgb(0xf4f5f6)
}
/// 强调蓝。
pub fn blue() -> Rgba {
    rgb(0x1a75ff)
}
/// 侧栏选中项底色。
pub fn nav_active() -> Rgba {
    rgb(0xe8eaed)
}
/// 侧栏未选中图标。
pub fn nav_icon() -> Rgba {
    rgb(0x4a4d52)
}
/// 品牌黄。
pub fn brand_yellow() -> Rgba {
    rgb(0xdebb0b)
}
/// 用量页橙色。
pub fn amber() -> Rgba {
    rgb(0xf7a51f)
}
/// 用量页浅橙（热力图低档）。
pub fn amber_light() -> Rgba {
    rgb(0xfbe2b4)
}
/// 用量页高亮卡片底色。
pub fn cream() -> Rgba {
    rgb(0xfdf8f1)
}
/// 用量页高亮卡片描边。
pub fn cream_border() -> Rgba {
    rgb(0xf6e6cf)
}
/// 成功绿（已开启）。
pub fn success() -> Rgba {
    rgb(0x2f9e5f)
}
/// 成功绿底色。
pub fn success_bg() -> Rgba {
    rgb(0xe9f6ee)
}
/// 深色主按钮。
pub fn solid_dark() -> Rgba {
    rgb(0x1f2023)
}
/// 侧栏功能卡底色（白）。
pub fn panel() -> Rgba {
    rgb(0xffffff)
}

/// 基准窗口尺寸（与原版一致）。
pub const WINDOW_W: f32 = 1000.0;
pub const WINDOW_H: f32 = 700.0;
/// 侧栏宽度（像素校准值）。
pub const SIDEBAR_W: f32 = 203.0;
/// 内容列宽（x=268..926）。
pub const CONTENT_W: f32 = 658.0;

/// 字号常量。
pub mod size {
    pub const TITLE: f32 = 20.0;
    pub const SUBTITLE: f32 = 13.0;
    pub const BODY: f32 = 13.0;
    pub const SMALL: f32 = 11.5;
    pub const TINY: f32 = 10.5;
}

/// 生成一段文本元素（样式可继续链式设置）。
pub fn text(content: impl Into<SharedString>) -> Div {
    gpui::div().child(content.into())
}

/// 常用文本样式组合。
pub fn label(content: impl Into<SharedString>, size: f32, weight: FontWeight, color: Rgba) -> Div {
    text(content)
        .text_size(px(size))
        .font_weight(weight)
        .text_color(color)
}

/// 页面标题（20 / 700）。
pub fn title(content: impl Into<SharedString>) -> Div {
    label(content, size::TITLE, FontWeight::BOLD, ink())
}

/// 页面副标题（13 / 400 / muted）。
pub fn subtitle(content: impl Into<SharedString>) -> Div {
    label(content, size::SUBTITLE, FontWeight::NORMAL, muted())
}

/// 间距快捷方式。
pub fn gap(size: Pixels) -> Div {
    gpui::div().h(size).w_full()
}

/// 弹性占位。
pub fn spacer() -> Div {
    gpui::div().flex_1()
}

/// 细横线。
pub fn rule() -> impl IntoElement {
    gpui::div().h(px(1.0)).w_full().bg(divider())
}
