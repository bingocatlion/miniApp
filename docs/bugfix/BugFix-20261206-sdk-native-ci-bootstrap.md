# 原生 SDK CI 的 Linux 制品校验和运行器启动

恢复 SDK workflow 后，GitHub 的 Dart 制品校验在 Linux 数到第一个库后提前退出。脚本启用了 Bash `set -e`，后置自增在旧值为零时返回非零状态。改用前置自增，成功路径继续检查头文件、绑定和包清单，失败路径汇总缺失项。已有 Linux Docker 镜像以离线模式复现、修复并再次运行。 [SDK 静态作业](https://github.com/bingocatlion/miniApp/actions/runs/47586682018/job/145883236601)

两个 Android 作业依赖运行器 PATH 上的 `sdkmanager`，实际在安装平台和 NDK 前失败。现在在 JDK 之后初始化固定提交的 Android SDK 安装器，再按现有版本安装作业所需组件。体积矩阵只在 Android 分支执行该安装器。 [Android 作业](https://github.com/bingocatlion/miniApp/actions/runs/47586682018/job/145883236733) [Android SDK 安装器](https://github.com/android-actions/setup-android/tree/138b5fb1cf087fdb4c5f3c621466fe304d0cf2e3)

两个 iOS 作业被 GitHub 以不支持 `macos-14-arm64-us-default` 取消。发布检查与体积矩阵改用受支持的 `macos-15` ARM64，原 iPhoneOS 目标和预算保持原值。 [iOS 作业](https://github.com/bingocatlion/miniApp/actions/runs/47586682018/job/145883236635) [运行器退役公告](https://blog.github.com/changelog/2026-10-01-github-actions-macos-14-runner-image-retirement/)

SDK 静态合同在 macOS 和 Linux Docker 各通过 20 项。离线 Linux Docker 的 Dart 制品路径合同另通过 2 项。Android 与 iOS 的安装、构建和原生产物检查由新提交的远端 workflow 实际复验。
