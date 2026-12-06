//! 流缓冲池 + 泵（Buffer Pool + Pump）—— 端到端可控流。
//!
//! ## 为什么存在
//!
//! **下游连的是我们，不是上游。我们不断，下游就不断。**
//!
//! 透传（旧）把端到端连接降级成了管道：上游 chunk 到了立刻写给客户端 →
//! 上游一断（TCP reset / 不发 / 吐 error），客户端就断。
//!
//! 缓冲池把「上游」和「下游」解耦：
//!
//! ```text
//!   上游 A ──> 解析器 ──> 缓冲池（窗口 W / 上限 M）──> 泵 ──> 客户端 TCP（永远不断）
//!                       └──────────^──────────────────┘
//!                                  │ 上游挂了？
//!                                  ▼
//!                             换模型 B，往同一个池子写
//! ```
//!
//! - 客户端看到：一条永不间断的流
//! - 上游换几次：客户端不知道
//! - 池子空了：泵发 keepalive（SSE 注释行）等下一批
//! - 永远不发错误：最坏是内容短（L3 收场，补结束符）
//!
//! ## 设计要点
//!
//! 1. **池是唯一真相**：泵只从池读，不直接碰上游
//! 2. **上游是可替换的写入方**：A/B/C 谁写都行，泵不关心
//! 3. **结束符由泵发**：上游的结束符只是「写入方说完了」，不是「下游该结束了」
//! 4. **背压**：池满 → 暂停读上游（TCP 自然背压）
//! 5. **协议无关**：池里是**原始字节**（已按 SSE 帧切分），各家协议只是不同的-tap
//!
//! ## 与链契约的关系
//!
//! 链是**模型侧**契约（下游只看到链名）；缓冲池是**流侧**契约（下游只看到一条不断的流）。
//! 两者合起来 = 下游全链无感。

use std::collections::VecDeque;
use std::time::Duration;

/// 池子配置
#[derive(Debug, Clone)]
pub struct PoolConfig {
    /// 池子上限（字节）：超了 → 背压（暂停读上游）
    pub max_bytes: usize,
    /// 泵最多等多久（首字延迟）：池空时超过这个时间发首个 keepalive
    pub first_byte_wait: Duration,
    /// 池空时发 keepalive 的间隔
    pub keepalive_interval: Duration,
    /// 换模型最长容忍空窗：超了 → L3 收场
    pub max_gap: Duration,
    /// 整条流总预算
    pub total_budget: Duration,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            max_bytes: 256 * 1024,
            first_byte_wait: Duration::from_millis(200),
            keepalive_interval: Duration::from_secs(5),
            max_gap: Duration::from_secs(30),
            total_budget: Duration::from_secs(120),
        }
    }
}

/// 写入方的状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterState {
    /// 正在写
    Writing,
    /// 说完了（收到结束符 / 流正常结束）
    Done,
    /// 挂了（可换写入方）
    Failed,
}

/// 池里的一段数据
#[derive(Debug)]
pub struct Chunk {
    pub bytes: bytes::Bytes,
    /// 这段数据是否含结束符（[DONE] / message_stop / response.completed）
    pub is_terminal: bool,
}

/// 缓冲池：写入方往里写，泵从里读
pub struct BufferPool {
    cfg: PoolConfig,
    queue: VecDeque<Chunk>,
    buffered: usize,
    /// 写入方状态
    writer: WriterState,
    /// 是否已经向客户端发过数据（首字节是否已发出）
    pub client_started: bool,
    /// 统计
    pub keepalive_count: u64,
    pub writer_switches: u64,
}

impl BufferPool {
    pub fn new(cfg: PoolConfig) -> Self {
        Self {
            cfg,
            queue: VecDeque::new(),
            buffered: 0,
            writer: WriterState::Writing,
            client_started: false,
            keepalive_count: 0,
            writer_switches: 0,
        }
    }

    /// 池子是否满（背压信号）
    pub fn is_full(&self) -> bool {
        self.buffered >= self.cfg.max_bytes
    }

    /// 池子是否为空
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// 当前缓冲字节数
    pub fn buffered(&self) -> usize {
        self.buffered
    }

    /// 写入方状态
    pub fn writer(&self) -> WriterState {
        self.writer
    }

    /// 写入一段数据。返回 false = 池满（调用方应背压）。
    pub fn write(&mut self, bytes: bytes::Bytes, is_terminal: bool) -> bool {
        if self.is_full() {
            return false;
        }
        self.buffered += bytes.len();
        self.queue.push_back(Chunk { bytes, is_terminal });
        if is_terminal {
            self.writer = WriterState::Done;
        }
        true
    }

    /// 标记写入方失败（可换写入方）
    pub fn fail_writer(&mut self) {
        if self.writer == WriterState::Writing {
            self.writer = WriterState::Failed;
            self.writer_switches += 1;
        }
    }

    /// 换写入方（上游挂了 → 新上游接手）
    pub fn switch_writer(&mut self) {
        self.writer = WriterState::Writing;
        self.writer_switches += 1;
    }

    /// 泵读一段。返回 None = 池空且写入方已结束/失败。
    pub fn read(&mut self) -> Option<Chunk> {
        let chunk = self.queue.pop_front()?;
        self.buffered = self.buffered.saturating_sub(chunk.bytes.len());
        if !chunk.bytes.is_empty() {
            self.client_started = true;
        }
        Some(chunk)
    }

    /// 是否需要发 keepalive（池空 + 写入方还活着 + 距上次输出超过间隔）
    pub fn needs_keepalive(&self, last_output: std::time::Instant, now: std::time::Instant) -> bool {
        self.queue.is_empty()
            && self.writer == WriterState::Writing
            && now.duration_since(last_output) >= self.cfg.keepalive_interval
    }

    /// 是否超了换模型空窗上限
    pub fn gap_exceeded(&self, last_output: std::time::Instant, now: std::time::Instant) -> bool {
        now.duration_since(last_output) >= self.cfg.max_gap
    }

    /// 是否超了总预算
    pub fn budget_exceeded(&self, start: std::time::Instant, now: std::time::Instant) -> bool {
        now.duration_since(start) >= self.cfg.total_budget
    }

    pub fn cfg(&self) -> &PoolConfig {
        &self.cfg
    }
}

/// SSE keepalive 注释行（客户端按 SSE 规范忽略）
pub fn keepalive_frame() -> bytes::Bytes {
    bytes::Bytes::from_static(b": keepalive\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_then_read_preserves_order() {
        let mut p = BufferPool::new(PoolConfig::default());
        assert!(p.write(bytes::Bytes::from_static(b"a"), false));
        assert!(p.write(bytes::Bytes::from_static(b"b"), true));
        assert_eq!(&p.read().unwrap().bytes[..], b"a");
        assert_eq!(&p.read().unwrap().bytes[..], b"b");
        assert!(p.read().is_none());
        assert_eq!(p.writer(), WriterState::Done);
    }

    #[test]
    fn backpressure_when_full() {
        let mut p = BufferPool::new(PoolConfig { max_bytes: 4, ..Default::default() });
        assert!(p.write(bytes::Bytes::from_static(b"ab"), false));
        assert!(p.write(bytes::Bytes::from_static(b"cd"), false));
        assert!(p.is_full());
        assert!(!p.write(bytes::Bytes::from_static(b"e"), false), "池满应拒绝");
    }

    #[test]
    fn writer_switch_keeps_buffer() {
        // 上游 A 写了一半挂了 → 换 B，池里的数据不丢
        let mut p = BufferPool::new(PoolConfig::default());
        p.write(bytes::Bytes::from_static(b"hello "), false);
        p.fail_writer();
        assert_eq!(p.writer(), WriterState::Failed);
        p.switch_writer();
        p.write(bytes::Bytes::from_static(b"world"), true);
        let mut out = Vec::new();
        while let Some(c) = p.read() {
            out.extend_from_slice(&c.bytes);
        }
        assert_eq!(String::from_utf8(out).unwrap(), "hello world");
        assert_eq!(p.writer_switches, 2); // fail + switch 各算一次
    }

    #[test]
    fn keepalive_only_when_idle_and_alive() {
        let p = BufferPool::new(PoolConfig::default());
        let t0 = std::time::Instant::now();
        // 刚启动、池空、写入方活着、但没到间隔 → 不发
        assert!(!p.needs_keepalive(t0, t0));
        // 超过间隔 → 发
        assert!(p.needs_keepalive(t0, t0 + Duration::from_secs(6)));
    }

    #[test]
    fn terminal_marks_done() {
        let mut p = BufferPool::new(PoolConfig::default());
        p.write(bytes::Bytes::from_static(b"data: [DONE]\n\n"), true);
        assert_eq!(p.writer(), WriterState::Done);
        assert!(p.read().unwrap().is_terminal);
    }
}