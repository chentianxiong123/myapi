---
name: myapi
description: 个人 LLM 网关 + 配置下发器的运维技能。当需要诊断 myapi 状态、查看请求日志/统计、管理运行时配置、热重载、导出配置、导入 cc-switch provider、下发 agent 配置时使用。所有操作默认本地/模拟，不自动打真实上游。
---

# myapi 运维技能

## 项目定位

个人 LLM 网关（路由/转发/可观测）+ 配置下发器（把配置同步到 agent）。单进程 Rust（axum + rusqlite）+ React 面板。

## 关键路径

- 源码：`rs/src/`，web：`web/src/`
- 网关配置：`config/gateway.yaml`（启动必需，真相源）
- 运行时配置：`config/runtime.db`（DB settings，运行时旋钮）
- 请求日志：`config/gateway-logs.db`（明细 + `usage_daily_rollups` 日聚合）
- 面板：`http://<panel_listen>:<panel_port>/`（端口在 gateway.yaml `panel_port`；监听地址在 DB runtime_settings `panel_listen`，默认 127.0.0.1；本机当前 0.0.0.0:18345）

## 配置分层（混合方案，学 sub2api）

| 配置 | 存哪 | 改法 |
|---|---|---|
| provider/base_url/key/channels/路由 | gateway.yaml | Web「配置」页 YAML 区 / `post_config` |
| 日志保留天数/聚合间隔/单次上限 | runtime.db settings | Web「配置」页 DB 区 / `myapi settings` + `POST /api/settings` |
| 日志存储形态（file/memory） | env `MYAPI_LOG_STORAGE` | 启动时决定，不进 DB（鸡生蛋） |

## CLI 命令（在 `rs/` 下 `cargo run -- <cmd>`）

- `help` — 列出全部命令
- `status` — 系统状态（健康/版本/uptime/存储形态/rollup 配置）
- `settings` — 列出运行时配置
- `export` — 导出 gateway.yaml + runtime settings 为 JSON
- `reload` — 校验配置可读（**不重启进程**）
- `doctor` — 环境诊断
- `check [--host h1,h2]` — 主机连通性
- `probe [--host h1,h2]` — 主机探测
- `models` — 拉 myapi 模型列表
- `list` — 列出 agent 当前配置
- `apply [--host h1,h2]` — 下发配置到 agent（**真改 agent，谨慎**）
- `sync` — 诊断 + 预览
- `import-ccswitch --db <cc-switch.db> [--config <gateway.yaml>]` — 导入 cc-switch provider 资产

## Web API（监测相关）

| 端点 | 用途 | 真实性 |
|---|---|---|
| `GET /api/system/status` | 健康/版本/uptime/存储形态 | 真数据 |
| `GET /api/storage/status` | 库大小/行数/保留天数 | 真数据 |
| `GET /stats/errors?hours=24` | 错误分布 + top 错误 | 真聚合 |
| `GET /stats/latency?hours=24` | 延迟直方图 + avg/max | 真聚合 |
| `GET /v1/health/upstream` | 上游通道探测 | ⚠️ **手动点击才打真实上游** |
| `POST /api/reload` | 配置热重载（不重启） | 安全 |
| `GET /api/config/export` | 导出全部配置 | 真数据 |
| `GET /api/settings` / `POST /api/settings` | 运行时配置读写 | 真数据 |
| `GET /stats/summary` `/providers` `/trend` `/daily` | 仪表盘数据 | 真数据 |

## 铁律（用户明确要求）

1. **不自动打真实上游**——探测仅在用户手动点击时发起；无定时 sniffing
2. **不真接入 / 不切流**——等用户发话才把 mock 配置换真实、才接入拓扑
3. **假数据零容忍**——API 失败时前端显示空/错误，不 fallback 假数字
4. **测试仅 win11 + mock**——`cargo test` 全本地，不连真实服务
5. **不 push git**——未来 push 走 SSH（`ssh.github.com:443`）

## 常用操作

```bash
# 编译 + 测试（win11）
cd rs && cargo test

# 前端类型检查
cd web && node_modules\.bin\tsc --noEmit

# 看系统状态
cd rs && cargo run --quiet -- status

# 改运行时参数（Web「配置」页 DB 区，或 CLI 看）
cd rs && cargo run --quiet -- settings

# 导入 cc-switch 攒的 provider（省手录）
cd rs && cargo run --quiet -- import-ccswitch --db <cc-switch.db路径>
```

## 可观测实现

- 明细：`request_logs`（含 app_type/session_id/is_stream/request_model）
- 日聚合：`usage_daily_rollups`（本地午夜 UTC+8 对齐，SAVEPOINT 事务）
- 裁剪：`rollup_and_prune`（LEFT JOIN 合并去重，DELETE 超期明细）
- 周期任务：`spawn_periodic_rollup`（tokio interval，间隔 DB 可配，0 禁用）
- 汇总查询 merge 明细 + rollup，不双计
