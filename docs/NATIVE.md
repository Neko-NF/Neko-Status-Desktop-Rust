# 首版原生窗口选择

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
