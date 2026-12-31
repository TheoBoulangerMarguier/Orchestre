//! SP3 process-tree checks. On Windows these use a Job Object. On Linux they
//! exercise the stand-in only; that stand-in is not a security boundary.

use orchestre_win::job::{Job, process_alive, wait_gone};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("orchestre-sp3-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&dir).expect("temp");
    dir
}

#[test]
fn job_kills_a_sleeper() {
    let dir = temp_dir();
    let job = Job::create().expect("job");
    let probe = if cfg!(windows) {
        // cmd /c timeout waits, and the child stays in the job on modern Windows.
        job.spawn(
            &PathBuf::from(r"C:\Windows\System32\cmd.exe"),
            &["/c", "timeout", "/t", "30", "/nobreak"],
            &dir,
        )
        .expect("spawn")
    } else {
        job.spawn(&PathBuf::from("/bin/sleep"), &["30"], &dir)
            .expect("spawn")
    };
    assert!(process_alive(probe.pid), "sleeper should start");
    job.terminate().expect("terminate");
    assert!(
        wait_gone(probe.pid, 40),
        "job terminate should end the sleeper"
    );
    probe.reap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn job_kills_a_child_of_the_shell() {
    let dir = temp_dir();
    let marker = dir.join("child.pid");
    let job = Job::create().expect("job");
    let probe = if cfg!(windows) {
        let script = format!(
            "$p = Start-Process -FilePath ping.exe -ArgumentList '-n','30','127.0.0.1' -PassThru -WindowStyle Hidden; Set-Content -Path '{}' -Value $p.Id; Start-Sleep -Seconds 30",
            marker.display()
        );
        job.spawn(
            &PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
            &["-NoProfile", "-NonInteractive", "-Command", &script],
            &dir,
        )
        .expect("spawn")
    } else {
        let script = format!("sleep 30 & echo $! > '{}'; sleep 30", marker.display());
        job.spawn(&PathBuf::from("/bin/sh"), &["-c", &script], &dir)
            .expect("spawn")
    };
    for _ in 0..40 {
        if marker.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let child_pid: u32 = fs::read_to_string(&marker)
        .unwrap_or_default()
        .trim()
        .parse()
        .unwrap_or(0);
    job.terminate().expect("terminate");
    assert!(wait_gone(probe.pid, 40), "shell should end with the job");
    if child_pid != 0 {
        assert!(
            wait_gone(child_pid, 40),
            "background child should end with the job"
        );
    }
    probe.reap();
    let _ = fs::remove_dir_all(&dir);
}
