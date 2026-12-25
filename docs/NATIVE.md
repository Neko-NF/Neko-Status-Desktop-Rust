# 桌面架构决策

## 2026-12-25 · 配对、暂停与窗口释放

[设备会话](../desktop/src/device.rs)跨窗口保留。关联页面离开即丢弃未确认候选。Windows [CredWriteW](https://learn.microsoft.com/windows/win32/api/wincred/nf-wincred-credwritew) 按目标和类型替换，因此不把主机名和账号拼进目标名。只用本机持久化的通用凭据。写入前后与删除前后复读，检测到替换即停。Windows 没有给这组 API 提供条件删除，无法排除同用户程序在最后一次检查后并发替换。需要隔离同用户程序时应重新评估存储方案。

[WTS 会话通知](https://learn.microsoft.com/windows/win32/api/wtsapi32/nf-wtsapi32-wtsregistersessionnotification)和挂起使操作失效。宿主直接触发停止，窗口恢复失败先停发再提示。配对网络交付和记住时复核当前前台窗口。授权中的基础分享可在收起后继续，须单独检查输入桌面、凭据与旧版冲突。状态以[回执](../desktop/src/sharing/ledger.rs)为准，暂停后不把可能已发出的请求显示为撤回。锁扣和锁体用两个 SVG，配对完成短暂合拢，减少动态效果时显示终态。

## 2026-12-25 · B 以 GPUI Kit 实现完整主窗

[第一阶段记录](#首版原生窗口选择)仍解释 Win32 宿主。主窗方向改为 [GPUI 0.3.0](https://github.com/zed-industries/gpui/tree/v0.3.0) 与 [GPUI Kit 1.1.0](https://github.com/longbridge/gpui-kit/blob/v1.1.0/crates/kit/Cargo.toml)，在独立 desktop 清单和锁文件中固定版本。上游的 [系统监测](https://github.com/longbridge/gpui-kit/blob/v1.1.0/examples/system_monitor/src/main.rs)、[侧边导航](https://github.com/longbridge/gpui-kit/blob/v1.1.0/examples/sidebar/src/main.rs)、[编码指南](https://github.com/longbridge/gpui-kit/blob/v1.1.0/skills/gpui-kit/references/coding-guides.md)与[设计指南](https://github.com/longbridge/gpui-kit/blob/v1.1.0/skills/gpui-kit-design-guides/references/design-guides.md)用于验证真实组件组合、焦点和密度。项目采用 Root、Input、Switch、主题、可滚动区域、原生绘图和矢量节点。原生窗口与系统边框保留。按 [MISSION](MISSION.md) 的 30 / 20 / 15 / 15 / 10 / 10 权重，优先投入视觉、组件和维护，数据不足的项目保留验证项，不填虚构总分。

- 窗口只消费 [采样模型](../src/monitor.rs) 的时间序列。平台读数在 [sensors](../src/win/sensors.rs)，托盘事件在 [tray](../src/win/tray.rs)，配对和回环协议在 [pairing](../desktop/src/pairing.rs)，不引入网页运行时。主题、窗口策略、图表、动态节点均可独立调整。[宿主](../desktop/src/resident.rs)在独立 Win32 线程唯一拥有采样、通知图标与菜单。[会话](../desktop/src/session.rs)串行打开 GPUI 主窗，仅保留弱引用和最新快照。仅在托盘注册成功后使用 Explicit 退出模式，失效时恢复可见窗口。关闭主窗不保证销毁整个 Direct3D 会话，仍须测驻留资源。后续由后台接管授权、凭据和取消，主窗与快捷面板只持有脱敏快照和动作入口。不会同时启动两个采集程序作为产品架构。
- Kit 允许直接实现交互和切换高质量原生主题，图形比原型 GDI 更易维护。Windows 后端的 [DPI 和输入](https://github.com/zed-industries/gpui/blob/v0.3.0/crates/gpui_platform_windows/src/events.rs)、[图形连接](https://github.com/zed-industries/gpui/blob/v0.3.0/crates/gpui_platform_windows/src/platform.rs)与 [D3D11 着色器构建](https://github.com/zed-industries/gpui/blob/v0.3.0/crates/gpui_renderer_d3d11/build.rs)需要真实验证。显式连接图形会话，失败给出可见退路。CI 分开检查两个可执行文件。Win32 托盘保留为独立回退，待窗口释放、唤回、Explorer 重启、睡眠、读屏、跨 DPI、实际 release 驻留资源和离线可用性通过后决定是否退役。成本按同机同场景实测。
- 若图形后端在目标设备不可靠，优先实跑 [iced daemon](https://github.com/iced-rs/iced/blob/0.14.0/src/daemon.rs) 和 [Halloy](https://github.com/squidowl/halloy) 的常驻路径。另有 [iced_aw](https://github.com/iced-rs/iced_aw)、[iced_anim](https://crates.io/crates/iced_anim) 等组件可选，须核实版本和输入语义。Slint 有 DSL 和平台控件，渠道许可需另查。egui 有 [Rerun](https://github.com/rerun-io/rerun) 的绘制实践，优先验证中文、表单与空闲帧。[Xilem](https://github.com/linebender/xilem) 与 [Floem](https://github.com/lapce/floem) 保留观察。当前只有 Win32 与 GPUI Kit 做过本项目实窗对照。

### 实际参考与设计取舍

| 证据 | 体现在 Neko 的选择 |
| --- | --- |
| [Windows 11 任务管理器](https://blogs.windows.com/windows-insider/2022/02/16/announcing-windows-11-insider-preview-build-22557/)、[微软电脑管家](https://pcmanager.microsoft.com/zh-CN)、[PowerToys 快捷面板代码](https://github.com/microsoft/PowerToys/blob/22ea44f880ac3d029b34fdf1a5d8bc9ece492ed4/src/settings-ui/QuickAccess.UI/Services/QuickAccessFlyoutHost.cs#L101-L145)、[Tailscale](https://tailscale.com/blog/windows-gui-features-1106)、[Mullvad](https://mullvad.net/en/help/using-mullvad-vpn-app) | 读数与本机、分享状态并列。状态旁保留主操作，快捷层锚定系统图标。 |
| [GitHub Desktop 实图](https://github.com/github/docs/blob/main/assets/images/help/desktop/changes-and-history.png)、[Clash Verge Rev](https://github.com/clash-verge-rev/clash-verge-rev.github.io/blob/main/docs/assets/preview_light.png)、[Zen](https://github.com/zen-browser/desktop/blob/dev/src/zen/images/layouts/single-toolbar.png)、[Spotify 桌面版](https://newsroom.spotify.com/2023-06-20/spotify-desktop-experience-redesign-your-library-now-playing-views-customize/) | 同一视野内保留任务上下文，设置限宽，比较顶栏和可折叠侧栏，窄窗先释放导航空间。 |
| [Windows 导航](https://learn.microsoft.com/windows/apps/develop/ui/controls/navigationview)、[Snap](https://learn.microsoft.com/windows/apps/desktop/modernize/ui/apply-snap-layout-menu)、[Apple 分栏](https://developer.apple.com/design/human-interface-guidelines/split-views)、[Material 自适应布局](https://developer.android.com/develop/adaptive-apps/guides/canonical-layouts) | 让内容约束驱动断点。系统标题栏支持原生拖动、双击和边缘。贴靠实测单列，CI 离屏客户区取样只验证排版。 |
| [Linear](https://linear.app/now/how-we-redesigned-the-linear-ui)、[Apple 色彩](https://developer.apple.com/design/human-interface-guidelines/color/)、[Fluent](https://fluent2.microsoft.design/color)、[Windows 色彩](https://learn.microsoft.com/en-us/windows/apps/design/signature-experiences/color)、[Geist](https://vercel.com/geist/colors) | 大面积使用独立设计的明暗中性色。强调仅用于焦点、主操作、选择、少量品牌与图表，文案和边界保持对比度。 |
| [Zed 主题](https://zed.dev/docs/themes)、[VS Code 颜色注册表](https://code.visualstudio.com/api/references/theme-color)、[Figma](https://help.figma.com/hc/en-us/articles/5576781786647-Change-themes-in-Figma)、[Notion](https://www.notion.com/en-us/help/account-settings) | 统一角色和用户偏好，可随系统明暗。独立记录强调色，用 [UISettings](https://learn.microsoft.com/en-us/uwp/api/windows.ui.viewmanagement.uisettings.getcolorvalue) 获取主动选择的系统色。 |
| [Raycast](https://manual.raycast.com/themes)、[Discord](https://support.discord.com/hc/en-us/articles/207260127-How-to-Change-Discord-Color-Themes-and-Customize-Appearance-Settings)、[Arc Windows](https://resources.arc.net/hc/en-us/articles/22513842649623-Arc-for-Windows-2023-2026-Release-Notes) | 个性化选择有即时反馈，默认避免大范围色彩抢夺注意力。 |
| [Material 3](https://m3.material.io/m3/pages/color-roles?s=m3)、[Ant Design](https://ant.design/docs/react/customize-theme/)、[Radix](https://www.radix-ui.com/colors/docs/palette-composition/understanding-the-scale)、[GitHub Primer](https://primer.style/product/ui-patterns/data-visualization/) | 拆出前景、底色、交互阶梯与功能语义。图表增加形状、图例与缺口，不用叠色区分历史。 |

落地规则、七套配色取舍及图形来源见[设计系统](DESIGN-SYSTEM.md)。参考仅限分析，不随包引入对方图形或组件。

## 首版原生窗口选择

以下为阶段 A 的历史依据。有关主界面和图标验证范围的结论已由上述决策更新。

2026-12-25 对照。首版要让未登录的人一眼知道数据是否离开设备，收起后还能找回。试过两种信息顺序。若先放曲线再把分享说明放在底部，小窗容易只见百分比。于是将“仅本机”固定在首屏上方，读数在中间，操作在下方。小窗紧凑排列，宽窗并排。短屏优先保留文字和退出。参考 [Zed 的状态栏](https://github.com/zed-industries/zed/blob/v1.33.0/crates/workspace/src/status_bar.rs#L190-L226) 分开外观与窗口操作。

| 候选 | 取舍 |
| --- | --- |
| [Windows Rust 绑定](https://github.com/microsoft/windows-rs) | 锁定 windows-sys 0.61.2，传递依赖 windows-link 0.2.1，[MIT 说明](THIRD-PARTY.txt)。x64 单 EXE，直接使用系统字体和按钮，无外部运行时。代价是显式处理 DPI、绘制、句柄和重入。 |
| [GPUI Kit 1.1.0](https://github.com/longbridge/gpui-kit/releases/tag/v1.1.0) | Apache-2.0，组件和焦点管理完整。近期仍在[修复窗口释放](https://github.com/longbridge/gpui-kit/pull/5166)。单独验证动态图标与 GPU 成本，不给产品装两套 GUI。 |
| [iced 0.14](https://github.com/iced-rs/iced/blob/0.14.0/src/daemon.rs) | MIT，daemon 可脱离窗口，需验证输入、读屏与托盘接入。 |
| [Slint 1.19.1](https://github.com/slint-ui/slint/blob/v1.19.1/internal/core/items/system_tray/windows.rs) | DSL 与内建控件方便适配，但需另外判断图标添加失败，核对[分发条件](https://www.slint.dev/legal/royalty-free/)。 |
| [egui / eframe 0.38.1](https://github.com/emilk/egui/blob/0.38.1/crates/eframe/Cargo.toml) | MIT 或 Apache-2.0，支持 AccessKit。需要额外验证根窗销毁后重建、CJK 字体与渲染成本。 |

比较时各仓库近期仍有活动，GPUI Kit 约 2.4 万星，Slint 约 2.5 万，iced 与 egui 各约 3.2–3.3 万。实际决定因素是能否获取托盘结果、释放窗口和用原生按钮完成操作。短实验在 Wine 10 的隔离 X11 会话中运行 Win32 EXE，检查销毁后重开、合成六图、菜单停留期间采样、无托盘退路。若 Windows 实测显示 Narrator 无法读出关键信息、中文输入不可靠，或 DPI 与长期维护成本过高，优先重开框架比较。

[微软通知区域规范](https://learn.microsoft.com/windows/win32/shell/notification-area) 和 [PowerToys](https://github.com/microsoft/PowerToys/blob/v0.103.3551/src/runner/tray_icon.cpp#L232-L279) 影响了宿主选择。隐藏顶层窗口接收 TaskbarCreated，添加图标后设置 V4 回调，注册失败时保留可见窗口。[bottom 的时间序列](https://github.com/ClementTsang/bottom/blob/0.16.0/src/app/data/time_series.rs#L102-L152) 和 [Electron 的采样](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host/platform.ts) 影响了缺测处理。[GetSystemTimes](https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-getsystemtimes) 在多组处理器上仅报告一组，当前拒绝把它当作全机用量。

只读检查 [GPUI Kit 两份 Markdown 技能](https://github.com/longbridge/gpui-kit/tree/141aa755a0fafcec191b854873de36ae6e4b425f/skills)（组件和视觉指南，无单独版本，插件 Apache-2.0）、[Slint 技能](https://github.com/slint-ui/slint/blob/1c70a2ec4787f7a3e8f278faa15f2637b70807b1/ai-plugins/skills/slint/SKILL.md)（插件 1.20.0，文档 MIT）及 [Zed 测试说明](https://github.com/zed-industries/zed/blob/51241d4560e98778bbf56a645655652b45993e96/.agents/skills/gpui-test/SKILL.md)（未单列版本和许可）。未执行安装或引入控制驱动。下一步的 [Bell 源](https://github.com/CityPulso/PulsoIcon-Package/blob/5179997995a71c227167196116367ece7c078b7e/packages/core/src/icons/bell.ts) 与[许可](https://github.com/CityPulso/PulsoIcon-Package/blob/5179997995a71c227167196116367ece7c078b7e/LICENSE) 需另验，当前猫图形独立绘制。
