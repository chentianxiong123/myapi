//! 泵（Pump）—— 从缓冲池读，写给客户端；上游挂了就换写入方。
//!
//! ## 职责
//!
//! 泵是「客户端 TCP 连接」的唯一写入方。它只做三件事：
//!
//! 1. **从池读**：有数据就写给客户端
//! 2. **池空时**：发 keepalive 续命，等写入方
//! 3. **写入方挂了**：触发换模型（通过 `on_writer_failed` 回调），新写入方往同一个池写
//!
//! ## 为什么不透传
//!
//! 透传 = 上游 chunk 到了立刻写给客户端 → 上游一断，客户端就断。
//! 泵 = 池是唯一真相，上游只是「往池里写的可替换写入方」。
//!
//! **下游连的是我们，不是上游。我们不断，下游就不断。**
//!
//! ## 结束符
//!
//! 结束符由**泵**发，不是上游发。上游的结束符只是「写入方说完了」：
//! - 写入方 `Done` + 池读空 → 泵发结束符（`[DONE]` / `message_stop` / `response.completed`）
//! - 写入方 `Failed` + 池读空 + 换模型也失败 → L3 收场（仍发结束符，不发错误）
//!
//! ## 背压
//!
//! 池满 → 泵暂停读上游（`write` 返回 false → 上游 TCP 自然背压）。

use super::buffer_pool::{BufferPool, WriterState};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

/// 泵的输出项
#[derive(Debug)]
pub enum PumpItem {
    /// 数据（原样写给客户端）
    Data(bytes::Bytes),
    /// keepalive（SSE 注释行，客户端忽略）
    Keepalive,
    /// 结束（泵决定发结束符了）
    Done,
}

/// 泵的配置（在池配置之外，泵自己的行为）
#[derive(Debug, Clone)]
pub struct PumpConfig {
    /// 池配置
    pub pool: super::buffer_pool::PoolConfig,
    /// 首字节前的最长等待（池一直空着，等写入方）
    pub first_byte_timeout: Duration,
}

impl Default for PumpConfig {
    fn default() -> Self {
        Self {
            pool: super::buffer_pool::PoolConfig::default(),
            first_byte_timeout: Duration::from_secs(10),
        }
    }
}

/// 泵：驱动「池 → 客户端」的单向流
pub struct Pump {
    pool: BufferPool,
    cfg: PumpConfig,
    start: Instant,
    last_output: Instant,
    /// 首字节是否已发出
    first_byte_sent: bool,
    /// 是否已结束
    finished: bool,
    /// 待发的 keepalive（池空时）
    pending_keepalive: bool,
}

impl Pump {
    pub fn new(cfg: PumpConfig) -> Self {
        let now = Instant::now();
        Self {
            pool: BufferPool::new(cfg.pool.clone()),
            cfg,
            start: now,
            last_output: now,
            first_byte_sent: false,
            finished: false,
            pending_keepalive: false,
        }
    }

    /// 写入方写数据（上游 tap 调用）
    pub fn write(&mut self, bytes: bytes::Bytes, is_terminal: bool) -> bool {
        self.pool.write(bytes, is_terminal)
    }

    /// 写入方失败（上游挂了）
    pub fn fail_writer(&mut self) {
        self.pool.fail_writer();
    }

    /// 换写入方成功（新上游接手）
    pub fn switch_writer(&mut self) {
        self.pool.switch_writer();
    }

    /// 池满（背压信号）
    pub fn is_full(&self) -> bool {
        self.pool.is_full()
    }

    /// 是否已结束
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// 池缓冲字节数（可观测）
    pub fn buffered(&self) -> usize {
        self.pool.buffered()
    }

    /// 写入方切换次数（可观测）
    pub fn writer_switches(&self) -> u64 {
        self.pool.writer_switches
    }

    /// keepalive 次数（可观测）
    pub fn keepalives(&self) -> u64 {
        self.pool.keepalive_count
    }

    /// 泵的下一步动作
    fn next_action(&mut self) -> PumpItem {
        let now = Instant::now();

        // ① 池里有数据 → 读出来写
        if let Some(chunk) = self.pool.read() {
            self.last_output = now;
            self.pending_keepalive = false;
            if !self.first_byte_sent {
                self.first_byte_sent = true;
            }
            // 结束符在数据里（写入方说完了）→ 读完这段就结束
            if chunk.is_terminal {
                self.finished = true;
                return PumpItem::Data(chunk.bytes);
            }
            return PumpItem::Data(chunk.bytes);
        }

        // ② 池空
        // ②a 写入方已 Done → 发结束符（L3）
        if self.pool.writer() == WriterState::Done {
            self.finished = true;
            return PumpItem::Done;
        }
        // ②b 写入方 Failed 且池空 → 等换模型；超了空窗上限 → L3 收场
        if self.pool.writer() == WriterState::Failed {
            if self.pool.gap_exceeded(self.last_output, now) {
                self.finished = true;
                return PumpItem::Done;
            }
            // 还没超时 → 发 keepalive 等
            self.pending_keepalive = true;
            return PumpItem::Keepalive;
        }
        // ②c 写入方 Writing 但池空 → 首字节等超时 / keepalive
        if !self.first_byte_sent {
            if now.duration_since(self.start) >= self.cfg.first_byte_timeout {
                // 首字节超时：写入方可能挂了
                self.pool.fail_writer();
                return PumpItem::Keepalive;
            }
            return PumpItem::Keepalive;
        }
        // 首字节已发，池空，写入方还活着 → keepalive
        self.pending_keepalive = true;
        PumpItem::Keepalive
    }
}

impl futures_core::Stream for Pump {
    type Item = Result<bytes::Bytes, std::io::Error>;

    /// 事件驱动：从不空转。
    ///
    /// - 池有数据 → 立刻读出来返回 Ready
    /// - 池空且写入方活着 → 注册定时器（keepalive 间隔 / 首字节超时 / 空窗上限），返回 Pending
    /// - 池空且写入方 Done/Failed 超时 → 结束
    ///
    /// 定时器到点由 tokio 唤醒 → 重新 poll → 要么发 keepalive，要么收场。
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.finished {
            return Poll::Ready(None);
        }

        // ① 池里有数据 → 立刻读
        if let Some(chunk) = self.pool.read() {
            self.last_output = Instant::now();
            self.first_byte_sent = true;
            if chunk.is_terminal {
                self.finished = true;
            }
            return Poll::Ready(Some(Ok(chunk.bytes)));
        }

        // ② 池空：先看是否该发 keepalive（定时器到点后由 next_action 判定）
        if self.pool.needs_keepalive(self.last_output, Instant::now()) {
            self.pool.keepalive_count += 1;
            self.last_output = Instant::now();
            return Poll::Ready(Some(Ok(super::buffer_pool::keepalive_frame())));
        }

        // ③ 决定下一次唤醒时间
        let now = Instant::now();
        let deadline = if !self.first_byte_sent {
            // 首字节还没发：等首字节超时
            self.start + self.cfg.first_byte_timeout
        } else if self.pool.writer() == WriterState::Writing {
            // 写入方还活着：等 keepalive 间隔
            now + self.pool.cfg().keepalive_interval
        } else {
            // 写入方 Done → 立刻收场；Failed → 等空窗上限
            if self.pool.writer() == WriterState::Done {
                self.finished = true;
                return Poll::Ready(None);
            }
            self.last_output + self.pool.cfg().max_gap
        };

        // 注册定时器：到点唤醒（不空转）
        let waker = cx.waker().clone();
        tokio::spawn(async move {
            tokio::time::sleep(deadline.saturating_duration_since(Instant::now())).await;
            waker.wake();
        });

        // 首字节超时了 → 写入方可能挂了，标记失败（下次 poll 会走 Failed 分支）
        if !self.first_byte_sent && now >= self.start + self.cfg.first_byte_timeout {
            self.pool.fail_writer();
        }

        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn pump() -> Pump {
        Pump::new(PumpConfig {
            pool: super::super::buffer_pool::PoolConfig {
                max_bytes: 1024,
                first_byte_wait: Duration::from_millis(10),
                keepalive_interval: Duration::from_millis(5),
                max_gap: Duration::from_millis(30),
                total_budget: Duration::from_secs(1),
            },
            first_byte_timeout: Duration::from_millis(20),
        })
    }

    /// 直接 poll（不用 next()，避免 Pending 被吞）
    fn poll_item(p: &mut Pump) -> Option<PumpItem> {
        use std::task::Context;
        let waker = futures_util::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        match futures_core::Stream::poll_next(Pin::new(p), &mut cx) {
            Poll::Ready(Some(Ok(b))) => {
                if b.as_ref() == b": keepalive\n\n" {
                    Some(PumpItem::Keepalive)
                } else {
                    Some(PumpItem::Data(b))
                }
            }
            Poll::Ready(None) => Some(PumpItem::Done),
            _ => None,
        }
    }

    async fn next_item(p: &mut Pump) -> Option<PumpItem> {
        // 事件驱动：Pending 时等定时器唤醒
        for _ in 0..50 {
            if let Some(item) = poll_item(p) {
                return Some(item);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        None
    }

    #[tokio::test]
    async fn data_then_done() {
        let mut p = pump();
        p.write(bytes::Bytes::from_static(b"hi"), true);
        let mut out = Vec::new();
        while let Some(item) = next_item(&mut p).await {
            match item {
                PumpItem::Data(b) => out.extend_from_slice(&b),
                PumpItem::Keepalive => {}
                PumpItem::Done => break,
            }
        }
        assert_eq!(String::from_utf8(out).unwrap(), "hi");
        assert!(p.is_finished());
    }

    #[tokio::test]
    async fn keepalive_when_pool_empty_and_writer_alive() {
        // 首字节已发 + 池空 + 写入方活着 → 定时器到点 → Pending（不空转）
        let mut p = pump();
        p.write(bytes::Bytes::from_static(b"x"), false);
        let first = next_item(&mut p).await;
        assert!(matches!(first, Some(PumpItem::Data(_))), "先读走数据");
        // 池空 → Pending，等 keepalive 间隔（不空转）
        assert!(poll_item(&mut p).is_none(), "池空应 Pending");
        // 等过一个 keepalive 间隔
        tokio::time::sleep(Duration::from_millis(20)).await;
        let item = next_item(&mut p).await;
        assert!(matches!(item, Some(PumpItem::Keepalive)), "定时器到点应发 keepalive");
        assert_eq!(p.keepalives(), 1);
    }

    #[tokio::test]
    async fn writer_fail_then_switch_keeps_data() {
        let mut p = pump();
        p.write(bytes::Bytes::from_static(b"a"), false);
        p.fail_writer();
        p.switch_writer();
        p.write(bytes::Bytes::from_static(b"b"), true);
        let mut out = Vec::new();
        while let Some(item) = next_item(&mut p).await {
            match item {
                PumpItem::Data(b) => out.extend_from_slice(&b),
                PumpItem::Keepalive => {}
                PumpItem::Done => break,
            }
        }
        assert_eq!(String::from_utf8(out).unwrap(), "ab");
        assert_eq!(p.writer_switches(), 2);
    }

    #[tokio::test]
    async fn no_busy_loop_when_idle() {
        // 池空、写入方活着：应该 Pending（不空转），200ms 内最多 1 次 keepalive
        let mut p = pump();
        let t0 = Instant::now();
        let _ = next_item(&mut p).await;
        let _ = next_item(&mut p).await;
        // 两次调用都靠定时器驱动，不应该 busy loop 出成千上万次
        assert!(p.keepalives() <= 3, "keepalive 次数过多: {}", p.keepalives());
        assert!(t0.elapsed() < Duration::from_secs(1));
    }
}