# tweb 移植来源记录

该 Web 应用包为 GPL-3.0-only。上游项目：<https://github.com/morethanwords/tweb>，包元数据声明 `GPL-3.0-only`；上游许可证文本保存为应用包根目录 `LICENSE`。不把 Telegram 网络端点、账号、品牌资产或运行时带入该独立客户端。

## 输入快照

- 移植的固定来源是 [tweb `1372e66`](https://github.com/morethanwords/tweb/tree/1372e66ca53a15d2ce95b7f2b92cbe19889ba5a5)。下文 14 个参考文件在这一提交下的 SHA-256 与本机快照逐一一致。
- 2026-12-06 整体比对上游归档与本机目录。上游普通文件中有 9,934 个一致、132 个内容不同、894 个在本机缺失。比对排除环境配置。后续移植以固定提交和本表中的摘要为准。 [该提交源码归档](https://codeload.github.com/morethanwords/tweb/tar.gz/1372e66ca53a15d2ce95b7f2b92cbe19889ba5a5)
- 修改或再导入时，追加来源、逐文件 SHA-256 与改动记录，并保留此次核验的信息。

## 已审阅候选文件摘要

| 上游相对路径 | 本机快照 SHA-256 | 用途 / 状态 |
|---|---|---|
| `src/components/chat/inputEditor/selectionVisibility.ts` | `8f00ddc21718e9e25985adb4550d3a14bc55697e37eb78ee364d60b46f8a598e` | 已移植纯函数 `getVerticalVisibilityAdjustment`；适配源为 `src/ported/tweb/selectionVisibility.ts`。 |
| `src/helpers/clipboard.ts` | `559c8e954b0e10ee1737e8ce3bcc6a9aa2a5496c939922d00dd7a837c5c70c61` | 已审阅；Telegram UI/全局状态耦合较多，尚未导入。 |
| `src/components/chat/inputEditor/mediaPaste.ts` | `217d62b9f466b84db06eb28a00a8afb458a4c66e267628013dd10e5f317b2835` | `src/ported/tweb/mediaPaste.ts` 保留剪贴板和 WebKit 拖入的纯逻辑，`src/components/AttachmentDropZone.tsx` 按浏览器实际提供的文件列表或项目入队。 |
| `src/components/chat/dragAndDrop.ts` | `eb0f864dab50226207385ce5c27d6777034208b6a47c578564aa858b17343dda` | 参考文件进入、离开和放下的提示，在 `src/components/useFileDropTarget.ts` 与独立会话页面实现整区拖放。 |
| `src/components/mediaViewer/viewerFocusTrap.ts` | `81d322385d45f38e30370e3ba843899431cd7b037580132806cb4c9eaaa4dbb6` | 已审阅。在 React 附件预览中使用浏览器原生对话框实现进入、关闭和焦点恢复。音视频继续使用浏览器自身的播放控件。 |
| `e2e/sendFlightApp.spec.ts` | `e8c6c0311b47d61ca589cfd5413cb3dafbe73198ada2de237e2001a309ef60eb` | 参考连续发送行为，在 `scripts/docker-acceptance.integration.test.mjs` 中使用当前 Auth 和 Wire2 重写。 |

此提交的包版本为 `1.0.0`，声明 `GPL-3.0-only`。上游许可证与应用根目录及静态包内的 `LICENSE` 字节一致，SHA-256 为 `3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986`。 [上游包元数据](https://github.com/morethanwords/tweb/blob/1372e66ca53a15d2ce95b7f2b92cbe19889ba5a5/package.json) [上游许可证](https://github.com/morethanwords/tweb/blob/1372e66ca53a15d2ce95b7f2b92cbe19889ba5a5/LICENSE)

## 2026-12-02 Layout reference snapshot

Reviewed for the 360px sidebar, 925px floating boundary, 24px plates, centered timeline and composer. Adapted in React/CSS; no upstream runtime or branding imported.

| Source | SHA-256 |
|---|---|
| `src/scss/variables.scss` | `5aab6564952d3a32ef7032756e7acba54c9fef5aa42ed6a1fdff894029eddc8c` |
| `src/scss/partials/pages/_chats.scss` | `f1e74747080e697a04934572ebc21ad2b9858ab323aef37800510d694bf1ede3` |
| `src/scss/partials/_chatTopbar.scss` | `edc904857e1a7cf11606ea9051bca92b4568ae9465fe9af25896c1990f64646a` |
| `src/scss/partials/_chatVariables.scss` | `e9d0bf4eeba452cadc1b9a0c5c8105e250eea9507b1d8cf5b7eb370eab9d0f99` |
| `src/scss/partials/_chat.scss` | `6ce688f6c536626a1a04e599460b2d13e906d51e7af2c032bd5ae7354c6b5591` |
| `src/scss/partials/_chatlist.scss` | `0d3b33e29a44f952d6c9401fd8d4a124cea5e4ff4226d81ec88bc4b08bc3294c` |
| `src/scss/partials/_sidebar.scss` | `2348f8ac8335f984c793bd56e5ccad635da234992a1a23f5fe07881fe53092bd` |

## 2026-12-03 移动键盘可视区参考

另审阅 `src/components/chat/input.ts` 的触屏输入及 VisualViewport resize 行为，本机快照 SHA-256 为 `92cfabb343b3e5e5ce983b955d2efcbf66f7c4d57758fb380577f45d685f28ea`。在 React 的 `src/chat/useChatViewport.ts` 和既有聊天壳中独立适配可视高度/顶部偏移、缩放回退、逐帧合并和卸载清理；这是宿主无关布局适配，并非导入原文件或 Telegram replyKeyboard。真实 Auth/Wire2 浏览器用例使用合成软键盘视口信号，真机/WebKit 验收仍待完成。详见 `docs/chat-viewport.md`。
