# Neko Desktop · GPUI 主窗开发版

Windows x64 未签名开发程序。适用于可用 Direct3D 11 的交互桌面。解压到空目录后打开 neko-desktop.exe。请保留说明、THIRD-PARTY.txt 与 PulsoIcon-LICENSE.txt。不要覆盖旧客户端。开发用构建，禁止作为正式版分发。

- Windows 默认显示本机 CPU、内存和电源。CPU 需要两次有效读数。每 5 秒采样，保留约 5 分钟。趋势缺口表示没有可靠读数。仅在内存保存，退出清空。
- 设置内比较侧边导航、分栏控制中心和轻量工作台。隐私页核对范围。铃铛查看本机采样提醒。Ctrl+1 概览，Ctrl+2 隐私，Ctrl+, 设置，Ctrl+T 切换明暗，Esc 返回，Tab 与 Shift+Tab 移焦，Enter 或空格操作。
- 这是独立的主窗候选。未接管托盘，Ctrl+W 最小化，关闭窗口或 Ctrl+Q 退出。普通模式只记录窗口几何与最大化状态。退出后可切回原有 neko-status.exe 托盘原型。
- 用 PowerShell 运行 `./neko-desktop.exe --demo` 看合成数据，配合 `--sidebar`、`--split`、`--dark`、`--contrast`、`--still`、`--stale` 或 `--failed`。演示模式不记录窗口。Linux 开发环境限定演示。
- 仅 `./neko-desktop.exe --pair-lab` 启用配对演练。在隐私页点开始，用合成身份连接进程自己创建的 127.0.0.1 随机端口。核对来源后 20 秒内确认。离页、失焦或隐藏将取消未完成操作。可解除模拟配对。没有用户登录、长期密钥存储、真实服务连接或分享能力。
- 从仓库根执行 `cargo run --manifest-path desktop/Cargo.toml --locked -- --demo`。依赖 GPUI Kit 1.1.0，Windows 需 stable MSVC、Visual Studio 的 C++ 桌面组件及 Windows SDK（fxc）。Linux 需 X11、Vulkan、字体与相应开发包，简体中文建议 Noto Sans CJK SC。测试用 `cargo test --manifest-path desktop/Cargo.toml --locked`。
