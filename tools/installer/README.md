# Neko Desktop 开发版安装包

仅在隔离的 Windows x64 测试账户中使用。未签名，禁止公开分发。安装范围是当前账户，包含桌面版的六个文件、开始菜单快捷方式和独立的版本登记。

## 构建和核对

[桌面评估](../../.github/workflows/neko-evaluation.yml)仅在非候选的开发构建执行 [check.ps1](check.ps1)。它使用同一作业中 [candidate.ps1](../ci/candidate.ps1) 校验后的 ZIP 摘要、`out/distribution` 三件和 `out/clean` 六件。MSI 只生成到 `out/installer`，不执行、不上传。不要使用根目录的 Win32 原型、外部 ZIP 或他人提供的 DLL。

本机复核时，在同一可信工作区完成该评估的 Windows x64 MSVC release 构建和解压核验，再用 PowerShell 7.4 以上在仓库根目录运行以下命令。请使用原始打包日志中的摘要。输出目录须不存在。

```powershell
$sha = (Read-Host '输入 candidate.ps1 记录的 ZIP SHA-256').Trim().ToLowerInvariant()
./tools/installer/check.ps1 -ZipSha256 $sha
```

脚本测试并构建打包器和内嵌检查 DLL，核对动态运行库。[声明检查](check_notices.py)从 Cargo 元数据追溯该 DLL 的 Windows 正常依赖，逐项核对两份锁文件、同包 THIRD-PARTY.txt 中的版本、来源、摘要、原文编号和正文。该核对不能代替分发许可审批。

`pack-dev` 只接受 `vX.Y.Z-dev.N`，前三项 0–255，末项 1–255。先核对 ZIP 摘要、成员顺序、文件名、实际字节和内外说明，再生成 `Neko-Desktop-<tag>-windows-x64-unsigned.msi`。已有文件不会被覆盖。`verify-dev` 使用同一工具和输入重新生成整包并逐字节比较，再核对 MSI 表、DLL 和 CAB 六项内容。保留上一次核验过的安装包、完整构建和日志。重编译可能改变 DLL 字节。摘要不能证明发布者身份。

## 安装和恢复

- 安装前从托盘退出。双击已核验的 MSI，确认后从开始菜单打开 Neko Desktop。位置为 `%LOCALAPPDATA%\Programs\Neko Desktop Dev\<tag>`。安装不会启动客户端、登记登录项或开启分享。
- 更新或卸载前，打开原程序的「设置 → 后台与启动」，关闭「开机自启动」。Windows 已禁用时点「取消登记」。确认完成后再从托盘退出。无法核对时保留原项，先核对账户权限和原程序。程序缺失时先用原安装包修复。
- 更新前备份普通设置并保留上次已核验的安装包。新版不继承旧程序的「启动后上报」授权。如需使用，在「上报与隐私」中关闭旧选择，再逐项确认。修复或重新安装后也请核对。登录启动和启动上报是两项独立设置。
- 缺失文件可用同一安装包补回。文件或快捷方式已变更时，先备份并移走改动项，再修复。更新会在独立目录写入新版，提交前核对文件、快捷方式和登记。提交前失败由 Windows Installer 撤销。提交后才移除旧版。若清理失败，在 Windows 的「已安装的应用」核对版本。两版都在时重试卸载指定旧版，只剩旧版时重新运行新版安装包。不要同时运行两份客户端。
- 在「已安装的应用」中卸载。安装器不清除设置、登录、本机配对和启动上报记录。若要清除授权，请在卸载前关闭启动上报、移除本机配对、退出登录并确认成功。移除本机配对不会删除服务上的设备和已上传内容。
- 禁止覆盖降级。旧版 Rust 可能无法读取新记住的配对和配置。回退前在新版确认关闭启动上报、移除本机配对并取消登录启动。按[迁移与回退](../../desktop/README.md#迁移与回退)核对兼容的设置副本和排除名单，完全退出后卸载新版，再安装已核验的旧版并重新配对。安装器只回退程序文件。请勿复制凭据或用备份恢复分享授权。

## 验收边界

开发包使用独立 UpgradeCode。ProductCode 绑定开发标签、六项内容摘要、打包源码与锁文件摘要及 DLL 摘要。相同标签更换 DLL 或配方会拒绝覆盖。Windows Installer 只比较[前三个版本字段](https://learn.microsoft.com/windows/win32/msi/productversion)，开发版映射为 X.Y.(256×Z+N)。不同版本的组件和快捷方式不共用身份。[旧包移除](https://learn.microsoft.com/windows/win32/msi/removeexistingproducts-action)在 InstallFinalize 之后。

预检只查询客户端互斥量和 [Restart Manager](https://learn.microsoft.com/windows/win32/api/restartmanager/nf-restartmanager-rmgetlist) 的占用数，不终止进程。只读核对客户端格式的登录命令 `"<程序路径>" --background`，从自己的安装路径取得[短文件名](https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-getshortpathnamew)并核对文件身份，不执行登录命令，也不访问它指定的外部路径。登记和撤销由 Windows Installer 管理。

[正式发布](../../docs/AUTOMATION.md)的三件候选输入和 ZIP、SHA256SUMS.txt 两项附件保持不变。此开发包无发布资格。正式安装仍需明确交付方式、签名与许可审查、MSI 验证，以及真实 Windows 10/11 标准账户下的启动、跨会话占用、断电、重启、卸载和回退验收。
