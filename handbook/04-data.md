# 04　数据、凭据与可逆迁移

[回到手册](../README.md) · [上一章　分享范围、隐私试算与撤回](03-privacy.md) · [下一章　系统集成、更新与切回旧版](05-platform.md)

本章对照 [Electron 7c98fdc 的配置存储](https://github.com/Neko-NF/Neko-Status-Desktop/blob/7c98fdc1de841f33fa52777eba5f0d90a4ecf6df/client/host/store.ts)。客户端属于 v2，主文件的格式号仍为 1。旧桌面端 v1 使用另一种文件 `neko-config.json`。**更换程序会保留账户下的偏好和已记住的密钥。暂停分享也会保留配对。**

## 找到正确的资料

Windows 上，Electron 根据[启动入口](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/package.json#L8-L27)和[打包状态](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/main.ts#L20-L35)选择根目录。各根目录下的主文件均为 `profile.v1.json`，备份为 `profile.v1.json.bak`。

| 运行方式 | 根目录与旧配置来源 |
| --- | --- |
| v2 安装版和便携版 | 共用 `%APPDATA%\Neko Next Electron`。移动 ZIP 解压目录不会带走配置。卸载程序也保留这份资料 |
| v2 开发版 | `npm run dev` 和 `npm start` 默认进入新版，使用 `%APPDATA%\Neko Next Electron Dev`。旧配置仅查本目录下的 `legacy\neko-config.json` 及备份。开发版仍可连接真实服务 |
| 显式隔离 | `NEKO_NEXT_HOME` 优先于上述选择，值须为绝对目录。旧配置也只查该目录内的 `legacy`。使用合成设备身份，仅连接数字回环地址，停用真实标题、截图、登录项和更新查询 |
| 打包版查找 v1 | 按顺序查看 `%APPDATA%` 下的 `neko-status-desktop`、`NekoStatus`、`Neko Status`、`neko_status`。每个目录先查 `neko-config.json`，再查同名 `.bak` |

根目录内的 `runtime` 供 Electron 的 `userData` 与 `sessionData` 使用。窗口使用内存分区。迁移偏好无需复制 Chromium 目录。详见[设备身份与旧版候选路径](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/main.ts#L384-L402)。

## 主文件里有什么

以下字段、默认值和范围来自[共享模型](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/shared/model.ts#L135-L148)、[输入校验](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/shared/validate.ts#L20-L64)和[主备解析](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/store.ts#L178-L238)。

| 字段 | 含义与兼容细节 |
| --- | --- |
| `version` | 固定为数字 1。根对象和偏好对象按字段集合校验 |
| `prefs` | `theme` 默认 `system`，也可选 `light` 或 `dark`。`reduced` 默认关闭。`interval` 默认 10 秒，可选 5、10、15、30、60、120、300 秒。`channel` 默认 `stable`，另有 `beta`、`nightly` |
| `endpoint` | 规范化服务源，例如 `https://status.example`。最长 255 个 UTF-16 单元。去掉末尾斜线和默认端口，拒绝账号、路径、查询、片段和零端口。仅 `127.0.0.1`、`[::1]`、`localhost` 可用 HTTP，隔离时只接受前两项。无密钥的本机资料也可以用空字符串表示地址待确认 |
| `excluded` | 默认空数组，最多 64 个完整 `.exe` 文件名，每项最多 128 个 UTF-16 单元。拒绝路径、通配符、控制字符、默认可忽略字符、孤立代理码和首尾空白 |
| `migration` | `null`、`imported`、`dismissed`，记录当前资料对 v1 导入提示的处理 |
| `protectedKey` | 设备密钥密文的规范 Base64，或 `null`。只有主文件能恢复身份 |

格式校验和旧名单合并按 JavaScript 小写去重。实际[排除匹配](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/privacy.ts#L24-L42)采用更保守的 `exclusionKey`，先 NFC 规范化，再转小写、大写，最后再做 NFC。移植时需区分 UTF-16 单元与 UTF-8 字节，并留意大小写映射差异。

文件不含分享授权、停止时间、回执、图像、趋势、账号会话或 Windows 登录项。重启时能恢复密钥就进入 `ready`，否则进入 `local`。两者都要重新选择分享范围。

## 配对、保存与移除

1. [配对前与确认时](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/store.ts#L521-L552)都会检查目标是否与旧资料重合、当前内容是否变化、能否写入。即使选择仅本次运行，也要写入服务地址并形成主文件。预检成功后仍可能写入失败。
2. 验证成功后，设备密钥短暂保存在宿主内存。可见窗口仍持有本次操作时发出 `acceptPair`。确认限时 20 秒，墙钟或单调时钟任一到期即失效。写入成功后才建立本机配对。[配对确认](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/engine.ts#L347-L420)与开始分享相互独立。
3. 用户选择记住时，Windows 适配器用 Electron `safeStorage` 加密包含格式号 1、规范化服务源和设备密钥的三元素数组。密钥为 1 至 2048 个不含空格的可见 ASCII 字符。写入前校验密文非空、不同于明文且能原样解密。密码与账号令牌不落盘。详见[密钥封装](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/store.ts#L240-L270)。
4. 密文无法解开、服务源不匹配或内容无效时，显示 `lockedCredential`，保留原件并限制普通写入。可用原 Windows 账户重开，或明确[移除本机配对](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/engine.ts#L460-L477)。移除先停发、清空内存身份和回执，再写盘。写入失败时磁盘上仍可能有旧密钥。服务端密钥和已上传内容不受影响。

## 分享期间怎样识别配置被替换

[Store.grantCurrent](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/store.ts#L481-L492)用启动读取或最近一次成功写入时记录的 SHA-256，对照主文件当前字节。它不重新解密、不自动接受新身份，也不监视备份。相同字节换了文件仍会通过，内容哪怕只变更空白也会失配。

- [开始分享](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/engine.ts#L478-L510)先核对主文件。每轮在设备验证前、验证后采集前、实际递交前，以及接受成功或失败结果时[重新核对](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/engine.ts#L240-L315)。耗时操作结束后再次检查期限。准备发送[主动退出事件](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/engine.ts#L674-L693)时也核对主文件和期限。
- 主文件丢失、无法读取或摘要不符时，当前进程停止继续使用旧授权，进入 `storageBlocked`。检查正常资料后退出重开，核对目的地、凭据与名单，再决定是否分享。检查发生在上述时点，已交给网络的请求仍可能送达。
- 配置写入失败会触发 `storageWarning`。原主文件仍可确认时，当前配置可能继续生效。新排除项只有成功保存后才可视为已采用。

## 从 v1 导入哪些内容

[旧版解析](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/store.ts#L355-L430)只读原件。`themeMode` 的 `auto` 映射为 `system`，其余仅接受已支持的主题。`reportInterval` 只接受与选项精确匹配的数值。`privacyRules` 追加到本机名单末尾，保留首次拼写。例如已有 `Notes.exe`，旧文件含 `NOTES.EXE` 和 `日记.exe`，预览只新增 `日记.exe`。无效规则或合并超过 64 项时整批不导入。

旧版活动、截图、推流、诊断、界面实验和自动任务只用于提示。服务器地址、设备密钥、安全存储、更新源和发送队列均不导入。保留本机现有身份、服务源、更新通道和减少动效设置。

缺失、可读但截断或无法识别的旧文件允许继续查找。不可读、重复键歧义或已发现的名单无效则停止搜索，避免套用缺项的旧副本。备份和其他目录需要额外核对。选择“不再提示”后仍可手动导入，已导入则不重复应用。

[预览和确认](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/store.ts#L580-L625)通过一次性 `reviewId` 关联窗口上下文、目标主备文件及已检查的旧文件状态，包括更优先但当时缺失的文件。确认时重读，提交前再核对来源与窗口。预览失效需重新核对，目标主文件遭替换时还可能触发存储阻断。

## 损坏与中断

[读取](https://github.com/Neko-NF/Neko-Status-Desktop/blob/61c3f42df74d84d57a7e88f3d280daed4d0fa1ce/client/host/store.ts#L61-L147)限普通文件，v2 单份上限 128 KiB，旧版 4 MiB。严格解码 UTF-8，检查同一对象内解码后的重复键，嵌套上限 128 层，容器起始符和分隔逗号合计上限 65,536。未知 v2 结构、额外字段、不可读或有歧义的文件会阻断覆盖与分享。完整主文件优先。若主文件截断，可采用备份公开偏好，忽略备份密钥。局部字段出错时尽可能保留可独立确认的排除项。

[写入](https://github.com/Neko-NF/Neko-Status-Desktop/blob/7c98fdc1de841f33fa52777eba5f0d90a4ecf6df/client/host/store.ts#L320-L362)在同目录独占创建临时文件，刷盘、回读，复核原件摘要和操作上下文。已有旧配置时先替换备份，再替换主文件。备份采用上一份公开偏好和最新排除名单，服务地址置空，密钥设为 `null`。主文件替换失败会尝试还原旧名单。单文件替换具有原子性，两份文件可能因断电停在不同代。

**恢复资料时，把“目标还没确认”保留下来。** 以前用户从服务 A 换到 B，备份里可能还有 A 的地址。若主文件损坏，先改一次主题，重启时 A 就会被自动填回。自 [7c98fdc](https://github.com/Neko-NF/Neko-Status-Desktop/blob/7c98fdc1de841f33fa52777eba5f0d90a4ecf6df/client/host/store.ts#L224-L246) 起，恢复的资料不带目标，导入设置、修改偏好和重开窗口也不会令旧地址重新受信。[配对表单](https://github.com/Neko-NF/Neko-Status-Desktop/blob/7c98fdc1de841f33fa52777eba5f0d90a4ecf6df/client/web/consent.ts)要求用户手动输入地址。只有没有密钥的本机文件可用空地址，网络请求不接受。正常解除已核实的配对可以保留目标，主动移除无法解开的密钥时则清空地址。

若切回更早的 Electron 开发构建，空地址可能触发配置警告。以前的版本会尝试保留排除项并回到默认外观，再次保存时仍有可能预填默认服务。保留原件并亲自核对目标。

## Rust 的当前行为

查[字段和恢复表](../docs/MIGRATION-GAPS.md)及[实际操作](../desktop/README.md#迁移与回退)。Rust 使用独立 settings-v1 与用户凭据管理器。与上述 Electron 的自动查找、修复不同，Rust 只列举普通路径，主文件和备份分列。点选一份后与当前设置对照。备份可能漏掉新规则，不能自动套用或与其他来源拼接。v1 的定时深色、两个颜色值、关闭方式和保护图频率、v2 的减少动态效果均需预览确认，分享间隔与本机采样分开。异常配置不当成空排除名单。旧凭据、旧分享授权和自动启动不随导入启用。
