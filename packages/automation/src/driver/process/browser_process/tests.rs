use super::*;
use std::time::Duration;

#[test]
fn parses_absolute_user_data_dir_args() {
    #[cfg(unix)]
    {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("profile");
        std::fs::create_dir(&dir).unwrap();
        let arg = format!("--user-data-dir={}", dir.display());
        let parsed = parse_user_data_dir_args(["chrome", &arg].into_iter());
        assert_eq!(parsed, Some(dir.canonicalize().unwrap()));
        let split = parse_user_data_dir_args(
            ["chrome", "--user-data-dir", dir.to_str().unwrap()].into_iter(),
        );
        assert_eq!(split, Some(dir.canonicalize().unwrap()));
        assert_eq!(
            parse_user_data_dir_args(["chrome", "--user-data-dir=relative"].into_iter()),
            None
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn finds_and_stops_only_processes_for_the_private_profile() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("isolated");
    std::fs::create_dir(&profile).unwrap();
    let mut browser = tokio::process::Command::new("/bin/sh");
    let mut child = browser
        .args(["-c", "while :; do /bin/sleep 0.1; done", "test-browser"])
        .arg(format!("--user-data-dir={}", profile.display()))
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let pid = u64::from(child.id().unwrap());
    // Process arguments may not have been installed by exec at the first probe.
    tokio::time::timeout(Duration::from_secs(2), async {
        while !os::find_profile_processes(root.path())
            .iter()
            .any(|process| process.pid == pid)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("private profile process was not discoverable");
    stop_profile(root.path(), None).await;
    tokio::time::timeout(Duration::from_secs(2), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(BrowserProcess::read(pid).is_none());
}
