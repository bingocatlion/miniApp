# Owl 官网可点击原型（apps/website）

> 对象：`web/apps/website`（官网 + 账户 H5「我的授权」）。品牌对外统一为 **Owl**。
> 依据（按权威顺序）：`docs/mp-platform-架构与产品文档.source.md`（C、D、E、L、P、V、P27 节）、`docs/detailed-design/frontend/consoles.md`（§2、§6.4、§7.6、§9、§11、§12）、`docs/detailed-design/api/catalog.md`（§1、§7、§8）、`docs/detailed-design/product/user-stories.md`（§1 TNT、§10 EUA、§16 I18N、§17 SET），以及为核对限流和错误码而读到的 `services/mp-saas.md` §7、`services/mp-server.md` §14.7、`nfr/slo-capacity-limits.md`、`_conventions/error-codes.md`。
> 用法：用浏览器直接打开 `index.html`（支持 `file://`，不依赖网络、CDN 或外部字体）。有接口的页面右下角有紫色的「原型 · 状态切换」面板；也可以在 URL 后加 `?state=<名称>` 直接打开某个状态。

## 1. 页面清单

| 页面 | 路由名 | 文件 | 用途 | 对应 catalog 方法 ID | 对应用户故事编号 |
|---|---|---|---|---|---|
| 原型目录 | —（仅原型） | `index.html` | 站点地图、状态直达链接、评审提示 | — | — |
| 首页 | `home`（`/`） | `home.html` | 价值主张、三方关系、平台能力、三端截图（CSS 线框）、租户开通三步、开发者接入三步 | — | US-TNT-01（入口）、US-I18N-01（语言切换） |
| 套餐 | `pricing`（`/pricing`） | `pricing.html` | D 节三档套餐卡片 + 完整对比表（静态）；CTA 带 `?plan=` 跳到申请页 | —（§6.4 规定为静态） | US-TNT-03（套餐由运营设置，官网仅展示）、AC-TNT-06（配额超限说明） |
| 租户申请 | `apply`（`/apply`） | `apply.html` | 企业信息、联系人、意向套餐、备注、人机验证；提交后进入运营后台待开通 | `public.tenant_applications.create` | US-TNT-01、AC-TNT-01、AC-TNT-02 |
| 公告 | `announcements`（`/announcements`） | `announcements.html` | 平台公告列表（分页，点开看正文，无详情路由） | `public.announcements.list` | —（没有对应故事，见 §4 缺口 12） |
| 文档中心首页 | `docs`（`/docs/*`，VitePress 独立产物） | `docs.html` | 五大分区（宿主接入、小程序开发、CLI、API、审核规范）+ SDK / 工具下载入口 | — | US-I18N-01（文档多语言） |
| 文档文章样例 | `docs`（`/docs/…/quickstart`） | `docs-page.html` | 宿主接入快速开始：左侧导航、正文、右侧本页目录 | — | — |
| 我的授权 H5 | `account_authorizations`（`/account/authorizations`） | `account-authorizations.html` | 宿主 WebView 内查看并撤销对小程序的授权，移动端优先 | `open.users.me`、`open.authorizations.list`、`open.authorizations.revoke` | US-EUA-02、AC-EUA-04、AC-EUA-08（3414） |
| 404 | `404` | `404.html` | 未知路由 | — | — |
| 授权同意 / 登录（**参考稿，不属于官网路由**） | —（SDK UI Kit 原生页） | `consent.html` | 对照「我的授权」的上游：login_required、consent_required、部分勾选、拒绝、3412 | `oauth.authorize`、`oauth.authorize.consent`、`oauth.native.login` / `oauth.native.otp` | US-EUA-01、AC-EUA-01、AC-EUA-02、AC-EUA-05、AC-EUA-13 |

一共 **10 个 HTML 文件**：§6.4 的 7 个路由（docs 一个路由做了首页和文章两页）、1 个参考稿、1 个原型目录。共享 `assets/style.css` 与 `assets/app.js`。

## 2. 各页关键交互

**全局（官网各页）**
- 顶栏：Logo（内联 SVG 猫头鹰）、首页 / 套餐 / 文档中心 / 公告、语言切换（zh-CN / en-US / ja-JP）、「登录 / 注册」下拉、「申请开通」主按钮。
- 「登录 / 注册」只放链接（L 节）：开发者平台登录 `developer.example.com/login`、开发者注册 `…/login/register`（consoles §6.1 `login` 的 register 子模块）、租户管理平台 `console.example.com/login`。
- 语言切换按 §9 的协商顺序（`?lang=` → 本地偏好 → 浏览器 → `zh-CN`），偏好存在 `MP_WEB_lang`，前缀与 `VITE_STORAGE_PREFIX` 一致。原型只翻译导航、首页主标题与副标题、各页 H1、"撤销"等少量词条作示例。
- 宽度 < 900px 时导航收进汉堡菜单，菜单里补上申请和登录链接；375px 下所有页面都没有横向滚动，套餐对比表在自身容器内横向滚动。
- 颜色跟随 `prefers-color-scheme`；有可见焦点框和跳到正文链接；状态不只靠颜色表达（标签带文字）；Toast 区域是 `aria-live="polite"`；开启 `prefers-reduced-motion` 时关闭动画。

**首页**：无接口。两条三步流程的文案来自 AC-TNT-03/04（邀请 7 天有效、TOTP 后激活）与开发者 `auth.register` → 组织 → `dmcc build` / `mp-cli upload` → 提审。

**套餐**：数据逐行照搬 D 节；三张卡片的 CTA 分别跳 `apply.html?plan=basic|standard|enterprise`，申请页据此预选意向套餐。页面明示「当前版本不提供在线支付与自助升级」（D 节「计费不在 v1」与 TNT 非目标 D7）。

**租户申请**
- 字段与 catalog 载荷一一对应：`company`*、`contact_name`*、`contact_email`*、`contact_phone?`、`plan_id?`、`note?`、`captcha`*。
- 字段失焦和提交时做前端校验，出错的字段标红，焦点回到第一个错误项；提交按钮显示「提交中…」并防重复提交；成功后切到结果页。
- 状态切换：`invalid`（服务端 1001，`details.fields[]` 回填到邮箱和验证码字段）、`error`（1003 可重试，已填内容保留，显示 `request_id`）、`ratelimit-ip`（1005，**每 IP 每天 5 次**，Retry-After 倒计时，结束前提交按钮禁用）、`ratelimit-email`（AC-TNT-02 的「同一邮箱 24h」口径，并列展示供评审取舍）、`offline`（顶部横幅 + 提交禁用）、`success`。conflict（3901）在官网不适用，按钮置灰并说明原因。

**公告**：状态有 `list` / `loading`（5 行骨架，`aria-busy`）/ `empty` / `error`（1003，保留上次数据并标「数据可能过期」）/ `ratelimit`（1005 倒计时）/ `offline`。正文按当前语言取 `title_i18n` / `body_i18n`，只显示未过期公告，分页。

**文档中心**：VitePress 风格的首页和文章页；dimina 开发文档外链到 `https://github.com/didi/dimina`（源文档里出现过的地址）；下载区列出 Android / iOS / HarmonyOS / Web 宿主 SDK、`mp-cli`、`@mp/server-sdk`，下载地址文档未给出，按钮都是禁用的占位。

**我的授权 H5**
- blank 布局，没有官网顶栏和页脚；单列，`max-width: 640px`，按钮 ≥ 44px；顶部用 `open.users.me` 的昵称和头像。
- 每项显示小程序图标、名称、已授权 scope（中文标题）、授权时间；点「撤销」弹出确认框（只确认，不填原因；窄屏下是底部弹层），撤销中显示加载 → 该项移除 → Toast「立即生效」；全部撤完自动进入空状态。
- 状态：`loading`、`empty`、`error`（1003）、`offline`（显示缓存列表 + 撤销禁用）、`expired`（3414 / 1102，提示「会话失效，请重新登录」，并调用 `window.__mp.sessionExpired()`）、`no-host`（浏览器直接打开、没有 `window.__mp`，显示「请在宿主 App 内打开」，不提供口令登录）。
- 语言由 `?lang=` 决定，H5 内不放切换器；工具条里的下拉只是为了演示。

**授权同意（参考稿）**：手机框里底部弹出同意面板；可部分勾选 scope，`openid` 静默授权、不展示；`phone` 带「每次确认」标签；同意后显示本次授权的 scope；另外演示了登录页（原生账号 OTP）、拒绝、3412（租户禁用该 scope）。

## 3. 假设（文档没有规定时，原型采用的默认做法）

1. **视觉**：主色靛蓝 `#3b4fd8`，猫头鹰琥珀色只作点缀；系统字体栈；Logo 和插画全部用内联 SVG / CSS 画；三端截图是 CSS 线框，不是真实截图。正式视觉需要设计稿。
2. **价格**：D 节没有价格，v1 也不计费，所以三档都显示「联系商务」，没有编造金额。
3. **`plan_id` 取值**：假设为 `basic` / `standard` / `enterprise`（实际 id 由运营后台 `admin.plans` 决定）。
4. **表单长度规则**：企业名称 2–100、联系人 1–50、备注 ≤ 500、手机号 6–20 位数字。catalog 没有给出长度限制。
5. **验证码**：画成一个通用的「我不是机器人」组件；实际提供方由 `TENANT_APPLICATION_CAPTCHA_PROVIDER`（turnstile / hcaptcha / none）决定。
6. **倒计时数值**（5400 秒、3600 秒、42 秒）、`request_id` 和全部示例数据（星河零售集团、鲜果到家、林小鹿等）都是虚构的。
7. **公告类别标签**（版本 / 维护 / 规则 / 安全）只是为了好读，公告数据模型里没有这个字段。
8. **文档中心**：信息架构和站内搜索（假设用 VitePress 本地搜索）由原型自定；文章内容摘自架构文档 T、V、Z 节。
9. **语言切换器**的可选项假设来自 `public.locales.get`。
10. **深色模式**：官网各页也跟随系统。§7.6 只对 H5 要求了 `prefers-color-scheme`，官网页面文档没写。
11. **同意页**的用途说明假设回显开发者在「申请 scope」时填写的用途；手机号脱敏规则也是假设。
12. **「原型 · 状态切换」面板和紫色虚线「待确认」框**只用于评审，实现时删除。

## 4. 发现的缺口与冲突（未自行裁决）

1. **租户申请限流口径冲突**：`services/mp-saas.md` §7 与 `nfr/slo-capacity-limits.md` 写的是「每 IP 5 次/天 → 1005」；`user-stories.md` AC-TNT-02 写的是「同一邮箱 24h 内已提交 → 1005」。两条规则是并存还是二选一？前端文案应该显示哪一种？原型两种都做了。
2. **验证码契约缺失**：catalog `public.tenant_applications.create` 要求 `captcha` 必填，但公开面没有获取或配置验证码站点 key 的方法；提供方为 `none` 时这个字段是否仍然必填也没说；验证码校验失败用哪个错误码（1001 还是专用码）也未定义。
3. **申请响应和后续查询未定义**：catalog 没有给出 `public.tenant_applications.create` 的响应体（是否返回申请编号），也没有申请进度查询方法，所以成功页无法展示编号或进度入口。
4. **意向套餐的数据来源**：§6.4 规定 `pricing` 页为静态，但 D 节说「套餐数值为默认建议，运营后台可改」，而且公开面没有 `public.plans.list`。官网展示的配额可能与实际不一致，`plan_id` 的取值官网也无从得知。
5. **价格**：本次原型需求要求「价格与 D 节一致」，但 D 节没有价格，D7 也明确 v1 不计费、不支持在线支付和自助升级。
6. **「案例」页缺失**：架构 L 节有「案例 / 公告：租户展示（`/api/v1/public/*`）」，但 consoles.md §6.4 的路由树没有案例页，catalog §1 也没有案例或租户展示方法。原型没有做这一页。
7. **小程序展示 / 搜索不在官网范围**：公开面没有匿名的小程序列表或搜索方法（`dist.search` 需要 Host Key），所以没有做。如果官网需要「小程序广场」，要先补契约。
8. **「我的授权」字段与能力不一致**：架构 V 节要求列表显示「最近使用」并支持「一键撤销全部」；consoles.md §7.6 的列表字段只有图标、名称、scope、授权时间，catalog 也只有单项 `open.authorizations.revoke`。原型按 §7.6 + catalog 实现。
9. **同意页的归属**：本次需求要求官网包含授权同意页，但架构 V 节规定同意页和登录页是 SDK UI Kit 原生页面、「不在 WebView 里跑授权页」，§6.4 也没有对应路由。原型只把它做成参考稿，并明确标注。
10. **账户 H5 的品牌和主题**：H5 在宿主 WebView 中打开，是否套用租户品牌（`public.tenant_branding.get`）或宿主换肤，文档没有说明（website 的 `VITE_MP_BRANDING=N`，而 SDK UI Kit 是「宿主可换肤」）。
11. **H5 离线缓存机制未定义**：§7.6 要求无网络时显示「只读缓存列表 + 横幅」，但没有说明缓存存在哪里、何时失效（token 由 SDK 注入）。
12. **公告缺少维护入口和故事**：公告存在 `platform_settings.announcements` 里，只能通过通用的 `admin.system.settings` 修改，没有专门的公告管理方法和用户故事；数据模型 `{id, title_i18n, body_i18n, published_at, expires_at}` 没有类别字段，也没有正文格式（纯文本还是 Markdown）。
13. **下载与 CLI 信息缺失**：SDK、mp-cli、`@mp/server-sdk` 的下载地址、包仓库坐标、版本号，以及 mp-cli 的安装、登录、参数都没有定义；文档站的多语言路径和站内搜索也没有规定；consoles.md §2 中 website 的 `VITE_MP_DOCS_URL` 是「—」。
14. **语言代码不一致**：架构 P27 写 `zh-CN / en / ja-JP`，consoles.md §9 和架构 P 节写 `en-US`。原型用 `en-US`。另外 §6.4 没有说明官网语言切换器是否调用 `public.locales.get`。
15. **对外名称**：consoles.md §2 中 website 的 `VITE_APP_TITLE` 是 `MP`，与对外品牌 Owl 不一致。
16. **「三端截图」的含义**：L 节 / §6.4 写「三端截图」，没有说明是哪三端（C 节列了 6 个用户面）。原型按开发者平台、租户管理平台、平台运营后台来做。
17. **合规页面缺失**：官网收集申请人的个人信息（姓名、邮箱、手机），H5 和同意页处理个人授权，但文档没有隐私政策、服务条款等页面或路由。
18. **表单校验规则来源为空**：§11 说表单规则「由 gen-sdk 从 catalog 载荷生成（必填、长度、正则）」，但 catalog 的公开面载荷没有给出长度和格式约束。
19. **「24h 未处理 → expired」指向不明**：user-stories TNT 节边界写「审批 24h 未处理 → `expired`，需重新发起」，不清楚指的是租户申请本身还是第二审批。如果是前者，申请人需要知道自己的申请可能过期，而现在没有任何通知或查询渠道（参见第 3 条）。

## 5. 未覆盖或刻意未做

- 没有实现真实的 i18n 全量词条，只翻译了少量示例词条。
- 文档中心只做了首页和一篇样例文章；其余文档链接指向这篇样例或其中的锚点。
- 外部链接（`developer.example.com`、`console.example.com`）是示例域名，离线状态下打不开。
