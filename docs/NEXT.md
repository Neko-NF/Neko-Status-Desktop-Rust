# 当前交接

## 可体验内容

[A 原型 PR #1](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/1) 提供 Windows x64 离线托盘、CPU、内存、电源和五分钟趋势。按 [README](../README.md) 启动，Ctrl+W 收起，再次启动唤回，Ctrl+Q 退出。未实现配对、分享、迁移和自启。版本 v0.1.0-dev.2，未签名，禁止公开发布。

## 决策和证据

- [原生选型](NATIVE.md) 采用 windows-sys 0.61.2。单个隐藏宿主接收系统事件，前台窗口可释放。Linux 单测与 Windows MSVC 检查、[Windows Server 合成验窗与打包](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51791395753) 已运行。复核发现演示实例混用、菜单内漏采、同刻清历史、窗口超出工作区和控件描边问题，已修复并同场景复看。最终提交、独立复核和产物关联见 PR。
- 隔离 Wine 10 桌面验证了开关窗、键盘、模拟托盘回调和菜单停留期间采样，复看了 150% 和 200% 的小窗。Windows CI 使用合成数据和无托盘模式。仍需真实 Windows Explorer、跨屏 DPI、Narrator、高对比与休眠验证。没有正式验收结论。
- [首个默认分支构建](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51792177198) 的开发包可以解压运行，但导入 VCRUNTIME140.dll。修订版通过目标级 crt-static 静态链接，并在 CI 中检查实际 EXE 的导入表。请只使用通过检查的最新默认分支产物。
- 开发包只含主 EXE、使用与回退说明和第三方声明。项目许可未声明。正式版前补齐独立证据验收适配器、核对默认分支和精确标签、草稿与附件回读。现有工作流缺验收时会停止。不能放宽版本检查来发布开发包。
- 已核对只读服务端 `server-import` HEAD 为 [1d1303e](https://git.koirin.com:39520/NF/nekostatus/src/commit/1d1303e3d6e12f9e059f58ad296c8f060de29916/)。开发联调仅限合成身份和本地隔离服务。

## 协作和下一步

先核对默认分支、未合并 PR、CI、标签和发布。原型 #1 已合并。若静态运行库修复在途，续接 `codex/offline-runtime`。已合并则从新基线开始，不复用旧分支。若另一轮正在写入，跳过本轮。唯一聊天计划已建立，首次定时运行须确认工作区与实际写入。Actions 管理与变量 API 返回 403，不推断变量为空，不开通或调用备用付费路线。

按 [任务](MISSION.md) 先做 B 的 GPUI Kit 独立 Bell 样例和 C 的隔离配对，核对逐节点运动与图形许可。继续 D 基础分享、E 隐私试算、F 平台和迁移、G 桌面验收、H 驻留测量、I 至 K 产物复核与发布。核验首个正式版后停止。
