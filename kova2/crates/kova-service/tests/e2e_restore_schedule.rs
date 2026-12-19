//! 복원·예약 실행 통합 시험:
//! 1) 원위치 복원(target 없음)은 바뀐 파일을 되돌리고 지워진 파일을 되살리며 스냅샷에 없는 파일은 건드리지 않는다
//! 2) 예약 실행은 놓친 주기를 한 번만 따라잡고 같은 주기 안에서는 다시 돌지 않는다
use chrono::Local;
use kova_core::config::{ConfigStore, Profile};
use kova_engine::ops::{run_backup, run_restore, BackupOptions, RestoreOptions};
use kova_service::Supervisor;
use std::fs;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

fn wait_idle(sup: &Supervisor) {
    let start = Instant::now();
    while sup.counts() != (0, 0) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "백그라운드 작업이 제한 시간 내에 끝나지 않았습니다"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn inplace_restore_overwrites_changed_files_and_keeps_unrelated_ones() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let repo = dir.path().join("repo");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("changed.txt"), "original content").unwrap();
    fs::write(src.join("deleted.txt"), "will be deleted").unwrap();
    fs::write(src.join("sub").join("nested.bin"), vec![7u8; 100_000]).unwrap();
    fs::write(src.join("same.txt"), "untouched").unwrap();

    let cancel = AtomicBool::new(false);
    run_backup(
        &BackupOptions {
            sources: vec![src.clone()],
            repo: repo.clone(),
            session_id: Some("snap1".into()),
            zstd_level: 3,
            ..Default::default()
        },
        &|_| {},
        &cancel,
    )
    .unwrap();

    // 백업 뒤에 원본을 망가뜨린다
    fs::write(src.join("changed.txt"), "tampered later, and longer").unwrap();
    fs::remove_file(src.join("deleted.txt")).unwrap();
    fs::write(src.join("sub").join("nested.bin"), b"short").unwrap();
    fs::write(src.join("extra_after_backup.txt"), "not in snapshot").unwrap();

    run_restore(
        &RestoreOptions {
            repo: repo.clone(),
            session_id: "snap1".into(),
            target: None,
            only: None,
        },
        &|_| {},
        &cancel,
    )
    .unwrap();

    assert_eq!(
        fs::read_to_string(src.join("changed.txt")).unwrap(),
        "original content"
    );
    assert_eq!(
        fs::read_to_string(src.join("deleted.txt")).unwrap(),
        "will be deleted"
    );
    assert_eq!(
        fs::read(src.join("sub").join("nested.bin")).unwrap(),
        vec![7u8; 100_000]
    );
    assert_eq!(
        fs::read_to_string(src.join("same.txt")).unwrap(),
        "untouched"
    );
    // 스냅샷에 없던 파일은 지우지 않는다
    assert_eq!(
        fs::read_to_string(src.join("extra_after_backup.txt")).unwrap(),
        "not in snapshot"
    );
    // 임시 파일이 남지 않는다
    let leftovers: Vec<_> = fs::read_dir(&src)
        .unwrap()
        .chain(fs::read_dir(src.join("sub")).unwrap())
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp") || n.contains(".kova"))
        .collect();
    assert!(leftovers.is_empty(), "임시 파일 잔재: {leftovers:?}");
}

#[test]
fn scheduled_run_catches_up_once_and_waits_for_next_interval() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_dir = dir.path().join("cfg");
    let src = dir.path().join("src");
    let repo = dir.path().join("repo");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), "payload").unwrap();

    let store = ConfigStore::new(&cfg_dir);
    let mut p = Profile::new("sched", "예약 시험");
    p.sources = vec![src.to_string_lossy().into()];
    p.repo_dir = repo.to_string_lossy().into();
    p.auto_backup_enabled = true;
    p.schedule_type = "interval_hours".into();
    p.schedule_value = "1".into();
    // 두 시간 전에 마지막으로 성공한 것으로 둔다 → 한 주기를 놓친 상태
    let now = Local::now();
    p.last_run = Some(now.timestamp() as f64 - 7200.0);
    p.last_status = "success".into();
    store.upsert(p).unwrap();

    let mut st = store.settings();
    st.use_vss = false;
    st.min_free_disk_gb = 0;
    st.enable_ransomware_protection = false;
    st.pause_on_battery = false;
    store.save_settings(&st).unwrap();

    let sup = Supervisor::new(&cfg_dir, 2);

    // 놓친 주기는 켜지는 즉시 한 번 따라잡는다
    assert_eq!(sup.tick(now), 1);
    wait_idle(&sup);
    let after = store.get("sched").unwrap();
    assert_eq!(after.last_status, "success");
    assert!(after.last_snapshot_id.is_some());

    // 같은 주기 안에서는 다시 돌지 않는다
    let soon = now + chrono::Duration::seconds(60);
    assert_eq!(sup.tick(soon), 0);
    assert!(kova_core::schedule::next_run_at(&store.get("sched").unwrap(), soon).is_some());

    // 한 주기가 지나면 다시 돈다
    let later = now + chrono::Duration::minutes(61);
    assert_eq!(sup.tick(later), 1);
    wait_idle(&sup);
    let snaps = fs::read_dir(repo.join("snapshots")).unwrap().count();
    assert_eq!(snaps, 2, "스냅샷이 주기마다 하나씩 생겨야 함");
}
