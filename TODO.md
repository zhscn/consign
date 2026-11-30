# Harness 原生命令

做模型侧集成时，为各 Harness 增加一个本地命令或快捷键，复用
`consign self` 复制当前 Thread 最近一条已落盘用户输入的 URL。
引用更早的输入时，用 `consign self --recent <数量>` 提供选择。
复制动作由宿主处理，无需提交新的模型轮次。

- Pi：用扩展的 `registerCommand` 注册本地命令，从
  `ctx.sessionManager.getSessionId()` 获取当前会话 ID。
- DSH：注册本地命令，从 `invocation.agent.session.id` 获取当前会话 ID。
- OpenCode：用 TUI 插件注册命令或快捷键，使用当前选中的会话 ID。
- Codex：确认是否有公开的本地命令扩展点。会话工具进程可用
  `CODEX_THREAD_ID` 调用 `consign self`。
- Claude Code：确认是否有本地命令入口。Hook 的 `session_id` 可供宿主
  绑定当前会话，Bash 工具可用 `CLAUDE_CODE_SESSION_ID` 调用 `consign self`。
- agy：确认插件是否能注册本地命令。Hook 的 `conversationId` 可供宿主
  绑定当前会话，工具进程可用 `ANTIGRAVITY_CONVERSATION_ID`。

对于缺少本地命令扩展点的 Harness，可由终端宿主绑定 pane 与原生会话，
再用快捷键调用同一个入口。
