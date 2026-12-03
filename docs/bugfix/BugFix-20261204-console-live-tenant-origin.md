# 租户真实浏览器验收域名与 HTTPS

租户控制台用 `window.location.hostname` 查询品牌。在测试浏览器中打开 `127.0.0.1` 时，服务端正确返回未绑定，页面不显示密码表单。直接访问示例租户域名的 HTTP 入口可以完成登录，但 Rust Console SDK 只对 `localhost` 和回环 IP 放行明文 HTTP，直到测试使用 HTTPS 前都只能用 TypeScript 传输。

测试将播种回执中的域名映射到回环地址，启动一个使用临时证书的 HTTPS 入口。Chrome 进程按证书公钥信任该入口，租户前端与 API 各自看到同一租户域名。MFA 提交由表单控件触发，可以覆盖种子配置里的中文界面。 [真实浏览器用例](../../web/e2e/console-live-login.mjs)
