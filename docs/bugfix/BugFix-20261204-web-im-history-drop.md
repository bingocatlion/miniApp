# Web IM 在聊天记录区拖放附件

聊天记录区原先没有接收文件拖放。现在整个活动会话都可以接收文件，提示层穿透指针事件，放下后文件进入当前会话的待发送队列。输入框保留已有草稿，附件仍由用户点击发送。

浏览器用真实拖放事件类型验证普通文本、文件拖入和离开、单次入队与确认回读。上传和消息确认走受控 SDK，冻结 WASM 的附件读取和上传继续按各自真实网关验收跟踪。 [验证回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-history-drop.json)
