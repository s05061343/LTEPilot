//! A single policy shared by startup application and periodic checks.
use crate::{Mode, Router, Verification, R};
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
    pub verifying: Option<(Mode, bool)>,
}
impl Watch {
    pub fn reset(&mut self, first: bool) {
        *self = Self {
            first,
            ..Default::default()
        }
    }
    pub fn finish_manual(&mut self, p: &mut Policy, target: Mode, sync: bool, verified: bool) {
        self.reset(false);
        self.paused = !sync || !verified;
        if !verified {
            self.verifying = Some((target, sync))
        } else if sync {
            p.target = target.lte
        }
    }
    pub fn reconcile(&mut self, p: &mut Policy, actual: Mode) -> Option<Verification> {
        let (target, sync) = self.verifying.clone()?;
        if !target.matches(&actual, false) {
            return Some(Verification::pending(&target, Ok(actual)));
        }
        let result = Verification::confirmed(&target, actual, "後續回讀已確認");
        self.finish_manual(p, target, sync, true);
        Some(result)
    }
    pub fn active(&self, p: &Policy) -> bool {
        !self.paused && (p.monitor || self.first && p.startup)
    }
    pub fn decide(&self, p: &Policy, actual: &Mode) -> R<Action> {
        p.validate()?;
        if !self.active(p) || self.failures >= 3 {
            return Ok(Action::Halt);
        }
        if Mode::new(&p.target)?.matches(actual, false) {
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
                let result = r
                    .apply(&target, false)
                    .await
                    .and_then(Verification::into_result);
                if let Err(e) = &result {
                    if r.reconnecting() {
                        return Err("等待自動重連".into());
                    }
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
                    result?,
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
