use super::*;

#[cfg(unix)]
#[tokio::test]
async fn crash_cleanup_stops_descendants_after_the_driver_exits() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("stand-in");
    std::fs::write(
        &program,
        "#!/bin/sh\n/bin/sleep 8 </dev/null >/dev/null 2>&1 &\nprintf '%s\\n' \"$!\"\nexit 17\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut driver = Process::spawn(&program, false).unwrap();
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), driver.stdout.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let descendant = line.trim().parse().unwrap();
    assert!(BrowserProcess::read(descendant).is_some());
    tokio::time::timeout(Duration::from_secs(2), async {
        while !driver.exited() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    driver.stop().await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while BrowserProcess::read(descendant).is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("driver crash left a live descendant");
}
