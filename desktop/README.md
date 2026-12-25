# Neko Desktop · GPUI 主窗开发版

Windows x64 未签名开发程序。适用于可用 Direct3D 11 的交互桌面。解压到空目录后打开 neko-desktop.exe。请保留说明、THIRD-PARTY.txt 与 PulsoIcon-LICENSE.txt。不要覆盖旧客户端。开发用构建，禁止作为正式版分发。

- Windows 默认显示本机 CPU、内存和电源。CPU 需要两次有效读数。每 5 秒采样，保留约 5 分钟。趋势缺口表示没有可靠读数。仅在内存保存，退出清空。
- 设置内比较侧边导航、分栏控制中心和轻量工作台。隐私页核对范围。铃铛查看本机采样提醒。Ctrl+1 概览，Ctrl+2 隐私，Ctrl+, 设置，Ctrl+T 切换明暗，Esc 返回，Tab 与 Shift+Tab 移焦，Enter 或空格操作。
- Windows 普通启动启用单实例和托盘。点 × 或按 Ctrl+W 释放主窗，保留采样。点托盘、从右键菜单选打开或再次启动即可唤回。无托盘或传入 `--no-tray` 时 Ctrl+W 最小化，× 退出。Ctrl+Q 或托盘菜单可完全退出。普通模式在本机 %LOCALAPPDATA%\NekoStatusDesktopRust 下记录窗口几何与最大化状态（window-v1）和外观（appearance-v1）。退出后可切回原有 neko-status.exe 托盘原型。
- 设置中分别选跟随系统、浅色、深色与强调色。默认雾霭蓝，另有鸢尾蓝紫、石墨灰、薰衣草、暖杏、樱花、海洋蓝。可主动选择跟随 Windows 强调色，或输入六位 HEX 后点应用。为保证辨识度，显示色可能与原色有差别。支持减少动态效果、高对比度与恢复默认外观。高对比度生效时 Ctrl+T 先退出高对比度。布局只影响本次窗口。
- 用 PowerShell 运行 `./neko-desktop.exe --demo` 看合成数据，配合 `--sidebar`、`--workbench`、`--dark`、`--contrast`、`--still`、`--stale` 或 `--failed`。演示和配对演练不读写窗口和外观。普通演示关闭即退出，Windows 下加 `--demo --tray` 单独验证合成托盘。配对演练始终禁用托盘。用 `--accent=0` 至 `--accent=6` 固定预设。Linux 开发环境限定合成数据，显式设置 XDG_STATE_HOME 且不传演示参数时可以验证外观记忆。
- 仅 `./neko-desktop.exe --pair-lab` 启用配对演练。在隐私页点开始，用合成身份连接进程自己创建的 127.0.0.1 随机端口。核对来源后 20 秒内确认。离页、失焦或隐藏将取消未完成操作。可解除模拟配对。没有用户登录、长期密钥存储、真实服务连接或分享能力。
- 从仓库根执行 `cargo run --manifest-path desktop/Cargo.toml --locked -- --demo`。依赖 GPUI Kit 1.1.0，Windows 需 stable MSVC、Visual Studio 的 C++ 桌面组件及 Windows SDK（fxc）。Linux 需 X11、Vulkan、字体与相应开发包，简体中文建议 Noto Sans CJK SC。测试用 `cargo test --manifest-path desktop/Cargo.toml --locked`。

## 配对和暂停

普通 Windows 模式中按 Ctrl+2，在「配对与隐私」选择设备密钥或账号。请先使用隔离测试服务。填写 HTTPS 源站（HTTP 只允许本机回环），核对账号与地址后再输入密钥或密码。验证会发送指纹，账号换钥还可能在服务端创建设备。临时登录结束后尽力注销。离开、失焦、收起或超过 20 秒未确认，候选失效。核对来源并确认后仍未分享。

默认只保留到退出。可主动选择「记住设备密钥」，将服务源与密钥放到当前 Windows 用户的凭据管理器，目标为 `Neko-NF/NekoStatusDesktopRust/device-v1`。同一用户下的其他程序也可能读写这项凭据。配对异常请先检查当前系统账户。解除只清除本机身份与回执，删除失败时 Windows 可能还有副本。请重试或退出后在凭据管理器核对上述条目。移除不会撤销服务端密钥，也不会删除对方已收到的内容。

点「核对分享范围」，另选设备状态和时长，确认后才开始。主窗、托盘右键或 Ctrl+. 可以暂停。收起后继续，重启不恢复授权。绑定、桌面、旧版运行与启动项检查失败时停止。仅分享基础设备状态，CPU、内存、标题、图片均不发送。暂停、超时或断网时，已经交付的报告仍可能送达。试算只使用合成数据，开关不改变任何权限。

`--demo` 支持完全离线的表单与授权演示。加 `--demo-limited` 可在模拟授权后查看限流和未知回执。使用预填的合成数据，不要输入任何真实凭据。`--pair-lab` 仍只做临时回环演练。不要将开发包用于生产。
