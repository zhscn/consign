# Consign

Consign 读取本机 agent 会话。给定一条用户输入的链接，它返回这条输入和下一条用户输入之前可识别的模型文本。需要核对细节时，可以读取同一段的原始记录。

```sh
cargo build --locked
./target/debug/consign resolve 'consign://harness/<harness>/<session_id>/user_input/<id>'
```

输出为 JSON，包含 `url`、`user_input` 和 `model_outputs`。加上 `--raw` 会返回 `url` 和 `raw`，其中包含原始材料、来源和读法。每个适配器按原生格式组织材料。日志适配器在 `raw.jsonl` 中保留原始记录，OpenCode 在 `raw.json` 中保留导出的会话信息和该段消息。两种模式都返回 `next_input_url`，可用来继续读取下一段。尚无下一条输入时，该字段为 `null`，结果覆盖本次读取时已有的完整记录。

## 输入链接

| Harness | 会话 ID | 输入 ID |
| --- | --- | --- |
| `codex` | rollout 首行 `session_meta.payload.id` | `item-<原生 ID>`，来自 `item_completed.payload.item.id` 且 item 类型为 `UserMessage`。旧 `user_message` 或缺少可用原生 ID 的记录用 `L<行号>-<SHA-256>`。 |
| `agy` | conversation UUID | `S<step_index>-<SHA-256>`，来自 `USER_EXPLICIT / USER_INPUT` 步骤。 |
| `dsh` | 首行 `session.id`，即头记录的顶层 `id` | `item-<原生 ID>`，来自 `user/message` 的 `data.id`。仅 `data.source.kind = "user"` 的消息构成输入边界。缺少可用原生 ID 时用 `L<行号>-<SHA-256>`。 |
| `pi` | 会话头记录的 `id` | `item-<条目 ID>`，来自用户 `message` 记录的顶层 `id`。 |
| `claude-code` | 主会话 JSONL 的文件名，去掉扩展名 | `item-<消息 UUID>`，来自用户记录的 `uuid`。 |
| `opencode` | 导出的 `info.id` | `item-<消息 ID>`，来自用户消息的 `info.id`。 |

行号从 1 开始。哈希是该行原始 UTF-8 字节的 SHA-256 十六进制小写表示，计算时去除行尾换行符。比如已知 rollout 的第 17 行是旧式用户消息，可以这样生成输入 ID：

```sh
sed -n '17p' "$rollout" |
  python3 -c 'import hashlib, sys; print("L17-" + hashlib.sha256(sys.stdin.buffer.readline().rstrip(b"\n").rstrip(b"\r")).hexdigest())'
```

Codex 从 `$CODEX_HOME`（默认 `~/.codex`）下的 `sessions` 或 `archived_sessions` 读取 `.jsonl` 和 `.jsonl.zst`。 `agy` 从 `~/.gemini/antigravity-cli/brain/<session_id>/.system_generated/logs/transcript_full.jsonl` 读取。部分 `agy` 会话缺少这份 transcript，有文件时也可能缺少个别步骤。

DSH 从 `$DSH_HOME`（默认 `~/.dsh`）下的 `sessions/<project>/<session_id>/` 读取当前 V4 generation，支持 `session.v4.jsonl` 和 `session.v4.jsonl.zstd`。Goal、运行时上下文等注入消息留在原始记录里。可读输出来自 `assistant/message` 的文本块。

Pi 从 `$PI_CODING_AGENT_DIR/sessions/<project>/` 读取 `<timestamp>_<session_id>.jsonl`，默认 agent 目录为 `~/.pi/agent`。解析按文件顺序，原始记录保留分支关系 `parentId`。

Claude Code 从 `$CLAUDE_CONFIG_DIR/projects/<project>/<session_id>.jsonl` 读取主会话，默认配置目录为 `~/.claude`。工具结果、内部上下文和压缩摘要留在原始记录里。Pi 和 Claude Code 缺少可用的原生输入 ID 时，都用 `L<行号>-<SHA-256>` 定位。

OpenCode 通过 PATH 上的官方 CLI 导出会话。可以用 `opencode export <session_id>` 或 `opencode session export <session_id>` 查看会话和消息 ID，具体命令取决于 OpenCode 版本。分段以含有正常文本或附件的用户消息为边界，合成或被忽略的内容仍可在原始导出记录中查看。

链接依赖本地原始材料。原生记录被清理时，链接会失效。使用位置和哈希定位的链接也会在该记录变化或移位后失效。

[DESIGN.md](DESIGN.md)、[IMPLEMENTATION.md](IMPLEMENTATION.md) 和 [INTERACTION.md](INTERACTION.md) 描述更广的设计范围。
