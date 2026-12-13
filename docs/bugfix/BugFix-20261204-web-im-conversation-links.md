# BF-20261204-WEB-82 会话链接与登录后恢复

旧工作区生成的会话引用留在本次运行的内存里。直接访问地址后即使账号完成登录，工作区也无法选择会话。独立静态服务对会话路径返回 404。

会话地址由当前应用的规范会话键生成。登录并确认账号及设备后，从当前账号的原始会话页定位地址，再走对应私聊或普通群的资料与历史读取。退出清除当前地址，路由取消使在途解析结果失效。静态服务只将约定的应用路径返回到登录壳。 [浏览器 History API 规范](https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-history-interface)

回归覆盖分页、无权账号、新鲜群资格检查、取消后丢弃迟到历史、窄屏列表切换、浏览器刷新复登和历史前进后退。浏览器使用受控 Auth 与 SDK。 [会话链接回执](../../openspec/changes/standalone-web-im/evidence/local-web-conversation-links.json)
