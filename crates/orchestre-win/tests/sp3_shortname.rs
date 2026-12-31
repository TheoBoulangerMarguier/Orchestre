//! SP3: a Windows short name must expand through the final-path call.

use orchestre_win::{OpenKind, open_nofollow};
use std::fs;
use std::process::Command;

#[test]
fn short_name_expands_to_the_long_final_path() {
    if !cfg!(windows) {
        return;
    }
    let dir = std::env::temp_dir().join(format!("orchestre-short-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let long = dir.join("this-is-a-long-name.txt");
    fs::write(&long, b"short\n").unwrap();
    let listing = Command::new("cmd")
        .args(["/c", "dir", "/x", dir.to_str().unwrap()])
        .output()
        .expect("dir /x");
    let text = String::from_utf8_lossy(&listing.stdout);
    let short = text.lines().find_map(|line| {
        let upper = line.to_ascii_uppercase();
        if !upper.contains("THIS-I") && !upper.contains("THIS-IS") {
            return None;
        }
        line.split_whitespace()
            .find(|tok| tok.contains('~') && tok.to_ascii_uppercase().ends_with(".TXT"))
            .map(|tok| dir.join(tok))
    });
    let Some(short) = short else {
        // 8.3 generation can be off. The long name itself must still resolve.
        let opened = open_nofollow(&long, OpenKind::Read).expect("open long");
        let final_path = opened
            .identity
            .final_path
            .to_string_lossy()
            .to_ascii_uppercase();
        assert!(
            final_path.contains("THIS-IS-A-LONG-NAME.TXT"),
            "{final_path}"
        );
        let _ = fs::remove_dir_all(&dir);
        return;
    };
    let opened = open_nofollow(&short, OpenKind::Read).expect("open short name");
    let final_path = opened
        .identity
        .final_path
        .to_string_lossy()
        .to_ascii_uppercase();
    assert!(
        final_path.contains("THIS-IS-A-LONG-NAME.TXT"),
        "short name did not expand: {final_path} from {}",
        short.display()
    );
    let _ = fs::remove_dir_all(&dir);
}
