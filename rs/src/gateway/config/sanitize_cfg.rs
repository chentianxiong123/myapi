//! sanitize 配置（整流器 / 循环检测开关，全部可选）
//!
//! 热生效：`load_config` 每次请求重新读盘（见 `gateway/routing.rs`），
//! 改 `config/gateway.yaml` 后下一个请求即用新配置，无需重启。
//!
//! 全部字段 `#[serde(default)]`：整块缺失 = 全关，行为与未装整流器一致。

use serde::{Deserialize, Serialize};

/// 整流失败时的处置方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OnUnrepairable {
    /// 不转发坏数据：整包 4xx/5xx 拒掉，客户端可重试/切模型。
    #[default]
    Reject,
    /// 原样透传（保留旧行为，不推荐：坏数据会进客户端历史）。
    Passthrough,
}

/// 工具身份整流器配置。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SanitizeConfig {
    /// 总开关：false 时整流器完全不挂链（零开销）。
    pub enabled: bool,
    /// 补全缺失的 tool_call `id`（用上游 responseId + index 合成稳定 id）。
    pub repair_tool_identity: bool,
    /// 闭合被 max_tokens 截断的 tool_call arguments JSON。
    pub repair_truncated_json: bool,
    /// 修不了时怎么办。
    pub on_unrepairable: OnUnrepairable,
}

/// 循环检测配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RepetitionConfig {
    /// 总开关：false 时看门狗完全不挂链（零开销）。
    pub enabled: bool,
    /// 尾部滑窗大小（字符，不是 token；实现保守下限 256）。
    pub window: usize,
    /// 尾部同一周期至少重复次数（越小越敏感；默认 6）。
    pub max_repeats: usize,
    /// 最近 96 字符内 distinct 2-char 块占比低于此值即判定多样性崩塌。
    pub min_unique_ratio: f64,
    /// 触发后动作：terminate 丢弃整个响应并换模型重试；flag 只打日志不干预。
    pub action: RepetitionAction,
    /// 探测缓冲：转发前先缓冲多少 reasoning 字符再放行（0 = 不预读，直接透传）。
    ///
    /// 缓冲的意义：客户端在裁决前收不到任何字节 → 退化时可完整重试，
    /// 客户端无感、循环内容不落盘。代价是首字延迟增加。
    /// 注意：一旦放行就不再检测，后续退化仍可能发生。
    pub probe_tokens: usize,
}

/// 循环触发后的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepetitionAction {
    /// 终止流：返回 502，客户端可重试/切模型。
    #[default]
    Terminate,
    /// 只记录，不干预流（用于灰度观察误报率）。
    Flag,
}

impl Default for RepetitionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            window: 512,
            max_repeats: 6,
            min_unique_ratio: 0.28,
            action: RepetitionAction::Terminate,
            probe_tokens: 512,
        }
    }
}

impl SanitizeConfig {
    /// 是否真的需要挂整流器（总开关 + 至少一项修复开启）。
    pub fn active(&self) -> bool {
        self.enabled && (self.repair_tool_identity || self.repair_truncated_json)
    }
}

impl RepetitionConfig {
    /// 是否真的需要挂看门狗。
    pub fn active(&self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 接入 GatewayConfig 时的形状验证（不依赖完整 GatewayConfig 构造）。
    #[derive(Debug, Deserialize)]
    struct Wrapper {
        #[serde(default)]
        sanitize: SanitizeConfig,
        #[serde(default)]
        repetition: RepetitionConfig,
    }

    #[test]
    fn default_is_all_off() {
        let s = SanitizeConfig::default();
        assert!(!s.enabled);
        assert!(!s.active());
        let r = RepetitionConfig::default();
        assert!(!r.enabled);
        assert!(!r.active());
    }

    #[test]
    fn enabled_without_repairs_is_inactive() {
        let s = SanitizeConfig { enabled: true, ..Default::default() };
        assert!(!s.active(), "开了总开关但没开任何修复项 → 不挂链");
    }

    #[test]
    fn yaml_missing_block_is_all_off() {
        let cfg: Wrapper = serde_yaml::from_str("listen: 8317\n").unwrap();
        assert!(!cfg.sanitize.active());
        assert!(!cfg.repetition.active());
    }

    #[test]
    fn yaml_partial_block_keeps_defaults() {
        let raw = "sanitize:\n  enabled: true\n  repair_tool_identity: true\n";
        let cfg: Wrapper = serde_yaml::from_str(raw).unwrap();
        assert!(cfg.sanitize.active());
        assert!(!cfg.sanitize.repair_truncated_json, "未写字段取默认 false");
        assert_eq!(cfg.sanitize.on_unrepairable, OnUnrepairable::Reject);
    }

    #[test]
    fn repetition_defaults_are_sane() {
        let r = RepetitionConfig::default();
        assert_eq!(r.window, 512);
        assert_eq!(r.max_repeats, 6);
        assert_eq!(r.action, RepetitionAction::Terminate);
    }
}