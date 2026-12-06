# Agent 重试机制调研

> 2026-12-05 全量调研 14 个 agent。

## 对比表

| Agent | 重试次数 | 429 | 5xx | **流中途断** |
|---|---|---|---|---|
| **Claude Code** | **10**（上限 15） | ✅ | ✅ | ✅ 正文块完成前都重发 |
| **Codex CLI** | req 4 + **stream 5** | ⚠️ 仅带 Retry-After | ✅ | ✅ **重发** |
| **opencode** | **5** | ✅ | ✅ | ✅（idle timeout） |
| **pi** | **3** | ✅ | ✅ | ✅ **重发**（stream disconnected 模式） |
| **Gemini CLI** | **10** + mid 4 | ✅ | ✅ | ✅ **重发**（丢弃部分结果） |
| **Qwen Code** | 7 / 10 / 2 | ✅ | ✅ | ✅ **重发** |
| **Crush** | 3 | ✅ | ✅ | ✅ **重发**（重置流） |
| **Cline** | 3 | ✅ | ? | 未明确 |
| **Continue** | 5 | ✅ | ❌ | ❌ 不重发 |
| **Aider** | 2（60s 内） | ✅ | ✅ | ❌ 不重发 |
| **Goose** | 3 | ✅ | ✅ | ❌ 不重发（bug） |
| **Zed** | 4 / 3 | ✅ | ✅ | 未明确 |
| **Droid** | 3 | ? | ? | 未明确 |
| **Cursor** | 2 | ✅ | ✅ | CLI 重连 / ACP 不重 |

## 结论

1. **主流 agent 重试 3~10 次**（不是 SDK 默认的 2 次）
2. **大部分会重试流中断**（Claude Code / Codex / opencode / pi / Gemini / Qwen / Crush）
3. **只有少数不重试**（Continue / Aider / Goose）
4. **SDK 是手动接入的开发者用的**，不是实际用户

## 各 agent 细节

- **Claude Code**：默认 10 次，`CLAUDE_CODE_MAX_RETRIES` 上限 15；流中断在「正文/工具块完成前」都重发
- **Codex CLI**：`request_max_retries=4` + `stream_max_retries=5`（上限 100）；429 仅带 `Retry-After` 才重试
- **opencode**：`RETRY_MAX_RETRIES=5` 硬编码；底层 OpenAI SDK 还有 2 次
- **pi**：`retry.maxRetries=3`；provider 层 0；模式匹配含 "stream disconnected before completion"
- **Gemini CLI**：`maxAttempts=10`；mid-stream 4 次，丢弃部分结果
- **Qwen Code**：HTTP 7 / rate-limit 10 / invalid stream 2
- **Crush**：fantasy 层 3 次，重跑步骤并重置流

## 来源

OpenAI/Anthropic SDK 文档、Codex CLI 源码、opencode `session/retry.ts`、pi `settings.md`、
Gemini CLI 源码、Qwen Code 源码、Crush RFC、各 agent 的 GitHub issue。
