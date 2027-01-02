# Rimless

[English](README.md) · 简体中文

**一套键鼠控制 Mac 和 Windows。** 如果竖屏右上方是 Windows 主屏，右下方是 MacBook，鼠标从哪一段划出去，就进入对应的电脑。键盘跟着指针走，文字、图片和文件通过局域网共享。无需云账号或视频串流。

**下载 [v0.2.0-beta.6](https://github.com/kasaahx/rimless/releases/tag/v0.2.0-beta.6)** · [Mac（Apple 芯片）](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.6/Rimless_0.2.0-beta.6_arm64.dmg) · [Mac（Intel）](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.6/Rimless_0.2.0-beta.6_x86_64.dmg) · [Windows x64](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.6/Rimless_0.2.0-beta.6_x64-setup.exe) · [全部版本与校验文件](https://github.com/kasaahx/rimless/releases)

测试版安装包尚未签名，Mac 版尚未经过 Apple 公证。**本版使用协议 v6，两台电脑请同时升级。** 旧版用户请先阅读[升级说明](CHANGELOG.md)，升级后在两端的「通用设置」页检查权限。

## 三台电脑，四块屏幕

![竖屏右侧上段通往 Windows 主屏，下段通往 MacBook。两块绿色屏幕同属一台 Windows 电脑。](docs/images/rimless-layout-zh.png)

在「桌面布局」里按实际位置摆放屏幕组。每块屏幕都有自己的物理边界，橙色线段会预览可跨越的位置。同一台电脑的多块屏幕一起移动。要改变它们之间的排列，请先在系统显示设置里调整。

![跨屏移动指针、复制文字与发送文件的操作示意动画](docs/images/sharing.gif)

## 连接两台电脑

1. 在两台电脑上安装并打开 Rimless。Mac 用户先将应用从 DMG 拖进「应用程序」文件夹。Windows 用户可选 EXE 或 MSI，安装其中一个即可。
2. 让两台电脑连上同一个局域网。在「系统」页检查权限。Mac 需要辅助功能、输入监控和本地网络权限。Windows 需要允许 Rimless 在受信任的网络上通过防火墙。
3. 打开「设备与连接」。将两台电脑的六位配对码设为相同即可自动发现对方，也可输入对方的 IP 地址手动连接。核对两端设备名和安全码后，在两端确认配对。配对完成后，即使更换配对码，已信任的设备也能自动重连。
4. 打开「桌面布局」，按桌上显示器的实际位置拖动设备。橙色边缘表示指针可以穿越的位置。保存并同步后，将鼠标移过橙色边缘即可切换控制。

**连按三次 Esc 可立即收回控制权。** 按 Ctrl+Alt+P（Mac 上为 Control+Option+P）可暂停或恢复共享。暂停后，控制权回到本机，文件传输和剪贴板同步停止，设备仍保持连接。重启后会保留暂停状态。

关闭设置窗口后，Rimless 会继续运行。点击菜单栏或系统托盘图标重新打开设置，右键菜单可切换设备、锁定指针、暂停共享或完全退出。

## 多屏布局如何配置？

下表对照各项目文档中的配置方式，不涉及性能排名。

| 工具 | 如何设置跨机位置 |
| --- | --- |
| [Rimless](crates/rimless-topology/src/graph.rs) | 在毫米画布上拖动屏幕组，按单块显示器边界计算跨屏位置，保存后同步布局。 |
| [Synergy 1 / 3](https://support.symless.com/hc/en-us/articles/51545616912145-Arranging-your-computers-in-Synergy) | 同一台电脑的多块显示器视为一个整体。Synergy 1 也可以[用配置文件划分边缘区间](https://support.symless.com/hc/en-us/articles/35726025831697-Multiple-monitor-and-custom-monitor-positioning-support)。 |
| [Deskflow](https://github.com/deskflow/deskflow/blob/master/docs/Configuration.md) | 在服务端配置屏幕连接，可在配置文件中把同一条边的不同区间映射到不同电脑。 |
| [Barrier](https://github.com/debauchee/barrier#usage) | 在服务端布局中放置客户端，屏幕名称需要与客户端匹配。 |

## 常用设置

![桌面布局预览，三台电脑之间的橙色边缘表示指针可以穿越的位置](docs/images/desk-layout-zh.png)

| 页面 | 用途 |
| --- | --- |
| 设备连接 | 管理已连接/附近设备、配对码、直连地址、设备备注、控制方向、文件传输与按需抓窗授权。 |
| 桌面布局 | 在毫米画布上调整每台电脑的位置，预览橙色跨屏边缘并同步布局。 |
| 跨屏行为 | 设置跨屏触发方式（边缘阻力或按住修饰键）、防误触死角、全屏保护、文件下载目录与锁屏联动。 |
| 剪贴板 | 配置跨机剪贴板同步方向与上限、离线持久化跨机剪贴板历史、快捷浮窗热键（`Shift+Cmd+V` / `Ctrl+Shift+V`）与隐私忽略名单。 |
| 键盘热键 | 按全局或指定设备配置跨系统修饰键映射、常用快捷键与全局热键（含一键抓取副机窗口 `Ctrl+Alt+G`）。 |
| 指针触控 | 按全局或指定设备调整指针速度倍率、滚轮/触控板滚动、多指手势、物理指针速度统一与摇晃找回指针。 |
| 运行日志 | 查看结构化/原始运行日志与实时键鼠事件映射可视化。 |
| 通用设置 | 检查系统权限、管理后台服务与开机自启、设置更新检查或导出脱敏诊断报告。 |

## 共享文件和剪贴板

在「设备与连接」中选择已连接的设备，可发送不超过 256 MiB 的普通文件。接收方默认需要确认，文件保存到下载目录下的 `Rimless` 文件夹。传输过程加密，并通过 SHA-256 校验文件内容。

也可以为每台设备分别开启自动发送复制的文件或自动接收文件。通过剪贴板复制文件时，每个文件受单独设置的大小上限限制（1–64 MiB）。文字和图片同步可单独开关。

## 平台与反馈

- 当前 v0.x 版本支持 macOS 和 Windows。Linux 与 Wayland 暂不在支持范围内。
- 在 Windows 上控制以管理员身份运行的应用时，可能需要以管理员身份启动 Rimless。登录界面和安全桌面不保证能控制。
- 更新检查默认关闭，可在「系统」页开启。下载与安装仍需手动完成。
- [提交问题](https://github.com/kasaahx/rimless/issues)时，请使用「系统」页的「复制脱敏诊断报告」或运行 `rimless diagnostics`。请勿公开配对码、原始日志、配置文件或 `rimless status` 的输出。

## 开发与文档

- [本地开发](README.md#local-development) · [命令行](README.md#command-line) · [构建与校验](docs/RELEASING.md)
- [架构](docs/ARCHITECTURE.md) · [网络协议](docs/PROTOCOL.md) · [安全政策](SECURITY.md) · [贡献指南](CONTRIBUTING.md)

可选择 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) 许可证。
