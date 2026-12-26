# 02　配对、上报与退出协议

[回到手册](../README.md) · [上一章　迁移地图](01-map.md) · [下一章　隐私与撤回](03-privacy.md)

本文对照 [Electron 客户端 4057b52](https://github.com/Neko-NF/Neko-Status-Desktop/tree/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client) 与 [server-import 1d1303e](https://git.koirin.com:39520/NF/nekostatus/src/commit/1d1303e3d6e12f9e059f58ad296c8f060de29916/)。示例全部使用虚构身份和占位凭据。历史依据结合 [main 与实际发布物](../docs/PRODUCT-DECISIONS.md)。当前 Rust 实现见 [protocol](../desktop/src/protocol.rs)。部署中的版本和代理配置未知。授权与撤回见 [03　分享范围、隐私试算与撤回](03-privacy.md)，密钥如何保存见 [04　数据、凭据与可逆迁移](04-data.md)。

**先分清三个动作。** 配对获得设备密钥，授权开始一轮分享，回执确认某一次上报。成功配对后仍停在本机。登录换钥可能已经在服务端创建设备，移除本机配对不会删除该设备。

## 连接、注册、配对和上报

路径都从用户选定的服务源站根目录开始。除报告使用 multipart 外，POST 请求体使用 JSON。表中 Bearer 表示 `Authorization: Bearer <相应凭据>`。

| 方法与路径 | 身份 | 输入 | 用途 |
| --- | --- | --- | --- |
| `GET /api/health/ready` | 无 | 无 | 只读检查服务和数据库，不确认身份 |
| `POST /api/auth/register` | 新账号、密码在请求体 | `username`、`password`、`clientInstanceId`、`clientVersion` | 用户确认后创建账号，不申请设备 |
| `POST /api/auth/login` | 账号、密码在请求体 | `username`、`password`、`clientInstanceId`、`clientVersion` | 独立账号登录，或为设备配对临时登录 |
| `GET /api/auth/me` | Bearer 访问令牌 | 无正文 | 刷新个人信息 |
| `POST /api/auth/refresh` | 刷新令牌 | `refreshToken`、`clientInstanceId`、`clientVersion` | 一次性续期 |
| `PUT /api/auth/profile` | Bearer 访问令牌 | `currentPassword`、`newPassword`、`clientInstanceId`、`clientVersion` | 修改密码并轮换会话 |
| `POST /api/auth/device-key` | Bearer 访问令牌 | `deviceName`、`platform`、`deviceFingerprint` | 取回或新建当前用户名下的状态设备密钥 |
| `POST /api/auth/logout` | 请求体中的刷新令牌 | `refreshToken` | 尽力撤销刷新会话 |
| `GET /api/device/validate?fingerprint=…` | Bearer 设备密钥 | URL 编码的完整指纹 | 手填密钥配对时验证一次，每次上报采集前再验证 |
| `POST /api/v2/status/report` | Bearer 设备密钥，`data` 内也带密钥 | 字符串字段 `data`，可选文件 `screenshot` | 发送当次状态与可选保护图 |
| `POST /api/v2/status/lifecycle` | Bearer 设备密钥 | 本次退出事件 | 分享中由用户明确退出客户端时调用一次 |

注册不采集设备指纹。用户名与原服务规则一致，新密码至少 6 个 UTF-16 单位，至多 72 个 UTF-8 字节，避免服务端 bcrypt 静默截断。限制不追溯旧账号。只认 200 成功、有效会话和回显的用户名。明确的原服务重名 409 可换名，其余不确定结果先尝试登录，不自动重发。注册成功与临时会话注销确认分开。注册、配对、测试连接的等待期按源站和操作分别保留。先看 Retry-After，登录和注册 429 无此头时，仅解析 S lib/rate-limit.ts 的精确 1–900 秒否定回复。各操作限时独立，不因关窗或改址清零。独立账号的续期见下。

## 请求的边界

- **地址**　接受规范的 HTTPS 源站，可含端口和一个结尾斜杠，最长 255 个 UTF-16 单元。HTTP 仅限 `127.0.0.1`、`[::1]` 或 `localhost`。隔离模式仅接受前两个数字环回地址。拒绝用户信息、子路径、查询、片段、端口 0 和会改写主机含义的非规范写法。每次请求重新核对源站，禁止重定向，不使用 Cookie，凭据不进入 URL。验证路径中的指纹可能进入访问日志，也应当作敏感标识处理。
- **等待**　单次普通 HTTP 请求 8 秒，账号注销和客户端退出各 1.2 秒。验证和报告各有独立截止时间。调用方可撤销整轮请求。迁移时关闭 HTTP 库对报告的透明重试，重试时机由分享会话掌握。
- **解析**　就绪、登录、注册、注销、设备验证和状态报告要求原 URL、200 和 `application/json` 对象，允许媒体类型带参数。其他路由要求原 URL、2xx 与相同的 JSON 规则。登录及注册 200 允许旧版资料内的头像，声明长度和实际读取均限 512 KiB，其他均限 96 KiB，严格按 UTF-8 解码。HTML、无正文、数组、截断或无法解析的响应均不能确认。界面只接收内部结果分类，原始响应、请求体及异常文本都可能含隐私。
- **肯定回执**　验证、登录、换钥、报告和退出都依赖布尔值 `success: true`。若响应提供 `ok` 或 `accepted`，也要是布尔真。字符串 `"true"`、数值 `1` 以及互相矛盾的字段不算成功。各路由还有下面的附加判断。

## 设备身份与配对

设备路径同一次运行只生成一个随机 UUID，临时登录时写 `clientInstanceId`，报告和退出时写 `runtimeSessionId`。它与稳定设备指纹、单次退出事件 ID 分开。指纹取五个字段，用 ASCII 连字符按顺序拼接，按 UTF-8 做 SHA-256，输出小写十六进制。字段是主机名、Node 平台名、Node 架构名、逻辑 CPU 数、总内存字节数。保留主机名大小写，两个数字写成十进制，不带单位或末尾换行。

| 合成对照 | 值 |
| --- | --- |
| Windows x64 的原始串 | `Fixture-win32-x64-8-17179869184` |
| 指纹 | `c0aaa52662e17ef850a5e047c91a0bfd7741ba109c485f0aff02bcca3037e2fd` |
| 换钥请求中的平台显示名 | `Windows`，其他平台为 `Linux` 或 `macOS` |

新的实现若直接使用 `windows`、`x86_64` 或物理核心数，会算出不同指纹。硬件变化、设备改名也可能导致不匹配。提示用户核对绑定并重新配对，避免自动重绑。

### 手填设备密钥

只调用验证接口。该服务端接受 8–64 位 ASCII 字母、数字、下划线和连字符。Electron 允许输入更广的 1–2048 位可见 ASCII，实际有效性由服务端确认。兼容接口虽可读取查询参数中的密钥，客户端只通过 Bearer 传递密钥。

| 验证响应片段 | 判断 |
| --- | --- |
| `{"success":true,"valid":true,"fingerprintMatch":true}` | 匹配。返回的 `boundFingerprint` 可能已遮挡，不能拿它和完整指纹逐字比较 |
| `{"success":true,"valid":true,"fingerprintMatch":false,"boundFingerprint":null}` | 明确未绑定，允许继续。省略该字段不等价于 `null` |
| HTTP 200，`{"success":true,"valid":false,"errorCode":"KEY_NOT_FOUND"}` | 密钥无效。格式错误也可能是 200 |
| HTTP 403，`{"success":false,"valid":true,"errorCode":"KEY_REVOKED"}` | 已绑定另一设备，立即停发。正文内的 `valid` 不能覆盖 HTTP 拒绝 |
| 有警告、要求接管或指纹不符且已有绑定 | 拒绝当前绑定，跳过采集 |
| 缺少足以确认的字段 | 未获确认，不采集，不创建发送记录 |

### 独立账号

[账号会话](../desktop/src/account/session.rs)与设备密钥无所有权推断。每次账号登录新建随机 UUID，记住登录时与刷新令牌一起写入单独的 [Windows 凭据](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw)，不上云同步。访问令牌仅在进程内。重启后读取本地身份，不自动联网。账号离页、失焦和锁屏中断请求，过期回执不能恢复资料。授权与设备暂停独立。

`GET /api/auth/me` 用访问令牌刷新同一 UID 的资料。用户主动续期时，先串行取出并移除旧记录，确认移除后才以原登录 UUID、当前版本和刷新令牌请求 `POST /api/auth/refresh`，丢回执不可重放。改密用访问令牌向 `PUT /api/auth/profile` 提交当前和新密码、登录 UUID 及版本。成功后须核对同一 UID 和新刷新令牌。S 的 `lib/desktop-auth.ts` 会撤销此前的续期会话。退出登录仅请求撤销对应的刷新会话族，不能保证已发访问令牌立即失效。仅在本机退出不发请求。

### 账号换钥

登录成功示例只列关心的字段。尖括号文本代表不会送出的占位值。

```json
{
  "success": true,
  "accessToken": "<access>",
  "refreshToken": "<refresh>",
  "user": { "id": 7 }
}
```

1. 客户端优先取 `accessToken`，缺失或空值 `null` 时回退到 `token`。令牌须为 1–8192 个可见 ASCII 字符且不含空格，`user.id` 必须是正的 32 位有符号整数。两种访问令牌同时存在时必须相同。登录如有回显用户名，须与输入相符（英文字母忽略大小写）。换钥只使用访问令牌，服务端按用户、指纹和 `purpose=status` 查找已有设备，找不到才新建。
2. 成功换钥的最小示意为 `{"success":true,"isExisting":true,"deviceKey":"<device-key>"}`。设备密钥最多 2048 个可见 ASCII 字符，有警告时不采纳。换钥后真正开始分享时还要验证绑定。
3. 登录返回有效刷新令牌且操作未取消时，即便换钥失败，客户端仍尝试一次注销。该服务端撤销同族刷新会话，不能据此推断已签发的访问令牌立即失效。注销失败不阻塞后续收尾。客户端不留存账号密码、访问令牌或刷新令牌。

## 一次报告的实际内容

先验证，再按本次授权采集。HTTP 库负责生成 multipart 分隔符。`data` 是一段 JSON 文本。以下是未分享标题的完整字段集。

```json
{
  "deviceKey": "<device-key>",
  "deviceFingerprint": "",
  "clientVersion": "2.0.0-alpha.1",
  "appVersion": "2.0.0-alpha.1",
  "runtimeSessionId": "00000000-0000-4000-8000-000000000001",
  "appName": "隐身模式",
  "packageName": "",
  "status": "online",
  "batteryLevel": 73,
  "isCharging": true,
  "screenStatus": "on"
}
```

**两个易错字段。** 固定版本的报告路由从 `data.deviceKey` 查找设备，单传 Bearer 会失败。该路由收到非空且冲突的 `deviceFingerprint` 会清除旧状态、应用历史并重绑。Electron 在验证请求携带真实指纹，在报告里固定填空字符串。即使验证通过也保持空串。两个请求之间仍可能发生绑定变化，服务端没有提供原子条件写入。

- 两个版本字段均使用实际客户端版本。只有标题获准且可用时，`appName` 才换成窗口标题，`packageName` 换成程序文件名。CPU、内存、完整路径、排除名单、图标及原始截图不在请求内。
- 锁屏或系统空闲至少 300 秒等情形发送 `away`，其余发送 `online`。此版本的 `screenStatus` 固定为 `on`，`isCharging` 来自接入外部电源的读数。电量或电源缺失时，协议兼容值分别为 0、false，本地仍保留缺测。

以上为旧客户端的取值。Rust 的 [power_status](../desktop/src/power_status.rs) 按 [SYSTEM_POWER_STATUS](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-system_power_status) 的充电位与[会话显示事件](https://learn.microsoft.com/en-us/windows/win32/power/power-setting-guids)上报，变暗仍属开屏。未知、无电池或未收到本轮通知时省略相应字段。空闲检测失败时不伪造在线。仅应用授权下 appName 与 packageName 都是可执行文件名，不查询标题或长度。测试连接只读 GET /api/health/ready，不带账号、设备或报告。

- 只有保护图通过全部判断时才附加 `screenshot`，文件名 `screenshot.png`，类型 `image/png`。无图时直接省略该部分。服务器支持的其他图像尺寸、图标字段 `file` 和已有图 URL 均不属于此次授权。

## 如何解释结果

每次采集前还要从本轮验证中取得正的 32 位有符号整数 `deviceId`。本次授权只在内存中记住首次验证的设备编号。重连、重试和缩小授权范围仍须一致。编号变化、缺失、类型错误或有警告时不采集，不创建报告记录。报告交给网络层时才建立 `pending` 记录。回执必须与本轮验证的设备一致。状态和图片分别判断。S 只按密钥确定写入的设备，不检查客户端预期编号。若验证后、上报前服务端恰好改变目标，客户端只能在收到异常回执后暂停，不能撤回已交付的内容。

| 已发报告的响应 | 状态记录 | 图像结果及下一步 |
| --- | --- | --- |
| 正常肯定回执，本次未附图 | `confirmed` | `none`，无需推断旧图是否仍在 |
| 肯定回执，`screenshot.uploaded=true` 且无图像错误，存储路径属于本设备，大小与所发 PNG 字节数相同 | `confirmed` | 附图时记 `stored` |
| 肯定回执，`uploaded=false` 或 `screenshot.error` 有内容 | `confirmed` | 附图时记 `failed`。文件可能已写入，随后数据库更新失败 |
| 肯定回执，缺少明确图像结果 | `confirmed` | 附图时记 `unknown`，不重传原图 |
| 声称 `takeover.occurred=true`，即使同时声称成功 | `unknown` | 已发图保持未知，停止当前绑定，保留上次可信确认时间 |
| 401、403，或带 `code=DEVICE_CREDENTIAL_INVALID` 的 404 | `rejected` | 停发并提示重新配对 |
| 429 | `rejected` | 等待限流结束，重新验证 |
| 缺设备编号、编号不符、意外跳转、HTTP 200 后读取正文超时或中断等无法核对的响应 | `unknown` | 暂停上报，不重发，不据此认定本机密钥失效 |
| 连接阶段超时或断网、5xx 或发送后被取消 | `unknown` | 已发内容可能送达。仅有效授权还在且允许重试时，才重新取基础状态 |

例如 `{"success":true,"deviceId":27,"screenshot":{"uploaded":true,"error":"Database update failed"}}` 在本轮验证设备为 27 时表示状态已确认、图片处理异常。服务端先写文件，再更新关联记录，最后写状态。这也是为何不能把 500、断开连接或停止本机任务解释成“对方没有拿到数据”。

## 退出、在线状态与留存

用户从托盘或窗口明确退出，且授权仍有效时，停止调度并取消在途报告，再尽力发送一个退出事件。仅收回托盘、暂停、到期、系统注销和更新交接不触发这个请求。服务端要求事件与运行会话 ID 均为 8–64 个字符，请求体最多 8 KiB。

```json
{
  "eventId": "00000000-0000-4000-8000-000000000002",
  "eventType": "client_exit",
  "reason": "user_requested",
  "source": "tray",
  "runtimeSessionId": "00000000-0000-4000-8000-000000000001",
  "occurredAt": "2026-01-01T00:00:00.000Z",
  "clientVersion": "2.0.0-alpha.1"
}
```

`source` 还可为 `window_close`。响应须肯定成功且原样回显本次 `eventId`。服务端可附 `deduplicated:true`。失败也完成退出，下一次启动不补发。

设备页取最近的普通状态，在线窗严格小于 5 分钟。同一运行会话的退出事件到达时间不早于最后状态时，设备页标离线。组件接口可能取到元数据，使用 15 分钟窗口，未套用同样的退出判断。相同 `appName`、间隔小于 10 分钟的报告还可能合并在同一行，并沿用旧图。**上报次数、数据库行数、网页在线和图像是否仍可见是四个不同问题。**

迁移时另留意服务端的保留名称。设备页将 `__neko_meta__` 当作开关元数据。Electron 自 `73806ed` 起对重合的真实标题或匿名占位“隐身模式”按不可分享处理，避免普通状态被当成元数据或合并到不合适的旧记录。

## 查证入口

- 桌面端的 [请求与响应判断](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host/protocol.ts)、[设备身份](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/host/platform.ts) 和 [源站校验](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/client/shared/validate.ts)。
- 服务端源码在页首的固定提交。表内端点均映射到 `app/api/<相对路径>/route.ts`。身份会话另看 `lib/desktop-auth.ts`，设备页和组件另看 `app/api/devices/route.ts` 与 `app/api/v2/widget/status/route.ts`。
- 原项目留有[合成账号与临时数据库的联调记录](https://github.com/Neko-NF/Neko-Status-Desktop/blob/4057b5276e3133fbdc9a66c758db78b2bf1c9efd/docs/rewrite/server.md)，记录了未绑定、绑定冲突、旧图保留和退出事件。这份记录只覆盖隔离环境。
