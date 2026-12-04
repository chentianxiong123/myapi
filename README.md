# myapi — AI 模型网关

> **项目定位：本系统仅考虑免费模型，不考虑计费、不按 token 计价、不做成本核算。** 所有与费用/价格/billing 相关的能力均不在范围内。

统一入口 · 模型链路由 · 通道级熔断 · 面板管理

myapi 是一个**自托管 AI 模型网关**：一个 OpenAI 兼容入口，把多个上游供应商（OpenAI / Anthropic / 兼容端点）的模型统一成**命名模型链**，按策略分流、通道级熔断、故障转移，并带完整的 Web 面板（日志 / 仪表盘 / 密钥 / 路由 / 模型健康 / 状态 / 部署 / 配置下发）。

## 优势

### 核心能力

- **多供应商统一入口** —— 一个 `/v1`，多条上游链，下游只认模型名（OpenAI 兼容，Claude / Codex / Crush / opencode / pi 等客户端直接可用）
- **命名模型链** —— 一个模型名 = 多通道（跨供应商、跨密钥、跨路径），按权重分流
- **通道级三态熔断** —— `closed / open / half_open`，故障自动跳过、半开试探恢复
- **故障转移** —— 首选通道失败 → 按序回退到其他通道（回退粒度 = 通道）
- **会话黏性省 token** —— 同一会话固定通道，减少换模型 / 重复上下文的浪费
- **透传 Headers 统一管道** —— 认证 + 标准头 + 供应商固定改写 + 透传（敏感头 skip 名单硬编码，安全底线不可配置）
- **上下文窗口 + 硬能力过滤** —— 超长请求跳过装不下的通道；识图 / 搜索按能力路由（不靠探测靠声明）
- **思考模式** —— 推理模型与普通模型同待遇，不特殊处理
- **热重载** —— 改 `gateway.yaml` 下一请求生效，不重启进程
- **上游模型嗅探** —— 手动 detect / apply，绝不主动打真实上游
- **被动健康度** —— 通道成功率 / 首字 / 请求数全部来自真实请求，不主动探测
- **系统资源监测** —— 进程 **CPU 占用 + 内存 RSS** 实时显示（面板状态页）
- **请求日志 + 日聚合** —— SQLite 明细 + 超期自动裁剪 + 周期 rollup
- **升级检测** —— GitHub Releases 自动比对（可开关）
- **面板登录** —— HMAC session（cookie httpOnly 7 天），可关闭；改密码旧 session 全失效

### 个人自托管（方便自己用）

- **单机一条命令** —— `cargo run` 即起，首次启动自动生成默认配置 + 数据库
- **零云依赖** —— 全部本地（SQLite + 自托管），API 密钥不出机器
- **本地面板** —— `127.0.0.1:18345` 直接管理，登录可关（本地用不输密码）
- **配置自动生成** —— 首次启动无 `gateway.yaml` 自动建默认模板，不覆盖已有
- **热重载不重启** —— 改完配置下一请求生效，不用重启
- **恢复默认** —— 面板一键清空运行时设置，回落默认值
- **备份简单** —— 就 `gateway.yaml` + `runtime.db` + `gateway-logs.db` 三个文件
- **客户端直连** —— Claude Code / Codex / Crush / opencode / pi 等把 `base_url` 指过来即可
- **开关集中** —— 登录 / 透传 / 更新检测 / 显示系统资源 都在面板配置页可关
- **人类可读** —— 日志 / 状态 / 用量本地化（万 / 千 / 小时 / 分钟 / 本地时间）
- **真实数据不造假** —— 面板失败显示真实状态、空态不编造、统计全部来自真实请求

## 功能

### 网关
- OpenAI 兼容端点：`/v1/chat/completions`、`/v1/messages`、`/v1/responses`、`/v1/embeddings`
- 命名模型链（`model_routes`）：模型轮换 / 权重 / 延迟感知 / 随机 / 最闲 策略
- 通道级熔断 + 故障转移 + 重试
- 上下文窗口过滤（超长请求跳过装不下的通道）+ 硬能力过滤（识图 / 搜索按能力路由）
- 透传 Headers 统一管道：认证 + 标准头 + 供应商固定改写 + 透传（敏感头 skip 名单硬编码，安全底线不可配置）
- 上游模型嗅探（手动 detect / apply，不主动打真实上游）

### 面板（Web）
- **仪表盘**：请求数 / 总 Tokens / 输入 / 输出 / 缓存读取 / 错误率 + Provider / 模型统计 + 趋势热力图
- **日志**：请求链 / 密钥 / Provider / 模型 / 用量 / 时序 / 速度（new-api 式列组织 + 人类可读）
- **供应商**：密钥池 + 通道 + 模型映射（按权重分流）+ 透传规则（供应商级 > 全局兜底）
- **路由策略**：命名模型链 + 决策记录 + 通道熔断状态（实时，三态）
- **模型健康度**：模型聚合表 + 点开展开通道详情（成功率 / 首字 / 请求数 / 熔断）
- **密钥**：主密钥（#1，不可删）+ 分享密钥（#2+，编号记录不分类）
- **状态**：进程状态（CPU / 内存 / 版本 / 运行时间）+ 数据库状态 + 错误分布 + 延迟直方图 + 关于与升级
- **配置**：运行时设置（保留天数 / 聚合间隔 / 透传规则 / 登录密码 / 检查更新 / 显示系统资源）+ 恢复默认
- **部署**：Nginx 主备高可用拓扑 + SQLite 同步 + 实例管理
- **配置下发**：SSH 到主机同步 Agent 配置（全局默认 + 单点覆盖）
- **面板登录**（可关闭）：HMAC session token，cookie httpOnly 7 天；改密码旧 session 全失效

### 可观测
- SQLite 请求日志（明细 + 日聚合 rollup，超期自动裁剪）
- 错误分布 / 延迟直方图 / 上游通道健康 / 模型健康度（被动统计真实请求，不主动探测）

## 架构

```
Rust 网关（axum）
  ├─ /v1/*        OpenAI 兼容转发（多供应商）
  ├─ /api/*       面板 REST（管理 / 监测 / 运维）
  └─ 核心模块
       gateway/      路由策略、熔断、故障转移、透传头管道、健康度
       adapters/     客户端 agent 配置适配（claude / codex / crush / opencode / pi ...）
       monitoring/   系统状态、错误分布、延迟直方图、库状态
       runtime_settings/  运行时配置（SQLite + metadata）
       panel_auth/   面板登录（HMAC session）
       nginx/        部署拓扑生成（主备 + SQLite 同步）
       sync/         SSH 配置下发
       gateway_logs/ 请求日志 + 日聚合 rollup

Web 面板（React + Vite + Tailwind）
  └─ 页面：仪表盘 / 日志 / 供应商 / 路由 / 模型 / 密钥 / 状态 / 配置 / 部署 / 同步 / 聊天 / 代理池 / MCP
     全部真数据（失败显示真实状态，绝不 mock）
```

## 快速开始

```bash
# 构建后端
cd rs && cargo build --release

# 运行（首次启动自动生成默认 gateway.yaml + 数据库）
./target/release/myapi

# 打开面板
http://127.0.0.1:18345
```

首次使用：**Providers 页加真供应商 → 路由页建命名模型链**，下游就能调模型了。

## 配置

`config/gateway.yaml`（唯一事实来源，热重载，下一请求生效）：

```yaml
listen: 18345
providers:
  - name: openai
    base_url: "https://api.openai.com/v1"
    keys:
      - name: "主"
        api-key: "sk-..."
    channels:
      - id: ch-1
        name: gpt-4o
        weight: 1
        models:
          - name: gpt-4o
            alias: gpt-4o
model_routes:
  - alias: gpt-4o
    candidates:
      - model: gpt-4o
```

运行时设置（面板配置页，SQLite 持久化 + metadata）：日志保留天数 / 聚合间隔 / 单次上限 / 透传 Headers 默认规则 / 面板登录密码 / 检查更新 / 显示系统资源（CPU / 内存）。

## 端点

| 端点 | 说明 |
|---|---|
| `/v1/*` | 下游 OpenAI 兼容（chat / messages / responses / embeddings） |
| `/api/system/status` | 系统状态（版本 / uptime / CPU / 内存） |
| `/api/storage/status` | 数据库状态（大小 / 行数 / 保留天数） |
| `/api/settings` | 运行时配置（列表 / 保存 / 恢复默认） |
| `/api/tokens` | 密钥管理（主密钥 #1 + 分享密钥 #2+） |
| `/api/providers` | 供应商 / 密钥池 / 通道 / 透传规则 |
| `/api/routing` | 路由策略（命名链 / 决策记录 / 熔断） |
| `/api/login` `logout` `me` | 面板登录（可关闭） |
| `/api/update/check` | 升级检测（可开关） |
| `/api/deploy/*` | Nginx 部署拓扑 + SQLite 同步 |
| `/api/sync/*` | SSH 配置下发 |

## 技术栈

- **后端**：Rust + axum + rusqlite + serde_yaml + tokio
- **前端**：React + Vite + Tailwind CSS + lucide-react
- **存储**：SQLite（runtime settings + 请求日志）

## 测试

```bash
cd rs && cargo test        # 后端 300+
cd web && npx vitest run   # 前端 300+
```
