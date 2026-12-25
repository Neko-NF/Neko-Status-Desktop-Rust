# 当前交接

## 已能操作

- [A 离线托盘](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/1) 与 [静态运行库修正](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/2) 已合入。根程序 `neko-status.exe` 开发版 v0.1.0-dev.3 保留独立托盘、单实例、五分钟读数和可释放的窗口，固定配色更新为雾霭蓝。按 [README](../README.md) 体验。Ctrl+W 收起，再次启动唤回，Ctrl+Q 退出。
- [B 横向主窗与 C 演练 PR #3](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/3) 已合入 [0279f01](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51799950839)。v0.2.0-dev.2 在此基础上把宿主接入 `neko-desktop.exe`。核对最新 PR 实际合并状态、审阅版本和对应 push CI。解压同 SHA 的 `neko-desktop-dev-<SHA>`。按 [操作说明](../desktop/README.md) 运行。普通 Windows 使用一个常驻采样宿主。点 × 释放窗口，再次启动或点托盘重开。无托盘时 × 退出，Ctrl+W 最小化，Ctrl+Q 始终退出。可用 `--demo --tray` 复测，另加 `--no-tray` 验证退路。演示 `--demo` 使用合成数据，Ctrl+, 选外观和布局，Ctrl+T 换明暗，Ctrl+2 看隐私。默认横向分栏和跟随系统明暗，强调色独立使用雾霭蓝。切勿退回绿色默认或旧纵向基准。延续[设计系统](DESIGN-SYSTEM.md)、[窗口决策](NATIVE.md)与[验收要求](UI-QUALITY.md)。
- [PR #5](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/5) 已合入 [316d5bc](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51807702653)，GPUI 更新至 v0.3.0-dev.1。用 `--demo` 与预填示例走 Ctrl+2 → 账号 → 模拟验证 → 确认来源 → 核对分享范围 → 选择设备状态 → 开始模拟。Ctrl+1 看去向与状态，Ctrl+. 暂停。Ctrl+2 可解除。演示不联网，`--pair-lab` 保留独立回环。普通 Windows 接入两种身份、按需记住、独立授权、逐轮校验、基础报告、回执与托盘暂停。参阅[凭据限制与回退](../desktop/README.md#配对和暂停)。仅用合成身份与隔离服务，不连生产。只读服务依据为 [server-import 1d1303e](https://git.koirin.com:39520/NF/nekostatus/src/commit/1d1303e3d6e12f9e059f58ad296c8f060de29916/)。
- Linux 原生 GPUI 在同一合成场景复看了分步表单、确认、授权、明暗概览、极窄暂停和键盘操作。Windows CI 另验编译、随机测试凭据目标、程序运行与客户区，核对 PR 最新 SHA 及默认分支 push。未在已授权的真实设备完成服务兼容验收。标题与图片的开发验证仅使用合成数据。

- [PR #6](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/6) 已合入 [2444567](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51809128879)。试用[设置迁移、隐私试算与还原](../desktop/README.md#迁移与回退)。普通 Windows 程序只在请求时只读查找 Electron 旧配置，按来源核对后导入明暗、分享间隔和排除项。可还原，旧凭据与授权不迁移。窗口关闭或失焦即取消待确认操作。演示可在设置中完整试用合成配置。分享时复查本机设置。Windows 测试以随机凭据项、合成指纹及回环服务覆盖跨进程重开和解除，[Windows PR CI](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51808752623) 的 64 项 GPUI 测试通过，含跨进程配对解除和配置回退。

- [PR #7](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/7) 已合入 974613e。[Windows PR 虚拟机](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51809221680) 优化配置、30 张客户区、10 次重开及解压校验通过。对照默认分支独立运行。
- [Windows 隔离评估](../desktop/README.md#Windows-隔离评估) 独立构建 GPUI release 配置并回读压缩包，复查解压后文件与托盘，测量合成负载。单独看 [Neko desktop evaluation](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/workflows/neko-evaluation.yml) 的实际结论、工件和受测 SHA。评估包无候选资格。普通 Windows CI 继续承担测试、开发包和 Win32 独立回退。

- [PR #8](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/8) 已合入 cc5e868。[Windows PR CI](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51811656403) 桌面 86 项、根项目 4 项通过。已核对原生菜单四种范围、跨进程配对与解除。
- [附加分享与排除名单](../desktop/README.md#附加内容与排除名单) 在 Ctrl+2 里试用。选择设备状态后再独立开启标题、保护图，核对风险后开始模拟，双击撤回标题不会连带撤回保护图。核对名单可添加、移除和保留导入后的手工编辑。普通 Windows 在每轮验证后才尝试按授权读取，状态和图片回执分开。开发只用合成窗口和回环服务，真实桌面与服务验收仍未完成。

- [PR #9](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/9) 已合入 2dd7e2c。[Windows 优化演练](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51813435237) 的评估包与内部演练包 EXE 相同，复核过 6 个文件、484 项依赖与 299 份文本。演练包不参与发布。另看[默认分支](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51815028475)真实结论。
- [PR #10](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/10) 已合入 e74ebb6。[Windows PR CI](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51815285043) 桌面 91 项通过。[断网与最近报告](../desktop/README.md#断网与最近报告) 通过 Ctrl+2 体验。一般等待可提前重试，限流不能提前。历史仅保留内存中最近 12 条。已在 Linux 独立网络命名空间用原始 server-import 1d1303e、临时空库与合成身份走通账号换钥、设备配对、五轮不同范围、退出和库内副作用。凭据管理与桌面在 Windows 上单独验证，尚未把同一份 Windows 正式候选连接到受支持服务。

- 首页 Ctrl+Enter 进入配对或本轮核对。松开 Ctrl 后继续按回车也不应预选范围。Esc 逐层返回，首页再按时收起。按[Windows 隔离评估](../desktop/README.md#Windows-隔离评估)复测托盘图标丢失、定向 TaskbarCreated、键盘回调和菜单退出，核对同一 SHA 的工作流结果。该测试不会主动重启 Explorer。

## 验证与缺口

Linux X11 软件 Vulkan 运行真 GPUI，复看三布局、七套明暗主题、HEX 与重启、键盘、高对比、动效和配对。按 100%、125%、150%、175%、200% 分别启动，测试分屏尺寸、最大化与还原。Wine 隔离运行 Win32 合成窗口，以 Windows 客户区复核相同数据和尺寸。修复 Win32 扩窗残影、连击意外确认、解除配对延迟、次按钮按下文字、插画解码、曲线混色、极窄页脚、滚动焦点与最大化留白。动作与复核记录在 PR。Windows 探针区分图形初始化、窗口内容与交互验收，检查日志和实际图片。Linux 上的 Wine 缺少 icuuc.dll，未用它冒充 GPUI Windows 验证。

尚未完成交互式 Windows Explorer 托盘实操、Snap、混合 DPI、系统强调色切换、中文输入法、Narrator、强制颜色、唤醒和实测资源验证。Win32 回退程序仍可独立运行，切换前先退出。开发包未签名且禁止公开发布。项目自有代码与品牌已确认可分发。mac 0.1.1 已附上游声明与所选 Apache 正文。seahash 4.1.0 附原项目 TFS 署名与后补 MIT 文本，另附 Debian 同一原包的下游署名及 MIT 正文，发布版本仍需独立核对。正式版前要独立审核完整依赖许可。不得将未审开发包改名放行。

## 从这里继续

1. 先核对默认分支、在途 PR、CI、标签和发布。优先续接现有未完成的 PR，已合并则从最新默认分支另开。另一写入者活跃就跳过。唯一聊天计划已建立，首次真实定时写入仍待核实。仓库方已建立 neko-release 环境，回读仅允许 handoff 分支，管理员不可绕过。Actions 变量接口返回 403，不推断变量为空，不启用备用付费路线。
2. 复核 Windows 普通模式凭据、来源确认、重启不恢复授权、清除和断网。补 Explorer 重启、菜单退出、跨屏、资源与快捷面板。真实服务兼容只在获得许可的隔离环境验证。确认可靠性与成本前保留单入口退路。
3. 按 [MISSION](MISSION.md) 继续 E 可选项隐私和 F 旧版兼容、回退核验、G 桌面验收、H 驻留测量、I 至 K 候选和发布。核对[受信验收来源与候选](AUTOMATION.md#3-可信验收适配器)，未接入独立实测报告时不可放行。核对许可、签名状态、回退、标签和附件二次下载。首个正式版核验完成才停止。
