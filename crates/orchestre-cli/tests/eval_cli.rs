//! The eval command refuses a live run and can print the fake KPI table.

use std::process::Command;

#[test]
fn eval_without_fake_does_not_call_a_model() {
    let output = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["eval"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("live baseline is on hold"), "{err}");
}

#[test]
fn fake_eval_prints_the_kpi_table() {
    let output = Command::new(env!("CARGO_BIN_EXE_orchestre"))
        .args(["eval", "--fake", "--passes", "1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("success_rate"), "{stdout}");
    assert!(stdout.contains("cost_per_success"), "{stdout}");
}
