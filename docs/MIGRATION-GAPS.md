# 迁移差距与恢复

编号沿用[功能矩阵](FEATURE-PARITY.md)。[产品取舍](PRODUCT-DECISIONS.md)不代替实现。以下按影响列出需要跨模块解决的问题，完成时以实际版本、运行环境、用户路径和存储结果更新。服务只读依据为授权 server-import 1d1303e3d6e12f9e059f58ad296c8f060de29916，S 指 nekostatus/app/api 下对应 route.ts。禁止用生产账户、凭据、截图或日志验证。

## 首先处理的边界

|编号|发现与影响|下一次有判别力的验证|
|---|---|---|
|02、17|S health 仅存活，health/ready 还查数据库。旧版任意 HTTP 及写入式探测会误导。|用户发起无凭据 GET，只认 HTTP 200、成功信封、status 和 database 均 ready。原服务已回读。登录前测试不切换账号或配对。体检默认本机，旧版冲突另从进程与启动项确认。等候本地读取最多 8 秒，旧调用返回前不叠加任务。摘要仅复制固定检查项与结果。Windows 复验 404、HTML、503、Retry-After、取消、改址。探测不能代表已配对。单独核对同时上报与暂停、剪贴板被占用、锁屏检测和旧版冲突变化。|
|02、05、37|常用服务器及启动授权菜单等待 WinCred 时可暂停和退出。停止等待不保证撤销已提交写入，结果不明必须重读。|实测 Windows 跨会话替换、服务阻塞和恢复。首次和托盘重开读取配置与窗口位置已移到后台。读取异常、取消或重试不再自动启动上报。原有上报在配置失配或读取失败时暂停。冷启读取、凭据核对、确认移除及记住和关闭启动上报已把 WinCred 移至后台。关闭先停发，凭据与本机确认仍沿用原有格式，前台接收后才显示保存成功。普通退出会提示未确认的关闭，主动退出、强杀或断电不能保证撤销完成。配对保存也已将 WinCred 读写移到后台。注册表确认、账号保存与设置读写仍需实测和改进。|
|11、37|逐项停发即时停止旧范围，连续操作共用 8 秒。原启动授权格式不变，不改其他会话的新选择。|超时或核对失败保持暂停，回读或清除后再决定是否重开。超时后只尝试清除仍含已撤项的对应记录。主动退出在通知的 1.2 秒预算内等待已请求的撤销，不能保证写入。实测 WinCred 长时间无响应、休眠、关到托盘、强退再开及多会话竞争。|
|16、21|首次使用依据原窗口记录和设置状态，跳过不写默认配置。普通偏好更改在后台合并写入，退出短等，强制终止可能丢失末次选择。设置分类和快捷键页不持久化，不接管输入、导入或截图确认。settings-v1 的 layout 和 reopen 只存枚举，默认值省略。旧 Rust 遇到新字段会拒绝读取。Windows 同用户写入互斥，保留原有版本和落盘检查。|降级前保留完整备份，undo 也可能含新字段。多会话、崩溃、磁盘空间、并发外部改写与托盘恢复待实测。旧进程和外部编辑器不受本次互斥保护。|
|16 本机备份|主动保留两份独立偏好和排除名单，位置固定在当前用户设置目录。恢复沿用授权确认，保留现有规则、配对和旧版本的导入回退记录。不会为恢复而重新开启分享。|原文件丢失但有本机备份时按 V18 恢复，恢复过程中发现新文件则取消。原文件截断时可按 V13 修复。原件保存为 settings-before-repair-v1，不覆盖已有的不同副本。排除名单须重新核对，丢失的导入前记录不能重建。备份包含应用名，不能重命名成旧版设置来降级。原文件损坏、换机或换版时仍须保留完整离线副本。实测 NTFS 写入中断、旧版本、规则合并和另存后撤回。|
|16、23 清理本机偏好|默认不选择任何项。重置外观、布局和恢复页面时保留减动、对比度以及现有排除名单，关窗改为每次询问。另可清除导入前记录、关闭自动检查或关闭系统通知。|清除导入前记录后无法用本机备份恢复该记录。个人备份、登录、配对、授权、启动项和旧版文件仍需分别处理。|
|02|旧版在本地、正式地址间切换。明确记住的地址与凭据分开保存在当前 Windows 用户的 servers-v1。|[CREDENTIALW](https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentialw) 的 2560 字节上限内存 8 条，每条至多 255 字节。校验后选取，更新前核对版本、更新后回读。跨会话变化应重读，损坏须另行确认清理。编辑列表不改已登录或已配对的服务器。|
|03、04|S auth/register 成功已创建桌面会话，重名 409。auth/login 可带 256×256 PNG 头像，统一 96 KiB 上限可能误拒。lib/desktop-auth.ts 对刷新令牌和 clientInstanceId 绑定并轮换。|注册需主动确认，超时不自动重发。登录和注册成功回复单设 512 KiB 上限。已隔离实测注册、注销、另行登录换钥与重名。独立登录后可主动刷新、续期与改密。续期先移除旧记录，丢回执要重新登录。仅本机退出不请求服务器。每次系统凭据等待最长 8 秒，整轮最多 45 秒。首次纯读取挂起时允许一次独立重试。可能改变记录或服务会话的操作未结束前不并行提交。实际写入或外发一旦开始，停止等待无法撤回。待实测锁屏、重启、离线、换服与 WinCred 故障。刷新令牌只能轮换一次，注销刷新会话不能证明已有访问令牌立刻失效。|
|04|S auth/profile 更新指定字段，空串清除邮箱或头像，重名与重复邮箱分别 409。auth/me 回读同一 UID。没有原子条件写。|仅发送变动字段。提交前核对待替换字段，变更先刷新。若两端对同一字段有不同修改，逐项核对已保存与草稿内容。写入和回读都匹配才确认，失联不重发。核对后到写入前另一端仍可并发修改。上传不含原图、路径及元数据。只粘贴图像，遇剪贴板变动、超时或不支持的格式要重选。外链和不兼容图片仅提示已设置。移除后服务器公开缓存仍可能保留。|
|05、05b|S auth/device-key 按账号、指纹和 purpose 处理。device/validate 只读，403 即使有 valid 也拒绝。显式未绑定时只能确认本机配对，或放弃密钥改走登录。不会发起额外的写入来建立绑定。v2/status/report 第 129–163 行可能重绑、清空历史。|凭据复核时取消不授权。已确认的移除由宿主跟踪，收起后重开会重新核对。系统删除超时仍可能完成，不能当作已移除。需实测 Windows 多会话、换钥和强制退出。逐轮验证，报告用空指纹。禁止用先查再写模拟条件绑定。对空绑定手输密钥，需核实服务新增不覆盖接口或同等方案。|
|05 本机记录|保留 WinCred 目标 `device-v1`。旧 Rust v1 只读兼容，不自动重写。新确认记住才写 v2，含 16 字节随机值、原字段和校验值。`HKCU\Software\NekoStatusDesktopRust\PairingApproval-v1` 只存 32 字节记录与写入时间的绑定摘要。|v2 必须和确认值匹配，半写拒用。取消只清理匹配版本。旧程序不识别 v2。回退前关闭启动上报、确认移除，再回退和配对。注册表确认仍在前台。两处存储无共同事务，外部程序不受本客户端写锁约束。实测 WinCred、受限账户、断电和安装回退。|
|07、08、12|S v2/status/report 需要 multipart 的 data.deviceKey，保存前删除。相同 appName 且相隔不足 10 分钟可合并。缺图或媒体可能沿用旧值。devices 用小于 5 分钟，widget/status 用 15 分钟。|空库确认仅应用的名称，图像停发后旧图可留存。核对显示分组和真实屏幕、电池缺测。同次授权按首次验证的设备编号重验。错号回执暂停，不移除配对。服务仅凭密钥选择设备，验证后到提交前可能变化。状态成功不推断图片成功，路径与字节数一致也不代表内容已做哈希校验。校验 lifecycle 事件回显，断网和撤销后不补传，不承诺立即离线或删除旧图。独立 device/meta 不得绕过停发。|
|09–11|16×10 保护图仍可看出背景布局。只开图也须本地读前台程序名。可点选窗口、本机程序或预设。输入完整文件名可在本地比较现有名单和本次修改，不能预知前台窗口和主屏遮挡。快捷添加不扫描安装记录，微信的 WeChat.exe 和 Weixin.exe 单独选择，不自动扩充旧名单。Windows Shell 自己管理文件浏览和图标加载。应用不读取所选文件或解开快捷方式。可拖准星到目标，只查松开时的窗口。待实测混合 DPI、负坐标和遮挡。有名单且本轮允许截图时另核对主屏相交进程。透明、遮挡、瞬态和跨屏有误判风险。定时只用保护图，清晰图须手动预览最终 PNG 并再次确认，旧授权和截图不导入。S 保留上次图片，取消不能撤回在途请求。|GPUI 合成小窗复验了查看中途滚走不能解锁。每次检查只看到当时的遮挡，无法证明帧已真正呈现或捕获检查间隙的变化。Windows 上核对主屏、预览键盘焦点、缩放裁切、虚拟桌面切换、快捷键冲突、失焦、最终像素、单次确认、遮挡与整张跳过。验证定时和自动仅发送保护图，独立间隔生效，失败不回落原图。|
|13–15、37|上报与截图前设置核对支持异步取消。启动授权和手动截图只接受当前窗口与最新文件的结果。已加入 WTS 注册重试、托盘退出先停及终止错误引导，新增托盘与显示监听重试，开机启动项后台核对与回读。需核实登录和托盘失效退路，尤其是同副本的短名与大小写、同名不同副本、系统禁用和目录移动前取消登记。旧版延迟自动上报涉及持久权限。|登录项操作等 8 秒后可重新检查。已进入的系统调用可能稍后完成，不并发重试，仍须核实外部程序同时改写 Run 的情况。托盘先撤权再退出，监测可恢复，失败引向配对或重开。测单次截图短于采样周期时托盘提示是否及时更新，以及 Explorer、休眠、弱网、429、改密、到期、无托盘与登录项冲突。逐项记住上报默认关闭。确认仅在目标、账号或设备身份、规则和授权一致时才可显示倒计时。倒计时中不联网、无敏感采集。不可见、取消、过期或撤销均不启动。|
|16、19–21|已可预览不同来源，普通偏好还未完全承接，损坏时回滚副本也可能不可读。|导入时可按六类偏好取舍，原文件变化须重新选择。还原使用导入前完整快照，会覆盖之后的普通偏好改动，预览可取消。验证下面的字段与反例，优先复核关闭方式、系统推送通知、勿扰与更新偏好，系统对比度主题优先于本机配色，关闭后恢复本机高对比度或主题。读屏反馈沿用系统辅助功能，无需迁移开关。实测 Windows 字形、讲述人、动态切换、浅色和深色高对比度及混合 DPI。|
|11、16、37|调整间隔和排除名单、导入与还原之前，后台复核启动授权，限定原窗口、原授权、会话与截止时间。未确认关闭就不写设置。预览或授权已失效时不应再发起清除。|超时、失焦、取消后检查当前授权，已在进行的系统删除可能完成。保存转到后台，替换前再次确认窗口和授权有效，替换后只能停止等待，重开时读取落盘结果。实测两会话交替登记、拒删、临时文件落盘慢、替换后回读失败。旧版只读，不能自动恢复旧授权或解除通知静音。|
|18|本机只看 Windows 标明已连接的硬件以太网、无线局域网和移动宽带。未实测驱动误标、桥接和虚拟化直通。旧版无独立网速偏好。|对齐任务管理器单位和时间窗，分开验证零流量、缺样本、睡眠、换卡、禁用再启用、驱动无响应和后台开销。|
|22、23|已接前台可选自动检查、手动检查、下载、版本与离线声明查找。可从最近 10 条发布记录中查找本版或较早的稳定版，仅展示匹配项，旧版可能缺少安全修复。下载会暴露所选的发布资产。当前程序可单独查询本机签名状态，不代表同目录其他文件可信，也不证明所选升级包的身份。打开下载位置前按本次发布记录重新核对，无法核对则不定位。只在点击项目主页和发行说明时把固定地址交给系统浏览器。[内部 MSI](../tools/installer/README.md) 仅验证开发包。卸载保留个人记录，换版本不沿用启动上报授权。更新中心可先处理配对、账号、启动和偏好，再自行进入 Windows 已安装的应用。仍需确认 SeaHash 归属、正式工具链、品牌与运行库的分发条件。缺发布者验证、正式安装、可信升级和回退。当前仅接受稳定版 ZIP 与 SHA256SUMS.txt 两项。增减发行附件须同步调整。|按 [AUTOMATION](AUTOMATION.md) 和 [MISSION](MISSION.md) 检查同一候选、NTFS 下载标记、磁盘不足、断网、休眠、坏包拒绝、断电后回退和干净卸载。|

## 活动与扩展

- 24–26 的 S lib/activity.ts 在生产默认禁用，health/ready 的 features.activity 只表能力。follows、users/search、me/privacy、me/apps、blocks 使用账号身份，关注不授予可见权限。已用两个合成账号确认未登记的查看方可浏览。服务端改变权限后重新获取，界面不沿用旧的在线结果。已接用户查找、关注和取消、对方公开应用与规则管理。已接关注者、拉黑、解除和名单刷新。关系变化与撤销待验，解除不会自动恢复。接收端不读取前台。rules 面向可见的 Windows 应用，限每人 20、总 200。agent/enroll 使用独立安装身份，可能同时签发发布和快照权限。浏览不调用该接口。按用户选择，须事先明确告知额外权限并由用户单独确认。客户端只接收提醒，不能用登记结果发布。当前使用开发通道和轮询，不自动跨启动恢复，不迁移 agent 身份。本机停收和服务器撤销分开，异常退出时可能保留服务端登记。验收 reset、过期、去重、静音、注销及断网重连。发布另需公开清单与授权。
- 27 的 activity/snapshots 另需代理权限、shareSnapshots、公开项和同意，限制 512 KiB、保留 24 小时。28 的 v1/stream 使用独立密钥。29 的附加来源须验证同一制品与凭据隔离。30 阅读和管理权限分开。31 的 history/[deviceId] 用网页会话。32 的 v2/diagnostics 有策略版本、类别和体积上限。33–34 与 35–36 的数据不从主报告、旧缓存或调试开关推断。具体取舍见同号决定。

## 配置迁移与故障恢复基线

对照 [main 8334925](https://github.com/Neko-NF/Neko-Status-Desktop/tree/83349259253ccdaaab290e7cbca887b918c30f71)、[rewrite-v2 493bd0a](https://github.com/Neko-NF/Neko-Status-Desktop/tree/493bd0a7699765d7c236e1fdf958360b15d21af4/client) 和 Rust 32e2245 及本轮变更。以下是源码审计，尚无同一构建的 Windows 用户路径验收。分组列出 v1 `src/main/config-store.helpers.js:17–122` 全部 95 个默认键及动态键，v2 `client/shared/model.ts`、`client/host/store.ts:14–19,46–75,181–215` 的持久字段。v2 未列出的对应项没有同名持久偏好。历史抽查 `v1.0.0` 已有两套地址、定时主题、双颜色、字体缩放及登录偏好，默认种子色是 `#06b6d4`。到 `v1.2.0` 有进程名单与推流、`v1.3.2` 有多更新源、`v1.4.1` 有活动身份及待同步隐私决定。到 `v1.5.0-beta.3` 增加刷新会话、诊断同意和 quiet 皮肤。以文件中实际存在的值为准，缺字段不拿新默认值替代本机偏好。

### 只读来源与目标

- v1 普通版 `%APPDATA%\neko-status-desktop\neko-config.json`，兼顾 `NekoStatus`、`Neko Status`、`neko_status` 同名文件，先主后 `.bak`。开发版 `NekoStatus Dev`、绝对路径 `NEKO_USER_DATA_DIR` 和历史开发目录不混入。依据 `src/main/main.js:14–25`、`user-data-path.js:4–6,39–70`、`config-store.js:28–49`、`resilient-json-store.js`。
- v2 安装与便携同用 `%APPDATA%\Neko Next Electron\profile.v1.json` 和 `.bak`。开发版 `Neko Next Electron Dev`、隔离根 `NEKO_NEXT_HOME` 和 `legacy` 不作为普通导入源。Windows 检测到旧隔离变量时，普通启动终止，避免误开模拟或连接本机常驻。见 `client/host/main.ts:20–35,396–397`、`store.ts:445–452`。v2 备份可能无地址、无凭据。勿把其它同名 profile 或浏览器缓存当设置。
- Rust `desktop/src/migration/sources.rs` 在 Windows 普通模式响应预览。按 v2、四个 v1 目录，每个主文件在备份前，列举最多十份可打开文件的来源和修改时间。仅列举时不读正文。参照 [VS Code 配置预览](https://code.visualstudio.com/docs/configure/profiles)，先选一份，再核对与当前设置的差异。只解析所选文件，不拼接多份或自动改选。旧文件只读。v2 限 128 KiB，v1 限 4 MiB，验证 UTF-8、重复键、深度、普通文件和路径，拒绝硬链接及重解析点。
- 为防旧版恢复主文件后继续导入更旧的备份，预览和提交还核对排在前面各路径的缺失、错误或元数据状态，复算可读且未超限文件的字节摘要。预览不占用文件，确认时用 [FILE_SHARE_READ](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew) 持有所选来源，直到本机替换完成。没有跨目录事务。核实本机磁盘较慢或十份配置接近上限时同步提交的耗时。
- Rust `desktop/src/preferences.rs`、`preferences/profile.rs` 写 `%LOCALAPPDATA%\NekoStatusDesktopRust\settings-v1`，格式为 `version=1`、`active`、`undo`，两组值均含 `appearance`（模式、深色时段、主题色、备用色、高对比与减动）、`interval`、`rules`，可选 `screenshot`（timed、seconds，仅频率）、`close`、`font`（已选家族）与 `scale`（百分比）。默认字体和 100% 不写扩展键。仅无新文件时读旧 Rust `appearance-v1`。暂存、同步、回读、复查、同目录替换和目标回读完成才更新内存。导入前值与当前值同文件，能撤回一次导入，无法靠它修复整份损坏文件。WinCred 用户级 `Neko-NF/NekoStatusDesktopRust/device-v1` 另存经确认的服务源和设备密钥，兼容规则见下。本次上报授权只在内存。本人另行确认的「启动后上报」使用独立 WinCred `startup-v1` 与当前用户注册表 `StartupApproval-v1`，两者都与本机副本、配对和设置匹配才可进入前台倒计时。导入和回退会先使这项选择失效，均不恢复旧授权。用户勾选「记住登录」时，独立的 `account-v1` 保存版本、服务源、UID、登录实例、续期到期时间和刷新令牌及校验值，密码和访问令牌不落盘。不从旧配置恢复，导入和回退不改这两项。

| main 键与默认或含义 | rewrite-v2 对应项 | Rust 行为与剩余工作 |
| --- | --- | --- |
| `themeMode` 默认 light，`darkModeStart` 18:00、`darkModeEnd` 07:00 | `prefs.theme` 默认 system | 明暗、system 可导入。v1 auto 以本地时间定时深色，可跨午夜。时段未填按旧版默认，格式异常时提示并保留本机值。已保存时段可手动切换后恢复。 |
| `seedColor` 默认 #0ea5e9、`customSeedColor` 默认空，历史启动页还读 `themeColor` | 无 | 当前色优先 seedColor，缺失时兼顾 themeColor，独立保留备用自定义色。预览原始 RGB，显示时修正对比度。无效项不覆盖本机值。 |
| `uiScale` 100、`uiFont` 空 | `prefs.reduced` 默认 false | 只接受旧控件的 75/90/100/110/125/150/175/200%。字体为空恢复系统默认，其他值须匹配本机家族，可识别常见中文别名。不支持的值提示并保留当前选择，缺项不覆盖。确认前复核来源。若之后字体卸载，回落到默认并保留原选择。v2 reduced 映射 still。 |
| `reportInterval` 10 秒、`reportIntervalMode` auto/custom | `prefs.interval` 默认 10，允许 5/10/15/30/60/120/300 | v1 整数 5–3600 秒，v2 按其七档校验。预设和输入共用秒值，授权及调度使用所存间隔。达到 300 秒警告离线窗口。两代未发现可迁移的本机采样键，Rust 仍每 5 秒采样。 |
| `privacyRules` 空数组 | `excluded` 空数组 | 合并首个拼写、同名去重，最多 64 个合法 exe，每项最多 128 个 UTF-16 单元。不能安全匹配的规则或溢出应拒绝整批并给出原因。v1 的标准程序名、简单无后缀标识和无歧义的盘符绝对路径可只按文件名导入，不访问该位置。旧版含参数、歧义多段 .exe、相对路径、网络位置或隐藏字符的名单需先核对。v2 沿用原校验。旧版只保存首个符合词边界的 .exe 名称。匹配实际程序时也核对该别名，可能多拦同名前缀的程序，不自动扩展可分享范围。撤回时保留手工规则。 |
| `enableIncognito` false、`incognitoScope` screenshot/title/both、`blurAllScreenshots` false | 授权范围仅内存 | 不继承授权。v1 读配置时清除隐身开关，截图模糊失败可能保留原图。Rust 前台命中排除名单时跳过附加读取，默认不采集，需解释背景窗口仍可能出现在色块中。 |
| `enableScreenshot` false、`screenshotMode` auto/interval/manual、`syncScreenshotInterval` true、`screenshotInterval` 60 秒 | 按次授权 screen | 不继承抓图开关，不将原图权限转为保护图权限。按 v1 模式或同步标记读自动和定时。两者冲突、手动、非整数或不在 10–4294967295 秒时保留本机值。确认前列出频率，保留关闭定时前的间隔。没有模式与同步标记时不推断。 |
| `serverMode` production/local、`serverUrlProd`、`serverUrlLocal`、`serverConfigured` false | `endpoint` | 不从旧文件恢复信任或联网，不将“已配置”当验证通过。来源由用户重填、校验、核对。可手动记住常用地址。登录和配对各自确认来源，旧文件不会自动填入。 |
| `deviceKey`、`deviceId`、`authToken`、`authRefreshToken`、`authAccessTokenExpiresAt`、`authRefreshTokenExpiresAt`、`authSessionState`、`authClientInstanceId`、`authUser`、`localTestAccounts`、`_secure.version/values` | `protectedKey` | 不解密、不复制、不预览、不记录。v1 旧版或加密不可用时可能有明文，测试账户也可能有密码。新会话重新配对，选择记住时绑定准确服务源。 |
| `enable2FA` false、`authPromptDismissed` false | `migration` 为 null/imported/dismissed、`version` 为 1 | 独立语义。v1 2FA 开关仅见配置和 UI，不能当认证凭据或安全证据。旧引导和迁移状态不决定 Rust 是否导入，v2 版本须显式校验。 |
| `enableAutoStart` false、`minimizeOnAutoStart` false、`startupDelayMs` 5000、`enableAutoServiceStart` false | 登录项读 Windows Run，不在 JSON | 不复制启动项或自动上报。Rust 登录启动需本人设置、识别其它安装、可撤销。可选登录后显示主窗口或最小化到托盘，保留原有托盘命令。降级至不支持 --foreground 的版本前须在新版关闭登记。本人单独启用 37 后显示窗口，前台 15 秒可取消。旧延时不带入，绝不隐藏倒计时。 |
| 37 启动后上报 | 没有可继承的许可 | 仅在本用户本机主动选择。15、30、60 分钟。Windows 凭据中的启动选择及 HKCU 中的独立确认值均须与设备配对、程序副本和设置一致。账号会话不能授权设备。删除、导入、还原和缩小范围先撤销，失败要重新核对。 |
| `closeAction` ask/minimize/exit、`restoreLastState` false、动态 `lastPage`、`authListCollapsed` false、`dashboardLayout` null | 释放窗口，位置由进程保存 | 默认托盘。已支持 ask/minimize/exit 三选项、预览、导入和回退。仅布尔 true 恢复，page-device-status 对应网络与系统信息，mainDashboardArea 对应概览，其他回到概览。false 关闭，单独 lastPage 不开启。旧卡片坐标和折叠标志不适配。 |
| `enableNotification` true、`doNotDisturb` false | 无同名持久偏好 | v1 仅接布尔值。导入或还原会开启系统通知或解除已启用通知的勿扰时，须在预览单独选择。缺项保留现值，错误类型提示跳过。不改系统专注设置。关闭推送和开启勿扰立即静音，收起后仍优先保存。需要恢复系统提示时只接受原窗口的保存回执。确认变更通知选择前暂停投递，保存冲突或导入、还原变更失败时本次运行保持静音，重新打开窗口不会恢复旧开关。实测 Windows 策略、点击、去重、跨会话、Explorer 重启和失败退路。 |
| `enableAutoRestart` true、`maxRestarts` 3、`restartIntervalSec` 30、`watchdogTimeoutSec` 60 | 有界请求和重试 | 不移植会恢复发送的旧看门狗。用可撤销授权下的退避和限流替代。异常退出后授权清零。 |
| `autoCheckUpdate` true、`autoDownload` true、`updateChannel` stable/beta/nightly | `prefs.channel` 默认 stable | Rust 仅检查稳定版。settings-v1 的 auto_updates 默认关闭，启用后才写入。导入、还原及本机备份都保留本机原选择，旧值不授权联网。last-update-check 的修改时间限制自动尝试间隔。下载仍需手动选择，降级到不识别该字段的版本前应关闭。 |
| `githubOwner`、`githubRepo`、`githubToken`、`updateSourceType` github、`updateSourceMode` selected/smart、`activeUpdateSourceId` github-default、`updateSources[]`、`personalUpdateBaseUrl`、`personalUpdateRepo`、`personalUpdateOwner`、`personalUpdateRepoName`、`personalUpdateToken` | 固定产品目录 | 不信任旧仓、URL 或令牌。数组成员也可能含 token。按 Rust 产品身份验证新来源，不能将 Electron 包作为更新。 |
| `skippedVersion`、`lastUpdateCheck` 0、`changelogCache`、`pendingInstall`、`readAnnouncementIds` | 更新状态在内存 | 不复制旧包路径、缓存、旧产品版本跳过记录或与账号相关的已读状态，不执行待安装文件。 |
| `enableExperimentalActivityEntry`、`enableActivityFeature`、`enableActivityPublishing`、`enableActivitySnapshots`、`enableActivityBackground` 均 false、`enableActivityAutoStart` true | 无 | 关注、提醒和发布需分别评估，先保持关闭，不能由旧代理后台授权推出新授权。 |
| `activityInstallationId`、`activityDeviceBindings`、`activityBoundUserId`、`activityDeviceId`、`activityDeviceName`、`activityOnboardingSeen`、`activitySnapshotPrivacyPending` | 无 | 绑定按来源、用户、运行通道和安装身份隔离，待同步的快照隐私按来源和用户隔离。旧撤回可能尚未到服务端，提示在旧客户端核对，不能宣称已撤回或重放队列。 |
| `enableExperimentalStreamEntry` false、`streamConfig` 中的 `srsHost`、`srsRtmpPort`、`srsApp`、`srsApiPort`、`streamKey`、`obsWsHost`、`obsWsPort`、`obsWsPasswordEncrypted` | 无 | 不读取或携带推流目标、密钥、OBS 凭据。独立扩展如需接入须重新授权。 |
| `diagnosticsImprovementEnabled` false、`diagnosticsConsentPolicyVersion` 0 | 无 | 旧同意与旧队列不迁移。诊断默认本地、脱敏，上传需针对新内容单独同意。 |
| `enableExperimentalFeatures`、`enableExperimentalUiLabEntry`、`enableExperimentalCurveLoaders`、`loadingCurveStyle` auto、`uiAppearanceProfile` classic/quiet、`glassEffect` true | 无 | 不迁移实验布局、装饰及旧技术栈开关，保留独立评估后的业务偏好与新主题系统。 |
| `debugEnabled`、`developerUiInspectEnabled`、`developerUiInspectIncludeHidden`、`developerUiuxTuning`（radiusCard、radiusButton、glassOpacity、fontScale、textOpacity）、`developerScreenshotTuning`（uploadFormat、captureWidth、captureHeight、targetKb、maxKb、uploadLimitKb、jpegQuality、minQuality、resizeFloor） | 无 | 不继承调试显示、界面试验和原图编码调参。fontScale 属于实验面板，勿与 uiScale 混用。 |

**运行时证据**。main 的 `src/renderer/js/core/theme.js:22–70,132–143,192–208`、`core/app-init-runtime.js:226–300`、`pages/settings.page.js:361–438`、`pages/screenshot.page.js:253–264`，`src/main/status-service.js:164–183,299–319,356–393,433–452`、`main.js:483–500,1203–1242`、`app-shell.js:336–367`、`update-source.js:normalizeSource`、`activity-agent-controller.js:233–331,344–405,703–720`、`src/shared/screenshot-tuning.js:3–13`。v2 的 `client/shared/validate.ts`、`host/startup.ts`、`host/store.ts:364–438,530–565,589–634`。Rust 的 `desktop/src/migration/parse.rs`、`import_view.rs`、`preferences/profile.rs`、`privacy.rs`、`privacy/native.rs`、`sharing.rs`、`vault.rs`。

**独立代理存储边界**。main `native/presence-agent/src/config.rs:35–145` 在 `%LOCALAPPDATA%\NekoStatus\presence-agent\profile.v1.json`，另有 NekoStatus Dev。全部为代理私有字段，禁止当成 Electron v2 配置。包括 protocolVersion、serverUrl、deviceId、deviceName、userId、mainExecutable、featureEnabled、publishEnabled、backgroundEnabled、autoStartEnabled、notificationsEnabled、snapshotEnabled、snapshotMaxBytes、snapshotMaxWidth、snapshotMaxHeight、snapshotCacheDir、snapshotPrivacyBlockAll、snapshotBlockedProcesses、encryptedAgentToken、eventCursor、recentEventIds。

### 失败与回退验收

1. 区分从未设置与文件损坏。后者界面禁止配对、规则试算和开始上报，不能把未知名单写成空。托盘重开时复查授权版本并在不一致时暂停。本进程已读或写过设置时，首次授权前重开也不能将文件消失当作新安装。若任一本机备份还在，跨进程遗失主文件也会触发保护。主文件和两份备份同时消失或从未备份且整份主文件丢失，仍缺跨进程恢复依据。检查长间隔下外部更改、失去权限和文件消失。
2. 主文件存在、缺失、损坏三种情况下均可主动选备份，须提醒名单可能不全。重复键、错误根类型、尾随第二份文档、无效名单或不可安全读取时拒绝该来源，其他配置需重新选择。检查刷新列表、备份选中后主文件出现、同长度同时间戳修改、同字节文件替换，以及选择后取消不触发写入。
3. 用合成 v1 的两个不同颜色、跨日时段、45 秒和敏感字段，以及 v2 reduced 验预览、取消、失焦、休眠、来源变化、还原前差异、手改保留和重启。旧件逐字节不变，凭据和授权不迁移。
4. 模拟目录不可写、写满、替换冲突、回读失败、超长或超过 64 项名单。拒绝错误结果，保留可核对的原件。整份目标损坏须使用可靠外部副本。退回旧开发版前按[回退步骤](../desktop/README.md#迁移与回退)去掉无法识别的扩展并再次核对规则。Windows 普通模式和真实升级仍须独立验收。

## 开关同步与在线状态

旧版会在启动、上报开关切换和截图切换时同步设备开关。S 的 `app/api/device/meta/route.ts` 将其写入普通状态表并刷新时间。`app/api/devices/route.ts:44,66–74,191–202` 单独取开关。小组件 `app/api/v2/widget/status/route.ts:169–172,207–212,318–326` 却直接选最近记录。隔离联验见 [M3](FEATURE-PARITY.md#证据索引)。用户已关闭上报时，即使只发一次关闭，也会暴露新的活动时间。

兼容复测用空库和单个合成设备，先确认从未上报且小组件离线。只改开关，检查设备页、组件和历史。在普通状态后再次切换，确认在线截止时间、应用、统计和退出判断均未变化。服务需要能区分已过期或失联的开关值。即使读端修复，停发也不能触发新的联网请求。未经授权不改服务端。
