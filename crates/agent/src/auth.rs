//! 密碼、agent 權杖、登入狀態。設定檔只存加鹽雜湊。
use ring::{digest, pbkdf2, rand::{SecureRandom, SystemRandom}};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::Write,
    net::IpAddr,
    num::NonZeroU32,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const ITERATIONS: u32 = 210_000;
const MAX_SESSIONS: usize = 64;
const SESSION_LIFETIME: Duration = Duration::from_secs(30 * 24 * 3600);
/// 一分鐘內錯這麼多次就暫停
const MAX_FAILURES: usize = 5;
/// 所有來源合計的上限，限制 PBKDF2 吃掉的 CPU
const MAX_TOTAL: usize = 60;
const WINDOW: Duration = Duration::from_secs(60);

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub salt: String,
    pub hash: String,
    /// 權杖本身是 256 位元亂數，單次雜湊就夠
    pub agent: String,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

pub fn random(len: usize) -> String {
    let mut bytes = vec![0; len];
    SystemRandom::new().fill(&mut bytes).expect("讀不到系統亂數");
    hex(&bytes)
}

fn sha256(text: &str) -> String {
    hex(digest::digest(&digest::SHA256, text.as_bytes()).as_ref())
}

impl Config {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("config.json")
    }

    pub fn load(dir: &Path) -> std::io::Result<Self> {
        match std::fs::read(Self::path(dir)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let temp = dir.join("config.tmp");
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(temp, Self::path(dir))
    }

    /// 換密碼會一併撤銷 agent 權杖。
    pub fn set_password(&mut self, password: &str) -> Result<(), &'static str> {
        if !(8..=128).contains(&password.len()) {
            return Err("密碼要 8 到 128 個字元");
        }
        let salt = random(16);
        let mut out = [0; 32];
        let rounds = NonZeroU32::new(ITERATIONS).unwrap();
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, rounds, salt.as_bytes(), password.as_bytes(), &mut out);
        (self.salt, self.hash, self.agent) = (salt, hex(&out), String::new());
        Ok(())
    }

    pub fn create_agent_token(&mut self) -> Result<String, &'static str> {
        if self.hash.is_empty() {
            return Err("要先設密碼");
        }
        let token = format!("agent-{}", random(32));
        self.agent = sha256(&token);
        Ok(token)
    }

    pub fn is_agent_token(&self, candidate: &str) -> bool {
        !self.agent.is_empty() && candidate.len() <= 128 && sha256(candidate) == self.agent
    }

    /// 故意很慢，不要在 async 執行緒上呼叫。
    pub fn matches(&self, candidate: &str) -> bool {
        if candidate.len() > 128 {
            return false;
        }
        if self.is_agent_token(candidate) {
            return true;
        }
        let Some(hash) = unhex(&self.hash).filter(|h| !h.is_empty()) else { return false };
        let rounds = NonZeroU32::new(ITERATIONS).unwrap();
        pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256, rounds, self.salt.as_bytes(), candidate.as_bytes(), &hash).is_ok()
    }

    /// 密碼或權杖一變，舊的登入就失效
    fn generation(&self) -> String {
        format!("{}{}", self.hash, self.agent)
    }
}

/// 只放記憶體，重開服務全部登出。
#[derive(Default)]
pub struct Sessions {
    live: HashMap<String, (Instant, String)>,
    failures: Vec<(IpAddr, Instant)>,
}

impl Sessions {
    /// 還要等幾秒才能再試。
    pub fn locked(&mut self, from: IpAddr) -> Option<u64> {
        self.failures.retain(|(_, at)| at.elapsed() < WINDOW);
        let mine: Vec<Instant> = self.failures.iter().filter(|(ip, _)| *ip == from).map(|(_, at)| *at).collect();
        let oldest = if mine.len() >= MAX_FAILURES {
            mine[0]
        } else if self.failures.len() >= MAX_TOTAL {
            self.failures[0].1
        } else {
            return None;
        };
        Some(WINDOW.saturating_sub(oldest.elapsed()).as_secs().max(1))
    }

    /// 檢查密碼之前先記一次，同時送很多個要求也超不過上限。
    pub fn attempt(&mut self, from: IpAddr) {
        self.failures.push((from, Instant::now()));
    }

    /// 密碼對了，剛才記的那次不算。
    pub fn succeeded(&mut self, from: IpAddr) {
        if let Some(at) = self.failures.iter().rposition(|(ip, _)| *ip == from) {
            self.failures.remove(at);
        }
    }

    pub fn issue(&mut self, config: &Config) -> String {
        self.live.retain(|_, (at, _)| at.elapsed() < SESSION_LIFETIME);
        if self.live.len() >= MAX_SESSIONS {
            if let Some(oldest) = self.live.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| k.clone()) {
                self.live.remove(&oldest);
            }
        }
        let token = random(32);
        self.live.insert(token.clone(), (Instant::now(), config.generation()));
        token
    }

    pub fn valid(&self, token: &str, config: &Config) -> bool {
        self.live.get(token).is_some_and(|(at, made)| at.elapsed() < SESSION_LIFETIME && *made == config.generation())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_token_and_sessions() {
        let mut config = Config::default();
        assert!(!config.matches(""));
        assert!(config.create_agent_token().is_err());
        assert!(config.set_password("short").is_err());
        config.set_password("correct horse").unwrap();
        assert!(config.matches("correct horse") && !config.matches("correct hors"));
        let token = config.create_agent_token().unwrap();
        assert!(config.matches(&token));

        let [a, b] = [1, 2].map(|n| IpAddr::from([10, 0, 0, n]));
        let mut sessions = Sessions::default();
        let cookie = sessions.issue(&config);
        assert!(sessions.valid(&cookie, &config) && !sessions.valid("x", &config));
        config.set_password("another one!").unwrap();
        assert!(!sessions.valid(&cookie, &config) && !config.matches(&token));

        for _ in 0..MAX_FAILURES {
            assert!(sessions.locked(a).is_none());
            sessions.attempt(a);
        }
        assert!(sessions.locked(a).is_some() && sessions.locked(b).is_none(), "別的來源不受影響");
    }
}
