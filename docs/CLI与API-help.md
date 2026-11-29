# myapi CLI 与 Web API 帮助

> 全部数据来自本地（SQLite + 文件系统），不造假；API 失败时前端显示空/错误。
> 上游健康探测**仅手动点击**发起，无自动/定时真实上游调用。

## CLI（`cd rs && cargo run -- <命令>`）

| 命令 | 用途 | 风险 |
|---|---|---|
| `help` | 列出全部命令 + 简要说明 | 无 |
| `status` | 系统状态：健康、版本、uptime、存储形态、rollup 配置 | 无 |
| `settings` | 列出运行时配置（runtime.db settings） | 无 |
| `export` | 导出 gateway.yaml + runtime settings（JSON） | 无 |
| `reload` | 校验配置可读（不重启进程） | 无 |
| `doctor` | 环境诊断 | 无 |
| `check [--host h1,h2]` | 主机连通性 | 无 |
| `probe [--host h1,h2]` | 主机探测 | 无 |
| `models` | 拉 myapi 模型列表（本机配置） | 无 |
| `list` | 列出 agent 当前配置 | 无 |
| `sync` | 诊断 + 预览（不执行） | 无 |
| `apply [--host h1,h2]` | 下发配置到 agent | ⚠️ 真改 agent 配置 |
| `import-ccswitch --db <path> [--config <path>]` | 导入 cc-switch provider 资产到 gateway.yaml | 改 YAML（去重合并） |

## Web API

### 监测（Status 页数据源）

| 方法 | 路径 | 返回 | 说明 |
|---|---|---|---|
| GET | `/api/system/status` | `{ok,status,version,uptime_secs,started_at,log_storage,rollup}` | 真数据 |
| GET | `/api/storage/status` | `{ok,data:{log_db,runtime_db,retain_days}}` | 库大小/行数 |
| GET | `/stats/errors?hours=24` | `{hours,buckets,top_errors}` | status 分桶 + error top10 |
| GET | `/stats/latency?hours=24` | `{hours,buckets,total,avg_ms,max_ms}` | 延迟直方图 |
| GET | `/v1/health/upstream` | `{object:"list",data:[{provider,channel,live,status,status_code,latency_ms,error}]}` | ⚠️ 真打上游，手动才调用 |
| GET | `/health` | `{status:"ok"}` | 进程探活 |

### 配置

| 方法 | 路径 | 说明 |
|---|---|---|
| GET/POST | `/api/config` | gateway.yaml 读写 |
| GET/POST | `/api/settings` | 运行时配置（key/value） |
| POST | `/api/reload` | 热重载校验（不重启进程） |
| GET | `/api/config/export` | 导出全部配置 |

### 统计 / 日志

| 方法 | 路径 |
|---|---|
| GET | `/stats/summary` |
| GET | `/stats/providers` |
| GET | `/stats/trend?hours=24` |
| GET | `/stats/daily?days=30` |
| GET | `/api/logs?limit=100` |
| GET | `/v1/logs` |
| GET | `/v1/stats` |

### 其他

`/api/tokens`、`/api/providers`、`/api/routing`、`/api/proxypools`、`/api/mcp`、
`/api/deploy/*`、`/api/sync/*`、`/api/nodes/*`、`/api/probe*`、`/api/scripts`、`/api/run`。

## 配置分层

- **gateway.yaml**（真相源）：provider/base_url/key/channels/路由 → 启动必需
- **runtime.db settings**：日志保留天数（`log_retention_days`，默认 30）、聚合间隔（`log_rollup_interval_secs`，默认 3600）、单次上限（`log_max_rows`，默认 50000）
- **env**：`MYAPI_LOG_STORAGE`（file/memory）、`MYAPI_LOG_DB`、`MYAPI_RUNTIME_DB`；运行时参数 DB 优先、env 兜底

## 可观测链路

```
请求 → request_logs（明细）
     → rollup_and_prune（本地午夜 UTC+8 对齐，SAVEPOINT + LEFT JOIN 合并）
     → usage_daily_rollups（日聚合）
     → query_summary/query_daily 合并明细+聚合，不双计
```

前端 Status 页：进程状态 + 上游健康（手动探测）+ 库状态 + 错误分布 + 延迟直方图 + 重载/导出。
