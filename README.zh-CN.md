# Rimless

[English](README.md) · 简体中文

**一套键鼠，控制 Mac 和 Windows 电脑。** 把指针移过屏幕边缘，就能在另一台电脑上继续操作。两台电脑各自显示自己的桌面，通过局域网共享文字、图片和文件，无需传输视频或注册云账号。

**下载 [v0.2.0-beta.3](https://github.com/kasaahx/rimless/releases/tag/v0.2.0-beta.3)** · [Mac（Apple 芯片）](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.3/Rimless_0.2.0-beta.3_arm64.dmg) · [Mac（Intel）](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.3/Rimless_0.2.0-beta.3_x86_64.dmg) · [Windows x64](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.3/Rimless_0.2.0-beta.3_x64-setup.exe) · [全部版本与校验文件](https://github.com/kasaahx/rimless/releases)

测试版安装包尚未签名，Mac 版尚未经过 Apple 公证。**本版使用协议 v4，两台电脑请同时升级。** 旧版用户请先阅读[升级说明](CHANGELOG.md)，升级后在两端的「系统」页检查权限。

![跨屏移动指针、复制文字与发送文件的操作示意动画](docs/images/sharing.gif)

## 连接两台电脑

1. 在两台电脑上安装并打开 Rimless。Mac 用户先将应用从 DMG 拖进「应用程序」文件夹。Windows 用户可选 EXE 或 MSI，安装其中一个即可。
2. 让两台电脑连上同一个局域网。在「系统」页检查权限。Mac 需要辅助功能、输入监控和本地网络权限。Windows 需要允许 Rimless 在受信任的网络上通过防火墙。
3. 打开「设备与连接」。将两台电脑的六位配对码设为相同即可自动发现对方，也可输入对方的 IP 地址手动连接。核对两端设备名和安全码后，在两端确认配对。配对完成后，即使更换配对码，已信任的设备也能自动重连。
4. 打开「桌面布局」，按桌上显示器的实际位置拖动设备。橙色边缘表示指针可以穿越的位置。保存并同步后，将鼠标移过橙色边缘即可切换控制。

**连按三次 Esc 可立即收回控制权。** 按 Ctrl+Alt+P（Mac 上为 Control+Option+P）可暂停或恢复共享。暂停后，控制权回到本机，文件传输和剪贴板同步停止，设备仍保持连接。重启后会保留暂停状态。

关闭设置窗口后，Rimless 会继续运行。点击菜单栏或系统托盘图标重新打开设置，右键菜单可切换设备、锁定指针、暂停共享或完全退出。

## 常用设置

![桌面布局预览，三台电脑之间的橙色边缘表示指针可以穿越的位置](docs/images/desk-layout-zh.png)

| 页面 | 用途 |
| --- | --- |
| 桌面布局 | 调整每台电脑的位置，预览跨屏边缘。同一台电脑的多块屏幕会一起移动。 |
| 设备与连接 | 添加设备、修改配对码、限制控制方向、指定下载目录，或单独设置某台设备的键位和手势。 |
| 跨屏与同步 | 设置跨屏触发方式、屏幕死角、全屏保护、指针速度和剪贴板同步。 |
| 键盘与输入 | 调整修饰键、跨系统快捷键、触控板手势和滚动行为。 |
| 监视与日志 | 检查连接活动、查看日志、观察指针和按键转换。 |
| 系统 | 检查权限、管理后台服务和开机启动、复制脱敏诊断报告。 |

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
