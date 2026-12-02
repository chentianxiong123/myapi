//! repetition（reasoning 通道输出退化检测）
//!
//! 目标：模型**思维链**退化成循环时，在几十到几百个字符内识别，让网关能换模型重试。
//!
//! # 为什么只看 reasoning
//!
//! 实测证据（跨框架、跨模型）：
//! - Roo Code：现有重复检测**只检查 tool call，不检查 reasoning content** → reasoning-only 退化被当成「空响应」
//! - Cursor 官方：Auto 模式下「Loop detection sometimes doesn't catch a loop in the thinking block」
//! - DSH #10993：8 个严重退化 step 全部是 CoT 文本复读，`dsh-repeat-tool-reminder` 对 reasoning **零覆盖**
//! - 全部真实案例几乎都在 reasoning 通道，content 通道反而正常
//!
//! # 检测原理：最小周期 + 多样性
//!
//! 用真实样本标定过各统计量的区分度（实测数据）：
//!
//! | 样本 | 4-gram 最高频率 | 2-char 多样性 | **最小周期 P** |
//! |---|---|---|---|
//! | 单字符刷屏（退化） | 1.000 | 0.011 | **P=1, reps=300** |
//! | 动作短语轮换（退化） | 0.034 | 0.421 | **P=51, reps=20** |
//! | 中文短节律（退化） | 0.129 | — | **P=8, reps=60** |
//! | 符号循环（退化） | — | — | **P=6, reps=120** |
//! | 正常英文 | 0.069 | 0.642 | **none** |
//! | 正常中文 | 0.033 | 0.663 | **none** |
//!
//! 结论：n-gram 频率和块多样性**对「动作短语轮换」「嵌入式碎片」失明**
//! （指标与正常文本几乎一样），只有**周期性**能稳定区分。
//! 所以主检查是「尾部最小周期」，多样性检查只兜底单字符刷屏。
//!
//! # 为什么按字符而非按空白切分
//!
//! 真实退化形态（实测样本）：
//! - 中文短节律：「好。」「发。」「好。执行。」——按空白切分会变成一个整 token，抓不到
//! - 符号循环：`the = the = the =`、`.0.0.0.0`
//! - 动作短语轮换：`Let me write. OK. Go. Output.`
//!
//! # 开销
//!
//! 只保留最后 `window` 个字符，内存 O(window)。每个字符最多比较
//! `MAX_PERIOD` 个候选周期，且正常文本通常在第一个字符就比较失败；
//! 多样性检查只哈希最近 96 个字符组成的 2-char 块。无字符串分配。

use crate::gateway::RepetitionConfig;
use std::collections::{HashSet, VecDeque};

/// 触发原因（稳定枚举，便于日志聚合）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepetitionReason {
    /// 尾部存在稳定重复周期（严格周期退化）。
    TailCycle,
    /// 窗口多样性崩塌（单 token 刷屏）。
    LowDiversity,
}

impl RepetitionReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TailCycle => "tail_cycle",
            Self::LowDiversity => "low_diversity",
        }
    }
}

/// 触发事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepetitionEvent {
    pub reason: RepetitionReason,
    /// 已检测到的字符数。
    pub chars_seen: usize,
}

/// 在线检测器：逐字符喂入（reasoning 文本），返回是否触发。
///
/// 状态只保留尾部窗口，内存 O(window)。
pub struct RepetitionGuard {
    cfg: RepetitionConfig,
    /// 实际窗口（保守下限 256，避免过小窗口误报）。
    window: usize,
    /// 尾部字符缓冲。
    buf: VecDeque<char>,
    /// 已见字符总数。
    seen: usize,
}

impl RepetitionGuard {
    pub fn new(cfg: RepetitionConfig) -> Self {
        let window = cfg.window.max(256);
        Self { cfg, window, buf: VecDeque::with_capacity(window), seen: 0 }
    }

    /// 喂入一段 reasoning 文本。
    pub fn feed(&mut self, text: &str) -> Option<RepetitionEvent> {
        for c in text.chars() {
            self.seen += 1;
            if self.buf.len() == self.window {
                self.buf.pop_front();
            }
            self.buf.push_back(c);
            // 太短不判：正常推理开头不该误报。
            if self.seen < 64 {
                continue;
            }
            if let Some(r) = self.check() {
                return Some(RepetitionEvent { reason: r, chars_seen: self.seen });
            }
        }
        None
    }

    fn check(&self) -> Option<RepetitionReason> {
        let n = self.buf.len();
        if n < 64 {
            return None;
        }

        // 1) 周期性检测（主力）：找尾部能重复至少 min_reps 次的最小周期单元。
        //    实测可区分：动作短语轮换(P=51)、单字符刷屏(P=1)、
        //    中文短节律(P=8)、符号循环(P=6)；正常文本全部为 none。
        if let Some(reason) = self.check_period(n) {
            return Some(reason);
        }

        // 2) 多样性崩塌：最近 96 字符的 distinct 块占比过低。
        if let Some(reason) = self.check_diversity(n) {
            return Some(reason);
        }

        None
    }

    /// 周期性检测：找尾部能重复至少 `min_reps` 次的最小周期单元。
    ///
    /// 用**最小**周期而非任意匹配——自然语言里「the ... the ...」这种
    /// 偶然重复不会构成小周期；真正的循环会有稳定的最小周期 P。
    fn check_period(&self, n: usize) -> Option<RepetitionReason> {
        const MAX_PERIOD: usize = 96;
        // 默认 6 次：正常文本里同一段话重复 4 遍是合理的，
        // 真实退化会重复 20+ 遍（实测：动作短语轮换 20、中文短节律 60、符号循环 120）。
        // 允许配置调低，但 2 次以下没有统计意义。
        let min_reps = self.cfg.max_repeats.max(2);
        for p in 1..=MAX_PERIOD.min(n / 2) {
            let mut reps = 1usize;
            while (reps + 1) * p <= n {
                let mut same = true;
                for k in 0..p {
                    if self.buf[n - (reps + 1) * p + k] != self.buf[n - reps * p + k] {
                        same = false;
                        break;
                    }
                }
                if !same {
                    break;
                }
                reps += 1;
            }
            if reps >= min_reps {
                return Some(RepetitionReason::TailCycle);
            }
        }
        None
    }

    /// 多样性崩塌：最近 96 字符按 2 字符切块，distinct 占比过低。
    fn check_diversity(&self, n: usize) -> Option<RepetitionReason> {
        const LOCAL: usize = 96;
        if n < LOCAL {
            return None;
        }
        let start = n - LOCAL;
        let mut blocks = HashSet::with_capacity(LOCAL / 2);
        let mut count = 0usize;
        for i in (start..n).step_by(2) {
            if i + 1 >= n {
                break;
            }
            blocks.insert((self.buf[i], self.buf[i + 1]));
            count += 1;
        }
        if count >= 8 && (blocks.len() as f64) / (count as f64) < self.cfg.min_unique_ratio {
            return Some(RepetitionReason::LowDiversity);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> RepetitionConfig {
        RepetitionConfig::default()
    }

    #[test]
    fn normal_prose_does_not_trigger() {
        let text = "the quick brown fox jumps over the lazy dog and then runs away into the forest \
                    where it hides for a while before coming back out again to see the sun and the moon";
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed(text).is_none());
    }

    #[test]
    fn normal_chinese_does_not_trigger() {
        let text = "我需要先检查文件系统的挂载状态，然后确认对应的设备节点是否存在，最后再验证挂载参数是否正确。整个过程需要小心处理，避免遗漏任何细节。"
            .repeat(4);
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed(&text).is_none());
    }

    #[test]
    fn chinese_short_rhythm_triggers() {
        let text = "好。执行。OK。".repeat(60);
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed(&text).is_some(), "中文短节律应触发");
    }

    #[test]
    fn symbol_loop_triggers() {
        let text = "the = the = the = ".repeat(40);
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed(&text).is_some(), "符号循环应触发");
    }

    #[test]
    fn action_phrase_rotation_triggers() {
        let text = "Let me write. OK. Go. Output. Now. Writing. Final. ".repeat(20);
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed(&text).is_some(), "动作短语轮换应触发");
    }

    #[test]
    fn single_char_spam_triggers() {
        let text = "a".repeat(300);
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed(&text).is_some(), "单字符刷屏应触发");
    }

    #[test]
    fn short_text_does_not_trigger() {
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed("好的，我来处理这个问题。").is_none());
    }

    #[test]
    fn mild_repetition_does_not_trigger() {
        let text = "note this value. check the value again. note this value. check the value again. \
                    the result is stable and the analysis confirms this observation holds true.";
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed(text).is_none());
    }

    #[test]
    fn long_english_reasoning_does_not_trigger() {
        let text = "I will check the filesystem mount state first, then confirm the device node exists, \
                    and finally verify that the mount parameters are correct. Let me be careful to not \
                    miss any detail here. "
            .repeat(4);
        let mut g = RepetitionGuard::new(cfg());
        assert!(g.feed(&text).is_none());
    }
}
