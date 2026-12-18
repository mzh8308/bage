//! 内嵌资源：图标 SVG 与品牌图，编译期打进二进制（Windows 上无需附带资源目录）。

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use gpui::{AssetSource, Image, ImageFormat, Result, SharedString};

static LOGO_IMAGE: OnceLock<Arc<Image>> = OnceLock::new();

/// 返回内嵌的官方小鸟 PNG 图像（`Arc<Image>`，GPUI 可直接同步渲染，不依赖外部路径）。
pub fn logo_image() -> Arc<Image> {
    LOGO_IMAGE
        .get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/logo.png").to_vec(),
            ))
        })
        .clone()
}

/// 应用资源集合。
pub struct Assets;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        fn icon_bytes(path: &str) -> Option<&'static [u8]> {
            match path {
                $(
                    concat!("icons/", $name, ".svg") => Some(include_bytes!(concat!("../assets/icons/", $name, ".svg")).as_slice()),
                )*
                _ => None,
            }
        }

        fn icon_names() -> Vec<SharedString> {
            vec![$(SharedString::from(concat!($name, ".svg"))),*]
        }
    };
}

icons!(
    "bolt",
    "book",
    "chevron",
    "clock",
    "close",
    "download",
    "gauge",
    "gear",
    "info",
    "logo-bee",
    "mic",
    "more",
    "plus",
    "refresh",
    "search",
    "share",
    "shield",
    "stop",
    "trash",
    "translate",
    "user",
);

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = icon_bytes(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        match path {
            "logo.png" => Ok(Some(Cow::Borrowed(
                include_bytes!("../assets/logo.png").as_slice(),
            ))),
            _ => Ok(None),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path == "icons" || path.is_empty() {
            return Ok(icon_names());
        }
        Ok(Vec::new())
    }
}
