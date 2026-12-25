# Neko 桌面设计系统

2026-12-25 第一版。适用于主窗、托盘快捷面板、设置、图表、浮层与动态图标。验收步骤见 [UI-QUALITY](UI-QUALITY.md)，实现边界见 [NATIVE](NATIVE.md)。以源码中的语义角色为准。

## 先读状态，再做决定

横向主窗把读数、趋势和控制放在一个视野内。隐私摘要须明确本机、对象、允许范围、最近确认和下一步。未配对时用“仅本机”和“查看隐私范围”。以后分享时主操作变为即时暂停。设备配对、授权、提交、确认必须可区分，暂停先本地生效。旧版对照保留同一合成时间序列、空值与缺口。

| 真实布局 | 适合的任务与取舍 |
| --- | --- |
| 旧纵向与窄窗 | 适合快速查看与托盘。宽度不足以同时核对完整读数和同刻趋势，不能作为默认。 |
| 侧边栏 | 184 逻辑像素，宽不足 950 或高不足 540 时转顶栏。可容纳设备管理和分组设置。目前只有三个目的地，常驻侧栏占用了曲线宽度。 |
| 分栏控制中心 | 默认。顶栏放主要目的地，左侧用同一时间轴，右侧给出隐私范围和确认。每一栏有不同任务。垂直空间充足时附当前区间的有效样本均值与峰值。按字体实际宽度为百分比和容量预留空间，放不下时优先保留百分比。 |
| 轻量工作台 | 水平情境横幅和通栏趋势，读数密度高，适合分屏。横幅缩短了曲线纵向读数空间，详细隐私要多一步。 |

窗口逻辑尺寸首选约 1120×720。按显示器工作区限幅，保留系统标题栏、焦点操作与缩放边缘，恢复矩形遇到断开的屏幕要回到可见区。内容宽度至多 1840。设置页可用宽度达到 916 时改为双栏，左侧外观和配色，右侧分享间隔、旧版设置和布局，总宽度至多 1020。单栏设置与导入核对页至多 780。分栏所需净空间至少 850×476，右栏宽约三成。窄屏先收起插画与次要注解，再让可滚动区域跟随焦点。主操作和当前状态不移到横向滚动区。托盘面板按图标矩形和所在屏幕定位，只保留状态、立即暂停和打开主窗。托盘失效要有可见退路。

## 颜色与偏好

界面尺寸、文字、图标、行距和布局宽度在 [design.rs](../desktop/src/design.rs) 走 `dp`，主窗传下的宽高已按实际比例折算。直接读视口决定分栏时才除 `ui_factor(window)`。边线、指针、原图像素、真实裁剪及授权可见范围仍用逻辑像素。自绘时按当前字体、回落字体与实际大小测量。窗口太小时保留所选档位，临时约束到至少 320×300 的布局，设置显示当前比例。界面缩放与显示器 DPI 分开核验。

[preferences.rs](../desktop/src/preferences.rs) 分开记录外观、强调色来源、高对比和减少动态。默认跟随系统明暗并使用雾霭蓝。Windows 强调色必须主动勾选，读取失败回到雾霭蓝，保留用户选择。HEX 支持六位 sRGB 和可选 #。用户选色立即更新，同一窗口内切换，避免重新建窗、强光闪烁与延迟跳色。高对比优先显示固定高辨识色、隐藏插画，退出后恢复原偏好。恢复默认仅清除外观选择。窗口大小、授权和凭据均有独立边界。

对照使用合成数据、1120×720 客户区、分栏、同一时间和读数。下表为预设输入及首轮 Linux 原生窗口实采主按钮内部像素，按浅 / 深排列。评审关注辨识度、视觉负担和信息层级，未做长期疲劳临床测量。

| 预设 | 输入 | 实测 | 取舍 |
| --- | --- | --- | --- |
| 雾霭蓝 | #4869C6 / #91AEFF | #4767C4 / #91AEFF | 默认。与暖色猫和内存线区分稳定，适合中性背景。 |
| 鸢尾蓝紫 | #6658CF / #AEA2FF | #6658CF / #AEA2FF | 第二选择，选中态鲜明，夜间品牌感更强。 |
| 石墨灰 | #475569 / #CBD5E1 | #475569 / #C8D2DE | 操作低调，夜间应配暖色内存线。 |
| 薰衣草 | #8763B8 / #C5A7F0 | #7E5AAE / #C5A7F0 | 柔和，需保护浅色小字。 |
| 暖杏 | #B85C28 / #F5AD79 | #AC511B / #F5AD79 | 呼应窗台，采用冷色配线，警告加文字标识。 |
| 樱花 | #BE527A / #F39ABB | #B0456E / #F39ABB | 适合个性化，危险操作仍用独立语义。 |
| 海洋蓝 | #2473B5 / #83C5FF | #1E6EB0 / #83C5FF | 清晰、偏系统工具风格。 |

[palette.rs](../desktop/src/palette.rs) 的 Ink 是唯一业务颜色入口。[设置](../desktop/src/settings.rs)更新偏好，再由主窗同步 Kit 主题、图标与图表。明暗基础色独立设计。普通页面禁用散落 RGB、全窗染色、彩色等权卡片、无意义渐变和发光。绿色只用于有文字说明的成功、正常等状态，或用户主动选择的强调色。状态不可仅靠颜色、动画或图标方向传达。

| 设计角色 | Ink 与用途 |
| --- | --- |
| Background、Surface、SurfaceElevated、Sidebar | base、surface、surface_elevated、sidebar。主背景、内容、弹出层、侧栏分层，banner 仅作情境区。 |
| Primary、Accent、PrimaryHover、PrimaryPressed | accent 共用主操作及少量强调，primary_hover、primary_pressed 反馈，on_accent 用于其上文字和图标。 |
| TextPrimary、TextSecondary、TextMuted、Disabled | text、quiet、muted、disabled。禁用原因用正常文字。禁用行为由控件本身执行。 |
| Border、Divider、FocusRing、Selection | line、divider、focus、selected。选择有边框和可访问状态，主按钮键盘焦点内外两层。 |
| Success、Warning、Danger、Info | success、warning、danger、info 只随明暗和高对比映射。离线、未分享、已暂停、已确认使用明确措辞。 |
| ChartSeries | accent 圆点和浅填充表示 CPU。memory 采用与实际强调色在色度平面上距离较大的冷暖候选，配方点和无填充线。断线保留真实时间。 |

从 [OKLab](https://bottosson.github.io/posts/oklab/) 的色度向量实现 OKLCH 固定色相调节，压缩越界色度，逐级调明度。在量化到 sRGB 后逐背景检查，保留输入种子，界面说明修正。按 [WCAG 文字](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html) 和[非文字](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html) 指标，普通文字至少 4.5∶1，大字和关键非文字至少 3∶1。不四舍五入放行。校验浅深、极端自选色、选中、悬停、按压和焦点。另看灰阶、曲线交叉、眩光、信息识别和持久热点。

## 组件、插画和动效

- 中文优先 Microsoft YaHei UI，Linux 验证用 Noto Sans CJK SC。字号按逻辑像素。正文 14，辅助 12–13，分组 15–17，页标题 22，状态 26，读数 28。中文行高约 1.45 倍，数字、单位与中文光学对齐。缩小窗口时先省去次级注解，数值刷新不能挤动操作。
- 常用间距 4、8、12、16、20、24、28。控件圆角 8，面板 12–14，细分隔 1。普通表面用背景和边界区分，阴影仅在浮层或焦点有实际意义时用。操作默认高 36。分段选择、开关、输入、返回、图例和隐私行复用同一套状态，补全键盘、鼠标、错误与恢复。
- [设计组件](../desktop/src/design.rs) 的功能图标以 24 单位网格、约 1.8 描边和圆形接点为基准。按视觉重量修正光学边距。猫耳、蜷尾与窗台只用于品牌和情境，不铺在每个操作上。[猫标](../desktop/assets/brand/neko.svg)和[晨昏窗台](../desktop/assets/brand/window.svg)是本项目手工编写的矢量源，概念探索使用内置图像模型和合成描述，未嵌入生成页面。分栏和横幅共享源图，分别取景，按 GPUI 的 2× 栅格化开销设定尺寸。
- [Bell](../desktop/src/motion.rs) 移植 [PulsoIcon 源节点](https://github.com/CityPulso/PulsoIcon-Package/blob/5179997995a71c227167196116367ece7c078b7e/packages/core/src/icons/bell.ts)，随包保留 [ISC 与继承声明](../desktop/assets/icons/PulsoIcon-LICENSE.txt)。钟体以 (12,3) 转动，140 ms 一段共 700 ms，铃舌延迟 80 ms 独立横移。悬停及焦点共享一次触发，移出从当前位置缓出 250 ms，点击缩放与透明度用 160 ms。缓动由三次贝塞尔控制点定义。仅运动中请求新帧，隐藏或减少动态立即静止。
- 其余图标先核对 [Lucide](https://lucide.dev/license)、[Tabler](https://github.com/tabler/tabler-icons)、[Phosphor](https://github.com/phosphor-icons/core)、[Iconoir](https://github.com/iconoir-icons/iconoir)、[Fluent](https://github.com/microsoft/fluentui-system-icons)、[Material](https://github.com/google/material-design-icons) 与 [Remix](https://github.com/Remix-Design/RemixIcon/blob/master/License) 的具体版本、派生条款和版权。优先匹配现有轮廓。不得假设不同图库许可相同。当前只随业务提交使用中的矢量与声明。在 desktop/assets 下按 brand、icons、tray、illustrations 等用途按需建目录，保留来源、参数与可编辑源，未用稿、录屏和截图放短期证据包。
