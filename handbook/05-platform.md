# 05　系统集成、更新与切回旧版

[回到手册](../README.md) · [上一章　数据、凭据与可逆迁移](04-data.md) · [下一章　从 Electron 事件到 Rust 常驻架构](06-architecture.md)

本章依据 [Electron 61c3f42 的 Windows x64 打包入口](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/scripts/next.mjs#L89-L108)。**应用负责查询版本和核对用户选中的文件，用户决定何时退出和换版。** 安装版用 EXE，便携版用 ZIP。两者共用账户下的[个人配置](04-data.md)，都不会在升级后自动恢复分享。

## 谁能运行

应用名为 Neko Next，程序为 `NekoNextElectron.exe`，AppUserModelID 为 `com.koirin.neko.next.electron`。程序包包含 Koffi 的 x64 绑定，未捆绑 v1 活动代理。

- Electron 单实例锁让同一运行目录的再次启动唤回原窗口。[Windows 适配器](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/windows.ts#L77-L135)还尝试立即持有会话内互斥对象 `Local\NekoDesktopNext-v2`，允许接管已放弃的锁。安装与卸载程序遇到已存在或无法取得的互斥对象会退出。这个机制不覆盖其他 Windows 会话。
- 旧版检查用 Tool Help 进程快照匹配 `NekoStatus.exe`、`NekoStatusDev.exe`、`NekoPresenceAgent.exe`。正常枚举结束后再查当前用户 `Run` 下的 `NekoStatusPresenceAgent`、`NekoStatusPresenceAgentDev`、`com.koirin.neko-status`、`com.koirin.neko-status.dev`。值存在就视为已登记，即使 Windows 设置里已禁用。
- 只有 `clear` 允许开始分享。发现旧版运行、登记启动或检查不完整时，分别显示 `running`、`configured`、`unknown`。运行中在验证前、采集前和递交前再次检查，冲突时暂停本版本。用户可重新检查，宿主不会代为结束其他程序或清除其启动项。
- [Windows 组件加载失败](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/main.ts#L365-L425)时保留本机读数，提示锁屏检测不可用，阻止新配对与分享，仍可移除已有配对。先确认完整解压或恢复原安装，再重开程序。

## 托盘和窗口

后台进程持有采样时钟、凭据、分享权限和请求。托盘的[两组猫咪图标](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/main.ts#L54-L65)各有 16、20、24、28、32、40、48、64 像素版本。睁眼和琥珀圆点表示当前授权仍有效，包括排队、发送、等待重试和限流。休息状态表示本版本没有活动分享。最近一次送达结果看回执。

[托盘文本](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/engine.ts#L48-L70)同时说明允许范围，以及断线后会重试还是先到期。菜单提供打开、暂停当前分享和退出。界面可被销毁，暂停仍由宿主处理。

| 事件 | Electron 的反应 |
| --- | --- |
| 常规启动或登录启动 | 通常打开窗口。带 `--background` 且托盘可用时默认只显示托盘。单独授权的启动上报需要前台倒计时。单击、双击托盘或再次启动都能唤回 |
| 关闭或收起 | 托盘可用时取消未确认配对和授权草稿，保留已授权任务。正常构建隐藏 20 秒后销毁仍隐藏的窗口。最小化也撤销表单，但不触发销毁定时器 |
| 重建窗口 | 重新读取快照。可恢复首页、记录或偏好页及滚动位置。窗口默认 520 × 716，最小 360 × 440，实际受当前显示器工作区限制 |
| 托盘不可用 | 收起改为最小化，点 × 退出。图标、提示或菜单更新失败就放弃该托盘。如果窗口也无法从任务栏找回，先暂停，再尝试打开窗口 |
| 锁屏或挂起 | 取消待确认配对和在途采集。已递交而未确认的结果保持未知。挂起时停计时器，唤醒后核对期限，不补发积压数据 |
| 渲染进程崩溃或页面加载失败 | 暂停分享并销毁窗口，可从托盘重新打开。没有托盘时退出 |
| 用户主动退出 | 先停任务。只有本轮分享仍有效、主文件未变且未到期时，才按 `tray` 或 `window_close` 尽力发一次退出事件，等待上限 1.2 秒 |
| 系统注销或关机 | 直接收尾，不发用户主动退出事件。多次退出共用同一收尾操作 |

参见[窗口生命周期](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/main.ts#L98-L239)、[托盘失效恢复](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/main.ts#L241-L297)和[主动退出条件](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/engine.ts#L674-L693)。窗口内 Ctrl + 句点暂停，Ctrl + W 收起，Ctrl + Q 退出。Esc 返回上一级或收起。

## 后台唤醒和取数

一个调度器选择采样、上报、限流、配对确认和分享期限中最近的截止点。分享和配对同时核对墙钟与单调时钟。窗口绘制不驱动采样。

- [本机采样](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/platform.ts#L24-L65)每 5 秒一次，保留 60 个点。CPU 汇总各逻辑核心计时差并扣除空闲时间。首帧、核心数变化、负增量、时间倒退或间隔达到 15 秒时留空。内存使用总量减可用量。两项均留在本机。
- `GetSystemPowerStatus` 区分供电状态和未知值。系统锁定或空闲达到 300 秒时上报离开。采集另查输入桌面，无法打开、不能读取名称或名称非 Default 时按锁定处理。
- [前台窗口和主屏采集](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/windows.ts#L136-L225)通过窗口、进程、线程识别前台，先查排除项和授权再读标题。GDI 将主屏直接缩至 96 × 60，经 BGRA 缓冲生成 16 × 10 保护图。锁定、采集失败及前台切换见[分享范围与撤回](03-privacy.md)。

## 登录启动和注册表

**Rust 当前路径**　[启动项](../desktop/src/startup.rs)与[后台设置](../desktop/src/background.rs)沿用 main 页面「开机自启动」。参考 [Microsoft Run](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys) 的登录语义和 [PowerToys](https://github.com/microsoft/PowerToys/blob/22ea44f880ac3d029b34fdf1a5d8bc9ece492ed4/src/runner/general_settings.cpp#L233) 的机器状态回读。只操作 HKCU Run 的 NekoStatusDesktopRust，要求带引号的当前绝对路径加 ` --background` 精确匹配。只读系统禁用提示，未知编码不能推断登录可运行。同句柄校验与回读不能完全排除并发外部修改。仅后台参数、无启动倒计时且首次托盘登记成功才收起，普通二次启动唤回。无图标时回前台，使用已有节拍有限重试。

在一次性 Windows 用户下启用、注销登录、从托盘打开，确认仅本机。检查在系统启动设置禁用、恢复、关闭登记、重登、移动路径、外来同名项、权限不足、Explorer 中断、无托盘与卸载。核对未写 StartupApproved，未接管旧项。以下是 Electron v2 行为参考。

[应用登录项](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/startup.ts)仅供非隔离的 Windows x64 打包版使用。安装版和便携版都使用 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 64 位视图，值名 `NekoNextElectron`，类型 `REG_SZ`。内容是带双引号的本程序绝对路径、一个空格和 `--background`，含结尾空字符最多 260 个 UTF-16 单元。无空白路径还兼容旧的无引号形式。

应用逐级检查注册表键及链接，只对末级申请写值权限，用同一个句柄修改并回读。值不存在为关闭，内容与本程序匹配为已登记。其他路径、附加参数、类型不符或超长为 `other`，无法检查为 `unavailable`。两者都不接管。系统仍可通过 `StartupApproved` 禁用登记项。移动便携目录前，应先在旧位置关闭登录启动。

## 安装、升级和中断恢复

[打包过程](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/scripts/electron-setup.mjs)让 ZIP 和 NSIS 共用同一套应用文件。构建时固定文件路径、各文件 SHA-256 和排序后的路径清单摘要。常规双包输出到 `dist/electron-next`，另附 [SHA256SUMS.txt](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/scripts/electron-artifacts.mjs#L12-L19)。[安装程序](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/build/electron-v2.nsh#L261-L378)以当前用户权限安装到 `%LOCALAPPDATA%\Programs\Neko Next Electron`。不会主动结束旧进程、创建桌面快捷方式、启用登录启动或在完成后运行应用。

| 情形 | 实际处理 |
| --- | --- |
| 初次安装 | 要求目标目录与本产品卸载登记均不存在。新建同级 `Neko Next Electron.setup` 暂存目录，在 `new` 下解包。先核对 7z 的 SHA-512，再逐项核对文件 SHA-256。写入标记 `neko-electron.install`、清单 `neko-electron.files` 和 `Uninstall Neko Next.exe` |
| 登记安装 | 使用 64 位视图的 `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\com.koirin.neko.next.electron`，记录位置、版本、卸载命令及清单摘要 `InventorySHA256`。仅初装且开始菜单名称空闲时尝试创建 `Neko Next.lnk` 并记录 `ShortcutSHA256`，已有同名项保留 |
| 文件列表相同 | [核对原安装](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/build/electron-v2.nsh#L138-L191)的注册位置、卸载命令、标记、卸载器、清单与现有成员内容。暂存后再次校验，把已知旧文件移到 `old`，再逐项移入新文件。成功后清理暂存旧件，保留无关文件和登录启动设置 |
| 列表变化或归属不明 | 文件列表变化时用原版卸载器先卸载再安装。若登记不符、成员被修改或目录重定向，停止操作并核对原安装。不要补写标记、直接覆盖目录或从注册表执行陌生卸载命令 |
| 卸载 | [先移出已知文件](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/build/electron-v2.nsh#L411-L504)，再删除与安装路径及参数逐字匹配的登录项。保留其他命令。开始菜单快捷方式只在摘要仍匹配时移除。清理已知登记值及空目录，保留个人配置和无关文件 |

**中断时先保全两份目录。** [替换失败](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/build/electron-v2.nsh#L380-L408)会尝试撤下新文件并还原旧件。升级登记失败还会尝试恢复旧版本号和清单摘要。卸载时文件被占用或无法处理登录项，也会尝试还原。各文件与注册表之间没有整体原子提交，断电或还原失败可能留下混合状态。

发现已有 `.setup` 时，新安装与卸载都会停止。完整备份安装目录及暂存目录，检查 `old` 中尚未恢复的成员、`new` 和系统登记，再将暂存目录改名保留。不要直接删除或混合两版文件。若卸载后目标目录只剩个人文件，先备份并改名再装。安装脚本的主动拒绝或失败分支返回 2，操作收尾时暂存目录未能清空可返回 3。

## 应用内的手动更新

[运行位置与标记](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/update.ts#L28-L65)只影响查询哪种文件。安装、下载和回退能力没有接入 Electron 宿主。检查版本时不会读取旧安装包缓存或安装回执。

| `packageRoute` | 条件 | 查询目标 |
| --- | --- | --- |
| `setup` | 固定安装路径中的 `NekoNextElectron.exe`，且目录和单链接普通标记文件通过检查，标记内容精确等于 `com.koirin.neko.next.electron/1` | EXE |
| `zip` | 普通便携目录，确认没有安装标记 | ZIP |
| `development` | 从源码启动的非打包版 | ZIP |
| `uncertain` | 安装目录标记缺失或异常、复制出来的目录仍带标记、无法确认归属等 | 停用查询 |

隔离环境和缺少 Windows 适配器的构建也不发起查询。其余情况由用户点击「检查更新」，从桌面仓库的 [GitHub Releases API](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/update.ts#L8-L13) 读取前 30 条。目录上限 2 MiB，超时 60 秒，不跟随目录重定向。

1. [通道与版本](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/update.ts#L123-L180)按数字版本比较。稳定通道只看正式版，测试通道另含 `beta.N`，每日通道再含 `nightly.YYYYMMDD`。同核心版本优先级为正式版、beta、nightly。跳过草稿、预发布标志矛盾和远端 alpha。
2. 选择高于本机的最高匹配版本。文件名为 `NekoNext-Electron-<版本>-win-x64.exe` 或同名 `.zip`。候选须唯一、已上传、下载地址精确匹配、大小为 1 字节至 512 MiB，且有小写 SHA-256 摘要。目录异常、限流和离线分别报错。无匹配项只说明本次查询范围内没找到更新包。
3. [手动查询结果](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/update.ts#L330-L356)包含版本及可用时的 `proof.bytes`、`proof.digest`。有匹配项时才显示发布页和文件核对入口。点击发布页只由宿主构造该版本的 GitHub 标签页地址，交给系统浏览器打开。

### 用户选择文件后发生什么

[宿主](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/main.ts#L319-L358)核对请求来自受信、可见、有焦点的主窗口。宿主通过系统对话框选择单个 EXE 或 ZIP，要求系统不把文件加入最近使用列表。窗口不能指定路径、网址、摘要或执行参数，也拿不到所选文件路径。

[本机核对](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/update.ts#L67-L117)允许改过文件名的同扩展名文件。核对普通文件与声明长度后，从一个打开的句柄按 128 KiB 分块计算 SHA-256，再复查大小、修改时间及路径对应的文件身份。选择完成后读取限时 60 秒。页面离开、收起、锁屏、挂起或发布记录变化时取消或丢弃旧结果。网络盘等底层读取可能稍后才返回。

窗口只接收匹配、不匹配、读不到、已取消、忙或记录失效等[结果](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/web/app.ts#L597-L630)。文件不上传、不运行。**匹配仅说明本次读取的字节与发布记录一致。** 它不能证明发布者身份，也无法保证核对后文件未被替换。运行 EXE 前还要核实发布者签名，解压 ZIP 前要确认来源。

## 升级或主动切回

- **安装版**　暂停并彻底退出，再运行已核实的安装程序。安装程序按文件列表判断能否原位替换，未要求目标版本高于当前版本。若需主动切回，准备可信的旧版完整包并核对配置兼容性。文件列表改变时先用现有卸载器卸载，再安装目标版本，按需重开登录启动。成功升级后没有可供应用一键回退的 `old` 目录。
- **便携版**　先关闭原路径的登录启动并退出。完整解压到新目录，保留原目录。切回时同样先停发并退出，再从旧目录启动。不要把 ZIP 解压到安装版目录。
- **切回 v1**　先停发、关闭 v2 登录启动并彻底退出。断网后再开 v1，核对自动上报、截图、关注动态和自启，留意独立活动代理。确认旧任务处理完毕后再联网。切换程序不会撤销已经导入的偏好。

**给 Rust 版的建议**　沿用同一会话的互斥约定，增加对 Electron 进程和启动项的交接提示。另取自己的产品 ID、安装目录、登录项和发布来源。保留独立的暂停入口。以后若提供自动安装，单独设计发布者签名、产品与版本验证，以及中断后如何识别并恢复上一套完整文件。
