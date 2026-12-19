# 宿主小程序启动接入

## 启动入口

Web 宿主使用 `@mp/host-web` 的 `startMiniProgram(appId, entry?)`。Android、iOS 和 Harmony 宿主通过各自的 `MpPlatform.startMiniProgram` 包装容器。宿主先完成 SDK 设备配置，让 SDK 执行设备登记、分发启动检查和票据登记，再打开容器。将已通过授权的规范 `app_id` 和入口传给容器，把 `__mpt` 注入当次启动参数。容器销毁或启动失败后，用同一个 `app_id` 调用 `close_launch_ticket`。清单 URL、启动票据和含票据的入口均属于凭据，应避开日志、地址栏和分享链接。

iOS 宿主保留 `startMiniProgram` 返回的 `MpMiniProgramLaunch`，并通过 `bindApp(hostUserToken:)` 将账号绑定到该次准入。传入映射宿主的用户令牌，或让已配置的 SDK 使用其账号与令牌提供者。宿主在初始化时可传入 `PlatformConsentUi`，开发者授权需要向用户确认时交由该受信回调处理。

## 离线启动

分发传输不可用时，SDK 按宿主、平台源和设备读取最近在线决策。放行决定可用 24 小时，且受原授权到期时间限制。离线计划带 `from_cache=true`，SDK 为这一次启动登记新票据。原生宿主应按规范应用 ID 和计划中的版本选用已安装包。Web 宿主使用同一平台和版本下已验证的资源地址，浏览器还需要能够读取这些资源。资源不可用时结束本次启动并撤销票据。

下架和暂停决定持续拒绝，直到在线检查改写它们。首次离线、已有放行过期或系统时钟倒退时，按无可用离线授权处理。

Android 的 `startMiniProgram` 在缺少有效离线授权时返回 `9001`，宿主错误原因为 `launch_offline_no_cache`。原生调用方可用 `prepareLaunchWithDetails` 取得 `LaunchCheckError.Platform` 的整数错误码，原有 `prepareLaunch` 继续返回 `SdkError`。生成的绑定与对应版本的原生库一起构建。

## 启动拒绝和卸载

`9018 LaunchRefused` 由宿主启动调用返回，详情包含 `reason` 和 `action`。`keep` 保留本地安装包。`uninstall` 按规范应用 ID 调用平台的容器卸载 API，清除用户数据由宿主单独决定。Harmony 在同一队列串行执行安装与卸载。Web 清除相应的宿主清单记录。宿主记录卸载失败并继续向启动调用方返回原有的 `LaunchRefused`。

## 桌面 Rust 示例

示例从已配置设备的 `MpSdk` 取得启动计划，并接收宿主自己的包卸载回调。调用方拿到允许计划后选择在线清单或已安装包。拒绝时可以通过 `downcast_ref::<LaunchRefused>()` 读取原因、动作和本地化键。

```rust,no_run
use mp_sdk_core::{mini_updates::{LaunchPlan, LaunchRefused}, MpSdk, SdkError};
use std::error::Error;

/// Check authorization before choosing the desktop container's package source.
async fn authorize_desktop_launch(
    sdk: &MpSdk,
    app_id: &str,
    uninstall: impl AsyncFn(&str) -> Result<(), SdkError>,
) -> Result<LaunchPlan, Box<dyn Error>> {
    match sdk.prepare_launch(app_id).await?.require_allowed() {
        Ok(plan) => Ok(plan),
        Err(refusal) => {
            if refusal.details.action.as_deref() == Some("uninstall") {
                // The caller supplies the canonical app ID if the SDK has no alias mapping.
                let canonical_id = refusal.app_id.as_deref().unwrap_or(app_id);
                if let Err(error) = uninstall(canonical_id).await {
                    tracing::warn!(code = error.error_code(), "local package uninstall failed");
                }
            }
            Err(Box::new(refusal))
        }
    }
}

/// Convert the structured refusal to the fields a desktop host can display.
fn refusal_message<'a>(
    error: &'a (dyn Error + 'static),
) -> Option<(i32, &'static str, Option<&'a str>)> {
    let refusal = error.downcast_ref::<LaunchRefused>()?;
    Some((LaunchRefused::CODE, LaunchRefused::ERROR_KEY, refusal.details.reason.as_deref()))
}
```
