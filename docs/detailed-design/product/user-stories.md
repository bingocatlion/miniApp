# 用户故事与验收标准

> 版本 0.1 / 状态 草案 / 关联：架构 C、E、G、H、I、J、K、L 节；`api/catalog.md`；`db/state-machines.md`；`frontend/consoles.md`
> 格式 `[参: agent-base docs/agent-base/product/_template.md]`：故事 `US-<模块>-NN`，验收 `AC-<模块>-NN`（单行 GIVEN / WHEN / THEN，引用 catalog 方法 ID 与状态转换）。状态转换写作 `SM§<节>:from→to`（指 `db/state-machines.md`）。错误码写数字（`_conventions/error-codes.md`）。
> 角色名用 E 节规范名。`Admin+` = DeveloperOwner、DeveloperAdmin；`Editor+` = 再加 DeveloperEditor；`Viewer+` = 再加 DeveloperViewer。租户面 `TenantAuditor+` = 全部五个租户角色（TenantOwner、TenantAdmin、TenantReviewer、TenantHostAdmin、TenantAuditor），catalog 的 `TenantAdmin` 列含 TenantOwner，`TenantHostAdmin+` = TenantHostAdmin、TenantAdmin、TenantOwner（`api/catalog.md` 头部）。

模块代号：TNT 租户开通、HOST 宿主 App、ORG 开发者组织、APP 小程序登记、VER 版本上传、REV 审核、REL 发布 / 灰度 / 回滚、LST 上下架、OAC OAuth 客户端与开发者服务器、EUA 终端用户授权与我的授权、CAP 文件 / 媒体 / 存储能力、IM 客服会话、SRCH 搜索、ANA 统计、AUD 审计、I18N 国际化、SET 设置与品牌。

## 1. TNT 租户开通

- **US-TNT-01** 作为潜在租户，我想在官网提交企业申请，以便开通平台。
- **US-TNT-02** 作为 PlatformAdmin，我想审批申请并自动建租户、邀请 Owner，以便减少手工开通。
- **US-TNT-03** 作为 PlatformAdmin / PlatformFinance，我想设置租户套餐，以便控制配额。
- **US-TNT-04** 作为 PlatformSecurity，我想封禁违规租户（第二审批），以便止损。
- **US-TNT-05** 作为 TenantOwner，我想激活账号并首次登录设置 MFA，以便安全接管租户。

验收：
- **AC-TNT-01** GIVEN 官网申请表填写完整且验证码正确 WHEN 提交 THEN 返回成功、运营后台 `tenant-applications` 出现待处理行（`public.tenant_applications.create`）
- **AC-TNT-02** GIVEN 同一邮箱 24h 内已提交 WHEN 再次提交 THEN 返回 1005 并提示稍后（`public.tenant_applications.create`）
- **AC-TNT-03** GIVEN 待处理申请 WHEN PlatformAdmin 批准 THEN 建租户 `state=pending` 并向 `owner_email` 发邀请（`admin.tenant_applications.decide`；SM§5:—→pending）
- **AC-TNT-04** GIVEN pending 租户 WHEN Owner 接受邀请并完成 TOTP 登记 THEN 租户 `active`（`auth.mfa.enroll`；SM§5:pending→active）
- **AC-TNT-05** GIVEN pending 租户 WHEN 其成员调用任意租户接口 THEN 返回 1303（SM§5）
- **AC-TNT-06** GIVEN 套餐 `max_miniapps=20` 已用 20 WHEN 开发者登记第 21 个 THEN 返回 1304 且 `details.quota.name=max_miniapps`（`admin.tenants.plan.set`、`dev.apps.create`）
- **AC-TNT-07** GIVEN PlatformAdmin 发起封禁 WHEN 提交 THEN 返回 3902 与 `approval_id`，租户仍 active（`admin.tenants.suspend`；SM§8:—→pending）
- **AC-TNT-08** GIVEN 待审批封禁 WHEN 发起人本人批准 THEN 拒绝；WHEN 另一 PlatformAdmin / Security 批准 THEN 租户 suspended、所有面返回 1301、分发清单返回 3301、`dist.launch.check` 返回 `allowed=false, reason=suspended`（`admin.approvals.approve`；SM§5:active→suspended）

边界：申请邮箱已是现有租户 Owner → 仍可建新租户（不同租户独立账号域）；审批 24h 未处理 → `expired`，需重新发起。
非目标：v1 不做计费、在线支付、自助升级套餐（D7）。

## 2. HOST 宿主 App

- **US-HOST-01** 作为 TenantAdmin，我想登记宿主 App（平台、包名 / BundleId、用户来源），以便接入 dimina SDK。
- **US-HOST-02** 作为 TenantHostAdmin，我想签发 / 轮换 / 吊销 Host Key，以便安全调用分发面。
- **US-HOST-03** 作为 TenantHostAdmin，我想批准小程序上架到本宿主，以便控制白名单。

验收：
- **AC-HOST-01** GIVEN 套餐 `max_host_apps=1` 已有 1 个 WHEN 再登记 THEN 1304（`tenant.host_apps.create`）
- **AC-HOST-02** GIVEN 宿主 App WHEN 签发 Key THEN 响应含 `host_key` 与 `secret`，之后任何读取接口都不再返回 secret（`tenant.host_apps.keys.create`）
- **AC-HOST-03** GIVEN active Key WHEN 轮换 THEN 新 Key active、旧 Key `rotating` 7 天且签名仍通过；7 天后旧 Key 签名的 SDK 请求（`dist.launch.check` 等）返回 3400（`tenant.host_apps.keys.rotate`；SM§6:active→rotating→revoked）
- **AC-HOST-04** GIVEN Key 被吊销 WHEN 宿主 SDK 以该 Key 签名调用 `dist.launch.check` THEN 3400（`tenant.host_apps.keys.revoke`；SM§6:active→revoked）
- **AC-HOST-05** GIVEN 头签名时间戳偏差 > 300s WHEN SDK 调 `dist.launch.check` / `dist.device.register` THEN 3401；清单 GET 只校验 `mt` 令牌，附带的 `ts`/`sign` 不校验（R26）（`dist.manifest.get`）
- **AC-HOST-09** GIVEN 设备首次登记 WHEN `dist.device.register` THEN 返回 `manifest_token`（`mpmt_`，30 天）；到期前 7 天 `dist.manifest_token.rotate` 换新，新旧令牌并存 7 天都能拉清单；令牌吊销或过期后清单返回 3404（`dist.manifest_token.rotate`）
- **AC-HOST-06** GIVEN 开发者申请绑定 WHEN TenantHostAdmin 批准 THEN 绑定 `approved`，发布门禁 `host_binding` 通过（`tenant.host_bindings.decide`；SM§4）
- **AC-HOST-07** GIVEN TenantHostAdmin 只被授予宿主 a1 WHEN 操作 a2 的 Key THEN 1103（`tenant.host_apps.keys.*`）
- **AC-HOST-08** GIVEN 宿主被暂停 WHEN 拉清单或 `dist.launch.check` THEN 3403，且该宿主全部清单令牌被吊销（`tenant.host_apps.suspend`）

非目标：宿主 App 的商店发布、宿主侧推送证书托管。

## 3. ORG 开发者组织

- **US-ORG-01** 作为 DeveloperAccount，我想注册并验证邮箱，以便登录开发者平台。
- **US-ORG-02** 作为 DeveloperAccount，我想创建组织并申请加入某租户，以便开发小程序。
- **US-ORG-03** 作为 TenantAdmin，我想审批组织入驻、封禁 / 解封组织，以便管理开发者生态。
- **US-ORG-04** 作为 DeveloperAdmin，我想邀请成员并分配角色，以便协作。
- **US-ORG-05** 作为 DeveloperOwner，我想转让所有权或删除组织，以便交接。

验收：
- **AC-ORG-01** GIVEN 注册后未验证邮箱 WHEN 登录 THEN 允许登录但仅能访问验证提示页（`auth.register`、`auth.verify_email`）
- **AC-ORG-02** GIVEN 已登录 WHEN 创建组织 THEN 组织 `pending`、创建者为 Owner，租户管理平台入驻队列出现该组织（`dev.orgs.create`、`tenant.developer_orgs.list`）
- **AC-ORG-03** GIVEN 组织 pending WHEN 登记小程序 THEN 1103 并提示等待入驻审批（`dev.apps.create`）
- **AC-ORG-04** GIVEN 租户 `max_orgs` 已满 WHEN TenantAdmin 批准 THEN 1304（`tenant.developer_orgs.approve`）
- **AC-ORG-05** GIVEN DeveloperAdmin WHEN 邀请他人为 admin THEN 1103（授 admin 仅 Owner）（`dev.members.invite`）
- **AC-ORG-06** GIVEN 邀请超过 7 天 WHEN 接受 THEN 1002（`dev.invites.accept`）
- **AC-ORG-07** GIVEN 席位 `max_seats` 已满 WHEN 接受邀请 THEN 1304（`dev.invites.accept`）
- **AC-ORG-08** GIVEN 组织下仍有 `state≠tombstoned` 的小程序 WHEN Owner 删除组织 THEN 1001，`details.reason=org_has_apps`、`details.apps[]` 列出小程序（`dev.orgs.delete`；`services/mp-developer.md` 守卫）
- **AC-ORG-09** GIVEN 组织被封禁 WHEN 其成员调用任意 mutation THEN 1103，已上线小程序清单不受影响（`tenant.developer_orgs.suspend`）
- **AC-ORG-10** GIVEN 两人同时改组织资料 WHEN 后者提交旧 revision THEN 3901（`dev.orgs.update`）

边界：同一账号可属于多个租户的多个组织；Owner 不能被移除，只能转让。非目标：实名认证接第三方（v1 只收资料，人工审）。

## 4. APP 小程序登记

- **US-APP-01** 作为 DeveloperEditor，我想登记小程序（名称、类目、图标、多语言名称），以便获得 appId。
- **US-APP-02** 作为 DeveloperAdmin，我想轮换 AppSecret，以便处理泄露。
- **US-APP-03** 作为 DeveloperEditor，我想申请能力与 scope，以便使用文件、手机号等。

验收：
- **AC-APP-01** GIVEN Editor WHEN 登记 THEN 返回 `app_id`（`mp_app_` 前缀）与 `app_secret`（仅此一次），`state=draft`（`dev.apps.create`；SM§3:—→draft）
- **AC-APP-02** GIVEN 同租户已有同名 WHEN 登记 THEN 3002（`dev.apps.create`）
- **AC-APP-03** GIVEN `app_alias` 不匹配 `^[a-z][a-z0-9_]{3,31}$` WHEN 登记 THEN 1001 `details.fields[app_alias]`
- **AC-APP-04** GIVEN 套餐 `max_locales=1` WHEN 写第二种语言名称 THEN 1304（`dev.apps.i18n.put`）
- **AC-APP-05** GIVEN Admin WHEN 轮换 secret THEN 旧 secret 立即失效，`code2session` 用旧 secret 返回 3410（`dev.apps.secret.rotate`、`dist.auth.code2session`）
- **AC-APP-06** GIVEN 能力申请已提交 WHEN 租户裁决批准 THEN `miniapp.capabilities` 增加，门禁 `capabilities_approved` 通过（`dev.apps.capabilities.request`、`tenant.apps.capabilities.decide`）
- **AC-APP-07** GIVEN Viewer WHEN 打开详情 THEN 危险动作按钮禁用并显示所需角色、其余 mutation 按钮隐藏（`frontend/consoles.md` §5.2）；直接调接口 1103（`dev.apps.update`）

非目标：小程序转移组织、跨租户共享 appId。

## 5. VER 版本上传

- **US-VER-01** 作为 DeveloperEditor，我想上传 `dmcc build` 产物 zip，以便生成开发版。
- **US-VER-02** 作为开发者，我想看到校验报告（结构、appId、大小、静态扫描），以便修复问题。
- **US-VER-03** 作为开发者，我想下载已上传包，以便复现。

验收：
- **AC-VER-01** GIVEN 合法包 WHEN 上传 THEN 响应 `state=validating`，校验完成后 `dev`，`scan_report` 完整；小程序首版后 `draft→active`（`dev.versions.upload`；SM§1:—→validating→dev；SM§3:draft→active）
- **AC-VER-02** GIVEN 包缺 `main/logic.js` WHEN 校验 THEN `invalid`，`details.violations` 含 `main/logic.js`（3100；SM§1:validating→invalid）
- **AC-VER-03** GIVEN 主包 5 MB、基础版上限 4 MB WHEN 上传 THEN 3101
- **AC-VER-04** GIVEN `project.config.json.appid` 与 appId 和别名都不同 WHEN 校验 THEN 3102
- **AC-VER-05** GIVEN 包含禁用 API 调用 WHEN 静态扫描 THEN 3105 并给出文件与行
- **AC-VER-06** GIVEN 同一 `request_id` 重放上传 WHEN 服务端已处理 THEN 返回原 `version_ref` 且头 `X-Idempotent-Replay: true`
- **AC-VER-07** GIVEN 上传中网络中断 WHEN 用同一 `request_id` 重试 THEN 不产生重复版本
- **AC-VER-09** GIVEN 包 > 20 MB 且 ≤ 套餐 `max_total_pkg_mb` WHEN 开发者上传 THEN 走分片：`dev.versions.upload_sessions.create` → 各片 PUT → `dev.versions.upload_sessions.complete` 返回 `{version_ref, state:'validating'}`；缺片 complete → 1603（SM§9）
- **AC-VER-10** GIVEN 分片会话 open WHEN 开发者取消 THEN `dev.versions.upload_sessions.abort` 使会话 `aborted`，无版本行残留（SM§9:open→aborted）
- **AC-VER-08** GIVEN Editor WHEN 下载包 THEN 302 到签名 URL，URL 有效期 ≤ 10 分钟（`dev.versions.download`）

边界：小程序 suspended 时上传 3001。非目标：在线编译、IDE（C 节不做）。

## 6. REV 审核（租户 / 平台）

- **US-REV-01** 作为 DeveloperEditor，我想提交开发版审核、必要时撤回，以便上线。
- **US-REV-02** 作为 TenantReviewer，我想领取、按模板 checklist 审核并通过 / 驳回，以便把关质量。
- **US-REV-03** 作为 PlatformReviewer，我想复核被抽中或全量要求的版本，以便合规。
- **US-REV-04** 作为开发者，我想看到两级审核的结果与原因，以便修改。

验收：
- **AC-REV-01** GIVEN `review_mode=tenant_then_platform` WHEN 提交 THEN 版本 `tenant_review`，review `pending`，`due_at` 设置（`dev.versions.submit_review`；SM§1:dev→tenant_review）
- **AC-REV-02** GIVEN `review_mode=platform_only` WHEN 提交 THEN 直接 `platform_review`（SM§1:dev→platform_review）
- **AC-REV-03** GIVEN 同小程序已有版本在审 WHEN 提交另一版本 THEN 3103（SM§1 守卫）
- **AC-REV-04** GIVEN 声明能力超出套餐 WHEN 提交 THEN 3004
- **AC-REV-05** GIVEN review pending WHEN 审核员未领取直接裁决 THEN 3204（`tenant.reviews.decide`）
- **AC-REV-06** GIVEN 审核员是该版本提交人 WHEN 领取或裁决 THEN 3202（SM§2）
- **AC-REV-07** GIVEN A 已领取 WHEN B 领取 THEN 拒绝；GIVEN 领取超过 2h 未裁决 THEN 自动释放为 pending（`tenant.reviews.claim`；SM§2:claimed→pending）
- **AC-REV-08** GIVEN checklist 必填项未勾 WHEN 裁决 THEN 1001
- **AC-REV-09** GIVEN 抽审比例 20% 且 `hash(version_id)%100<20` WHEN 租户通过 THEN 版本 `platform_review`；否则 `approved`（SM§1:tenant_review→platform_review/approved）
- **AC-REV-10** GIVEN 驳回 WHEN 提交 THEN `rejected`、原因必填、开发者收到通知与 Webhook `review.decided`（SM§1:*_review→rejected）
- **AC-REV-11** GIVEN 已裁决 WHEN 再次裁决 THEN 3201
- **AC-REV-12** GIVEN review 未裁决 WHEN 提交人撤回 THEN 版本回 `dev`、review `withdrawn`（`dev.versions.withdraw`；SM§1:tenant_review→dev）
- **AC-REV-13** GIVEN 超过 `due_at` WHEN 到期任务运行 THEN review 标 `expired` 并通知升级，状态不变、仍可裁决（SM§2）
- **AC-REV-14** GIVEN 平台复核员 WHEN 裁决通过 THEN `approved`（`admin.reviews.decide`；SM§1:platform_review→approved）

非目标：审核员与开发者在线对话（v1 用驳回原因 + 新版本）；自动化 AI 审核。

## 7. REL 发布 / 灰度 / 回滚

- **US-REL-01** 作为 DeveloperAdmin，我想以 1–99% 灰度发布已通过版本，以便控制风险。
- **US-REL-02** 作为 DeveloperAdmin，我想逐步提高比例至全量，以便完成上线。
- **US-REL-03** 作为 DeveloperAdmin，我想一键回滚到上个稳定版本，以便止损。
- **US-REL-04** 作为宿主 App，我想按设备稳定分桶拿到 candidate 或 stable，以便灰度一致。

验收：
- **AC-REL-01** GIVEN approved 版本且门禁全过 WHEN 以 ratio=10 发布 THEN 铸新 `version_code`、candidate 槽 10%、版本 `gray`（`dev.releases.create`；SM§1:approved→gray）
- **AC-REL-02** GIVEN 无已批准宿主绑定 WHEN 发布 THEN 3300 且 `details.gates` 含 `host_binding`（SM§4）
- **AC-REL-03** GIVEN 当前 ratio=50 WHEN 调整为 30 THEN 3303（`dev.releases.rollout`）
- **AC-REL-04** GIVEN gray WHEN 调整为 100 THEN candidate 升 stable、旧 stable 版本 `superseded`、首次全量时 `listing=listed`（SM§1:gray→online；SM§3:unlisted→listed）
- **AC-REL-05** GIVEN 设备 d、ratio=10 WHEN 多次拉清单 THEN 结果一致；`xxh64(device_hash‖miniapp_id)%100<10` 的设备拿 candidate（`dist.manifest.get`）
- **AC-REL-06** GIVEN 首次灰度且无 stable WHEN 未命中设备拉清单 THEN 3302 `details.reason=not_in_rollout`
- **AC-REL-07** GIVEN online v5（vc=105）、上一个 stable v4 WHEN 回滚 THEN 用 v4 包铸新 vc=106 的 stable，v5 release `rolled_back`，candidate 清空，dimina 因 vc 更高而下载（`dev.releases.rollback`；SM§1:online→rolled_back）
- **AC-REL-08** GIVEN 不存在可回滚版本 WHEN 回滚 THEN 3103
- **AC-REL-09** GIVEN 两个 Admin 并发发布 WHEN 后者提交 THEN 3901（行锁串行）
- **AC-REL-10** GIVEN DeveloperEditor WHEN 发布 THEN 按钮禁用且接口 1103
- **AC-REL-11** GIVEN 宿主上报 `X-Dimina-Version` 低于 `minDimina` WHEN `dist.launch.check` THEN `allowed=false, reason=dimina_too_old`；拉清单 THEN 3302 `reason=dimina_too_old`

非目标：按地域 / 用户属性定向灰度；A/B 实验。

## 8. LST 上下架

- **US-LST-01** 作为 DeveloperAdmin，我想主动下架 / 重新上架，以便处理问题。
- **US-LST-02** 作为 TenantAdmin，我想强制下架 / 恢复本租户小程序，以便治理。
- **US-LST-03** 作为 PlatformSecurity / PlatformAdmin，我想跨租户强制下架，以便合规。

验收：
- **AC-LST-01** GIVEN listed WHEN 开发者下架 THEN `delisted`、版本 `offline`、清单返回 3301、`dist.launch.check` 返回 `allowed=false, reason=delisted, action=keep`，已装设备无法启动（`dev.apps.delist`；SM§3:listed→delisted；R27）
- **AC-LST-08** GIVEN 租户或平台强制下架 WHEN 设备下次启动 THEN `dist.launch.check` 返回 `allowed=false, action=uninstall`，SDK 调 dimina `uninstallMiniProgram`；设备离线时沿用缓存的拒绝结果（不过期）（`tenant.apps.force_offline`、`admin.apps.force_offline`）
- **AC-LST-02** GIVEN tenant_offline WHEN 开发者重新上架 THEN 3103 `details{from:'tenant_offline', action:'relist'}`，页面显示 `listing_reason`（`dev.apps.relist`）
- **AC-LST-03** GIVEN listed WHEN TenantAdmin 强制下架未填原因 THEN 1001；填写后 `tenant_offline`（`tenant.apps.force_offline`）
- **AC-LST-04** GIVEN PlatformAdmin 或 PlatformSecurity 强制下架 WHEN 提交 THEN 3902 待第二审批（平台强制下架属 SM§8 高危动作，发起人不限角色一律双人）；另一具备角色者批准后 `platform_offline`（`admin.apps.force_offline`、`admin.approvals.approve`；SM§8）
- **AC-LST-05** GIVEN platform_offline WHEN TenantAdmin 恢复 THEN 1103（`tenant.apps.restore`）
- **AC-LST-06** GIVEN 下架 WHEN 完成 THEN 搜索索引 60s 内移除，Webhook `app.listing_changed` 发出

- **AC-LST-07** GIVEN TenantAdmin WHEN 设置推荐位 `home_top` 的 items THEN 宿主 `dist.apps.list?featured=home_top` 按 `order` 返回；含非本租户或未 listed 的 app_id → 1001（`tenant.featured.set`、`tenant.featured.list`）

非目标：推荐位的自动排序与个性化（v1 仅人工配置 `tenant.featured.*`）。

## 9. OAC OAuth 客户端与开发者服务器

- **US-OAC-01** 作为 DeveloperAdmin，我想配置 redirect、域名白名单、IP 白名单、认证方式，以便服务器对接。
- **US-OAC-02** 作为 DeveloperAdmin，我想轮换 client_secret，以便处理泄露。
- **US-OAC-03** 作为 DeveloperAdmin，我想配置 Webhook、测试与重投，以便接收事件。
- **US-OAC-04** 作为开发者服务器，我想用 code + verifier 换 token 并查询用户，以便登录态打通。

验收：
- **AC-OAC-01** GIVEN `allowed_domains.request` 不含 `api.foo.com` WHEN 小程序 `mp.request` 访问 THEN 3416（`dev.oauth_client.update`）
- **AC-OAC-02** GIVEN 基础版 WHEN 打开认证方式下拉 THEN `private_key_jwt` 选项禁用；绕过前端直接提交 THEN 1304 且 `details.quota.name=auth_tier`（`dev.oauth_client.update`）
- **AC-OAC-03** GIVEN sandbox 与 production 两套配置 WHEN 轮换 sandbox secret THEN production 不受影响（`dev.oauth_client.secret.rotate`）
- **AC-OAC-04** GIVEN Webhook URL WHEN 测试 THEN 收到 `ping`，头含 `X-MP-Signature: t=,v1=` 可用 secret 验证（`dev.oauth_client.webhook.test`）
- **AC-OAC-05** GIVEN 接收端连续失败 WHEN 6 次重试后 THEN delivery `failed`；连续 50 次失败 THEN Webhook `disabled` 并通知（`dev.webhooks.deliveries.list`）
- **AC-OAC-06** GIVEN failed delivery WHEN 重投 THEN 新尝试使用原 `event_id`（`dev.webhooks.deliveries.redeliver`）
- **AC-OAC-07** GIVEN 有效 code + 正确 verifier WHEN 换 token THEN 返回 access / refresh / id_token；同一 code 第二次 THEN 3411 且吊销已签发 token 族（`oauth.token`；SM§7）
- **AC-OAC-08** GIVEN refresh 已被使用 WHEN 再次使用旧 refresh THEN 3415、整族吊销、Webhook `authorization.revoked(reason=refresh_reuse)`（SM§7）
- **AC-OAC-09** GIVEN 服务器 IP 不在 `ip_allowlist` WHEN 调 token 端点 THEN 3410
- **AC-OAC-10** GIVEN 兼容接口 WHEN `code2session` THEN 返回 openid、session_key（`dist.auth.code2session`）

非目标：开发者自带 IdP 联邦；OAuth 设备码流。

## 10. EUA 终端用户授权与我的授权

- **US-EUA-01** 作为终端用户，我想在首次使用某 scope 时看到同意页，以便知情授权。
- **US-EUA-02** 作为终端用户，我想在"我的授权"查看并撤销授权，以便管理隐私。
- **US-EUA-03** 作为 TenantAdmin，我想封禁终端用户、撤销其授权，以便风控。
- **US-EUA-04** 作为开发者，我想看到授权统计与按 openid 查询，以便排查。

验收：
- **AC-EUA-01** GIVEN 未授权 `phone` WHEN 小程序请求 THEN `consent_required` 并展示 scope 标题与说明（`oauth.authorize`）
- **AC-EUA-02** GIVEN 用户勾选部分 scope WHEN 同意 THEN code 只覆盖勾选 scope（`oauth.authorize.consent`）
- **AC-EUA-03** GIVEN 已授权 WHEN `prompt=none` 再请求 THEN 直接返回 code
- **AC-EUA-04** GIVEN 用户在 H5 撤销某小程序 WHEN 完成 THEN 该 (user, app) 所有 token 立即失效、`open.users.get` 返回未授权、Webhook `authorization.revoked`（`open.authorizations.revoke`；SM§7 consent→revoked）
- **AC-EUA-05** GIVEN 租户禁用 scope `phone` WHEN 小程序请求 THEN 3412，已有 phone 授权被撤销（`tenant.auth_policy.update`）
- **AC-EUA-06** GIVEN 用户被封禁 WHEN 宿主签发 host session THEN 1200（`tenant.users.ban`、`dist.host_sessions.issue`），已有 token 经撤销链 R2 失效
- **AC-EUA-07** GIVEN 宿主用户退出 WHEN 宿主调用 revoke THEN 设备 token 族吊销（`dist.host_sessions.revoke`；SM§7 device_key）
- **AC-EUA-08** GIVEN 小程序 suspended WHEN 用户 token 访问开放 API THEN 3414（SM§3）
- **AC-EUA-09** GIVEN 开发者 Admin WHEN 按 openid 查询 THEN 只返回本小程序授权（`dev.authorizations.list`）
- **AC-EUA-10** GIVEN 宿主 `user_source=host` WHEN SDK 首次启动 THEN `dist.device.register` → `oauth.device.challenge` → `oauth.device.session(host_user_token)` 得到 `mpdv_` 设备会话（24h）（`sdk/mp-sdk-core.md` §8）
- **AC-EUA-11** GIVEN 用户已绑定设备数 = `max_devices_per_user` WHEN 新设备 `oauth.device.session` 绑定该用户 THEN 1206，SDK `account_state=unbound`
- **AC-EUA-12** GIVEN 小程序已获 `openid` 授权 WHEN `mp.request({withToken:true})` 访问白名单域名 THEN SDK 用 `client_id=<app_id>.sdk` 静默授权并经 `oauth.token.device` 换得 `mpat_`（`aud=<app_id>.sdk`）附在请求头；开放 API 用该 token 访问缺 scope 的接口 → 3419
- **AC-EUA-13** GIVEN `source=native` 宿主 WHEN 用户在 SDK 登录页完成 OTP 登录 THEN 设备绑定用户（`oauth.native.otp`、`oauth.native.login`）；`oauth.session.logout` 后设备族吊销、设备公钥保留

非目标：用户数据导出（隐私导出见 `security/threat-model.md`，v1 人工处理）。

## 11. CAP 文件 / 媒体 / 存储能力

- **US-CAP-01** 作为小程序（经用户授权），我想分片上传文件并在开发者服务器读取，以便存储用户内容。
- **US-CAP-02** 作为 DeveloperAdmin，我想查看、删除用户文件元数据，以便治理。
- **US-CAP-03** 作为小程序，我想在端侧压缩图片 / 视频，以便节省流量。
- **US-CAP-04** 作为小程序，我想离线 KV 并跨设备同步，以便保存草稿。

验收：
- **AC-CAP-01** GIVEN `file.write` scope WHEN presign 后上传全部分片并 complete THEN `files` 行建立、配额累加（`open.files.presign`、`open.files.complete`；SM§9:open→completed）
- **AC-CAP-02** GIVEN 分片缺失 WHEN complete THEN 1603（SM§9）
- **AC-CAP-03** GIVEN 会话 24h 未完成 WHEN worker 运行 THEN `expired` 并 abort multipart（SM§9）
- **AC-CAP-04** GIVEN 小程序文件配额满 WHEN presign THEN 3700；单文件超套餐 THEN 3701
- **AC-CAP-05** GIVEN `allowed_domains.upload` 未配置 WHEN 小程序上传到外部域名 THEN 3416
- **AC-CAP-06** GIVEN Admin WHEN 删除文件 THEN 对象删除、配额回收、Webhook 无（`dev.files.delete`）
- **AC-CAP-07** GIVEN 移动端 WHEN 媒体压缩 THEN 使用系统编解码，不链接 FFmpeg（D14；SDK feature `media`）
- **AC-CAP-08** GIVEN 两设备离线修改同一 key WHEN 同步 THEN 以服务端接收时间判定后写入者胜，败方值写入本地 `appkv::v1::{app_id}::__conflict::{key}` 保留 7 天（`open.store.sync.push`、`open.store.sync.pull`；`sdk/mp-sdk-core.md` §10）

非目标：开发者自带对象存储（D11）；服务端转码队列（v1 仅端侧）。

## 12. IM 客服 / 通知会话（feature `im`，P7）

- **US-IM-01** 作为开发者服务器，我想向已授权用户发送客服消息与通知，以便服务用户。
- **US-IM-02** 作为终端用户，我想在宿主内收到并回复客服消息，以便沟通。

验收：
- **AC-IM-01** GIVEN 标准版且用户授权 `im.session` WHEN 发送 THEN 成功并计入月配额（`open.im.messages.send`）
- **AC-IM-02** GIVEN 未授权 `im.session` WHEN 发送 THEN 3801
- **AC-IM-03** GIVEN 基础版或 feature 关闭 WHEN 调用 THEN 3800
- **AC-IM-04** GIVEN 月配额用尽 WHEN 发送 THEN 3802
- **AC-IM-05** GIVEN 用户回复 WHEN 投递 THEN Webhook `im.message.received`

非目标：群组、媒体消息、已读撤回（企业版后续）；P2P / E2EE（D15、D16）。

## 13. SRCH 搜索

- **US-SRCH-01** 作为终端用户，我想在宿主内按关键词搜索已上架小程序，以便发现。
- **US-SRCH-02** 作为租户 / 开发者，我想检索小程序、组织、版本，以便管理。

验收：
- **AC-SRCH-01** GIVEN 宿主 a1 WHEN 搜索 THEN 只返回本租户且绑定到 a1 的 listed 小程序，带高亮（`dist.search`）
- **AC-SRCH-02** GIVEN 用户输入含过滤表达式 `tenant_id:other` WHEN 搜索 THEN 当作纯文本处理，不跨租户（`filter_safety`）
- **AC-SRCH-03** GIVEN 搜索引擎不可用 WHEN 搜索 THEN 3501，`retryable`
- **AC-SRCH-04** GIVEN `SEARCH_ENGINE=none` WHEN 搜索 THEN 3500
- **AC-SRCH-05** GIVEN 标准版 + `lang=en-US` WHEN 搜索英文名 THEN 命中 i18n 名称（`dev.search`、`tenant.search`）
- **AC-SRCH-06** GIVEN PlatformOps WHEN 重建租户索引 THEN 任务完成前旧索引继续服务（`admin.search.indexes.rebuild`）

非目标：向量检索在企业版之外开放；个性化排序。

## 14. ANA 统计分析

- **US-ANA-01** 作为开发者，我想看 DAU / MAU / 启动 / 更新漏斗 / 版本分布，按宿主拆分，以便评估版本。
- **US-ANA-02** 作为 TenantAdmin / TenantAuditor，我想看租户看板并导出 CSV，以便汇报。
- **US-ANA-03** 作为 PlatformOps，我想切换分析后端并补数，以便扩容。

验收：
- **AC-ANA-01** GIVEN 宿主上报 500 条事件 WHEN 批量提交 THEN 成功；501 条 THEN 1001（`dist.events.batch`）
- **AC-ANA-02** GIVEN 基础版 WHEN 查询 30 天前数据 THEN 只返回 7 天内（`dev.analytics.query`）
- **AC-ANA-03** GIVEN 导出 WHEN 提交 THEN 返回异步任务，完成后通知下载（`tenant.analytics.export`）
- **AC-ANA-04** GIVEN 后端不可用 WHEN 查询 THEN 3601，看板保留上次数据
- **AC-ANA-05** GIVEN 切换 DuckDB → ClickHouse WHEN 发起 THEN 3902 待第二审批（`admin.analytics.backend.switch`）
- **AC-ANA-06** GIVEN 租户 A 账号 WHEN 查询 THEN 永不出现租户 B 数据（分区 `tenant_id`）

非目标：自定义漏斗编辑器、实时（秒级）看板。

## 15. AUD 审计

- **US-AUD-01** 作为 TenantAuditor，我想查看并导出本租户全部写操作，以便内审。
- **US-AUD-02** 作为 PlatformAuditor，我想全平台审计，以便合规。

验收：
- **AC-AUD-01** GIVEN 任一 mutation 成功 WHEN 查询审计 THEN 有记录：操作者、方法 ID、对象 ref、原因、`request_id`、前后 revision（SM 前言）
- **AC-AUD-02** GIVEN 审计记录 WHEN 包含密钥 / 手机号 THEN 已脱敏（scrubber）
- **AC-AUD-03** GIVEN TenantAuditor WHEN 调用 `tenant.analytics.export`、`tenant.audit.export`、`tenant.inbox.mark_read` 以外的任何 mutation THEN 1103
- **AC-AUD-04** GIVEN 导出 WHEN 提交 THEN 异步 CSV，导出本身写一条审计（`tenant.audit.export`、`admin.audit.export`）

非目标：审计记录修改 / 删除（只追加）。

## 16. I18N 国际化

- **US-I18N-01** 作为任意用户，我想控制台与错误提示按我的语言显示，以便理解。
- **US-I18N-02** 作为 TenantAdmin，我想覆盖部分词条，以便贴合品牌。
- **US-I18N-03** 作为 PlatformAdmin，我想热更新后端词条，以便修正翻译。

验收：
- **AC-I18N-01** GIVEN `Accept-Language: ja-JP` WHEN 出错 THEN `message` 为日文、`error_key` 不变（`api-conventions.md` §7）
- **AC-I18N-02** GIVEN 租户覆盖 `page.home.title` WHEN 成员登录 THEN 显示覆盖文案；`error.*` 不可覆盖（`tenant.i18n_overrides.put`）
- **AC-I18N-03** GIVEN 后端词条更新 WHEN 60s 内 THEN 新请求使用新文案（`admin.i18n.messages.*`）
- **AC-I18N-04** GIVEN 小程序有 en-US 名称 WHEN 宿主 `lang=en-US` 拉列表 THEN 返回英文名（`dist.apps.list`）

非目标：RTL 语言（v1 仅 zh-CN、en-US、ja-JP）。

## 17. SET 设置与品牌

- **US-SET-01** 作为 TenantOwner，我想在套餐范围内设置审核模式，以便匹配团队。
- **US-SET-02** 作为 TenantAdmin，我想设置 Logo、主色、语言、通知渠道、授权策略，以便品牌化。
- **US-SET-03** 作为 TenantOwner，我想绑定自定义域名，以便员工访问。
- **US-SET-04** 作为 TenantOwner，我想任免租户管理员 / 审核员 / 审计员，以便分工。

验收：
- **AC-SET-01** GIVEN TenantAdmin WHEN 改 `review_mode_override` THEN 1103；TenantOwner 改为套餐不允许的模式 THEN 1001（`tenant.settings.update`）
- **AC-SET-02** GIVEN 品牌主色与白字对比度 < 4.5 WHEN 保存 THEN 警告，前端自动选深色字（`frontend/consoles.md` §12）
- **AC-SET-03** GIVEN 添加域名 WHEN DNS TXT 验证通过 THEN 待运营激活证书；激活后访问该域名加载租户品牌（`tenant.domains.create`、`tenant.domains.verify`、`admin.domains.activate`、`public.tenant_branding.get`）
- **AC-SET-04** GIVEN 基础版 WHEN 添加域名 THEN 1304（`custom_domain`）
- **AC-SET-05** GIVEN TenantAdmin WHEN 任命 tenant_admin THEN 1103（Owner 任免 Admin）（`tenant.members.add`）
- **AC-SET-06** GIVEN 授权策略 `force_mfa_roles` 含该成员角色 WHEN 成员下次登录 THEN 1104 要求 TOTP（`tenant.auth_policy.update`）
- **AC-SET-07** GIVEN 任一控制台用户 WHEN 有新站内信 THEN `{dev,tenant,admin}.inbox.list?unread=true` 返回该条；`inbox.mark_read{all:true}` 后未读数为 0

非目标：租户自定义 issuer 域名的证书自动签发（ACME，P5 未决）。

## 附录 A. `permissions.json` 格式

文件 `docs/product/permissions.json`，格式参照 `[参: agent-base docs/agent-base/product/permissions.json]`（`$schema / roles / mutations / queries / routes`）并简化：

```text
{
  "$schema": "mp-platform/product/permissions@1",
  "catalogVersion": "<contract_release_id>",
  "roleSets": { "<名>": ["Role", ...] },          // 别名展开，生成时内联
  "roles":   { "<RoleId>": {"surface": "dev|tenant|ops|sdk|public", "label": "…"} },
  "methods": { "<方法 ID>": {"kind": "mutation|query", "roles": ["RoleId"|"@roleSet"], "conditions": ["…"], "secondApprover": ["RoleId"]?, "idempotent": bool } },
  "routes":  { "<surface>.<route key>": {"view": [...], "act": [...], "methods": [...]} }
}
```

规则：
1. `methods` 的键集合必须 **等于** catalog 方法 ID 集合（`scripts/dd/product-check.mjs` 校验，多一个少一个均失败）；斜杠合并写法（`dev.members.list / invite`）展开为独立 ID；`tenant.review_templates.*` 的 CRUD 展开为 `list/get/create/update/delete`；§8b 的 `{dev,tenant,admin}.inbox.*` 展开为三面各两条。`roles` 必须与 catalog“角色”列逐字对应（`TenantAdmin` 列 → `@TenantAdminPlus`，`TenantAuditor+` → `@TenantAll`，`TenantHostAdmin+` 与 `TenantAdmin / TenantHostAdmin` → `@TenantHostPlus`，`TenantReviewer / TenantAdmin` → `@TenantReviewers`，开发者面“成员 / Viewer+”→ `@DevMember`，“任意登录”→ `DeveloperAccount`），不得在此放宽或收紧。
2. `roles` 为 OR；`conditions` 为 AND 的服务端守卫说明（资源归属、状态），不参与 Casbin。
3. Casbin 策略 `p, <RoleId>, <tenant>, <方法 ID>, call` 与前端 `buttons[]` 都从这里生成；`auth.*` 与 `public.*`、`dist.*`、`oauth.*`、`open.*` 不进 Casbin（各自中间件鉴权），但仍列出以保证覆盖。
4. **ops 面**（`admin.*`）由生成器从 `api/catalog.md` §5 表格的"角色"列直接生成，本文件不手写；`secondApprover` 取"第二审批"标注。
5. `routes` 由 `frontend/consoles.md` §6 生成。

dev 与 tenant 面完整骨架（`roleSets` 展开前形式；覆盖 catalog §3、§4、§8b 中全部 `dev.*` / `tenant.*` 方法 ID，共 120 条，CI 用 `jq` 解析校验）：

```json
{
  "$schema": "mp-platform/product/permissions@1",
  "catalogVersion": "2026-10-30",
  "roleSets": {
    "DevMember": [
      "DeveloperOwner",
      "DeveloperAdmin",
      "DeveloperEditor",
      "DeveloperViewer"
    ],
    "DevEditorPlus": [
      "DeveloperOwner",
      "DeveloperAdmin",
      "DeveloperEditor"
    ],
    "DevAdminPlus": [
      "DeveloperOwner",
      "DeveloperAdmin"
    ],
    "TenantAll": [
      "TenantOwner",
      "TenantAdmin",
      "TenantReviewer",
      "TenantHostAdmin",
      "TenantAuditor"
    ],
    "TenantAdminPlus": [
      "TenantOwner",
      "TenantAdmin"
    ],
    "TenantReviewers": [
      "TenantOwner",
      "TenantAdmin",
      "TenantReviewer"
    ],
    "TenantHostPlus": [
      "TenantOwner",
      "TenantAdmin",
      "TenantHostAdmin"
    ]
  },
  "methods": {
    "dev.orgs.create": {
      "kind": "mutation",
      "roles": [
        "DeveloperAccount"
      ],
      "conditions": [
        "组织初始 pending，待 tenant.developer_orgs.approve"
      ],
      "idempotent": true
    },
    "dev.orgs.list": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ],
      "conditions": [
        "只返回本人为成员的组织"
      ]
    },
    "dev.orgs.get": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ],
      "conditions": [
        "本组织成员"
      ]
    },
    "dev.orgs.update": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "expected_revision"
      ],
      "idempotent": true
    },
    "dev.orgs.transfer_ownership": {
      "kind": "mutation",
      "roles": [
        "DeveloperOwner"
      ],
      "idempotent": true
    },
    "dev.orgs.delete": {
      "kind": "mutation",
      "roles": [
        "DeveloperOwner"
      ],
      "conditions": [
        "组织下无 state≠tombstoned 的小程序"
      ],
      "idempotent": true
    },
    "dev.members.list": {
      "kind": "query",
      "roles": [
        "@DevAdminPlus"
      ]
    },
    "dev.members.invite": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "role=admin 仅 Owner",
        "席位 max_seats 未满"
      ],
      "idempotent": true
    },
    "dev.members.change_role": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "授予/撤销 admin 仅 Owner",
        "不能改 Owner"
      ],
      "idempotent": true
    },
    "dev.members.remove": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "不能移除 Owner"
      ],
      "idempotent": true
    },
    "dev.invites.accept": {
      "kind": "mutation",
      "roles": [
        "DeveloperAccount"
      ],
      "conditions": [
        "token 7 天内有效",
        "邀请邮箱 = 当前账号邮箱"
      ],
      "idempotent": true
    },
    "dev.apps.create": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "组织 active",
        "max_miniapps"
      ],
      "idempotent": true
    },
    "dev.apps.list": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ]
    },
    "dev.apps.get": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ]
    },
    "dev.apps.update": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "expected_revision"
      ],
      "idempotent": true
    },
    "dev.apps.delete": {
      "kind": "mutation",
      "roles": [
        "DeveloperOwner"
      ],
      "conditions": [
        "SM§3 active/suspended→tombstoned 守卫"
      ],
      "idempotent": true
    },
    "dev.apps.i18n.put": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "max_locales"
      ],
      "idempotent": true
    },
    "dev.apps.secret.rotate": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "idempotent": true
    },
    "dev.apps.capabilities.request": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "idempotent": true
    },
    "dev.apps.host_bindings.request": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "idempotent": true
    },
    "dev.apps.host_bindings.list": {
      "kind": "query",
      "roles": [
        "@DevAdminPlus"
      ]
    },
    "dev.versions.upload": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "小程序 draft/active",
        "包 ≤ 20 MB 且 ≤ 套餐上限"
      ],
      "idempotent": true
    },
    "dev.versions.upload_sessions.create": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "小程序 draft/active",
        "size ≤ 套餐 max_total_pkg_mb"
      ],
      "idempotent": true
    },
    "dev.versions.upload_sessions.complete": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "会话创建人本人",
        "SM§9 open→completed"
      ],
      "idempotent": true
    },
    "dev.versions.upload_sessions.abort": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "会话创建人本人或 DevAdmin+"
      ],
      "idempotent": true
    },
    "dev.versions.list": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ]
    },
    "dev.versions.get": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ]
    },
    "dev.versions.download": {
      "kind": "query",
      "roles": [
        "@DevEditorPlus"
      ]
    },
    "dev.versions.submit_review": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "SM§1 dev→*_review 守卫",
        "expected_revision"
      ],
      "idempotent": true
    },
    "dev.versions.withdraw": {
      "kind": "mutation",
      "roles": [
        "@DevEditorPlus"
      ],
      "conditions": [
        "提交人本人或 DevAdmin+（SM§1）"
      ],
      "idempotent": true
    },
    "dev.reviews.get": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ]
    },
    "dev.releases.create": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "发布门禁 SM§4",
        "expected_revision"
      ],
      "idempotent": true
    },
    "dev.releases.rollout": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "ratio 不降低（3303）"
      ],
      "idempotent": true
    },
    "dev.releases.rollback": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "存在可回滚目标（SM§1）"
      ],
      "idempotent": true
    },
    "dev.releases.list": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ]
    },
    "dev.apps.delist": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "listing=listed"
      ],
      "idempotent": true
    },
    "dev.apps.relist": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "listing=delisted"
      ],
      "idempotent": true
    },
    "dev.oauth_client.get": {
      "kind": "query",
      "roles": [
        "@DevAdminPlus"
      ]
    },
    "dev.oauth_client.update": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "auth_tier 限制认证方式",
        "expected_revision"
      ],
      "idempotent": true
    },
    "dev.oauth_client.secret.rotate": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "idempotent": true
    },
    "dev.oauth_client.webhook.test": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "idempotent": false
    },
    "dev.webhooks.deliveries.list": {
      "kind": "query",
      "roles": [
        "@DevAdminPlus"
      ]
    },
    "dev.webhooks.deliveries.redeliver": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "conditions": [
        "沿用原 event_id"
      ],
      "idempotent": true
    },
    "dev.authorizations.stats": {
      "kind": "query",
      "roles": [
        "@DevAdminPlus"
      ]
    },
    "dev.authorizations.list": {
      "kind": "query",
      "roles": [
        "@DevAdminPlus"
      ]
    },
    "dev.analytics.query": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ],
      "conditions": [
        "窗口 ≤ 套餐 analytics_retention_days"
      ]
    },
    "dev.files.list": {
      "kind": "query",
      "roles": [
        "@DevAdminPlus"
      ]
    },
    "dev.files.delete": {
      "kind": "mutation",
      "roles": [
        "@DevAdminPlus"
      ],
      "idempotent": true
    },
    "dev.search": {
      "kind": "query",
      "roles": [
        "@DevMember"
      ],
      "conditions": [
        "本组织"
      ]
    },
    "dev.usage.get": {
      "kind": "query",
      "roles": [
        "@DevAdminPlus"
      ]
    },
    "dev.inbox.list": {
      "kind": "query",
      "roles": [
        "DeveloperAccount"
      ],
      "conditions": [
        "recipient = 本人"
      ]
    },
    "dev.inbox.mark_read": {
      "kind": "mutation",
      "roles": [
        "DeveloperAccount"
      ],
      "conditions": [
        "recipient = 本人"
      ],
      "idempotent": true
    },
    "tenant.dashboard.get": {
      "kind": "query",
      "roles": [
        "@TenantAll"
      ]
    },
    "tenant.host_apps.create": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "max_host_apps"
      ],
      "idempotent": true
    },
    "tenant.host_apps.list": {
      "kind": "query",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "TenantHostAdmin 仅 host_app_admin 授予的宿主"
      ]
    },
    "tenant.host_apps.get": {
      "kind": "query",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "TenantHostAdmin 仅 host_app_admin 授予的宿主"
      ]
    },
    "tenant.host_apps.update": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "expected_revision"
      ],
      "idempotent": true
    },
    "tenant.host_apps.suspend": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.host_apps.unsuspend": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.host_apps.keys.create": {
      "kind": "mutation",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "TenantHostAdmin 仅 host_app_admin 授予的宿主"
      ],
      "idempotent": true
    },
    "tenant.host_apps.keys.rotate": {
      "kind": "mutation",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "TenantHostAdmin 仅 host_app_admin 授予的宿主"
      ],
      "idempotent": true
    },
    "tenant.host_apps.keys.revoke": {
      "kind": "mutation",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "TenantHostAdmin 仅 host_app_admin 授予的宿主"
      ],
      "idempotent": true
    },
    "tenant.host_apps.keys.list": {
      "kind": "query",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "TenantHostAdmin 仅 host_app_admin 授予的宿主"
      ]
    },
    "tenant.host_bindings.list": {
      "kind": "query",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "TenantHostAdmin 仅本宿主"
      ]
    },
    "tenant.host_bindings.decide": {
      "kind": "mutation",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "TenantHostAdmin 仅本宿主"
      ],
      "idempotent": true
    },
    "tenant.developer_orgs.list": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.developer_orgs.get": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.developer_orgs.approve": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "max_orgs"
      ],
      "idempotent": true
    },
    "tenant.developer_orgs.suspend": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.developer_orgs.unsuspend": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.apps.list": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.apps.get": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.apps.force_offline": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "reason 必填"
      ],
      "idempotent": true
    },
    "tenant.apps.restore": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "listing=tenant_offline"
      ],
      "idempotent": true
    },
    "tenant.apps.suspend": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "reason 必填"
      ],
      "idempotent": true
    },
    "tenant.apps.unsuspend": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.apps.capabilities.decide": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.reviews.list": {
      "kind": "query",
      "roles": [
        "@TenantReviewers"
      ]
    },
    "tenant.reviews.get": {
      "kind": "query",
      "roles": [
        "@TenantReviewers"
      ]
    },
    "tenant.reviews.claim": {
      "kind": "mutation",
      "roles": [
        "@TenantReviewers"
      ],
      "conditions": [
        "非本人提交",
        "未被他人领取或领取超 2h"
      ],
      "idempotent": true
    },
    "tenant.reviews.release": {
      "kind": "mutation",
      "roles": [
        "@TenantReviewers"
      ],
      "conditions": [
        "领取人本人或 TenantAdmin+"
      ],
      "idempotent": true
    },
    "tenant.reviews.decide": {
      "kind": "mutation",
      "roles": [
        "@TenantReviewers"
      ],
      "conditions": [
        "decided_by=claimed_by",
        "非本人提交",
        "checklist 必填项",
        "expected_revision"
      ],
      "idempotent": true
    },
    "tenant.review_templates.list": {
      "kind": "query",
      "roles": [
        "@TenantReviewers"
      ]
    },
    "tenant.review_templates.get": {
      "kind": "query",
      "roles": [
        "@TenantReviewers"
      ]
    },
    "tenant.review_templates.create": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.review_templates.update": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.review_templates.delete": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.users.list": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.users.get": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.users.ban": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.users.unban": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.users.authorizations.list": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.users.authorizations.revoke": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.auth_policy.get": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.auth_policy.update": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "disabled_scopes ⊆ tenant_disableable",
        "expected_revision"
      ],
      "idempotent": true
    },
    "tenant.featured.list": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.featured.set": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "items[].app_id 为本租户 listed 小程序"
      ],
      "idempotent": true
    },
    "tenant.settings.get": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.settings.update": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "review_mode_override 仅 TenantOwner 且在套餐允许范围",
        "expected_revision"
      ],
      "idempotent": true
    },
    "tenant.domains.create": {
      "kind": "mutation",
      "roles": [
        "TenantOwner"
      ],
      "conditions": [
        "套餐 custom_domain"
      ],
      "idempotent": true
    },
    "tenant.domains.verify": {
      "kind": "mutation",
      "roles": [
        "TenantOwner"
      ],
      "idempotent": true
    },
    "tenant.domains.delete": {
      "kind": "mutation",
      "roles": [
        "TenantOwner"
      ],
      "idempotent": true
    },
    "tenant.i18n_overrides.list": {
      "kind": "query",
      "roles": [
        "@TenantAll"
      ]
    },
    "tenant.i18n_overrides.put": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "不可覆盖 error.*"
      ],
      "idempotent": true
    },
    "tenant.i18n_overrides.delete": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "idempotent": true
    },
    "tenant.host_apps.push_credentials.put": {
      "kind": "mutation",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "feature im"
      ],
      "idempotent": true
    },
    "tenant.host_apps.push_credentials.delete": {
      "kind": "mutation",
      "roles": [
        "@TenantHostPlus"
      ],
      "conditions": [
        "feature im"
      ],
      "idempotent": true
    },
    "tenant.members.list": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.members.add": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "授予 tenant_admin 仅 TenantOwner"
      ],
      "idempotent": true
    },
    "tenant.members.change_role": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "涉及 tenant_admin 仅 TenantOwner"
      ],
      "idempotent": true
    },
    "tenant.members.remove": {
      "kind": "mutation",
      "roles": [
        "@TenantAdminPlus"
      ],
      "conditions": [
        "不能移除 TenantOwner；移除 tenant_admin 仅 TenantOwner"
      ],
      "idempotent": true
    },
    "tenant.search": {
      "kind": "query",
      "roles": [
        "@TenantAll"
      ]
    },
    "tenant.analytics.query": {
      "kind": "query",
      "roles": [
        "@TenantAll"
      ]
    },
    "tenant.analytics.export": {
      "kind": "mutation",
      "roles": [
        "@TenantAll"
      ],
      "idempotent": true
    },
    "tenant.audit.list": {
      "kind": "query",
      "roles": [
        "@TenantAll"
      ]
    },
    "tenant.audit.export": {
      "kind": "mutation",
      "roles": [
        "@TenantAll"
      ],
      "idempotent": true
    },
    "tenant.usage.get": {
      "kind": "query",
      "roles": [
        "@TenantAdminPlus"
      ]
    },
    "tenant.inbox.list": {
      "kind": "query",
      "roles": [
        "@TenantAll"
      ],
      "conditions": [
        "recipient = 本人"
      ]
    },
    "tenant.inbox.mark_read": {
      "kind": "mutation",
      "roles": [
        "@TenantAll"
      ],
      "conditions": [
        "recipient = 本人"
      ],
      "idempotent": true
    },
    "tenant.tombstone.request": {
      "kind": "mutation",
      "roles": [
        "TenantOwner"
      ],
      "idempotent": true,
      "conditions": [
        "生成 approval，平台双人审批后执行 admin.tenants.tombstone"
      ]
    }
  }
}
```

ops 面：`admin.*` 全部条目由生成器读 `api/catalog.md` §5 生成（例：`admin.tenants.suspend` → `roles:[PlatformAdmin, PlatformSecurity]`，`secondApprover:[PlatformAdmin, PlatformSecurity]`，`conditions:["approved_by ≠ requested_by"]`）；`auth.*`、`public.*`、`dist.*`、`oauth.*`、`open.*` 条目 `roles` 分别为 `["Anonymous"|"@DevMember"|...]`、`["Anonymous"]`、`["HostApp"]`、`["EndUser"|"OAuthClient"]`、`["EndUser"|"OAuthClient"]`，同样由生成器填充。
