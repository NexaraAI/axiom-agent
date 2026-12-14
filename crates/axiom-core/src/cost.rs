use crate::config::axiom_home;
use crate::types::{month_key_now, Usage};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonthLedger {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub turns: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CostLedger {
    #[serde(default)]
    pub months: BTreeMap<String, MonthLedger>,
}

pub fn ledger_path() -> PathBuf {
    axiom_home().join("cost-ledger.json")
}

pub fn load_ledger() -> CostLedger {
    let p = ledger_path();
    if !p.exists() {
        return CostLedger::default();
    }
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_ledger(l: &CostLedger) -> Result<()> {
    let text = serde_json::to_string_pretty(l)?;
    crate::atomic::write_atomic(&ledger_path(), text.as_bytes())?;
    Ok(())
}

pub fn record_usage(usage: &Usage, cost_usd: f64) -> Result<()> {
    let mut l = load_ledger();
    let key = month_key_now();
    let m = l.months.entry(key).or_default();
    m.input_tokens += usage.input_tokens;
    m.output_tokens += usage.output_tokens;
    m.cost_usd += cost_usd;
    m.turns += 1;
    save_ledger(&l)
}

pub fn current_month() -> MonthLedger {
    load_ledger()
        .months
        .get(&month_key_now())
        .cloned()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_zero() {
        let m = MonthLedger::default();
        assert_eq!(m.cost_usd, 0.0);
        assert_eq!(m.turns, 0);
    }
}
