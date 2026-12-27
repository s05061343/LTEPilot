//! A single policy shared by startup application and periodic checks.
use crate::{Mode, Router, R};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Policy {
    pub target: String,
    pub startup: bool,
    pub monitor: bool,
    pub repair: bool,
    pub seconds: u64,
    pub notify: bool,
}
impl Policy {
    pub fn validate(&self) -> R<()> {
        Mode::new(&self.target)?;
        if !(10..=3600).contains(&self.seconds) {
            return Err("檢查間隔需為 10 至 3600 秒".into());
        }
        Ok(())
    }
}
#[derive(Debug, PartialEq)]
pub enum Action {
    Keep,
    Report,
    Apply,
    Halt,
}
#[derive(Default)]
pub struct Watch {
    pub first: bool,
    pub failures: u8,
    pub paused: bool,
}
impl Watch {
    pub fn reset(&mut self, first: bool) {
        *self = Self {
            first,
            ..Default::default()
        }
    }
    pub fn active(&self, p: &Policy) -> bool {
        !self.paused && (p.monitor || self.first && p.startup)
    }
    pub fn decide(&self, p: &Policy, actual: &Mode) -> R<Action> {
        p.validate()?;
        if !self.active(p) || self.failures >= 3 {
            return Ok(Action::Halt);
        }
        if Mode::new(&p.target)?.matches(actual) {
            return Ok(Action::Keep);
        }
        if self.first && p.startup || p.monitor && p.repair {
            Ok(Action::Apply)
        } else {
            Ok(Action::Report)
        }
    }
    pub async fn check(&mut self, r: &Router, p: &Policy) -> R<(Mode, String, bool)> {
        if r.pending()?.is_some() {
            self.paused = true;
            return Err("前次掃描尚待還原，守護已暫停".into());
        }
        let actual = r.mode().await?;
        let action = self.decide(p, &actual)?;
        let prior = format!(
            "{}/{}/{}",
            actual.network_mode, actual.network_band, actual.lte
        );
        match action {
            Action::Apply => {
                let target = Mode::new(&p.target)?;
                if let Err(e) = r.set(&target).await {
                    self.failures += 1;
                    if self.failures >= 3 {
                        self.paused = true
                    }
                    return Err(format!(
                        "修復失敗 {}/3 · {} → {} · {e}{}",
                        self.failures,
                        prior,
                        p.target,
                        if self.paused { " · 已暫停" } else { "" }
                    ));
                }
                self.reset(false);
                Ok((
                    target,
                    format!("已套用並回讀確認 · {prior} → {}", p.target),
                    true,
                ))
            }
            Action::Keep => {
                self.reset(false);
                Ok((actual, format!("設定一致 · {prior}"), false))
            }
            Action::Report => {
                self.first = false;
                Ok((
                    actual,
                    format!("偵測到設定不同 · {prior} · 目標 {}", p.target),
                    true,
                ))
            }
            Action::Halt => Err("守護未啟用或已暫停".into()),
        }
    }
}
