# 功能与交付证据

按同一编号分别维护[产品取舍与原因](PRODUCT-DECISIONS.md)和[差距、服务约束及配置兼容](MIGRATION-GAPS.md)。新任务先对照真实远端和在途 PR。这里评估 Windows 普通模式。完成条件也是下一步操作。每次落地更新受影响行和实证，不按行数算完成率。

- M 指 [main/src/main](https://github.com/Neko-NF/Neko-Status-Desktop/tree/83349259253ccdaaab290e7cbca887b918c30f71/src/main)，P 指同版 src/renderer/js/pages 下对应的 .page.js，A 指 native/presence-agent/src，V 指 [rewrite-v2/client](https://github.com/Neko-NF/Neko-Status-Desktop/tree/493bd0a7699765d7c236e1fdf958360b15d21af4/client) 的 host/*.ts 或所列子目录。主导航、设置、弹层查 src/renderer/index.html 第 58–70、1039–1240、2020–2400、2534–2998 行。实际发行物及历史查决定页。
- S 指授权 server-import 1d1303e 的 nekostatus/app/api 对应 route.ts，R 指 [desktop/src](../desktop/src) 下的 Rust 模块。初核基线为 32e2245，以下包含本轮已落地变化。原版源码或仅有计划不证明该能力有效。
- MISSING 缺少，SCAFFOLD 只有骨架，DEMO_ONLY 仅演示，PARTIAL 部分路径可用，IMPLEMENTED 路径已实现待验，VERIFIED 实际用户路径验收通过，IMPROVED 已验收且有同条件改进证据。只有 Windows 同候选真实路径才可提升至后两种。多步骤以未闭合部分为准。
- 14 只记录开机自启动的默认路径。另行开启 37 后，登录启动也要显示窗口和可取消倒计时，不能在托盘静默恢复上报。

|编号|用户任务|旧版行为与定位|实现状态|当前实现、差距和证据|完成条件与下一步|
|---|---|---|---|---|---|
|01|P0 看本机 CPU、内存、供电、趋势|M system-utils.js:746、main.js:1287，V platform.ts、shared/model.ts，v2 5 秒 60 点，缺测留空|IMPLEMENTED|src/monitor.rs、src/win/sensors.rs、R resident、chart，Windows 真硬件未验 · A|离线、睡眠、首样本、未知/无电池不能假装 0 或 100%|
|02|P0 选择服务器和测试连接|P auth:858、config，M api-service.js:258 任何 HTTP 包括错误都称在线，回退 POST report|IMPLEMENTED|R connection/probe、connection/servers、vault/servers、account_view。登录前测所填地址、配对后独立复测。按目标共享冷却，常用地址读取可停止等待 · F、H、O、R|Windows 实机验证两会话存取和改址后清空草稿。地址、就绪、认证和配对独立，探测不写报告，复测不打断上报|
|03|P0 登录、注册、退出、账号恢复|P auth:207,247,292，M ipc/auth.ipc.js:204–353，登录、注册、refresh、离线缓存，亦会回退本地测试账号|PARTIAL|R account、account_view、protocol/account、vault/account。登录前测试、注册、独立登录、记住登录、资料、续期和两种退出。换钥另行授权 · B、H、K、R|同一 Windows 候选实测断网、锁屏、重启恢复、换服、同用户并发与撤销。原凭据不导入|
|04|P1 编辑头像资料与修改密码|P auth:562–849 和 M ipc/auth.ipc.js:308，含头像裁剪、验证旧口令|IMPLEMENTED|R account_view、avatar、protocol/account/edit。编辑用户名与邮箱、头像裁剪与移除，改密验证旧密码并轮换会话。待 Windows 实机 · K、N|核对选图、拖放和主动粘贴、失焦和锁屏、跨账号、跨端并发、输入法、读屏与回执中断，确认清除后刷新和重新登录结果|
|05|P0 设备密钥、换钥、绑定冲突|P auth:300、config，M api-service.js:495，V protocol:112，M 与 V 通过指纹检查，v1 不同入口的指纹不一致|PARTIAL|R protocol、device、vault、conflict 验证与配对。手输未绑定密钥不会远端绑定，见 05b · B|不自动接管。校验相符/明确未绑定，记住设备需另选，换机风险先告知，换服不复用|
|05b|P0 手输空绑定密钥的首次远端绑定|S device/validate 与 v2/status/report:129–163，携带非空指纹可能触发重绑|MISSING|手输只完成本机配对。账号换钥走 auth/device-key|与另一设备竞争时不能覆盖历史或新绑定，成功后独立回读|
|06|P2 扫码配对|M ipc/api.ipc.js:7 有 handshake，renderer 仅桥和 API 包装器，未见可操作扫码页|MISSING|不能按旧 IPC 宣称交付|先验证令牌来源、同源和服务支持。保留账号/密钥双路径|
|07|P0 设备上报、授权、限时与回执|M status-service.js:245–536、api-service.js:120。V engine:273,515，V protocol:149。空闲 5 分钟 away，电源，版本，会话，报告与图像分离|PARTIAL|R sharing、power_status、protocol/transport，区分状态、图片和迟到回执。充电、屏幕按会话读取，未知省略。隔离服务通过，硬件待验 · F|配对不授权，逐轮验绑定，时间双检。验证无电池、接电未充、暗屏和恢复，取消后迟到不计成功|
|08|P0 应用在线与标题|M status-service.js:278–329,430–450。V privacy、protocol:149 的进程与标题捆绑|IMPLEMENTED|R privacy/attachment、native、protocol/transport。仅应用不读标题及长度，可从标题模式单独停发标题，数据库已验 · F|允许分别选择应用名和窗口标题。仅授权应用时不得先读标题，应用与标题都受排除规则保护，确认服务端显示和分组|
|09|P0 用户主动图像分享|P screenshot:604–754，M status-service.js:310–426、system-utils.js:573，V privacy。旧版可清晰主屏、定时压缩、全局/命中模糊，模糊异常会回落原图|IMPLEMENTED|R privacy/native、mosaic、sharing/timing、picture。自动或定时仅 16×10 保护图，清晰图仅手动，回执分开。真实显示器、撤销与重连待验 · C、I、L、M1|默认关闭。手动清晰图先看成图、核对目标后单次确认。自动和定时只发隐私保护图。排除命中、锁屏、跨桌面或保护失败时跳过|
|10|P0 立即截图、手动模式|P screenshot:622–754、M ipc/system.ipc.js:25，立即截图只本地预览，模糊用 CSS。主进程定时仅读 enableScreenshot/syncScreenshotInterval/screenshotInterval|IMPLEMENTED|R privacy/manual、picture、sharing/single、protocol/bound。倒计时或临时快捷键，本机连续显示完整预览后另行确认一次。预览裁切、置顶遮挡、移出屏幕或检查中断会重新计时。发送前再检查确认按钮。S 已配对且绑定相符才能发送。Windows 主屏取图、恢复及多桌面待验 · M1|单次预览与单次发送分别确认。手动模式绝不能后台定时上传。不可沿用七天本地保留/已模糊等未核实文案|
|11|P0 隐私规则、排除与撤销|P screenshot，M app-shell.js:515–623、system-utils.js:693。V privacy、engine:551。点窗口、选 EXE、快捷预设、手填、全局保护|PARTIAL|R connection/rules、privacy/native/picker 和 sharing。手填、多选窗口所属程序、名单撤销、单独停发标题/应用/截图。缺文件选择、直接点选窗口和旧路径兼容 · C、F、I|本地先检查进程，命中直接省略，按需点选不扫标题。试算与执行同规则，主窗/托盘停发，部分撤回保留原期限|
|12b|P0 让设备页反映真实开关|M ipc/api.ipc.js:70，app-init-runtime.js:590、app-event-runtime.js:116、screenshot.page.js:609。S device/meta:18–80|MISSING|本机仅显示实际授权范围与回执。独立同步未接，服务写入会使已停发设备显示在线 · M3|无普通状态时同步关闭仍离线，开关不计入应用历史。再测更新、过期与清除。不得自动补发或继承旧授权|
|12|P0 元数据与退出|M ipc/api.ipc.js:70、main.js:1263、lifecycle-service.js:25、V engine:719。v1 启动可同步上报/截图开关，退出队列按当前密钥补发。V 只在活跃授权内尽力退出|PARTIAL|R sharing::exit、protocol::exit，独立 meta 未覆盖 · B|开关元数据另验实际服务存储和副作用，禁止启动附送。退出在有效时限内按原会话发送，断网不跨授权重放|
|13|P0 托盘、切回与退出|M app-shell.js:337–460，v1 关闭可询问、隐藏、退出，托盘支持启停上报和代理单独暂停/退出。V main:244 仅开启窗口、暂停、退出|IMPLEMENTED|单次清晰截图开始与结束主动刷新托盘。R resident、session、background。单实例、关窗三选项、托盘退出先停。丢失图标回前台并重试，Explorer 和睡眠待实测 · A、F、G|单实例、关窗释放、菜单即停、图标消失有退路，重开恢复读数，退出撤销本次授权。禁止无确认重新分享|
|14|P0 Windows 登录启动|M ipc/service.ipc.js、main.js:1215，自启持 key 即启动上报，30 秒兜底覆盖停发意图。V startup.ts 精确核对 HKCU Run 路径和 --background|IMPLEMENTED|R startup、background、session 精确登记、回读、系统禁用提示、开机仅托盘。注销重登、移动目录、系统策略与卸载待验 · G|独立开关、只改自己精确匹配的项，回读检查占用/失败，勿写 StartupApproved，登录最多静默本机采样，无托盘显示窗口|
|15|P0 弱网、限流、睡眠和故障恢复|M status-service.js:207–245,509、report-recovery-policy。V main:440、engine:273，恢复重试、不补发敏感数据|PARTIAL|R sharing、desktop_guard、resident。限流、锁屏、恢复、WTS 失败重试和终止错误引导，真实休眠未验 · F|瞬断与内部故障分开，429 不可早试，断点重采，锁屏、退出、时钟回拨均不得重放。watchdog 并回调度|
|16|P0 配置只读导入、回退|M user-data-path.js、config-store.helpers.js、resilient-json-store.js，V store:399,451。v1 可自动覆盖/修复旧文件，v2 导入支持有限|PARTIAL|R migration、import_view、preferences/profile。可选 v2 和四个 v1 目录的主文件或备份，含主题、定时、自定义色、v1 字体与缩放、v2 减动、关闭方式、页面恢复、上报与截图间隔、名单。余项和 Windows 待验 · D、J、L、Q、S1|仅按需读取，逐字段前后值、忽略原因、预览期间源变更拒绝、确认原子写入、保留手改和可还原，不继承任何敏感授权|
|17|P1 状态服务体检|M ipc/service.ipc.js:67，权限、进程、存储、延迟、重启策略。部分权限直接常量 granted，屏幕探测会取图|IMPLEMENTED|R health、connection/probe、conflict。本机提醒 → 一键体检，检测采样、设置、启动项、托盘、锁屏检测、旧版冲突，区分已授权和实际状态。主动测试、复制摘要和去处理 · R|Windows 实测托盘和会话恢复、旧版开机项、复制与剪贴板占用。区分未检查、关闭、不可用、失败和正常。体检无截图、试写或主动外联|
|18|P1 网络和系统信息|P device-status，M system-utils.js:746，首个非空网卡速度、服务延迟、系统版本、CPU、内存、uptime、权限|IMPLEMENTED|R overview、system_view、network_info，本机按需统计收发、CPU 型号与系统数据，权限只看当前进程是否提升。服务延迟见 02，关键功能诊断见 17。Windows 多网卡待验 · P|启停、拔插、换卡、回绕、待机和慢驱动不显示旧速率。核对同一网卡同一时间窗，虚拟网卡无流量不误报断网。外部请求由用户触发|
|19|P1 Windows 通知、勿扰|P device-status:391，M main.js:483,1204，内存>85%、CPU>90% 分别冷却三分钟，服务启停与密钥异常，勿扰和系统联动|PARTIAL|R main/Notices 只有应用内反馈，尚无 Windows 通知|宿主负责冷却和去重。用户可关闭、勿扰不改系统设置，点击回到相关页面。锁屏隐藏敏感信息|
|20|P1 明暗、强调色、字体、缩放、动效、无障碍|P settings，renderer/js/core/theme.js、app-init-runtime，V web/panels、shared/model|PARTIAL|R preferences、settings、palette、motion、system_accent。明暗定时和自选色、已安装字体搜索与样张、八档缩放、键盘与窄窗自适应。缺读屏、系统强制色和混合 DPI 实测 · D、Q|本地预览和重启恢复，系统减动、高对比、键盘、读屏、混合 DPI、跨日定时均需核对。不同于淘汰旧皮肤|
|21|P1 快捷操作、布局与初次使用|P dashboard:383–620 可分区拖放换面，auth:858。V web/panels:228。初次可跳过登录|PARTIAL|R main、placement、overview、settings/navigation。三种布局可记住，默认不恢复页面，开启也只恢复概览或网络与系统信息。初次引导尚待完善，窗口与托盘恢复待实测 · A、S1|保留可跳过引导、快捷键、关窗重开和布局选择。仅恢复非敏感页面，跨 DPI 焦点可达|
|22|P1 通用更新、升级、完整性与回退|P update:1178–1248,1559–1624，M ipc/update.ipc.js:258–311、startup-update-gate。v1 完整性入口主要测环境，下载后用自身算出的 SHA 复读，回滚取第二个稳定版。V update:61、web/panels:191 实际 Electron 仅查询和手动核对|MISSING|开发 ZIP/CI 无法证明内置升级|版本来源、目标包、独立可信摘要和签名、取消与坏包拒绝，保留上一可用版本且配置兼容，更新后默认不分享。拒绝旧版任意本地 EXE/ZIP/7z 直装或强迫静默执行|
|23|P1 双包、卸载、关于和许可|实发 Setup+ZIP，M update-installer、windows-app-identity，P about|PARTIAL|开发 ZIP 有声明，无正式候选安装/升级/卸载证据 · E|按同一候选核验干净安装、便携目录、登录项清理、卸载数据选择、回退与查看真实版本、许可|
|24|P2 关注/取消、公开应用和拉黑|P activity:1067–1148,1338–1393，M ipc/activity.ipc.js:297–440。搜索用户名/UID，关注、查看对方已开放会话，选目录或手填规则，关注者和拉黑、解除|MISSING|须授权的账号接口，非设备报告密钥|高差异化，接收者无须自己发布。保留可见性、取消关注、禁用后清理缓存，需两合成账号互验与撤销|
|25|P2 应用上线提醒与后台|M activity-agent-controller.js:1225–1384，A network.rs:978,1241,1437,1591。独立 enroll、bootstrap、SSE+游标、轮询降级、120 秒内 activity.entered 去重、Windows 通知。本机、接收、发布状态分轴|MISSING|依赖账号、/api/activity/agent、Windows 通知|独立订阅、暂停、静音、限流和重新登记，先做纯接收零前台采样，不复用常驻第二进程。断网降级、过期去重、换账号、禁用与注销均要验|
|26|P2 发布我的公开应用|P activity，A detector.rs、main.rs:196、network.rs:323–468,669。旧采样每 500ms，前台稳定 2/3/7 秒，10 秒心跳，服务端返回 active 才展示。未见逐程序本地公开白名单|MISSING|与 P0 状态上报为两条独立授权与协议|按公开清单、受众与排除项交集选择，仅发被允许的 appKey，不发送标题，撤销和锁屏立即停止，等待真实状态再展示|
|27|P2 活动窗口缩略图|M activity-agent-controller.js:703、A snapshot.rs、network.rs:516。640×360、512KiB 限额。取屏幕矩形可能含其他窗口，先上传图后确认可见性|MISSING|未见普通模式实现|默认无图提醒。先确保特定窗口隔离、接收端凭据与缓存清理、发布者独立授权和撤销。不可用 P0 主屏保护图代替|
|28|P2 OBS/SRS|M stream-service.js:232–387、P stream。SRS 探测与状态、取流密钥/重置、OBS WebSocket SetStreamServiceSettings、导出含 key 的 JSON。实际推流由 OBS 完成|MISSING|未见普通模式实现|交专业软件或独立扩展。正式客户端不导出明文流钥。若恢复，连接与改设置需明确授权，密钥分域|
|29|P2 多源、通道、测速择优|M update-source.js、main.js:722,1031、P update。GitHub/个人 Gitea、稳定/测试/夜间、手动或择优|MISSING|未见普通模式实现|保留可信稳定源。额外源扩大供应风险，先验证镜像同件、降级防护、切换撤销和 token 隔离|
|30|P2 阅读公告与已读回执|P announcement:541,1397–1483，M ipc/announcement.ipc.js。普通用户轮询、紧急通知、view/ack，管理员草稿、受众、过期、归档、统计、删除，也有本地模拟|MISSING|未见普通模式实现|通知可关，权限、过期、已读及确认在服务端一致，不静默发送阅读轨迹|
|30b|P2 公告管理|P announcement:1397–1483，M ipc/announcement.ipc.js|MISSING|替代入口待核实|验证管理端受众、归档和权限，普通用户无管理入口|
|31|P2 长历史和诊断记录|P dashboard:179–187、device-status，M main.js:285,1287。1 分、1 小时、12 小时，8640 点上限，实际 5 秒一次约 12 小时，代码中 24 小时为过期注释|MISSING|R chart 与 sharing/ledger 有 5 分钟及本次 12 条回执，缺小时级历史|高级统计与长时采样先评估内存和隐私，短时曲线及脱敏本次回执独立保留|
|32|P2 异常诊断上传|M diagnostics-service.js:43–111,176–233，默认关、版本同意、去重、每包 1MiB、最多 20 包/20MiB/14 天和能力协商|MISSING|未见普通模式实现|优先本地脱敏诊断。上传另审数据字段、明确同意、队列撤回、保留策略和服务器能力。不迁移旧许可/队列|
|33|P2 应用图标|M status-service.js:284,398、system-utils.js:608、api-service.js:120，媒体名、艺术家、播放进度与文件图标另随上报|MISSING|未见普通模式实现|图标按需提取、明示同意，验证大小限制、缓存清除和回执|
|33b|P2 媒体播放信息|M status-service.js:284,398、api-service.js:120，SMTC 曲名、进度等|MISSING|基础上报不附带媒体信息|授权、切歌、暂停、撤销和旧曲目留存逐项验证|
|34|P2 双重认证|P settings:312 的 enable2FA 仅保存字段，无认证逻辑。1.3.2 仅诊断助手计划|MISSING|未见普通模式实现|按服务真实挑战验证、重试和撤销。无挑战不出现虚假开关|
|34b|P2 诊断助手|1.3.2 发行说明中为计划|MISSING|未提供助手|先核实本地诊断仍不能解决的需求，另验输入边界和成本|
|35|P3 旧外观、实验室、数学曲线、辅助线和控制台|P ui-lab、renderer/js/components/{loading-curves,developer-mode,developer-console}、M app-shell|MISSING|无旧实验入口。R palette、motion 继续承担新版品质|旧预设和调试入口不进入普通模式。保持 GPUI 图标、主题、高对比和状态反馈。开发诊断另隔离|
|36|P3 Chromium 缓存和本地测试账号|M main.js:207–248、ipc/auth.ipc.js:117、P settings。多处开关分别写同一配置|MISSING|R main 仅显式 --demo、--pair-lab 启用 Windows 演示。普通模式若继承旧版隔离变量则停止，手动启动有恢复提示。无假账号回退|普通模式无虚假登录和演示数据。开发模式不能写真实凭据或发送数据|
|36b|P3 重复入口、重复设置|M app-shell.js 与 P dashboard、settings 共享多处开关|PARTIAL|R main、resident 复用部分动作，菜单与窗口状态仍需联验|修改后所有入口同步显示同一状态，旧入口无额外权限|
|37|P0 启动后自动上报及延迟|M main.js:1215，src/renderer/index.html:825–840|IMPLEMENTED|R automatic、device/automatic、vault/startup、sharing/resume。单独核对与确认，绑定本机副本、设备和设置。前台可取消 15 秒，首条仅状态，后续可选应用名、标题、保护图。待 Windows 实机 · M2|默认关闭。实测换包、用户切换、计时中通知或辅助工具遮挡、失焦、取消、停发、改规则、锁屏、凭据半写失败、断电和卸载。倒计时中不验证、不采集、不上报。不得恢复清晰图授权|

## 证据索引

无标号项仅有上表的源码、协议或缺项核查。缺少 Windows 与兼容性证据的项目均未通过实际交付验收。

- A　[原生托盘](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/1)、[静态运行库](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/2)、[横向 GPUI](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/3)及[窗口与构建评估](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/7)。合成读数和虚拟机窗口不证明真实硬件及 Explorer 行为。
- B　[账号与密钥](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/5)与[授权服务隔离互通](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/10)。五轮验证、图像存储、退出及服务端回读范围见 [desktop/README](../desktop/README.md)，未覆盖生产或本轮 Windows 成品。
- C　[隐私与附加上报](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/8)、[交互复查](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/9)。合成窗口与回环协议各自记证。
- D　[首版导入](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/6)、[定时主题与任意间隔](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/12)及 Linux X11 软件 Vulkan 原生窗口，1120×720 和 344×401，合成示例预览、撤回与键盘。独立临时目录实操起止相同被拒、20:14–07:00 与 45 秒回车保存，Ctrl+T 切换后重启恢复，损坏文件未改写。真实旧路径、定时跨日和 Windows 仍待验。
- E　[最近构建与测量](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/11)。开发 ZIP 与 CI 只证明对应工件范围，安装包、独立复验及放行另验。
- F　[上报与连接](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/13)。Linux 原生 GPUI、X11 和软件 Vulkan 操作浅色/深色配对、概览直达、逐项停发与窄窗，身份和采集合成。授权原服务在临时空库实测就绪、登录换钥、注销、六次验证与上报、退出，第四轮和第五轮同名导致旧图仍在，第六轮只留程序名。见 [隔离步骤](../desktop/README.md#隔离服务回归仅开发)。Windows 真实桌面、凭据及设备仍待验。
- G　[关闭和启动](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/14)。Linux X11 原生 GPUI，在临时目录设为每次询问，重启、Ctrl+W、Alt+F4、取消、最小化、复原、退出，浅深色 1120×720 和 344×401。旧版三种关闭方式含取消和回退用临时文件验证。独立注册表模块在隔离 Wine 中仅测临时键。实际登录、系统禁用及无托盘恢复见 [平台验收](../handbook/05-platform.md#登录启动和注册表)。
- H　[账号注册](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/15)。Linux GPUI 明暗实测注册表单、回车、纠错和窄窗取消，不在演示中提交。另用[全新隔离服务](../desktop/README.md#隔离服务回归仅开发)实测创建一人、临时注销、另行换钥、验证和重名 409。两次刷新会话已撤销，无状态或退出事件。大头像、歧义回复和限流用本机回环夹具验证。待 Windows 实机复核注册、失焦、恢复和输入法。
- I　[窗口与排除名单](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/16)。Linux X11 实窗核对合成窗口多选、手填、草稿、移除和撤销、Esc、窄窗长名。临时文件测保存、重新打开与失败。合成进程和布局测隐藏、自身、所有者变化、背景命中、跨屏、取消和无标题读取。Windows GNU 独立模块交叉检查不覆盖真实桌面。需实测窗口刷新、DWM、遮挡、进程权限与本机资源。
- J　[旧版来源选择](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/pull/17)。Linux 原生 GPUI 分别预览合成备份和主文件，返回改选、确认、还原、窄窗键盘取消。另用临时文件验证十位置、损坏、替换与回退。独立 Wine 模块验证短名和提交持有期间拒写。真实 Windows 文件、并发写、失焦、重启与慢盘仍待测。
- K　[独立账号](../desktop/README.md#账号)。Linux X11 原生 GPUI 在隔离桌面用合成账号、内存凭据槽、回环限定源站和替代前台检测，直连原 S 空库。注册、登录、刷新、续期、改错再改对密码、退出、再登录退出共 12 次请求，5 条刷新会话均撤销，无设备、上报或退出事件。另验未替换适配器的协议测试。不能替代 Windows WinCred、锁屏和实际桌面验收。
- L　[截图间隔](../desktop/src/sharing/timing.rs)。Linux X11 原生 GPUI 设 47 秒，换自动、重启、恢复定时、只读失败与重试、示例导入还原。真实临时文件另验兼容和回退。隔离调度测试用合成图、5 秒状态和 10 秒截图，在 35 秒内 9 次上报、4 次取图，含断线、回执丢失、重连及缩权。原生桌面、跨屏和睡眠仍待验。
- M1　[立即截图](../desktop/src/picture.rs)。Linux GPUI 私有 X11 以合成主屏、前台、设备与内存凭据替代 Windows，直连授权 S 原包空库。预览取消、到期、最小化及重启均无流量。1120×720 明暗及 344×401 窄窗实看，1600×900 合成大图放大、滚动与返回。键盘或双击在最终确认前零流量，各一次设备校验和一次上报，320×180 PNG 逐字节相同，无应用、标题、报告指纹、退出事件或重传。协议另测后续基础上报仍保留旧图。新预览另在隔离窗口模拟物理遮挡，由 GPUI 实际裁切、滚动、放大及失焦。[Windows 独立桌面测试](https://github.com/Neko-NF/Neko-Status-Desktop-Rust/actions/runs/51858701058/job/160328513156)核对了自建置顶窗口从旁侧到覆盖再到销毁，不代表实际输入桌面和 DWM 呈现。真实 Windows 路径未验。
- M2　[启动后上报](../desktop/src/automatic.rs)与[本机确认](../desktop/src/vault/startup.rs)。隔离 Linux GPUI、临时凭据与合成设备直连授权 S 原包空库。重启后首个可取消帧 15 秒内无流量，随后核对并收到一次基础上报回执。主动退出 1 次通知，暂停后退出 0 次。另验全选重启取消、失焦、最小化、关闭启动后上报再启动，均未多发。显示器、会话、托盘与凭据由适配器替代。另用 Wine 合成窗口实测重叠检测函数。非激活置顶、工具窗、半透明和单像素遮挡会阻止，纯边缘接触与全透明放行。未覆盖瞬时浮层和所有合成器，Windows 真实登录、辅助工具、跨屏、撤回和关机恢复仍需实测。
- M3　S 原包 1d1303e、独立回环、临时空库与新设备。注册、换钥、退出账号后先查 v2/widget/status，设备离线。依次只提交两项关闭、两项开启、两项关闭。三次均回成功，数据库同一条开关记录，零普通状态、零退出事件。每次小组件都显示在线、当前应用 `__neko_meta__`。见[复测条件](MIGRATION-GAPS.md#开关同步与在线状态)。
- N　[编辑个人信息](../desktop/src/account_view/profile.rs)和[更换头像](../desktop/src/account_view/photo.rs)。Linux GPUI 合成图、内存凭据及授权 S 隔离空库。16 步鉴权实测用户名、邮箱两种冲突与修改、移除、重新登录。另在临时库同时改两项，首轮仅核对，逐项选择后回读保留另一端的用户名和本地邮箱。头像 13 步含新增与替换，库内两份 PNG 数据 URL 分别与预览确认的结果一致，取消移除保留，确认后回读为空。均无新设备或状态上报。用合成文件代替系统选择结果，模拟拖放失焦后可继续裁剪，30 秒超时要求重选，两次都无上传。Windows 文件选择、拖放、主动粘贴、失焦和 WinCred 待验。
- O　[常用服务器](../desktop/src/connection/servers.rs)与[复测](../desktop/src/connection/probe.rs)。Linux GPUI、临时记录、合成设备。授权 S 隔离库中，已配对复测只有 1 次 GET health/ready，数据库无状态、会话或退出事件。另在基础上报确认后复测，只有一次就绪检查，暂停后无追加传输。账号页核对并保存地址，重启后选择，进入新登录表单并返回配对页，配对不变，零请求。另验两个地址间切换清空账号和记住登录选项、取消移除、并发删除和损坏清理。Windows WinCred、系统锁屏和实际多会话待验。
- P　[网络与系统信息](../desktop/src/system_view.rs)与[Windows 读取](../desktop/src/network_info/windows.rs)。隔离 Linux GPUI 演示在 960×640、1120×720 和窄窗实看图表、无网卡和读取失败。键盘和滚轮可读到末项，返回后可重新进入。合成计数覆盖多卡重排、休眠、计数下降、零流量和缺测。Windows CI 单独读取运行器本机信息和首次计数，日志不打印数值。均不代替真实网卡插拔、睡眠或性能验收。
- Q　[界面缩放](../desktop/src/settings/scale.rs)、[界面字体](../desktop/src/settings/font.rs)和[只读导入](../desktop/src/migration/parse.rs)。隔离 Linux GPUI 实窗，键盘搜索、取消、改字体与主题、125% 重启、缩放单独复位、344×401 搜索和 960×640 下的 200%。合成只读 v1 经导入入口适配，取消不变，确认后重启，再还原到原字体与 100%。旧字体缺失只改缩放。旧文件字节和修改时间没变，无旧授权。大字号下实际操作合成头像和可取消的启动倒计时，取消前后未产生状态报告。Windows 本机字体、输入法、读屏和真实 NTFS 待验。
- R　[体检](../desktop/src/health.rs)、[摘要](../desktop/src/health/results.rs)与[登录前测试](../desktop/src/connection/probe.rs)。隔离 Linux GPUI、合成配对与凭据槽、回环服务。打开体检、复制和重读损坏或恢复的设置均无外发。四次点击仅四次匿名 GET，覆盖正常、缺字段、503 等待和恢复。登录前另测 B，取消慢请求后重试，再切回 A 触发 429，换页不能重测。另在阻塞凭据槽的独立构建，授权 S 临时库仅各一次设备验证和基础上报，Ctrl+. 停止后观察 12 秒并退出，无后续请求。无真实 WinCred、Windows 剪贴板或会话验收。
- S1　[页面恢复](../desktop/src/settings/navigation.rs)与[写入保护](../desktop/src/preferences/profile.rs)。隔离 Linux GPUI 测试开启、切换工作台、Ctrl+4、Ctrl+Q 重启、Esc 返回与关闭恢复。合成空凭据槽复现进设置时丢失页面选择，调整写回顺序后同路径三次启动通过。外部更新排除名单后旧窗口退出不覆盖。合成 v1 只读文件验证预览、取消、导入、重启、还原，设备状态映射到本机信息，截图页退回概览，旧文件与修改时间未变。Wine 64 位双进程核对并发写锁占用与释放。Windows 跨会话、NTFS、倒计时、异常退出与托盘实机待验。
