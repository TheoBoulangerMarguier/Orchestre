//! Cost levers. Each stays off until a measured before/after passes the ship rule.

/// Names of the MS5 levers, in the order they were added.
pub const NAMES: &[&str] = &[
    "compaction",
    "context_budget_sweep",
    "symbol_map",
    "effort_cascade",
    "local_adapter",
];

/// Which levers a session may use. The live baseline is not recorded, so every
/// lever is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Levers {
    pub compaction: bool,
    pub context_budget_sweep: bool,
    pub symbol_map: bool,
    pub effort_cascade: bool,
    pub local_adapter: bool,
}

impl Levers {
    pub fn all_off() -> Self {
        Self::default()
    }

    pub fn any_on(self) -> bool {
        self.compaction
            || self.context_budget_sweep
            || self.symbol_map
            || self.effort_cascade
            || self.local_adapter
    }
}

/// A session may not turn a lever on. Measurement has not happened.
pub fn refuse_if_on(name: &str, on: bool) -> Result<(), String> {
    if on {
        Err(format!(
            "lever {name} stays off until it is measured on a recorded baseline"
        ))
    } else {
        Ok(())
    }
}
