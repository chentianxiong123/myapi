//! constants（精确拆分）
use super::super::*;

/// TTFT 滑动窗口大小已产品化：circuit_breaker.ttft_window_size（默认 10），见 routing_cfg.rs。
/// 早期本常量为硬编码，且曾有一个按秒的 latency_window_seconds 字段（从未实现，已删）。

/// 延迟 buffer 比例（学 lowest_latency_buffer，避免延迟接近时反复横跳）
pub(crate) const LATENCY_BUFFER_RATIO: f64 = 0.2;

/// 无延迟记录通道的中性分数（低于已知的差通道，但不抢最快的）
/// 注：算法常量（非产品配置），60s 是经验值。
pub(crate) const NEUTRAL_LATENCY_SCORE: f64 = 60_000.0;