# 08　从一次断网读懂现有客户端

[回到手册](../README.md) · [上一章　桌面交互](07-experience.md)

接手时，可以先在自己的电脑上看一遍“发出了，为什么还没有确认”。下面的操作都在 [Electron 参考仓库](https://github.com/Neko-NF/Neko-Status-Desktop/tree/1d770f1161d2be620b69c6d985b819b446501766/client) 进行。新仓库仅保存交接资料，未来 Rust 客户端可以自行选择技术栈，无需沿用 Node、Chromium 或 Electron。

## 在本机走一圈

用 Windows 的普通用户账户，先从托盘退出已经运行的 Neko。在 Electron 仓库的 `rewrite-v2` 分支使用 Node 22。以下步骤以 `1d770f1` 为可复查的参考点。

**只想体验界面时**，在根目录执行 `npm ci`，然后运行 `node scripts/next.mjs web` 和 `node scripts/walkthrough/build.mjs`。用浏览器打开 `dist/walkthrough/Neko-Walkthrough.html`。页面里的配对、上报、托盘、时钟和应用均为演示，适合先看[隐私试算与撤回](03-privacy.md)。不必填写个人信息。

**想观察真实请求时**，准备两个 PowerShell 窗口，均位于 Electron 仓库根目录。安装依赖后在第一扇窗口启动[仅监听 IPv4 回环的服务](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/tests/next/server.mjs)。

```powershell
node tests/next/server.mjs 0
```

记下终端显示的随机端口和演示密钥。第二扇窗口单独给这一次启动分配一个[临时目录](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/host/main.ts)。退出后关闭这扇终端即可结束该环境变量的作用。

```powershell
$env:NEKO_NEXT_HOME = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
npm start
```

1. 确认界面显示“隔离试用”。在服务地址中填写刚才输出的完整地址，例如 `http://127.0.0.1:49152`。仅使用终端显示的演示密钥配对。隔离试用会限制目标地址，并停用真实标题和屏幕采集。
2. 在第一扇窗口输入 `counts`。完成配对时仍未开始上报。在客户端选择设备状态，选择 15 分钟后自动停止并确认，等待第一条回执。再次输入 `counts`。
3. 在第一扇窗口输入 `offline`。下一份合成报告到达后，模拟服务主动断开连接。这里故意让发送方看不见明确的结果。比较 `reports` 与 `confirmed`，前者包括已经到达但没有得到成功答复的尝试。真实业务不能据此推断对端删除了什么。
4. 输入 `online`，从客户端重试，查看新旧两条记录。新的成功只解释这次发送。收起窗口，从托盘暂停，重新打开，核对当前状态和旧记录。最后退出客户端，再在服务窗口输入 `quit`。

如果调试时找不到请求，先看当前运行的是哪个程序、哪个临时目录、哪个端口。旧实例被唤回时会沿用自己的配置。换一个端口、等待新的确认，比复制旧密钥更有帮助。

## 追一条事件

| 观察到的现象 | 从哪里开始 | 在新客户端保留的区别 |
| --- | --- | --- |
| 配对通过，托盘仍未分享 | [命令和状态](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/shared/model.ts) 与 [会话处理](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/host/engine.ts) | 身份可以使用，授权尚未产生 |
| 断网后上次的时间仍在 | [协议返回](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/host/protocol.ts) 与 [状态文案](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/web/status.ts) | 最近确认时间、最近尝试结果、下一次重试是三项数据 |
| 试算开关改了，实际范围没变 | [试算样例](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/shared/trial.ts) 与 [前台过滤](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/host/privacy.ts) | 试算只提供样例，正式选择单独持有 |
| 用户从托盘点了暂停 | [托盘和窗口](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/host/main.ts) 与[会话时序](06-architecture.md) | 操作直接抵达后台，不依赖渲染进程 |
| 换了一台机器，密钥不能解密 | [本机存储](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/client/host/store.ts) 和[资料交接](04-data.md) | 保留旧文件，换机重新配对，不能用备份拼出会话 |

## 性能数字怎么用

[历史 Windows 对照](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/docs/rewrite/performance-electron.md)把开窗和托盘分开。相同业务代码只改收窗策略，15 分钟托盘时整棵进程树的专用工作集中位数为 36.348 和 22.879 MiB。长时间隐藏后，四次唤回的中位数从 250.5 增至 422 毫秒。旧版没有按预期节奏上报，整组未通过。上述数字仅供理解窗口策略的取舍，不能用作 Rust 的成绩或与 v1 的节省比例。

[另一项托盘实验](https://github.com/Neko-NF/Neko-Status-Desktop/blob/1d770f1161d2be620b69c6d985b819b446501766/docs/rewrite/tray-retention.md)把同一对状态反复切换 1,080 次。每次重新创建菜单，最后能观察到 10,836 个存活的菜单项。复用后只剩 41 个。移植时值得把焦点放在系统对象的所有权上。菜单、通知图标、窗口回调、图形资源和计时器分别由谁创建，谁在替换时释放，退出时是否仍有人持有。菜单点击时再读会话，旧闭包里的授权可能已经过期。

比较不同技术时，先看同机的采样点数、确认数、失败数、网络节奏和唤回体验，再比较整棵进程树的专用工作集和 Private Bytes。这两项分别反映私有驻留页与私有提交，不能相加。若使用 WebView，记得计入它的子进程。Windows 与 Linux、挂调试器与普通启动、单次冒烟与长时间驻留各自保留上下文。
