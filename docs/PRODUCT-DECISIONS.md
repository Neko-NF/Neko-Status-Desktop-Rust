# 产品决定

查[功能矩阵](FEATURE-PARITY.md)的同号行为、源码与实现状态，查[迁移差距](MIGRATION-GAPS.md)的协议、设置和待决事项。本页只决定范围，不能作为完成证明。

## 证据与边界

- GitHub [发布列表](https://api.github.com/repos/Neko-NF/Neko-Status-Desktop/releases?per_page=100) 实见 36 项，[latest](https://api.github.com/repos/Neko-NF/Neko-Status-Desktop/releases/latest) 为稳定版 [v1.4.1](https://github.com/Neko-NF/Neko-Status-Desktop/releases/tag/v1.4.1)（2026-07-15，588560c1216c41ac06fdab6788c4ade2a7044482）。最新预发布 [v1.5.0-beta.3](https://github.com/Neko-NF/Neko-Status-Desktop/releases/tag/v1.5.0-beta.3)（2026-07-31 UTC，83349259253ccdaaab290e7cbca887b918c30f71 = main）。两次都有 Setup EXE、Win ZIP 和 SHA256SUMS。38 个 Git 标签中 v1.5.0-beta.1、v1.1.0-beta.4 未列入可见 Releases。[rewrite-v2](https://github.com/Neko-NF/Neko-Status-Desktop/tree/493bd0a7699765d7c236e1fdf958360b15d21af4/client) 的 client/version.json 为 2.0.0-alpha.1，无相应 Release。
- 直接读取官方 Win ZIP。1.4.1 为 147783850 字节，SHA-256 57aeba3f98e2f9a3bc0e8df163ba577db8af9c2ad00f0333995d2ce0339c80c1。1.5.0-beta.3 为 147813701 字节，SHA-256 4912610f7e0698cb9a329b4f808d7330096b500e03226e6634a3fb357ba77927。均与资产 digest 一致，内含 NekoStatus.exe、resources/NekoPresenceAgent.exe 和 resources/app.asar。只在内存解析 ASAR 包头，包版本相符，归一化 CRLF 后各自与 tag 的 src/main/{main,app-shell,status-service,config-store.helpers,ipc/activity.ipc}.js 和 src/renderer/{index.html,js/pages/activity.page.js} 七个文件相同。未运行旧代码、未安装或验证安装签名，也未实测线上服务。功能依据为代码、实际发行物和发布历史。日常频率、留存、付费及用户偏好未知，以下价值均为设计推断。
- 版本脉络（GitHub 发行说明与 CHANGELOG.md 交叉）：1.0.0-beta.1 已有双包、采样、配对、托盘、自启、截图和三通道。1.0.0 针对同机密钥复用和接管警告。1.1.0-beta.5 增开关元数据同步。1.2.0 加隐身分项、点选窗口、回滚。1.2.5 修切换无效与开机断网。1.2.9 加个人更新源。1.3.0 提供公告管理、截图压缩和取色器。1.3.2 将大模型诊断列作计划。1.4.0 首发试验性关注、独立代理、原生通知与缩略图。1.4.1 专门修正接收/发布健康、服务端确认、转账号清理、更新交接。1.5.0-beta.2 引入沉静主题实验。1.5.0-beta.3 增加会话续期、弱网、敏感字段迁移、异常诊断、用户退出事件。CHANGELOG 日期与 UTC 发布日不能混用。

## 怎样判断

按真实任务分别判断核心定位、用户影响与差异化、可能的使用频率、可替代性、隐私安全、资源、界面负担、服务能力、维护成本、重复程度和旧栈依赖。没有使用统计，优先级来自明确需求与影响推断。常驻、采样、上报和暂停按日常路径设计。初次配对、迁移、更新和故障恢复即使偶尔发生，数据或权限损失的影响也很大。扩展按选择启用，未做不能通过改分类结项。变更要给出新证据、影响和替代，涉及重要损失或权限变化先保留或列为待决。

KEEP 完整保留，REDESIGN 保留需求并重设流程，MERGE 合并到共同能力，REPLACE 由更合适方案承接，OPTIONAL 按需启用，DEFER 有条件延期，RETIRE 明确退役，BLOCKED 有外部阻碍。替代方案未经实测不能当成原能力已覆盖。

|编号|优先级与用户任务|决定|依据、影响与替代|
|---|---|---|---|
|01|P0 看本机 CPU、内存、供电、趋势|KEEP|本机状态是离线也要能用的首屏。有限曲线足够定位眼前波动，长历史独立决定。[GetSystemTimes](https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-getsystemtimes) 在多组机器只给出主组，本机统计须逐组合计，任一组失效则该轮缺测。|
|02|P0 选择服务器和测试连接|REDESIGN|旧版本地和正式两地址保留为用户主动保存的常用服务器。借鉴 [WinSCP 站点管理](https://github.com/winscp/winscp/blob/master/source/forms/Login.cpp)，填入、管理和连接分开。单独复测服务与数据库，不用发状态证明连通。只存地址，不转移登录、设备或授权。|
|03|P0 登录、注册、退出、账号恢复|REDESIGN|只支持已有密钥会挡住首次使用者。保留注册、账号登录、退出与恢复，区分一次换钥和持续账号会话，去掉假登录回退。账号页提供配对入口以避免重复输入地址和用户名。设备换钥关系到历史归属，保留单独验证、确认、记住三步。读取超时或取消时可手动重新检查。一次性续期不自动重放。|
|04|P1 编辑头像资料与修改密码|MERGE|并入账号管理。用户名、邮箱、头像和改密服务于同一人，但公开头像与登录资料需分开确认。保留旧版圆形裁剪、缩放、重新选择和主动粘贴。仅选图时响应 Ctrl+V，不监听剪贴板。本机做成图，避免上传原图或自动访问头像外链。|
|05|P0 设备密钥、换钥、绑定冲突|REDESIGN|设备身份关系到历史归属。用户可选账号或密钥，凭据限明确的服务与本机，冲突时拒绝接管。直接绑定见 05b。|
|05b|P0 手输空绑定密钥的首次远端绑定|BLOCKED|该服务无“只在空时写入”的原子绑定契约，检查后直接上报指纹可能清掉另一台设备历史。保留账号换钥和本机配对。若验证结果明确未绑定，允许仅在本机配对或保留服务器地址重新登录。远端首次绑定仍等待条件绑定或等价安全路径。|
|06|P2 扫码配对|DEFER|旧端只有桥接能力，扫码还需要可信展示页、短期票据和防重放。先保留账号和密钥，按服务确认流程再评估。|
|07|P0 设备上报、授权、限时与回执|KEEP|状态上报和真实回执是核心。用户决定开始、期限与停止，旧客户端的自动开启和错认成功会破坏可信度。|
|08|P0 应用在线与标题|REDESIGN|程序名常已足够表达状态，标题可能泄露文档或聊天。给出仅应用、应用与窗口标题两种明确选择，排除规则优先。|
|09|P0 用户主动图像分享|REDESIGN|用户明确选择手动清晰截图，先看最终成图再单次确认发送。自动和定时只用隐私保护图，保留独立间隔。服务可能保留旧图，捕获或保护失败时跳过。默认关闭，不沿用旧授权。|
|10|P0 立即截图、手动模式|REDESIGN|单次表达不应带来持续权限。将本地预览、发送一次与定时分开，旧版立即截图仅能证明预览。|
|11|P0 隐私规则、排除与撤销|REDESIGN|使用者需要方便地排除敏感程序。按进程名判断，支持手填和点选。输入完整文件名即显示现有名单与本次修改的命中项，让用户在保存前看到移除的影响。旧版可选未运行的程序，按 [Windows 文件选择约束](https://learn.microsoft.com/windows/win32/api/shobjidl_core/ne-shobjidl_core-_fileopendialogoptions)和 [PowerToys 排除应用](https://learn.microsoft.com/windows/powertoys/always-on-top)保留按程序名排除。选好后只在草稿显示文件名，不保存完整路径。同名程序一起排除。v1 实际存储的名称可能已被截短，只核对完整名会漏拦。按 [Windows 鼠标消息](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-getmessagepos)和 [System Informer](https://github.com/winsiderss/systeminformer/blob/1283ddc8b2980fb4717a001438a8580987322fb6/phlib/directdraw.cpp#L1772-L2001)的目标选择交互，仅在松开时核对落点，不读标题。用省略降低漏遮挡风险，部分停发和全局暂停都应可达。|
|12|P0 元数据与退出|REDESIGN|退出信号有助及时离线。只在授权、身份和时限仍有效时尽力通知，不跨账号重放。开关元数据单列 12b，绝不据此恢复上报。|
|12b|P0 设备页同步上报与截图开关|BLOCKED|仅写两项关闭也会令 S 小组件把离线设备显示为在线，并把内部标记当成应用名。保留服务侧开关状态的需求，先在本机明确显示。待服务分离状态和开关、明确时效且不泄露活动，再让用户选择是否同步。不能用启动、暂停或退出自动推送开关。|
|13|P0 托盘、切回与退出|REDESIGN|常驻是持续观察的基础。关窗释放图形资源，提供明确去向、重开和即停，保留关闭行为选择，避免第二套常驻逻辑。|
|14|P0 Windows 登录启动|REDESIGN|登录后即用与自动发送是两项意图。保留旧版启动最小化的选择，使用 [Run](https://learn.microsoft.com/windows/win32/setupapi/run-and-runonce-registry-keys) 的固定参数控制主窗或托盘启动，避免偏好文件和系统登记相互矛盾。只注册本安装，系统禁用优先。遇到大小写或短名差异，逐层核实系统登记的名称与对象身份，避免同一安装无法取消。无法核实则保留原项。无托盘时回到主窗。|
|15|P0 弱网、限流、睡眠和故障恢复|KEEP|断网和唤醒很常见是风险推断。限流、退避与新鲜采样替代旧看门狗重启，敏感数据不排队补发。|
|16|P0 配置只读导入、回退|REDESIGN|保留有用偏好并避免扩大权限。旧版导入按实际差异分组，可保留本机的外观、窗口或间隔选择。新增排除项始终合并，通知扩权另行同意。按用户选择预览、原子提交和还原，旧文件只读，密钥和采集开关重新授权。变更分享规则、间隔、导入或还原前核对原授权。核对时可取消，绝不为回滚设置而恢复旧授权。仅保存过设置后提供备份。备份存在而主文件消失时先停发，用户确认名单后用 [MoveFileExW](https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-movefileexw) 在同目录新建，不能覆盖刚出现的主文件。|
|17|P1 状态服务体检|REDESIGN|保留旧版一键体检和重新检测。参考 [Windows 错误信息](https://learn.microsoft.com/windows/win32/uxguide/mess-error)和 [PowerToys 常规设置](https://github.com/microsoft/PowerToys/blob/main/src/settings-ui/Settings.UI/Views/GeneralPage.xaml)，从异常直达设置与上报。未检测、不可用与关闭分开，不以截图、写测试文件或固定授权值证明正常。服务器检查和复制摘要分别由本人触发。|
|18|P1 网络和系统信息|KEEP|沿用网络状态、下载、上传、系统运行与当前运行权限。按 [IP Helper](https://learn.microsoft.com/windows/win32/api/netioapi/nf-netioapi-getiftable2) 和 [sysinfo](https://github.com/GuillaumeGomez/sysinfo/blob/main/src/windows/network.rs) 的前后计数思路，按需合计已连接的硬件网卡，避免只看首卡或重复计算隧道。局域网也计入。保留原版 [CPU 型号](https://github.com/libuv/libuv/blob/v1.x/src/win/util.c#L622)，只显示首个处理器的型号文字。只测本机，服务延迟改由 02 主动测试，不上传身份。|
|19|P1 Windows 通知、勿扰|REDESIGN|后台故障需要反馈，重复通知会打扰。保留 Windows 的通知选择，可从投递提示[打开系统设置](https://learn.microsoft.com/windows/apps/develop/launch/launch-settings-app)，不自行更改权限。按 [Windows 通知状态](https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-shqueryusernotificationstate)和 [PowerToys 的分离激活](https://github.com/microsoft/PowerToys/blob/22ea44f880ac3d029b34fdf1a5d8bc9ece492ed4/src/common/notifications/notifications.cpp#L177-L207)，宿主去重，复用托盘，不新增冷启动或联网。尊重本应用勿扰及系统策略，保留应用内结果。通用正文不含站点、应用名、标题、图像、账号或服务响应。|
|20|P1 明暗、强调色、字体、缩放、动效、无障碍|KEEP|可读性是日用条件。保留深浅、定时、主题色、字体、缩放和减动，使用统一令牌与原生无障碍替换旧皮肤层。|
|21|P1 快捷操作、布局与初次使用|MERGE|减少反复寻找同一动作。全局暂停按 [RegisterHotKey](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-registerhotkey) 只注册用户为本次运行选择的组合键，不监听键盘，不允许全局恢复上报。菜单、快捷键、托盘和首页共用业务动作，保留可适配布局与可跳过引导。参考 [VS Code 恢复窗口](https://github.com/microsoft/vscode/blob/main/src/vs/workbench/electron-browser/desktop.contribution.ts)和 [Windows 导航](https://learn.microsoft.com/windows/apps/design/basics/navigation-basics)，启动任务和授权核对优先。提供三种布局代替按旧版卡片坐标复原。只记住非敏感页面，不恢复草稿或网络操作。|
|22|P1 通用更新、升级、完整性与回退|REDESIGN|自动检查默认关闭，另行开启后仅在概览前台低频检查。旧值不触发外联，下载始终由用户发起。升级影响整个安装。基于可信发布来源验证制品且能退回上一可用版本，拒绝自算摘要当信任依据和任意本地安装器。按 [GitHub 资产接口](https://docs.github.com/en/rest/releases/assets#get-a-release-asset)、[VS Code 暂存步骤](https://github.com/microsoft/vscode/blob/main/src/vs/platform/update/electron-main/updateService.win32.ts)及[本仓发布过程](../.github/neko/publish.py)先手动保存便携版。按 [GitHub 发布列表](https://docs.github.com/en/rest/releases/releases#list-releases)固定获取近期 10 条，在本机选择本版或较早的稳定版。查找请求不包含本机版本号。与 GitHub 同源的摘要只核对字节，不据此执行或替换程序。参考 [Sigcheck](https://learn.microsoft.com/sysinternals/downloads/sigcheck)，允许主动用 [WinVerifyTrust](https://learn.microsoft.com/windows/win32/api/wintrust/nf-wintrust-winverifytrust) 核对当前磁盘文件，使用本地证书缓存，不上传文件。系统信任、官方发布者和 ZIP 完整性分别说明。|
|23|P1 双包、卸载、关于和许可|KEEP|保留安装和便携两条通路，使用同一候选并明确数据位置、卸载清理、版本和许可，避免两套实现漂移。|
|24|P2 关注/取消、公开应用和拉黑|OPTIONAL|关注能让用户主动了解朋友动态。已有独立服务和历史修正，价值值得优先验证。用户主动通过账号查看已有关注，无需登记活动设备。保留屏蔽与取消。应用上线提醒另行选择，不因浏览动态授予发布权限。|
|25|P2 应用上线提醒与后台|OPTIONAL|上线提醒能免去反复查看，与主动关注互补。用户已决定支持接收。登记前须清楚告知服务同时授予发布应用状态和快照的权限，用户另行确认才允许登记。客户端只接收提醒，不采集、不发布。浏览、设置规则或迁移均不触发登记。保留停止、撤销与断线恢复。|
|26|P2 发布我的公开应用|REDESIGN|自己的公开活动是独立隐私决定。按程序清单和受众收窄，服务确认后再显示，不能借用状态上报授权。|
|27|P2 活动窗口缩略图|DEFER|按屏幕矩形截取会泄露其他窗口。先做无图提醒，验证单窗口隔离、双方权限、过期与清理再考虑。|
|28|P2 OBS/SRS|REPLACE|旧端实际由 OBS 推流。专业软件或独立扩展承接编码和配置，核心不持有流密钥。未核实等效联动前不声称替代完成。|
|29|P2 多源、通道、测速择优|DEFER|多源利于网络受限用户，但跨源凭据、镜像一致性与降级成本高。先稳定单一可信源，再评估自托管与测试通道。|
|30|P2 阅读公告与已读回执|MERGE|用户阅读与通知共用收件入口。需明确已读回执副作用和关闭能力，避免单独轮询面板。|
|30b|P2 公告管理|REPLACE|管理动作涉及管理员权限、定向发送与删除。交给经核实的授权管理端，普通客户端不保留模拟控制台。|
|31|P2 长历史和诊断记录|DEFER|长历史增加资源与行为留存。保留近期趋势和本轮回执，按本地容量和用户可清理性决定历史范围。|
|32|P2 异常诊断上传|DEFER|诊断包可能携带敏感环境。先让用户本机检查，待可预览、逐次同意、撤回和服务保留策略明确后再接上传。|
|33|P2 应用图标|OPTIONAL|应用图标能帮助识别，提取成本和程序身份暴露要独立评估。默认使用通用图标，不随基础状态发送。|
|33b|P2 媒体播放信息|OPTIONAL|媒体信息有额外表达价值，也可能直接暴露收听历史。需单独授权、停发和清除语义，不能从程序名权限推断。|
|34|P2 双重认证|DEFER|旧端没有执行二次认证，仅有本地开关。验证服务 challenge 后再接真实流程，禁止用客户端开关暗示保护。|
|34b|P2 诊断助手|DEFER|诊断助手仅见路线图。优先本地确定性诊断，远端分析还需明确数据边界、成本和同意。|
|35|P3 旧外观、实验室、数学曲线、辅助线和控制台|RETIRE|旧皮肤、实验室、加载曲线与面向用户的调试工具没有独立业务结果。由新设计系统、原生动效与隔离开发工具承接。|
|36|P3 Chromium 缓存和本地测试账号|RETIRE|Chromium 缓存和假登录属于旧栈或测试机制。普通运行使用真实状态，演示与本机数据及授权隔离。|
|36b|P3 重复入口、重复设置|MERGE|重复开关可能彼此冲突。保留高频快捷入口，所有入口共享同一状态与校验。|
|37|P0 启动后自动上报及延迟|REDESIGN|用户明确选择可逐项记住设备状态、应用、标题、保护图授权，每次启动上报前展示可取消的倒计时。默认关闭，独立于开机启动。禁止持久化清晰图许可，旧版授权一律不迁移。|

## 调研怎样改变设计

- [Microsoft 响应式布局](https://github.com/MicrosoftDocs/windows-dev-docs/blob/main/hub/apps/design/layout/responsive-design.md)和 [VS Code 辅助功能](https://code.visualstudio.com/docs/configure/accessibility/accessibility)支持按可用空间重排与独立缩放。沿用 v1.4.1 和 main 的「界面字体」「界面缩放」与八档比例（index.html:2074、2086 / 2169、2181，P settings:39–100、546），保留中西文样张与本机搜索。缩放不改显示器 DPI，贴靠小窗临时适配，放大窗口恢复选择。

- [VS Code 配置文件](https://code.visualstudio.com/docs/configure/profiles)将预览与导入分开。[Windows NumberBox](https://learn.microsoft.com/en-us/windows/apps/design/controls/number-box)提供范围、提交与校验的交互参考。设置中并列当前值和可编辑值，错误时保留生效值，回车提交，导入前后逐项对照。确认后仍可还原。保留原版通用词，见[界面标准](UI-QUALITY.md)。
- [Discord 官方活动共享 FAQ](https://support.discord.com/hc/en-us/articles/7931156448919-Activity-Sharing-on-Discord-FAQ) 将游戏提醒、共享总开关与可见受众区分。因此接收、发布、缩略图、受众、暂停要分开。不要继承其默认公开选择。
- [Microsoft 通知体验指南](https://learn.microsoft.com/en-us/windows/apps/develop/notifications/app-notifications/app-notifications-ux-guidance) 强调减少打扰、尊重专注、点击回到对应上下文和清理过期内容。[官方快速入门](https://learn.microsoft.com/en-us/windows/apps/develop/notifications/app-notifications/app-notifications-quickstart) 明确 Windows App SDK 提升权限程序不支持通知，需验证不可用反馈与应用内兜底。
- [OBS 官方远程控制指南](https://obsproject.com/kb/remote-control-guide) 指出 OBS 28 起自带 WebSocket 并建议认证。旧版实际解决的是配置联动，不宜把编码、推流、明文密钥交换并入状态宿主。
