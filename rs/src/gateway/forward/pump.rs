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

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.finished {
            return Poll::Ready(None);
        }
        match self.next_action() {
            PumpItem::Data(b) => {
                if self.finished {
                    // 最后一段数据 + 结束：先发数据，下个 poll 再 None
                    Poll::Ready(Some(Ok(b)))
                } else {
                    Poll::Ready(Some(Ok(b)))
                }
            }
            PumpItem::Keepalive => {
                self.pool.keepalive_count += 1;
                Poll::Ready(Some(Ok(super::buffer_pool::keepalive_frame())))
            }
            PumpItem::Done => {
                self.finished = true;
                Poll::Ready(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pump() -> Pump {
        Pump::new(PumpConfig {
            pool: super::super::buffer_pool::PoolConfig {
                max_bytes: 1024,
                first_byte_wait: Duration::from_millis(10),
                keepalive_interval: Duration::from_millis(5),
                max_gap: Duration::from_millis(50),
                total_budget: Duration::from_secs(1),
            },
            first_byte_timeout: Duration::from_millis(30),
        })
    }

    #[test]
    fn data_then_done() {
        let mut p = pump();
        p.write(bytes::Bytes::from_static(b"hi"), true);
        let mut out = Vec::new();
        while let Some(item) = next(&mut p) {
            match item {
                PumpItem::Data(b) => out.extend_from_slice(&b),
                PumpItem::Keepalive => {}
                PumpItem::Done => break,
            }
        }
        assert_eq!(String::from_utf8(out).unwrap(), "hi");
        assert!(p.is_finished());
    }

    #[test]
    fn keepalive_when_pool_empty_and_writer_alive() {
        let mut p = pump();
        // 池空、写入方活着、首字节未发 → keepalive
        let item = next(&mut p).unwrap();
        assert!(matches!(item, PumpItem::Keepalive));
        assert_eq!(p.keepalives(), 1);
    }

    #[test]
    fn writer_fail_then_switch_keeps_data() {
        let mut p = pump();
        p.write(bytes::Bytes::from_static(b"a"), false);
        p.fail_writer();
        p.switch_writer();
        p.write(bytes::Bytes::from_static(b"b"), true);
        let mut out = Vec::new();
        while let Some(item) = next(&mut p) {
            match item {
                PumpItem::Data(b) => out.extend_from_slice(&b),
                PumpItem::Keepalive => {}
                PumpItem::Done => break,
            }
        }
        assert_eq!(String::from_utf8(out).unwrap(), "ab");
        assert_eq!(p.writer_switches(), 2);
    }

    fn next(p: &mut Pump) -> Option<PumpItem> {
        use futures_core::Stream;
        let mut s = Pin::new(p);
        match s.poll_next(&mut Context::from_waker(futures_util::task::noop_waker_ref())) {
            Poll::Ready(Some(Ok(b))) => {
                if b.is_empty() {
                    None
                } else {
                    // 用 keepalive 帧判断类型
                    if b.as_ref() == b": keepalive\n\n" {
                        Some(PumpItem::Keepalive)
                    } else {
                        Some(PumpItem::Data(b))
                    }
                }
            }
            Poll::Ready(None) => Some(PumpItem::Done),
            Poll::Ready(Some(Err(_))) => None,
            Poll::Pending => None,
        }
    }
}