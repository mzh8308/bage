//! Windows 资源嵌入：应用图标 + 版本信息（其余平台为空操作）。

fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico")
            .set("ProductName", "网易叭哥说")
            .set("FileDescription", "网易叭哥说")
            .set("LegalCopyright", "MIT")
            .set_language(0x0804);
        if let Err(err) = res.compile() {
            println!("cargo:warning=嵌入 Windows 资源失败：{err}");
        }
    }
}
