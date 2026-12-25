# 05　系统集成、更新与切回旧版

以下说明对应 [Electron v2 基线 4057b52](https://github.com/Neko-NF/Neko-Status-Desktop/tree/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host)。主要交接对象是 Windows x64 桌面。各节标明现有行为和未来 Rust 版可采用的做法。

## 先确定谁在运行

Electron 托盘进程持有配置、采样时钟、分享权限和网络请求。窗口可以被销毁并重新创建。Windows 构建使用 `NekoNextElectron.exe`，AppUserModelID 为 `com.koirin.neko.next.electron`。程序包包含 Koffi 的 x64 绑定，未捆绑 v1 活动代理。

1. Electron 自身的单实例锁处理使用同一运行目录的再次启动，将已有窗口唤回。Windows 还以零等待获得会话内互斥对象 `Local\NekoDesktopNext-v2`。已被占用则提示用户打开已有版本。成功或接管已放弃的锁时，持有到退出。
2. 针对 v1，再通过 Tool Help 进程快照查找 `NekoStatus.exe`、`NekoStatusDev.exe`、`NekoPresenceAgent.exe`。只匹配固定程序名。枚举正常结束的依据是 `ERROR_NO_MORE_FILES`。
3. 检查当前用户 `Run` 下的 `NekoStatusPresenceAgent`、`NekoStatusPresenceAgentDev`、`com.koirin.neko-status`、`com.koirin.neko-status.dev`。值存在就视为 `configured`，即使用户已在 Windows 设置里停用它。
4. 只有 `clear` 可开始分享。检测到旧进程为 `running`，检查不完整为 `unknown`。开始前、每轮上报的设备验证前、验证后及发送前都会核对。出现冲突暂停本版本，用户可手动重新检查。程序不终止旧进程，也不删除它的登录项。

**移植建议**　新程序与现有 Electron 共用上述互斥对象的协调语义，使用自己的产品名和配置目录。交接检查增加 `NekoNextElectron.exe` 及其登录项。会话内互斥不能覆盖另一个 Windows 会话，每次进程快照也只能反映当时情况。需要跨会话共用账户时，另行设计每用户的写入协调。不要依赖重命名程序来获得安装或更新权限。

## 托盘和窗口的事件顺序

| 用户动作或系统事件 | 当前 Electron 行为 |
| --- | --- |
| 常规启动 | 启动一次采样调度，打开窗口。带 `--background` 且托盘可用时省略窗口，分享仍关闭 |
| 关闭或收起 | 托盘可用时先取消未确认配对及授权草稿，继续已授权的任务。收起 20 秒后销毁仍隐藏的窗口。最小化也会撤销表单，但不触发这次销毁 |
| 托盘点击或再次启动 | 有窗口就恢复、前置并刷新。已销毁则重建并取最新快照。只保留首页、记录或偏好页和滚动位置，敏感表单不恢复 |
| 托盘不可用 | 主窗口保持为可找回的入口。收起改为最小化，点 × 退出。更新托盘失败且没有可用窗口时，先暂停分享，再尝试唤回窗口 |
| 锁屏或挂起 | 取消进行中的配对和采集。已递送但结果未明的请求保留为未知。挂起时停计时器，恢复后先核对到期时间，不补发积压数据 |
| 窗口进程崩溃或页面加载失败 | 暂停分享，销毁窗口。托盘可用时可重新打开，否则退出 |
| 用户主动退出 | 停止调度、撤销在途操作。只有分享仍有效时，按 `tray` 或 `window_close` 尽力发送一次退出事件，等待上限 1.2 秒。随后释放托盘和互斥对象 |
| 系统注销或关闭 | 正常收尾，不把系统事件伪装成用户主动退出。多次退出共用同一收尾操作 |

窗口初始 520 × 716，最小 360 × 440，受工作区实际尺寸限制。重开时将位置约束在当前匹配屏幕的工作区。快捷键只在窗口内生效。首页用 Ctrl + Enter 打开配对或分享范围，Ctrl + 逗号打开设置。Ctrl + 句点暂停，Ctrl + W 收起，Ctrl + Q 退出。Esc 用于返回或收起。

## 用什么数据唤醒后台

宿主用一个调度器取最近截止点，综合本机采样、上报、限流、配对确认和分享截止时间。分享期限及配对确认同时检查墙钟和单调时钟。窗口没有采样任务。授权过期后先停发，再显示结果。

| 入口 | 参考行为和移植细节 |
| --- | --- |
| `client/host/platform.ts` | 每 5 秒采样，保留 60 个点。CPU 为各逻辑核心计时差汇总后扣除空闲占比，保留一位小数。首帧、核心数变化、负增量、时间倒退或间隔达到 15 秒时读数为空。内存使用总量减可用量，单位为字节。两项均留在本机 |
| `GetSystemPowerStatus` | 区分外接供电、未接、电源未知。没有电池或百分比无效时本机显示未知。线上字段的兼容默认值另按协议处理 |
| `powerMonitor`、`OpenInputDesktop` | 锁屏或空闲达到 300 秒时上报离开。本机桌面检查使用 `DESKTOP_READOBJECTS`，打不开、无法读名称或名称非 Default 时按锁定处理。锁屏期间即使基本状态仍获授权，也不附加标题和保护图 |
| 前台应用 | 通过 `GetForegroundWindow`、`GetWindowThreadProcessId` 识别窗口、进程和线程，排除自身。仅申请 `PROCESS_QUERY_LIMITED_INFORMATION`，从 `QueryFullProcessImageNameW` 取文件名。先检查排除项和标题授权，才可读标题长度和内容 |
| 保护图 | 主屏经 GDI `StretchBlt` 直接缩至 96 × 60，再经 `GetDIBits` 获取自上而下的 BGRA 缓冲，输出 16 × 10 色块。恢复 DC 原选入对象，释放位图、DC、进程和桌面句柄。采集任一步失败都可以省略图像 |

**移植建议**　平台适配器返回带缺失原因的可选读数，按权限逐项调用。让后台持续拥有暂停与退出入口，不让绘制频率支配采样间隔。Linux 版可保留基础状态与本机趋势，另行确认桌面环境是否真正提供托盘。仅成功构造托盘对象不足以证明用户看得见它。

## 管理自己的 Windows 登录项

现有打包版使用 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 64 位视图，值名 `NekoNextElectron`，类型 `REG_SZ`。内容为带双引号的当前程序绝对路径，后接空格和 `--background`，连 UTF-16 结束符最多 260 个单元。无空白路径还兼容旧的无引号写法。

读取时逐层打开键并检查链接，修改时只向末级键申请写值权限，写后回读同一个句柄。值缺失为关闭，完全匹配为已登记。类型不对、过长、其他路径或附加参数为 `other`。访问失败为 `unavailable`。后两种均不覆盖、不删除。该程序不更改 Windows 管理的 `StartupApproved`，登记成功也不代表系统必然执行。移动便携版前先在原目录关闭登录启动。

**移植建议**　另取专属值名，不接管 Electron 的值。关闭旧版应由用户在原版中完成。新登录项仅承诺启动本机宿主，开始分享仍需重新授权。

## 便携更新与安装权限

该基线的 Electron 版只提供手动 ZIP 更新查询。检查由用户发起，读取 [桌面项目的 GitHub Releases](https://github.com/Neko-NF/Neko-Status-Desktop/releases) 的前 30 条，目录响应上限 2 MiB，超时 60 秒。隔离环境和非 Windows 构建不发起此检查。

- 标签格式为 `v主.次.修订`，可带 `-beta.序号` 或 `-nightly.YYYYMMDD`。忽略草稿、预发布标识矛盾及远端 alpha。稳定通道只看正式版，测试通道再含 beta，每日通道再含 nightly。按数字版本排序，同版本核心下正式版优先于 beta 和 nightly。
- 只选匹配的 `NekoNext-Electron-<版本>-win-x64.zip`。候选条目应唯一且已上传，下载地址精确属于目标版本，声明大小为 1 字节至 512 MiB，并包含小写 SHA-256 摘要。超限、字段不符和完整性错误不能归类为“当前已是最新”。
- 该宿主没有安装适配器。检查只返回手动更新状态，无法启动安装程序或借用其他版本缓存的回退凭据。检查目录不代表已经核验用户下载的文件。

**未来若提供安装版**　新仓库应使用自己的发布来源、文件名、产品 ID 和签名身份。把安装能力限定在可信安装上下文中，将下载文件大小、摘要、发布者签名、产品和版本一并复核。回退记录只标识上次版本转换，重新从可信目录核实目标。没有可核验的安装包时保留手动切回路径。不要把 Electron 的安装记录当成授权。

## 切换时如何避免双重发送

1. 在当前版本暂停分享、关闭其登录启动并彻底退出。仅关闭窗口可能继续运行。保留原目录和[本机配置](04-data.md)。
2. 便携升级时核对发布来源和本地文件摘要，完整解压到新目录。首次启动先检查版本、排除名单和目标服务，明确授权后才开始分享。
3. 若需要切回，先让新版本停发并退出。切回同一产品的旧程序时若遇到较新配置格式，保留文件并使用能识别它的版本打开。切换程序不等于撤销偏好变更。
4. 若需打开 v1，先断网。旧版可能自行启动上报，活动代理也可能独立运行。检查并关闭自动上报、截图、关注动态与自启，核实旧任务后退出主程序和代理，再恢复联网。只暂停新版本无法取消另一套程序的授权。

实现索引见 [宿主入口](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host/main.ts)、[Win32 适配器](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host/windows.ts)、[登录项](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host/startup.ts) 与 [更新目录](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host/update.ts)。
