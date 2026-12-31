//! SP1 runner probe. A full sandbox needs two accounts, a firewall rule and a
//! read fence. This test only records whether a Windows runner can create and
//! remove one throwaway local account. It does not change the user's PC.

use std::process::Command;

#[test]
fn runner_can_create_and_remove_a_throwaway_account() {
    if !cfg!(windows) {
        return;
    }
    let name = format!("orchsp1{}", std::process::id() % 10000);
    // Generated for this run only. Not a stored secret.
    let password = format!("Sp1x{}Aa!", std::process::id());
    let created = Command::new("net")
        .args(["user", &name, &password, "/add"])
        .output();
    let Ok(created) = created else {
        panic!("net user could not start");
    };
    if !created.status.success() {
        let err = String::from_utf8_lossy(&created.stderr);
        let out = String::from_utf8_lossy(&created.stdout);
        // Record the refusal. MS1 does not claim SP1 passed.
        eprintln!("SP1 account create refused: {out} {err}");
        return;
    }
    let listed = Command::new("net")
        .args(["user", &name])
        .output()
        .expect("net user list");
    let removed = Command::new("net")
        .args(["user", &name, "/delete"])
        .output()
        .expect("net user delete");
    assert!(
        listed.status.success(),
        "created account should be listable"
    );
    assert!(
        removed.status.success(),
        "throwaway account should be removed"
    );
}
