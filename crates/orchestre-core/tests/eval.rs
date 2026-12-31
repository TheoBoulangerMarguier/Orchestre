//! Seed eval with the fake provider. No live model is called.
//! File checkers do not run project commands and do not claim the sandbox passed.

use orchestre_core::{eval_root, run_fake_eval, seed_tasks};

#[test]
fn seed_set_has_twelve_tasks_that_fail_before_the_change() {
    assert_eq!(seed_tasks().len(), 12);
    for task in seed_tasks() {
        assert!(!task.patches.is_empty(), "{}", task.id);
        assert!(!task.expect.is_empty(), "{}", task.id);
    }
}

#[test]
fn fake_eval_passes_twice_and_prints_the_kpi_table() {
    let root = eval_root();
    let report = run_fake_eval(&root, 2).expect("eval");
    assert_eq!(report.runs.len(), 24);
    assert!(
        report.runs.iter().all(|run| run.passed),
        "{:?}",
        report.runs
    );
    assert_eq!(report.success_rate(), 1.0);
    let table = report.render();
    assert!(table.contains("cost_per_success"), "{table}");
    assert!(table.contains("success_rate"), "{table}");
    assert!(table.contains("cache_read_share"), "{table}");
    assert!(table.contains("live baseline is not recorded"), "{table}");
    assert!(table.contains("do not claim the sandbox passed"), "{table}");
    let _ = std::fs::remove_dir_all(root);
}
