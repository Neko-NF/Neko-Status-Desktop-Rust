# 当前交接

## 已能操作

- [A 离线托盘](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/1) 与 [静态运行库修正](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/2) 已合入。根程序 `neko-status.exe` 开发版 v0.1.0-dev.3 保留独立托盘、单实例、五分钟读数和可释放的窗口，固定配色更新为雾霭蓝。按 [README](../README.md) 体验。Ctrl+W 收起，再次启动唤回，Ctrl+Q 退出。
- [B 横向主窗与 C 演练 PR #3](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/3) 的开发程序为 `neko-desktop.exe` v0.2.0-dev.1。核对 PR 实际合并状态、审阅版本和对应 push CI。解压同 SHA 的 `neko-desktop-dev-<SHA>`。按 [操作说明](../desktop/README.md) 运行。普通 Windows 读取本机采样，关闭即退出。演示 `--demo` 使用合成数据，Ctrl+, 选外观和布局，Ctrl+T 换明暗，Ctrl+2 看隐私。默认横向分栏和跟随系统明暗，强调色独立使用雾霭蓝。切勿退回绿色默认或旧纵向基准。延续[设计系统](DESIGN-SYSTEM.md)、[窗口决策](NATIVE.md)与[验收要求](UI-QUALITY.md)。
- 只有 `--pair-lab` 可演练。点开始，核对临时 127.0.0.1 来源，再确认或取消。合成身份经本进程的回环 HTTP 登录、换钥、注销，离开、隐藏、失焦或超时取消候选。演练解除后回到未配对，永不授权。没有真实账号、凭据持久化或分享。只读服务端依据为 [server-import 1d1303e](https://git.koirin.com:39520/NF/nekostatus/src/commit/1d1303e3d6e12f9e059f58ad296c8f060de29916/)，不得连接生产。

## 验证与缺口

Linux X11 软件 Vulkan 运行真 GPUI，复看三布局、七套明暗主题、HEX 与重启、键盘、高对比、动效和配对。按 100%、125%、150%、175%、200% 分别启动，测试分屏尺寸、最大化与还原。Wine 隔离运行 Win32 合成窗口，以 Windows 客户区复核相同数据和尺寸。修复 Win32 扩窗残影、连击意外确认、解除配对延迟、次按钮按下文字、插画解码、曲线混色、极窄页脚、滚动焦点与最大化留白。动作与复核记录在 PR。Windows 探针区分图形初始化、窗口内容与交互验收，检查日志和实际图片。Linux 上的 Wine 缺少 icuuc.dll，未用它冒充 GPUI Windows 验证。

尚未完成交互式 Windows Explorer 托盘和主窗一体化、Snap、混合 DPI、系统强调色切换、中文输入法、Narrator、强制颜色、唤醒和实测资源验证。现阶段两个程序分别体验，勿当作同一会话。开发包未签名且禁止公开发布。正式版前核清项目分发权、mac 0.1.1 与 seahash 4.1.0 等声明、完整依赖和品牌许可。不得将未审开发包改名放行。

## 从这里继续

1. 先核对默认分支、在途 PR、CI、标签和发布。优先续接未完成的 #3，已合并则从最新默认分支另开。另一写入者活跃就跳过。唯一聊天计划已建立，首次真实定时写入仍待核实。Actions 管理和变量接口返回 403，不推断变量为空，不启用备用付费路线。
2. 先完成 Windows 实窗与托盘共用同一采样宿主的验证，分离快捷面板、关窗释放、无图标退路和恢复。保留单入口回退，确认可靠性与成本后迁移。接续 C 的 Windows 用户凭据、配对来源确认与安全解除。所有开发身份仅用隔离测试数据。
3. 按 [MISSION](MISSION.md) 继续 D 分享及撤销、E 隐私试算、F 冲突与迁移、G 桌面验收、H 驻留测量、I 至 K 候选和发布。补齐可信验收适配器和正式打包，核对许可、签名状态、回退、标签和附件二次下载。首个正式版核验完成才停止。
