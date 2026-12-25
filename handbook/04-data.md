# 04　数据、凭据与可逆迁移

以桌面仓库 [4057b52 的 Electron 客户端](https://github.com/Neko-NF/Neko-Status-Desktop/tree/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client) 为基线。这里有三个不同的版本号。客户端属于 v2，本地配置格式是 `version: 1`，旧版桌面端 v1 则使用另一份 `neko-config.json`。它们不能按数字互相套用。

## 从哪里读

| 对象 | Windows 位置与用途 |
| --- | --- |
| Electron v2 主文件 | `%APPDATA%\Neko Next Electron\profile.v1.json`。便携包移动后仍使用该账户的同一份配置 |
| 公开偏好备份 | 主文件名后加 `.bak`。新写入的备份不含设备密钥 |
| Electron 运行目录 | 同级 `runtime` 目录用作 userData 和 sessionData。窗口输入使用内存分区，无需迁移浏览器缓存 |
| 旧版 v1 | 按顺序查找 `%APPDATA%` 下的 `neko-status-desktop`、`NekoStatus`、`Neko Status`、`neko_status`。每个目录先读 `neko-config.json`，再读 `neko-config.json.bak` |
| 隔离环境 | `NEKO_NEXT_HOME` 接受绝对目录，替换整个 v2 根目录。旧配置只查该目录内的 `legacy/neko-config.json` 及备份。隔离时使用合成设备身份、数字回环地址，停用真实标题和截图、登录项及更新 |

**给新仓库的建议**　新产品使用独立的用户数据目录和凭据名称。将 Electron v2 作为优先的只读导入来源，v1 作为单独可选来源。若二者同时存在，请用户选定一份，在预览中标明来源。不要自动合并不同安装的身份、地址或名单。新程序退出后，原安装仍能按原格式打开自己的文件。

## 看懂一份 v2 配置

下例完全合成，展示已保存偏好但没有保存密钥的状态。

```json
{
  "version": 1,
  "prefs": {
    "theme": "system",
    "reduced": false,
    "interval": 10,
    "channel": "stable"
  },
  "endpoint": "https://status.example",
  "excluded": ["Notes.exe", "日记.exe"],
  "migration": null,
  "protectedKey": null
}
```

- `prefs` 的四项默认值如上。`theme` 支持 `system`、`light`、`dark`，`reduced` 为布尔值。发送间隔按秒计，可选 5、10、15、30、60、120、300。更新通道可选 `stable`、`beta`、`nightly`。
- `endpoint` 为规范化服务源。示例域名仅作说明，实际默认值见 `client/shared/model.ts` 的 `DEFAULT_ENDPOINT`。地址最多 255 个 UTF-16 单元，只接受 HTTP(S) 源，不接受账号、路径、查询、片段和零端口。仅 `127.0.0.1`、`[::1]`、`localhost` 可用 HTTP。隔离环境排除域名形式。保存时去掉末尾斜线和默认端口。
- `excluded` 默认空数组，最多 64 个完整的 `.exe` 文件名，每项最多 128 个 UTF-16 单元。排除路径、通配符、控制字符、默认可忽略字符、孤立代理码和首尾空白。该版本按 JavaScript 小写结果去重。移植时注意 Rust 的 UTF-8 字节数与 UTF-16 长度不同，大小写映射也有边界。
- `migration` 为 `null`、`imported` 或 `dismissed`，仅描述这个 Electron 安装对旧版提示的处理。`protectedKey` 为密文的规范 Base64 字符串或 `null`。新程序应自行记录导入决定，重新配对。
- 主文件没有本次分享授权、截止时间、回执、图像、趋势、账号会话或自启开关。重启后可读的密钥只使设备进入 `ready`，其余情况从 `local` 开始。两者都等用户重新选定范围。

## 密钥在什么时候生效

1. 配对前检查文件可写性、目标与旧文件不重合、当前配置未被替换。即使仅本次使用密钥，仍需写入服务地址。修改账号或服务地址时，表单清空旧凭据和“记住”选项。
2. 验证成功后，宿主暂存设备密钥。原窗口仍可见且上下文有效时，界面自动发出 `acceptPair`。这两次内部调用对应一次配对操作。确认时限是 20 秒，墙钟或单调时钟任一到期即失效。配对和开始分享是两次独立操作。
3. 选择记住时，Windows 适配器借助 Electron `safeStorage` 加密一个三元素 JSON 数组，内容依次为格式号 1、规范化服务源、设备密钥。密钥限 1 至 2048 个 ASCII 可见字符且不含空格。写入前检查密文非空、与明文不同并可原样解密。密码和账户令牌不落盘。
4. 仅主文件可以恢复身份。解密、来源匹配或内容校验失败时保留密文，显示 `lockedCredential`，禁止普通编辑覆盖它。用户可尝试以原 Windows 账户重开，或明确移除配对。
5. 移除配对先终止运行中的分享，清除内存中的密钥和回执，再写入无密钥的配置。写盘失败仍然停发，同时提示磁盘上可能保留旧密钥。移除本机配对不会吊销服务端密钥，也不会删除已上传内容。

**给新仓库的建议**　把 Electron 密文当作不透明数据，初次迁移只导入用户核对过的公开偏好与排除项。保留本机原件并重新配对。新密钥可以使用 Windows 当前用户的凭据保护机制，绑定本产品、格式和服务源。凭据库不可用时保持可看本机状态，明确说明仅限本次使用。

## v1 偏好如何进入 v2

| v1 来源 | Electron v2 的处理 |
| --- | --- |
| `themeMode` | `auto` 映射为 `system`，其余仅接受支持的主题 |
| `reportInterval` | 仅导入精确匹配的数值，其他值保留本机设置 |
| `privacyRules` | 按本机在先的顺序合并，忽略大小写重复项，保留首次拼写。无效项或合并超过 64 项时整批取消 |
| 活动、截图、推流、诊断、界面实验、自动任务 | 仅在交接页提示旧功能曾启用。旧开关不会建立新授权或启动后台任务 |
| `_secure`、`deviceKey`、服务器地址、更新源、队列 | 不导入。保留本机已有的目标服务、设备身份、更新通道及减少动效偏好 |

例如本机已有 `Notes.exe`，旧文件含 `NOTES.EXE` 和 `日记.exe`。预览只列新增的 `日记.exe`，确认后保留两项。若旧文件换成了另一份，即使字节数相同，也要重新预览。

发现旧配置时只读原文件。遇到缺失或可读的截断文件可继续查找备份。若无法读取、存在重复键或已发现的名单不合法，就停止向后搜索，以免换成缺少新规则的旧副本。备用来源需要额外核对。“不再提示”仍允许以后手动导入，已导入则不重复应用。

`reviewMigration` 仅在直接答复中返回建议值、新增名称、来源类别和一次性编号。宿主在内存关联当前上下文、目标主备文件和所有已检查的旧文件状态，包括优先级更高但尚不存在的文件。`migrate` 消费编号后重读原件，在替换前再核对来源和窗口。过期返回 `stale`，无法安全导入返回 `legacy`。

## 对损坏和写入失败的处理

- v2 单份上限 128 KiB，旧版单份上限 4 MiB。读取普通文件并严格解码 UTF-8。检查同一对象内解码后的重复键，限制嵌套 128 层和容器起始符与分隔逗号合计 65,536 个。未知根结构、额外配置字段、不可读文件或歧义内容会阻止覆盖和新分享。修复后退出重开。
- 完整主文件优先。主文件损坏时可恢复备份的公开设置，忽略备份密钥。若已知格式中只有局部字段失效，尽量独立保留仍可验证的排除名单。无法确认名单时不要自动缩小保护范围。普通损坏警告 `storageWarning` 和只读阻断 `storageBlocked` 是不同状态。
- 写入时先在同目录独占创建随机临时文件，刷盘并回读，按 SHA-256 比较原文件版本。备份保留上一份公开偏好和最新排除名单，先替换备份再替换主文件。主文件替换失败时尝试还原旧名单。单文件替换具有原子性，两个文件可能因断电停在不同代。
- 若需切回旧程序，先按[系统集成与回退](05-platform.md)完成交接。更换程序版本并不会撤销已经导入的偏好。

在 Electron 仓库中可从 [Store](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host/store.ts)、[输入校验](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/shared/validate.ts)、[迁移预览](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/web/migration.ts) 与 [历史路径](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/src/main/user-data-path.js) 对照细节。
