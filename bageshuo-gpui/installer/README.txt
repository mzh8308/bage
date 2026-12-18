网易叭哥说（GPUI 重构版）Windows 绿色版
=========================================

运行
----
双击 bageshuo.exe 即可启动。首次运行会在 %APPDATA%\com.bageshuo 下
创建配置与历史数据库，与原版数据结构兼容。

语音转写凭据
------------
与官方客户端一致，语音识别签名凭据已内置于程序，安装即用，无需额外配置。
如需切换到自建/测试服务，可用环境变量 BAGESHUO_SECRET / BAGESHUO_KEY_ID 覆盖。

登录
----
点击设置页「账户」卡片中的「登录」，会按需弹出内置 WebView2 登录窗口，
加载官方登录页；完成手机号验证码 / 扫码登录后窗口自动关闭并同步账户信息。
需要系统已安装 Microsoft Edge WebView2 Runtime（Windows 11 与新版 Windows 10 默认自带）。
登录态与原版共用 %APPDATA%\com.bageshuo\bageshuo-settings-v2.json 中的
login 段（含会话 Cookie），不会在日志中输出凭据；退出登录会同时清理登录窗口缓存。

退出
----
点击窗口关闭按钮会最小化到系统托盘，右键托盘图标可「显示主窗口」或「退出」。
