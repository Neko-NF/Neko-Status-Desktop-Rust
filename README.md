# Neko Status Desktop · Rust

**Windows x64 开发版** · 未签名 · 默认仅本机

离线托盘原型 `neko-status.exe` 打开即可看 CPU、内存和电源。每 5 秒采样，最多 60 个点。第一笔 CPU 需要等待下一次采样。图表按真实时间排布，断线表示没有可靠读数。退出会清空历史。这个版本不会联网、收集前台标题、截屏或读写旧配置。

## 试用新的横向主窗口

同一轮 Windows CI 的 `neko-desktop-dev-<完整 SHA>` 是独立的 [GPUI Kit 开发包](desktop/README.md)。解压后运行 `neko-desktop.exe`。在设置中切换明暗、七种强调色或自定义 HEX，对比分栏、侧边栏与工作台。用 `--demo` 看合成趋势，`--pair-lab` 仅在本机演练配对。普通 Windows 模式内置常驻托盘。点 × 释放主窗，单击托盘或再次运行唤回。Ctrl+Q 完全退出。图标不可用时 × 直接退出。下文的 Win32 版本作为独立回退，建议一次只运行一个版本。参阅[设计系统](docs/DESIGN-SYSTEM.md)和[窗口技术决策](docs/NATIVE.md)。

Ctrl+3 进入[账号](desktop/README.md#账号)，可注册、登录、编辑个人信息、更换头像、续期、修改密码和退出。配对入口在 Ctrl+2。普通 Windows 模式支持设备密钥、临时登录换钥和按需记住设备。配对后仍须单独选择基础设备状态、时长并确认。可选择[常用服务器](desktop/README.md#常用服务器)，配对前后均能测试连接。可选「仅应用」或「应用与窗口标题」，独立选择主屏截图、编辑隐私规则、逐项停发。暂停用 Ctrl+. 或托盘菜单，解除仅清理本机。默认下次启动不发。若单独选择[启动后上报](desktop/README.md#启动后上报)，每次都有 15 秒可取消。请使用隔离测试服务，勿连生产。可用 `--demo` 全程离线试用。详见[配对和暂停](desktop/README.md#配对和暂停)。

在新主窗按 Ctrl+, 可设 5–3600 秒的上报间隔、只读预览旧配置或还原导入。详见[迁移与回退](desktop/README.md#迁移与回退)。

## 试用离线托盘

在本仓库 [Windows CI](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/workflows/neko-windows.yml?query=branch%3Ahandoff+event%3Apush) 选择默认分支 `handoff` 合并后的成功 push 运行。核对完整提交号，下载 `neko-offline-dev-<完整 SHA>`，解压后把其中的 `Neko-Status-Desktop-Rust-windows-x64.zip` 再解压到空目录，保留说明和第三方声明，双击 `neko-status.exe`。PR 预览仅供开发核对。正式版和预发布均未上线。详见[使用限制和回退](docs/NOTES.md)。

| 操作 | 效果 |
| --- | --- |
| 点 ×、Esc 或 Ctrl+W | 有托盘时销毁主窗并继续采样。无托盘时 × 退出，Esc 或 Ctrl+W 最小化 |
| 单击托盘图标、右键选打开或再次启动 | 恢复窗口，读数和本次主题保留 |
| Tab、Shift+Tab 和空格或 Enter | 选择并操作主题、退出、收起按钮 |
| Ctrl+Q 或托盘菜单退出 | 停止采样，移除图标并结束进程 |

找不到图标时先检查通知区域的折叠菜单，再次启动也能重开。超过 64 个逻辑处理器时，CPU 占用率按所有活动处理器组的时间合并计算。若某组读取失败，本轮不显示 CPU 百分比。读数过期后隐藏旧数值。无电池、供电未知与读取失败分开显示。

## 从源码开始

Windows 10/11 x64，安装 Visual Studio 2022 Build Tools 的 C++ 桌面工作负载及 Windows SDK，以及 rustup 的 stable MSVC 工具链。首次构建需取得依赖，程序启动后无需网络。

```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
rustup override set stable-x86_64-pc-windows-msvc
rustup component add rustfmt clippy
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked --target x86_64-pc-windows-msvc
$exe = ".\target\x86_64-pc-windows-msvc\release\neko-status.exe"
& $exe
```

在仓库根目录运行 Cargo，让 [.cargo/config.toml](.cargo/config.toml) 对 x64 MSVC 生效。开发 ZIP 从 v0.1.0-dev.2 起静态链接 C 运行库，CI 用 dumpbin 检查 EXE 的导入表。遇到 `link.exe` 缺失时检查 C++ 组件和 SDK。上面的窗口子系统不打印控制台输出。在 Linux 可用 `cargo test --locked` 检查采样模型，运行桌面版需要 Windows。提交贡献前请读 [CONTRIBUTING](CONTRIBUTING.md) 和 [UI 标准](docs/UI-QUALITY.md)。

- [主窗、按钮和快捷键](src/win/view.rs) 与 [图表](src/win/view/dashboard.rs) 只消费本机快照。[宿主](src/win/mod.rs) 接收计时器和系统事件。[托盘](src/win/tray.rs) 负责单个菜单和通知图标。
- [采样规则](src/monitor.rs) 与 [系统读数](src/win/sensors.rs) 分离。CPU 用相邻两次总时间差扣除空闲时间，跨 15 秒或计数不连续时留空。内存是物理总量减可用量。根托盘不联机，配对演练独立于此。完整协议约束见[协议手册](handbook/02-protocol.md)。
- `& $exe --demo --compact --dark` 固定合成数据。还可用 `--wide`、`--failed`、`--stale`，每次先退出上一个演示窗口。`--no-tray` 在启动时模拟通知区域不可用。演示和普通实例互相独立。
- 在干净会话用 PowerShell 7 运行 `./tools/ci/window.ps1 -Exe $exe -OutDir ./out/views`。输出目录必须是新目录。仅对刚启动的演示进程调用 [PrintWindow](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-printwindow)，采集客户区。核对实际尺寸及 DPI，窗口受工作区限制。此脚本关闭托盘，测试两种主题和退出。真实托盘、键盘读屏、缩放和休眠需另行实操。
- [选型依据](docs/NATIVE.md) · [当前进度](docs/NEXT.md) · [验收与发布](docs/AUTOMATION.md)

## 迁移手册

下面的章节记录 [Electron 参考实现](https://github.com/Neko-NF/Neko-Status-Desktop/tree/rewrite-v2) 的行为和后续目标。**本机读到、用户授权、请求已交付、服务端已确认**是四件事。

## 按问题查阅

| 想了解的内容 | 章节 |
| --- | --- |
| 如何查证产品行为与迁移决定 | [01　产品与迁移地图](handbook/01-map.md) |
| 怎样兼容现有服务，怎样避免重绑和误报 | [02　配对、上报与退出协议](handbook/02-protocol.md) |
| 为何重连时跳过标题，怎样撤回正在发送的保护图 | [03　分享范围、隐私试算与撤回](handbook/03-privacy.md) |
| 原文件在哪里，哪些设置能安全接过来 | [04　数据、凭据与可逆迁移](handbook/04-data.md) |
| 关闭窗口后谁继续工作，如何交接安装和启动项 | [05　系统集成、更新与切回旧版](handbook/05-platform.md) |
| 窗口、托盘和后台如何协作，迟到的答复由谁处理 | [06　从 Electron 事件到 Rust 常驻架构](handbook/06-architecture.md) |
| 窄窗怎样保留暂停和回执，托盘、键盘和读屏怎样配合 | [07　桌面交互与视觉设计](handbook/07-experience.md) |
| 怎样体验旧客户端、重现一次断网并理解常驻成本 | [08　开发者上手与排查](handbook/08-field-guide.md) |

## 阅读方式

- 想先了解产品，读第 1 章。要接服务端，带着第 3 章的授权时序看第 2 章中的请求样例。
- 手册用原项目的固定提交标明已知行为，区分现行实现与未来建议。示例均为合成内容。服务端参考 `server-import` 的 `1d1303e`，部署环境可能有差异。
- 原项目还保有 v1 和早期研究分支。以 [功能矩阵](docs/FEATURE-PARITY.md)、[产品决定](docs/PRODUCT-DECISIONS.md)和[迁移差距与字段表](docs/MIGRATION-GAPS.md)对照 main、实际发布、历史、rewrite-v2 和授权服务版本。手册记录的单代行为不能替代产品范围。
