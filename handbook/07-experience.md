# 07　桌面交互与视觉设计

[回到手册](../README.md) · [上一章　常驻架构](06-architecture.md) · [下一章　上手与排查](08-field-guide.md)

本章保留旧客户端的任务与恢复路径。旧图仅用于语义核对和极限适配。新主窗以[横向桌面规范](../docs/UI-QUALITY.md)和[设计系统](../docs/DESIGN-SYSTEM.md)为准。

用户正要共享屏幕，打开 Neko 只想确认两件事。**现在还允许发图吗？怎样只关掉截图，继续分享设备状态？** 最能说明这套界面取舍的是[撤回前](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/withdraw-screen-focus-light-344.png)和[撤回后](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/withdraw-screen-done-light-344.png)的两张小窗原图。焦点框圈住截图那一行的“撤回”。操作后，同一行写着“关闭”，应用标题仍可单独撤回。底部提醒“已停发新截图，旧图可能仍可见。”

下文以 [Electron 0e9e93d](https://github.com/Neko-NF/Neko-Status-Desktop/tree/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client) 为参照。链接指向原仓库保存的[实际前端渲染与操作记录](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/visual-review.md)，使用合成设备与回执。图中尺寸为内容区，部分画面来自较早的迭代。它们可以说明阅读顺序和操作结果，无法证明 Windows 系统托盘、真实网络或读屏软件的表现。

## 一扇小窗怎样安排信息

打开 [520 × 716 浅色首页](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/read-current-light.png)，再看[同一时刻的深色首页](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/read-current-dark.png)。两张图里的“允许 2 项”都指设备状态与应用标题，截图明确关闭。即使跳过风景和折线，也能从底部读到上次确认时间、该次发送的内容，以及“查看与撤回”和“暂停分享”。

- **看本机。** 顶端给设备名和电源。CPU 与内存旁保留数值、单位和数据时间。[折线](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/status.ts#L134-L177)按最近五分钟的真实时间排列，漏采处断开。最后读数超过 15 秒时标明[读数过期](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/data-stale-light.png)，避免旧值看起来仍在更新。
- **连接服务。** 用户把地址填在表单顶部，输入密码时可能已滚出视野。[344 × 401 的配对页](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/pair-login-dark-344.png)把校验后的“发送至”紧贴确认按钮。地址不合法时只提示核对，避免把误粘贴的密钥再显示一遍。配对成功后进入[范围确认](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/consent-default-light.png)，先勾设备，再选择标题、截图与停止时间。
- **核对分享。** [首页](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/home.ts#L24-L72)让截图排在授权清单第一行，长地址可以展开。[短窗先收掉曲线](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/style.css#L579-L612)，底部保留最近一次结果和停发入口。内容宽度达到 860 像素后，[右侧并排显示记录](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/read-current-light-1280.png)，左侧操作顺序不变。

用户在翻旧记录时，新回执可能随时到达。[记录列表](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/home.ts#L101-L135)保留已有行，向顶部插入新行。用户已向下滚动时，列表会补偿插入造成的位移，尽可能让正在读的内容停在原处。

### 按下确认时，还能看到什么

在试算里关掉截图、打开标题，然后回到[344 × 401 的授权页](https://github.com/Neko-NF/Neko-Status-Desktop/blob/f845d14ceb67ffa985a97e117bce302f52d5ff91/docs/rewrite/evidence/window/choose-screen-focus-light-344.png)。真正的开关可能已经滚出视口。底部摘要仍要显示本轮真正会发送的项目、排除数量和停止时间。[风险说明](https://github.com/Neko-NF/Neko-Status-Desktop/blob/f845d14ceb67ffa985a97e117bce302f52d5ff91/docs/rewrite/evidence/window/consent-default-light.png)在勾选前也应清晰，禁用态只减弱控件本身。更改排除名单后，即使只选设备状态，也要明确这次操作是否会写入或清空名单。

避免把连续输入解释成跨页授权。在小窗口里，“处理配对”和下一页的“移除本机配对”可能落在屏幕同一位置。[现有交互](https://github.com/Neko-NF/Neko-Status-Desktop/blob/f845d14ceb67ffa985a97e117bce302f52d5ff91/client/web/app.ts)识别跨页双击、同一位置的连续触控与按键自动重复，保留用户主动暂停的快捷路径。这也适用于列表删掉第一行后第二行移上来的情况。

## 异常时写清楚哪一步发生了

| 用户看到的场景 | 界面应给出的解释 |
| --- | --- |
| [连接中断](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/service-unreachable-light-360.png) | 保留上次确认时间，过期就标出。预检没通过时写“本次未发状态”。已交给网络却没有可靠答复时写“本次结果未知”。仍可暂停 |
| [重连后的第一次确认](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/reconnect-safely-light-360.png) | 上方仍允许保护图，底部这一笔写“截图重连跳过”。用户可以同时看懂当前选择与实际发送内容 |
| [状态已确认，图像报错](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/image-error-dark-1040.png) | 记录分别列出发送时间和收到状态确认的时间，图片一栏写“保护图可能已保留”。避免承诺旧图已删除 |
| 已到截止时间，后台还未答复 | 先显示“停发尚未确认，请手动暂停”。收到停发状态后再改成“分享已按时停止” |
| [服务要求等待](https://github.com/Neko-NF/Neko-Status-Desktop/blob/6bfd67c82d3629b7d83fe64d16fef0ff2aac8290/client/web/status.ts#L69-L94) | 429 和带等待时间的 503 都可能延后下一次发送。前者可能已被拒绝，后者仍可能送达。跨天要显示“明天”或日期。若授权先到期，只提示届时停止 |

例如，今天 21:04:44 发出报告，服务返回 503 并要求等待 86,400 秒。如果只写“21:04:44 再试”，用户会以为应用卡住了。用单调时钟安排等待，再根据本机日历显示重试时间。暂停后重新授权也不能跳过该源站的等待期限。

[状态文案](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/status.ts#L61-L125)按当前证据选词。[范围页](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/consent.ts#L87-L112)把风险写在选择旁。标题可能带出文档名，主屏 16 × 10 色块仍可能暴露配色与布局，排除名单只看前台应用，旁边的窗口仍可能入图。用户可以先在[合成桌面](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/trial-example-light.png)试算。

## 颜色、排版与托盘

[配色与字体](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/style.css#L1-L103)采用雾蓝和杏色。浅色背景、正文、主操作依次为 `#FBFBFD`、`#20283C`、`#2F5EBC`，深色为 `#191D26`、`#F2F4FA`、`#A9C6FF`。蓝色用于可操作项，红字指向撤回等动作。猫耳、窗沿和日月保留品牌轮廓。正文基准 14 像素、行高 1.55，优先使用 Segoe UI 与微软雅黑，读数采用等宽数字减少跳动。

[托盘图标尺寸对照](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/tray/scale.png)中，睁眼和琥珀圆点代表授权仍有效，等候重试时也保留。[菜单](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/host/main.ts#L233-L280)首行按[当前状态和允许范围](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/host/engine.ts#L47-L69)生成提示，分享时可直接暂停。托盘可用时点 × 会收起并继续分享。无托盘时点 × 退出，收起改为最小化。窗口已隐藏且托盘失效时，先停发，再尝试显示窗口。

## 键盘与无障碍

[窗口内快捷键](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/app.ts#L793-L816)避开输入法组字和按键重复。首页用 `Ctrl + Enter` 进入配对或范围核对，`Ctrl + ,` 打开设置。分享中用 `Ctrl + .` 暂停。`Esc` 返回上一级，在首页收起。`Ctrl + W` 收起，`Ctrl + Q` 退出。配对时按 Enter 逐栏前进，在凭据栏才提交验证。

[焦点恢复](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/client/web/app.ts#L194-L238)会记住返回位置。原按钮不可用时，焦点落回标题。只有溢出的阅读区才增加 Tab 停靠点，便于翻页。[强制颜色模式](https://github.com/Neko-NF/Neko-Status-Desktop/blob/0e9e93d49ddc97e302670d1816f9d3e97e7994e6/docs/rewrite/evidence/window/retry-contrast-light-344.png)隐藏风景，保留系统边框与清晰的重试焦点。减少动效时取消过渡。

**给 Rust 窗口的建议。** 可以沿用这些信息优先级，按系统字号和实际可用空间决定何时分栏。给重复的“撤回”按钮提供“撤回屏幕截图”等完整无障碍名称。为折线提供时间跨度、有效读数和范围的文字摘要。让读屏软件在暂停、断线或验证失效时播报一次，周期读数留给用户主动查询。恢复普通页面时可保留滚动位置，未提交的凭据和授权草稿随窗口收起清掉。
