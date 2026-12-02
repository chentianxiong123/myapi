# 命名模型链使用说明

## 目标

命名链是面向用户的模型路由入口：客户端发送链名（例如 `coding`），网关按链配置选择模型节点；每个节点仍通过已有 Provider / Channel 路由到具体上游。未命中任何命名链时继续执行原有显式模型、`auto/pro/flash` 和 `model_fallback` 路径。

## 配置示例

```yaml
model_routes:
  coding:
    public_models: [coding]
    strategy: fallback              # fallback | round_robin | scored_failover
    max_attempts: 0                 # 0=整条可用模型链；否则最多进入多少个模型节点
    sticky_requests: 1               # round_robin 每个节点连续使用次数
    candidates:                      # fallback 的数组顺序即人工链顺序
      - model: deepseek-v4-pro
        priority: 100
      - model: qwen-coder
        priority: 90
      - model: kimi-coder
        priority: 80
    requirements:
      capabilities: [thinking]       # 硬过滤，不满足就不调用
      min_context_window: 128000
    scoring:
      min_samples: 3
      window: 20
      reorder_interval_seconds: 60
      hysteresis: 0.1
```

`model` 填 ChannelModel 的上游模型名或其对外 alias。链键本身可直接当模型名请求；`public_models` 是可选额外别名。模型链名和别名不能与 `auto`、`pro`、`flash` 冲突。候选模型不能在同一链重复。

## 执行语义

- `fallback`：严格照 candidates 顺序逐模型尝试；每个模型内部使用现有通道 failover 和通道熔断。
- `round_robin`：跨请求轮换首选模型；失败仍按轮换后的剩余链路继续尝试。状态在进程内，重启后重置。
- `scored_failover`：priority 数值较大的节点优先；分数只在相同 priority 内重排。每个模型至少达到 `min_samples` 才参与比较，窗口内的近期成功率、首响应延迟和 reasoning 退化共同计分。缺样本时保留人工配置顺序。

运行分数不会写回配置，也不能证明模型回答质量；它只衡量当前实例观察到的运行可用性。能力与上下文是硬约束，不以健康分代替。每节点通道尝试数受全局 `retry.max_retries` 控制；链节点数受 `max_attempts` 控制。reasoning 退化仍遵守同上游模型禁止重试。

模型健康样本、轮换位置、动态排序和最近路由决策目前都是进程内状态，重启后重新冷启动。冷启动期间不会因无数据把模型判差。UI 上的数据来自真实转发样本，不代表外部主动探测，也不取代通道熔断器。

## Web 与 API

Routing 页面可新建链、编辑 alias/策略/priority、调整节点顺序、设置能力和上下文要求，并查看近期样本、成功率、延迟、退化计数与路由决策。

- `GET /api/model-routes` / `POST /api/model-routes`：读取/保存链配置。POST 会校验，非法配置返回 `400`，不会覆盖已保存配置。
- `GET /api/model-routes/status`：返回模型健康视图和最近路由决策。
- `GET /v1/models` 当前主要列出 Provider/Channel 暴露的具体模型；客户端使用自定义链名时，应直接在客户端配置该链名。后续可把命名链纳入模型发现列表。

## 上线边界

本实现只新增代码/API/UI 能力；不要因此直接改生产 `gateway.yaml` 或默认开启某条模型链。先在隔离测试配置或非生产实例创建链路，确认真实上游名、能力声明、上下文窗口和链式故障转移后再安排配置变更。

## 当前限制与后续

- 健康状态为当前进程内被动观察；尚未落 SQLite，也没有主动模型质量探测。
- 动态评分目前只重排同一 priority，不允许跨优先级调整。
- `priority` 表达用户指定层级；fallback 则完全按节点列表顺序。
- 决策日志目前是内存中的最近 100 条，延迟值在探测阶段可能为空；请求统计仍可在请求日志页查看。
- 候选排序和熔断状态按 Channel 维护；模型运行评分按 Channel + 上游模型维护，避免多模型共用一份成功率。
- New API 的渠道测试、响应时间、成功率和自动停用思路可作为下一步健康视图参考；静态测试结果不应混入在线成功率。

## 参考结论

9router 的命名 Combo、手工模型顺序、fallback 与 round-robin 是产品交互参考；CC Switch 的人工 failover 队列、三态熔断和半开探测是恢复行为参考；New API 的 priority/weight、响应时间和成功统计用于健康维度参考。组合后的原则是：**用户配置意图边界，网关只在边界内根据运行样本优化。**

在 `rs/` 执行 `cargo test --quiet` 验证 Rust 侧；在 `web/` 执行 `npm run build` 验证 UI。

## 参考来源

- CC Switch: `src-tauri/src/proxy/provider_router.rs`, `src-tauri/src/proxy/circuit_breaker.rs`, `src-tauri/src/database/dao/failover.rs`
- 9router: `open-sse/services/combo.js`, `src/lib/db/repos/settingsRepo.js`
- New API: `model/channel_cache.go`, `model/perf_metric.go`, `service/channel_select.go`
- 项目设计基线: `docs/模型轮换与动态评分设计.md`

> 本文描述命名模型链的配置、执行语义和当前限制。