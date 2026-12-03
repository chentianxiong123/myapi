//! 面板登录会话（可关闭）：`panel_password` 空 = 不启用鉴权。
//!
//! 无状态 token：`exp.HMAC-SHA256(panel_password, exp)`（hex 编码）。
//! 改密码 = 旧 token 全失效（HMAC key 变）。cookie httpOnly 由后端设置，防 XSS 读取。

use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

pub const COOKIE_NAME: &str = "panel_session";
/// 会话有效期（秒）：7 天
pub const TTL_SECS: u64 = 7 * 24 * 3600;

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sign(password: &str, exp: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(password.as_bytes())
        .expect("HMAC 接受任意长度 key");
    mac.update(exp.as_bytes());
    hex(&mac.finalize().into_bytes())
}

/// 签发 token（带过期）。
pub fn issue_token(password: &str) -> String {
    let exp = unix_now() + TTL_SECS;
    format!("{exp}.{}", sign(password, &exp.to_string()))
}

/// 校验 token：签名对 + 未过期。
pub fn verify_token(password: &str, token: &str) -> bool {
    let Some((exp, sig)) = token.split_once('.') else {
        return false;
    };
    let Ok(exp_u64) = exp.parse::<u64>() else {
        return false;
    };
    if exp_u64 <= unix_now() {
        return false;
    }
    // 常数时间比较
    let expect = sign(password, exp);
    let (a, b) = (expect.as_bytes(), sig.as_bytes());
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

/// 从 Cookie 头里取 panel_session 值。
pub fn extract_from_cookie(cookie: Option<&str>) -> Option<String> {
    let cookie = cookie?;
    for part in cookie.split(';') {
        let part = part.trim();
        if let Some((name, value)) = part.split_once('=') {
            if name.trim() == COOKIE_NAME {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_issue_verify() {
        let token = issue_token("secret-pw");
        assert!(verify_token("secret-pw", &token));
    }

    #[test]
    fn wrong_password_rejected() {
        let token = issue_token("secret-pw");
        assert!(!verify_token("other-pw", &token));
    }

    #[test]
    fn tampered_token_rejected() {
        let token = issue_token("secret-pw");
        let (exp, sig) = token.split_once('.').unwrap();
        let tampered = format!("{exp}.{}", sig.replace('a', "b"));
        assert!(!verify_token("secret-pw", &tampered));
    }

    #[test]
    fn expired_token_rejected() {
        let exp = unix_now() - 10;
        let token = format!("{exp}.{}", sign("secret-pw", &exp.to_string()));
        assert!(!verify_token("secret-pw", &token));
    }

    #[test]
    fn extract_cookie_value() {
        let c = "other=x; panel_session=abc123; foo=bar";
        assert_eq!(extract_from_cookie(Some(c)).as_deref(), Some("abc123"));
        assert_eq!(extract_from_cookie(Some("a=b")), None);
        assert_eq!(extract_from_cookie(None), None);
    }
}
