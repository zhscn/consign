# Consign

Consign 为跨 Agent 会话协作提供本地基础设施。它的设计包括面向 Agent 的进程间通信（Agent IPC）和工作账本。

在复杂的工程任务中，工作往往分散在 Codex、agy、Claude Code、OpenCode 等多个执行环境（Harness）的独立会话里：不同模型各有所长，需要在排查、设计、实现与审查之间交叉验证，而关键工程取舍由人拍板。如今单个会话已经具备局部执行能力，真正的瓶颈在于**跨会话的因果连接**——人被迫充当串行路由器，在不同终端之间回忆出处、翻找历史、复制粘贴上下文。

Consign 将协作轨迹与通信机制从单个会话的上下文窗口中剥离出来，下沉为本地基础设施。传统 IPC 在进程间传递数据结构；Consign 在具备认知能力的会话与人之间传递**意图（Intent）、不可变引用（Immutable References）与工作契约**，让局部认知成果脱离原会话生命周期，转化为其他会话可直接按需消费的公共事实。

## 核心设计

- **传递 `Intent + References`，而非搬运 Context**：跨会话交接的最小原语是 `Recipient + Intent + References`。Consign 不替发送方把引用拼接成庞大的 prompt，也不替接收方预判哪些背景值得读；接收方按需展开引用。固定后的证据引用可以独立于原会话保留。
- **对等通信语义，不对等权限与唤醒**：原生会话（Session）是一等通信端点，交接只记录历史血缘（Lineage）而不构成树状主从控制。操作者与 Agent 共享同一套寻址、消息与账本语义，但**最终裁决权归操作者**（人类特权通道与机器通道物理隔离），且**投递与唤醒解耦**：
  - **观察模式**：由操作者在原生客户端内推进，会话通过 MCP 和原生记录接入协作网络。
  - **驱动模式**：Consign 通过官方执行接口自动委派任务，准入取决于 Harness、接口、认证方式和适用条款。AGY 的官方 ACP 与 headless CLI 支持此类接入。 [Antigravity 附加服务条款 §6](https://antigravity.google/terms/)
- **单环节独立交付与系统不变量**：默认每个会话只专注交付一个明确界定的环节，独立审查会话只读产物快照与有效决定，不继承作者会话的推理偏见。框架在底层守住跨步骤不变量：作者与审查者血缘隔离、基于决定集版本（`decision_version`）的乐观并发准入、操作者介入与纠偏留痕，以及崩溃恢复时的副作用核对。
- **持久的账本，临时的界面**：工作流与账本持久存在，而交互界面随具体裁决事项按需组合、用完即弃。通过以声明式带属性文本（Attributed Text）为核心的界面宿主，`consign://` 链接成为贯穿各会话 Buffer 与决策视图的超文本主干，同时始终遵守“事实与动作源于内核、提交时校验最新状态版本、账本只记决定不存界面”的契约。

## 架构文档

- [DESIGN.md](DESIGN.md)：核心问题背景、概念模型、六大最小内核原语（`Address` / `Reference` / `Message` / `Stream` / `Subscription` / `Policy`）与关键机制设计
- [INTERACTION.md](INTERACTION.md)：人机交互立场、界面与内核的三条契约、声明式带属性文本媒介，以及界面宿主的七条架构边界
- [IMPLEMENTATION.md](IMPLEMENTATION.md)：系统进程拓扑、寻址语法、SQLite 数据模型、状态机契约、同机安全边界与各 Harness 接入规格

## 本地状态

| 用途 | XDG 路径 | 默认路径 |
| --- | --- | --- |
| 状态数据库 | `$XDG_STATE_HOME/consign/state.sqlite3` | `~/.local/state/consign/state.sqlite3` |
| 配置目录 | `$XDG_CONFIG_HOME/consign` | `~/.config/consign` |

XDG 变量为空、未设置或使用相对路径时，Consign 使用默认路径。发现 Thread 时，Consign 将返回的会话元数据写入本地目录，并按需初始化数据库。读取用户输入和模型输出仍直接访问 Harness 的原生记录。

## 读取会话

`consign resolve` 从本机记录读取链接指向的用户输入和下一条用户输入前的模型输出。`next_input_url` 指向下一条用户输入，便于连续读取。

构建后，打开 `consign://harness/<harness>` 可发现最近的 Thread。Thread 是 Harness 的顶层会话，也是人在原生客户端中发起或继续对话的入口。Codex 和 DSH 会省略原生记录明确标记的子 agent 会话。`threads` 最多包含 20 项，每项提供原生会话 ID（`session_id`）、修改时间和输入列表链接。原生记录提供工作目录时，结果也会包含它。

```sh
cargo build --locked
./target/debug/consign resolve 'consign://harness/codex'
```

省略末尾的输入 ID 可以列出会话内的用户输入。结果按原始记录顺序排列，每项包含链接和前 120 个 Unicode 字符的文本预览，超出时加省略号。

```sh
./target/debug/consign resolve 'consign://harness/<harness>/<session_id>/user_input'
./target/debug/consign resolve 'consign://harness/<harness>/<session_id>/user_input/<id>'
```

需要核对工具调用或内部事件等细节时，加上 `--raw` 获取该片段的原始记录。

```sh
./target/debug/consign resolve --raw 'consign://harness/<harness>/<session_id>/user_input/<id>'
```

### 获取当前会话的输入链接

在工具进程内，`consign self` 根据 Harness 提供的会话 ID 输出最近一条已落盘用户输入的 URL。用 `--recent <数量>` 可按会话顺序读取最近几条输入及其预览。模型代为查询时，查询请求本身可能已落盘，可以从列表中选择要引用的原话。

| Harness | 原生会话环境变量 |
| --- | --- |
| `agy` | `ANTIGRAVITY_CONVERSATION_ID` |
| `claude-code` | `CLAUDE_CODE_SESSION_ID` |
| `codex` | `CODEX_THREAD_ID` |
| `dsh` | `DSH_SESSION_ID` |
| `opencode` | `OPENCODE_SESSION_ID` |
| `pi` | `PI_SESSION_ID` |

```sh
consign self
consign self --recent 3
consign self --harness pi --session-id '<session_id>'
```

环境变量是否存在取决于 Harness 的版本和启动工具进程的方式。如果没有会话变量，或同时存在多个 Harness 的会话变量，可用成对的 `--harness` 和 `--session-id` 显式指定。

### 支持的 Harness

| Harness | 数据来源 | 环境变量 / 默认位置 |
| --- | --- | --- |
| `codex` | 本地会话与归档记录 | `$CODEX_HOME`（默认 `~/.codex`） |
| `agy` | 本地会话 transcript | `~/.gemini/antigravity-cli/brain/<session_id>/` |
| `dsh` | 本地 V4 会话记录 | `$DSH_HOME`（默认 `~/.dsh`） |
| `pi` | 本地会话记录 | `$PI_CODING_AGENT_DIR`（默认 `~/.pi/agent`） |
| `claude-code` | 本地项目会话记录 | `$CLAUDE_CONFIG_DIR`（默认 `~/.claude`） |
| `opencode` | 官方 CLI 导出 | 调用 `PATH` 上的 `opencode` |

链接格式为 `consign://harness/<harness>/<session_id>/user_input/<id>`：

- `<session_id>` 为各 Harness 的原生会话 ID；
- `<id>` 优先使用用户消息的原生条目 ID（`item-<原生 ID>`）；原生记录无条目 ID 时，使用步骤或行号加内容哈希（`S<step_index>-<SHA-256>` 或 `L<行号>-<SHA-256>`）定位。

### 查询反向引用

对受支持的 Harness Thread 执行 `index`，Consign 会从完整用户输入中提取指向其他输入的链接并更新本地索引。同一输入反复引用同一链接时，只记录一次。普通 JSONL 在校验前缀后续扫。压缩归档和 OpenCode 导出每次重新扫描。

```sh
consign index 'consign://harness/codex'
consign index 'consign://harness/codex/<source_session>/user_input'
consign backlinks 'consign://harness/<harness>/<target_session>/user_input/<id>'
```

Harness 级地址发现并直接刷新最近最多 20 个 Thread。发现阶段遇到无法读取的候选文件时，会向 stderr 报告并继续发现其他会话。命令返回 `refreshed` 和 `failed`。部分刷新失败时，其余 Thread 继续处理，命令输出报告后以非零状态退出。更早的 Thread 可以用输入列表地址单独刷新。

查询结果的 `sources` 包含引用该目标的原生输入链接。若返回 `next_after`，用 `--after <next_after>` 继续读取。原生历史被裁剪后，索引仍保留已观察到的引用，其来源链接可能已无法打开。

用输入列表地址可查询整个 Thread 收到的引用：

```sh
consign backlinks 'consign://harness/codex/<target_session>/user_input'
```

`mentions` 中每项包含被引用的 `target_url` 和引用它的 `source_input_url`。继续翻页时，将 `next_after` 的两列分别传给 `--after-target` 和 `--after`。
