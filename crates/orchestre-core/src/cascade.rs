//! Effort cascade. SP5 has not measured the checker, so the lever stays off.
//! An escalation is a new session. Effort does not change inside one session.

/// The two efforts a cascade would use, if it were measured and switched on.
pub fn cascade_efforts() -> (&'static str, &'static str) {
    ("low", "high")
}

/// True when a failed checked task would start a second session.
/// The lever is off, so callers must not use this to change a running session.
pub fn should_escalate(lever_on: bool, checker_passed: bool) -> bool {
    lever_on && !checker_passed
}
