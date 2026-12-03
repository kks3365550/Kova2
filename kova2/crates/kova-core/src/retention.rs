//! 보존 정책 (core/retention.py 이식).
//! - 프로필별로 그룹을 나눠 세대 수 초과분과 보관 기간 만료분을 고른다.
//! - 그룹의 가장 최신 스냅샷은 절대 삭제하지 않는다. 스냅샷이 1개 이하면 아무것도 지우지 않는다.
//! - 디스크 여유 공간 부족을 이유로 스냅샷을 지우지 않는다(fail-closed).
use chrono::{Datelike, Local, NaiveDateTime, TimeZone};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotMeta {
    pub id: String,
    /// 초 단위 유닉스 시각, 해석 불가면 0
    pub created_at: f64,
    pub profile_id: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub retention_count: Option<usize>,
    pub retention_days: Option<u32>,
    /// 최근 N일 각각의 가장 최신 스냅샷을 추가로 남긴다(0=끔)
    pub keep_daily: u32,
    /// 최근 N주 각각의 가장 최신 스냅샷을 추가로 남긴다(0=끔)
    pub keep_weekly: u32,
    /// 최근 N개월 각각의 가장 최신 스냅샷을 추가로 남긴다(0=끔)
    pub keep_monthly: u32,
    /// 최근 N년 각각의 가장 최신 스냅샷을 추가로 남긴다(0=끔)
    pub keep_yearly: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            retention_count: Some(30),
            retention_days: Some(60),
            keep_daily: 0,
            keep_weekly: 0,
            keep_monthly: 0,
            keep_yearly: 0,
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct RetentionResult {
    pub deleted_snapshots: Vec<String>,
    pub deleted_blobs: usize,
    pub freed_bytes: u64,
    pub status: String,
}

/// created_at 값(숫자, 숫자 문자열, ISO 8601 문자열)을 초 단위 시각으로 바꾼다. 실패하면 0.
pub fn parse_timestamp(v: &serde_json::Value) -> f64 {
    match v {
        serde_json::Value::Number(n) => normalize(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                return 0.0;
            }
            if let Ok(f) = s.parse::<f64>() {
                return normalize(f);
            }
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
                return dt.timestamp_millis() as f64 / 1000.0;
            }
            for fmt in [
                "%Y-%m-%dT%H:%M:%S%.f",
                "%Y-%m-%d %H:%M:%S%.f",
                "%Y-%m-%dT%H:%M:%S",
            ] {
                if let Ok(nd) = NaiveDateTime::parse_from_str(s, fmt) {
                    if let Some(dt) = Local.from_local_datetime(&nd).single() {
                        return dt.timestamp_millis() as f64 / 1000.0;
                    }
                }
            }
            0.0
        }
        _ => 0.0,
    }
}

fn normalize(f: f64) -> f64 {
    // 밀리초로 기록된 값은 초로 낮춘다
    if f >= 100_000_000_000.0 {
        f / 1000.0
    } else {
        f
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Period {
    Day,
    Week,
    Month,
    Year,
}

fn period_key(ts: f64, period: Period) -> (i32, u32) {
    match Local.timestamp_opt(ts as i64, 0).single() {
        Some(dt) => match period {
            Period::Day => (dt.year(), dt.ordinal()),
            Period::Week => (dt.iso_week().year(), dt.iso_week().week()),
            Period::Month => (dt.year(), dt.month()),
            Period::Year => (dt.year(), 0),
        },
        None => (0, 0),
    }
}

/// 최신순으로 정렬된 그룹에서, 최근 `n`개 구간(일·주·월·년) 각각의 가장 최신 스냅샷 id.
fn keepers(group: &[&SnapshotMeta], n: u32, period: Period) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut keep = Vec::new();
    if n == 0 {
        return keep;
    }
    for s in group {
        if s.created_at <= 0.0 {
            continue;
        }
        if seen.insert(period_key(s.created_at, period)) {
            if seen.len() as u32 > n {
                break;
            }
            keep.push(s.id.clone());
        }
    }
    keep
}

/// 순수 선택 로직: 지울 스냅샷 id 목록(정렬됨)을 돌려준다.
pub fn select_expired(snapshots: &[SnapshotMeta], policy: Policy, now: f64) -> Vec<String> {
    if snapshots.len() <= 1 {
        return Vec::new();
    }
    let mut groups: BTreeMap<&str, Vec<&SnapshotMeta>> = BTreeMap::new();
    for s in snapshots {
        groups.entry(s.profile_id.as_str()).or_default().push(s);
    }
    let cutoff = policy
        .retention_days
        .filter(|d| *d > 0)
        .map(|d| now - d as f64 * 86400.0);
    let mut out = std::collections::BTreeSet::new();
    for group in groups.values_mut() {
        group.sort_by(|a, b| {
            b.created_at
                .partial_cmp(&a.created_at)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if let Some(count) = policy.retention_count.filter(|c| *c > 0) {
            if group.len() > count {
                // 시각을 모르는(0) 스냅샷은 순서를 알 수 없으므로 지우지 않는다
                for s in group[count..].iter().filter(|s| s.created_at > 0.0) {
                    out.insert(s.id.clone());
                }
            }
        }
        if let Some(cut) = cutoff {
            for s in group.iter().skip(1) {
                if s.created_at > 0.0 && s.created_at < cut {
                    out.insert(s.id.clone());
                }
            }
        }
        // 일·주·월·년 보관분은 세대 수·기간을 넘어도 남긴다
        for id in keepers(group, policy.keep_daily, Period::Day)
            .into_iter()
            .chain(keepers(group, policy.keep_weekly, Period::Week))
            .chain(keepers(group, policy.keep_monthly, Period::Month))
            .chain(keepers(group, policy.keep_yearly, Period::Year))
        {
            out.remove(&id);
        }
        // 그룹의 최신 스냅샷은 항상 보호
        if let Some(first) = group.first() {
            out.remove(&first.id);
        }
    }
    out.into_iter().collect()
}

#[derive(Deserialize)]
struct MetaOnly {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    created_at: Option<serde_json::Value>,
    #[serde(default)]
    profile_id: Option<serde_json::Value>,
}

/// 저장소의 snapshots/*.json 에서 메타 정보만 읽는다. 하나라도 읽지 못하면 오류(삭제 안전).
pub fn list_snapshots(repo: &Path) -> std::io::Result<Vec<SnapshotMeta>> {
    let dir = repo.join("snapshots");
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for e in fs::read_dir(&dir)? {
        let p = e?.path();
        if p.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let sid_stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let plain = crate::repocrypto::read_manifest_plain(repo, &p, &sid_stem)?;
        let m: MetaOnly = serde_json::from_slice(&plain).map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{}: {}", p.display(), e),
            )
        })?;
        let id = m
            .session_id
            .or(m.id)
            .or_else(|| p.file_stem().map(|s| s.to_string_lossy().to_string()))
            .unwrap_or_default();
        let profile_id = match m.profile_id {
            Some(serde_json::Value::String(s)) => s,
            Some(serde_json::Value::Null) | None => String::new(),
            Some(v) => v.to_string(),
        };
        // created_at 이 없거나 해석되지 않으면 매니페스트 파일의 수정 시각으로 대신한다(그래도 없으면 0 = 삭제 제외)
        let created_at = m
            .created_at
            .as_ref()
            .map(parse_timestamp)
            .filter(|t| *t > 0.0)
            .or_else(|| {
                fs::metadata(&p)
                    .and_then(|md| md.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs_f64())
            })
            .unwrap_or(0.0);
        out.push(SnapshotMeta {
            id,
            created_at,
            profile_id,
        });
    }
    Ok(out)
}

/// 보존 정책을 적용한다. 목록을 읽지 못하면 status="list_failed" 로 아무것도 지우지 않는다.
pub fn apply(repo: &Path, policy: Policy) -> RetentionResult {
    apply_inner(repo, policy, None)
}

/// 한 프로파일의 스냅샷에만 정책을 적용한다. 다른 프로파일과 profile_id 가 없는 구형 스냅샷은 건드리지 않는다.
/// (한 저장소를 여러 프로파일이 공유할 때 다른 프로파일의 정책으로 잘못 지우지 않기 위함)
pub fn apply_for_profile(repo: &Path, profile_id: &str, policy: Policy) -> RetentionResult {
    if profile_id.is_empty() {
        return RetentionResult {
            status: "no_profile".into(),
            ..Default::default()
        };
    }
    apply_inner(repo, policy, Some(profile_id))
}

fn apply_inner(repo: &Path, policy: Policy, only: Option<&str>) -> RetentionResult {
    let mut snaps = match list_snapshots(repo) {
        Ok(s) => s,
        Err(e) => {
            return RetentionResult {
                status: format!("list_failed: {}", e),
                ..Default::default()
            };
        }
    };
    if let Some(pid) = only {
        snaps.retain(|s| s.profile_id == pid);
    }
    if snaps.len() <= 1 {
        return RetentionResult {
            status: "safe_minimum".into(),
            ..Default::default()
        };
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let mut res = RetentionResult {
        status: "ok".into(),
        ..Default::default()
    };
    for id in select_expired(&snaps, policy, now) {
        // 경로 조작 방지: id 는 파일 이름 한 조각이어야 한다
        if !is_safe_id(&id) {
            continue;
        }
        if crate::worm::remove_protected(&repo.join("snapshots").join(format!("{}.json", id)))
            .is_ok()
        {
            res.deleted_snapshots.push(id);
        }
    }
    if !res.deleted_snapshots.is_empty() {
        match crate::gc::prune_orphans(repo, crate::gc::DEFAULT_MIN_AGE_SECS) {
            Ok(g) => {
                res.deleted_blobs = g.deleted_blobs;
                res.freed_bytes = g.freed_bytes;
            }
            Err(e) => res.status = format!("ok (블롭 정리 실패: {e})"),
        }
    }
    res
}

/// 스냅샷 id 는 경로 조각 하나(Normal)여야 하고 그 자체와 같아야 한다. `:`(드라이브·대체 데이터 스트림)도 막는다.
fn is_safe_id(id: &str) -> bool {
    use std::path::Component;
    let mut c = Path::new(id).components();
    matches!((c.next(), c.next()), (Some(Component::Normal(n)), None) if n == id)
        && !id.contains(':')
}

/// 사용자가 고른 스냅샷 하나를 지운다(복구할 수 없다). 저장소를 쓰는 작업이 있으면 하지 않고,
/// 저장소의 마지막 스냅샷은 지우지 않는다. 지운 뒤 다른 스냅샷이 쓰지 않는 블롭을 정리한다.
pub fn delete_snapshot(repo: &Path, id: &str) -> Result<String, String> {
    if !is_safe_id(id) {
        return Err("스냅샷 번호가 올바르지 않습니다".into());
    }
    let _lock = crate::lock::RepoLock::try_acquire(repo)
        .map_err(|_| "저장소를 쓰는 작업이 있어 지금은 지울 수 없습니다".to_string())?;
    let snaps = list_snapshots(repo).map_err(|e| format!("스냅샷 목록을 읽지 못했습니다: {e}"))?;
    if !snaps.iter().any(|s| s.id == id) {
        return Err("이미 없는 스냅샷입니다".into());
    }
    if snaps.len() <= 1 {
        return Err("저장소의 마지막 스냅샷은 지울 수 없습니다".into());
    }
    let file = repo.join("snapshots").join(format!("{id}.json"));
    crate::worm::remove_protected(&file).map_err(|e| format!("지우지 못했습니다: {e}"))?;
    if let Ok(h) = crate::history::History::open(repo) {
        let _ = h.delete_snapshot_record(id);
    }
    match crate::gc::prune_orphans(repo, crate::gc::DEFAULT_MIN_AGE_SECS) {
        Ok(g) => {
            let mut msg = format!(
                "스냅샷을 지웠습니다 (정리된 공간 {:.1} MB)",
                g.freed_bytes as f64 / (1024.0 * 1024.0)
            );
            if g.kept_young > 0 {
                msg.push_str(&format!(
                    ". 1시간 안에 만든 조각 {}개는 안전을 위해 남겼습니다. 1시간 뒤 [저장소 정리]로 비울 수 있습니다",
                    g.kept_young
                ));
            } else if g.freed_bytes == 0 {
                msg.push_str(". 남은 스냅샷이 같은 데이터를 쓰고 있어 줄어든 공간이 없습니다");
            }
            Ok(msg)
        }
        Err(e) => Ok(format!(
            "스냅샷을 지웠습니다 (쓰지 않는 블롭 정리 실패: {e})"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: &str, ts: f64, p: &str) -> SnapshotMeta {
        SnapshotMeta {
            id: id.into(),
            created_at: ts,
            profile_id: p.into(),
        }
    }
    const DAY: f64 = 86400.0;

    #[test]
    fn single_snapshot_is_never_deleted() {
        let v = vec![s("a", 1.0, "")];
        assert!(select_expired(
            &v,
            Policy {
                retention_count: Some(1),
                retention_days: Some(1),
                keep_weekly: 0,
                keep_monthly: 0,
                keep_daily: 0,
                keep_yearly: 0,
            },
            1e9
        )
        .is_empty());
    }

    #[test]
    fn count_limit_keeps_newest_n() {
        let v: Vec<_> = (0..5)
            .map(|i| s(&format!("s{}", i), 1000.0 + i as f64, ""))
            .collect();
        let del = select_expired(
            &v,
            Policy {
                retention_count: Some(2),
                retention_days: None,
                keep_weekly: 0,
                keep_monthly: 0,
                keep_daily: 0,
                keep_yearly: 0,
            },
            2000.0,
        );
        assert_eq!(del, vec!["s0", "s1", "s2"]);
    }

    #[test]
    fn age_limit_never_deletes_newest_even_if_old() {
        let now = 1_000_000_000.0;
        let v = vec![
            s("old1", now - 100.0 * DAY, ""),
            s("old2", now - 90.0 * DAY, ""),
        ];
        let del = select_expired(
            &v,
            Policy {
                retention_count: None,
                retention_days: Some(60),
                keep_weekly: 0,
                keep_monthly: 0,
                keep_daily: 0,
                keep_yearly: 0,
            },
            now,
        );
        assert_eq!(del, vec!["old1"]);
    }

    #[test]
    fn groups_by_profile_are_independent() {
        let now = 1_000_000_000.0;
        let v = vec![
            s("a1", now - 1.0, "A"),
            s("a2", now - 2.0, "A"),
            s("b1", now - 3.0, "B"),
        ];
        let del = select_expired(
            &v,
            Policy {
                retention_count: Some(1),
                retention_days: None,
                keep_weekly: 0,
                keep_monthly: 0,
                keep_daily: 0,
                keep_yearly: 0,
            },
            now,
        );
        assert_eq!(del, vec!["a2"]);
    }

    #[test]
    fn parse_timestamp_handles_formats() {
        use serde_json::json;
        assert_eq!(parse_timestamp(&json!(1_700_000_000)), 1_700_000_000.0);
        assert_eq!(
            parse_timestamp(&json!(1_700_000_000_000u64)),
            1_700_000_000.0
        );
        assert_eq!(parse_timestamp(&json!("1700000000.5")), 1_700_000_000.5);
        assert_eq!(
            parse_timestamp(&json!("2023-11-14T22:13:20+00:00")),
            1_700_000_000.0
        );
        assert!(parse_timestamp(&json!("2026-11-11T10:00:00")) > 0.0);
        assert_eq!(parse_timestamp(&json!("garbage")), 0.0);
        assert_eq!(parse_timestamp(&json!(null)), 0.0);
    }

    #[test]
    fn unreadable_manifest_aborts_without_deleting() {
        let d = tempfile::tempdir().unwrap();
        let snaps = d.path().join("snapshots");
        fs::create_dir_all(&snaps).unwrap();
        fs::write(snaps.join("good.json"), r#"{"id":"good","created_at":1}"#).unwrap();
        fs::write(snaps.join("bad.json"), "not json").unwrap();
        let r = apply(
            d.path(),
            Policy {
                retention_count: Some(1),
                retention_days: None,
                keep_weekly: 0,
                keep_monthly: 0,
                keep_daily: 0,
                keep_yearly: 0,
            },
        );
        assert!(r.status.starts_with("list_failed"));
        assert!(snaps.join("good.json").exists() && snaps.join("bad.json").exists());
    }

    #[test]
    fn apply_for_profile_leaves_other_profiles_and_legacy_alone() {
        let d = tempfile::tempdir().unwrap();
        let snap = d.path().join("snapshots");
        fs::create_dir_all(&snap).unwrap();
        for (id, ts, p) in [
            ("a1", 100, "A"),
            ("a2", 200, "A"),
            ("a3", 300, "A"),
            ("b1", 100, "B"),
            ("b2", 200, "B"),
            ("old1", 1, ""),
            ("old2", 2, ""),
        ] {
            let pj = if p.is_empty() {
                String::new()
            } else {
                format!(",\"profile_id\":\"{p}\"")
            };
            fs::write(
                snap.join(format!("{id}.json")),
                format!("{{\"id\":\"{id}\",\"created_at\":{ts}{pj}}}"),
            )
            .unwrap();
        }
        let r = apply_for_profile(
            d.path(),
            "A",
            Policy {
                retention_count: Some(1),
                retention_days: None,
                keep_weekly: 0,
                keep_monthly: 0,
                keep_daily: 0,
                keep_yearly: 0,
            },
        );
        let mut del = r.deleted_snapshots.clone();
        del.sort();
        assert_eq!(del, vec!["a1", "a2"]);
        for keep in ["a3", "b1", "b2", "old1", "old2"] {
            assert!(
                snap.join(format!("{keep}.json")).exists(),
                "{keep} 가 지워짐"
            );
        }
        assert_eq!(
            apply_for_profile(d.path(), "", Policy::default()).status,
            "no_profile"
        );
    }

    #[test]
    fn delete_snapshot_removes_one_but_keeps_the_last() {
        let d = tempfile::tempdir().unwrap();
        let snaps = d.path().join("snapshots");
        std::fs::create_dir_all(&snaps).unwrap();
        for id in ["a", "b"] {
            std::fs::write(
                snaps.join(format!("{id}.json")),
                format!("{{\"session_id\":\"{id}\",\"created_at\":1.0}}"),
            )
            .unwrap();
        }
        assert!(delete_snapshot(d.path(), "../x").is_err());
        assert!(delete_snapshot(d.path(), "zzz").is_err());
        assert!(delete_snapshot(d.path(), "a").is_ok());
        assert!(!snaps.join("a.json").exists() && snaps.join("b.json").exists());
        let e = delete_snapshot(d.path(), "b").unwrap_err();
        assert!(e.contains("마지막"));
        assert!(snaps.join("b.json").exists());
    }

    #[test]
    fn daily_and_yearly_keepers_extend_retention() {
        let day = 86400.0;
        let base = 1_700_000_000.0; // 2023-11
        let mut v = Vec::new();
        // 최근 5일, 하루 2개씩
        for d in 0..5 {
            v.push(s(&format!("d{d}b"), base + d as f64 * day + 3600.0, ""));
            v.push(s(&format!("d{d}a"), base + d as f64 * day, ""));
        }
        // 2년 전 스냅샷
        v.push(s("y2021", base - 2.0 * 365.0 * day, ""));
        let pol = Policy {
            retention_count: Some(2),
            retention_days: None,
            keep_daily: 3,
            keep_weekly: 0,
            keep_monthly: 0,
            keep_yearly: 0,
        };
        let del = select_expired(&v, pol, base + 10.0 * day);
        // 최신 2개 + 일 단위 3일(d4,d3,d2 각 최신) 보존 → d4b,d4a,d3b,d2b 유지
        for keep in ["d4b", "d4a", "d3b", "d2b"] {
            assert!(!del.contains(&keep.to_string()), "{keep} {del:?}");
        }
        assert!(del.contains(&"d1b".to_string()) && del.contains(&"y2021".to_string()));
        // 연 단위 보존 시 오래된 해의 최신본이 남는다
        let pol2 = Policy {
            keep_daily: 0,
            keep_yearly: 3,
            ..pol
        };
        let del2 = select_expired(&v, pol2, base + 10.0 * day);
        assert!(!del2.contains(&"y2021".to_string()), "{del2:?}");
    }

    #[test]
    fn unknown_created_at_is_never_deleted_and_falls_back_to_file_time() {
        // 순수 선택: 시각 0 은 세대 수 초과여도 지우지 않는다
        let v = vec![s("new", 300.0, ""), s("mid", 200.0, ""), s("zero", 0.0, "")];
        let pol = Policy {
            retention_count: Some(1),
            retention_days: None,
            keep_weekly: 0,
            keep_monthly: 0,
            keep_daily: 0,
            keep_yearly: 0,
        };
        assert_eq!(select_expired(&v, pol, 400.0), vec!["mid"]);
        // 목록: created_at 이 없거나 깨지면 파일 수정 시각을 쓴다
        let d = tempfile::tempdir().unwrap();
        let snaps = d.path().join("snapshots");
        fs::create_dir_all(&snaps).unwrap();
        fs::write(snaps.join("a.json"), r#"{"id":"a"}"#).unwrap();
        fs::write(snaps.join("b.json"), r#"{"id":"b","created_at":"garbage"}"#).unwrap();
        let l = list_snapshots(d.path()).unwrap();
        assert!(l.iter().all(|m| m.created_at > 1_000_000_000.0), "{l:?}");
    }

    #[test]
    fn snapshot_id_check_is_single_normal_component() {
        for bad in [
            "", ".", "..", "../x", "a/b", "a\\b", "a/", "C:", "a:b", "/a", "\\a",
        ] {
            assert!(!is_safe_id(bad), "{bad:?}");
        }
        for ok in ["20261121_120000", "a.b", "스냅샷"] {
            assert!(is_safe_id(ok), "{ok:?}");
        }
        let d = tempfile::tempdir().unwrap();
        assert!(delete_snapshot(d.path(), "a:b").is_err());
        assert!(delete_snapshot(d.path(), "a/").is_err());
    }

    #[test]
    fn gc_failure_is_reported_in_status() {
        let d = tempfile::tempdir().unwrap();
        let snaps = d.path().join("snapshots");
        fs::create_dir_all(&snaps).unwrap();
        fs::write(snaps.join("a.json"), r#"{"id":"a","created_at":100}"#).unwrap();
        fs::write(snaps.join("b.json"), r#"{"id":"b","created_at":200}"#).unwrap();
        // 메타는 읽히지만 전체 매니페스트로는 깨진 스냅샷 → 블롭 정리(GC)가 실패한다
        fs::write(
            snaps.join("c.json"),
            r#"{"id":"c","created_at":300,"files":"not-a-list"}"#,
        )
        .unwrap();
        let r = apply(
            d.path(),
            Policy {
                retention_count: Some(2),
                retention_days: None,
                keep_weekly: 0,
                keep_monthly: 0,
                keep_daily: 0,
                keep_yearly: 0,
            },
        );
        assert_eq!(r.deleted_snapshots, vec!["a"]);
        assert!(r.status.contains("블롭 정리 실패"), "{}", r.status);
    }

    #[test]
    fn weekly_and_monthly_keepers_survive_count_and_days() {
        let day = 86400.0;
        let base = 1_704_110_400.0; // 2024-01-01 12:00 UTC 근처, 매일 하나씩 90일치
        let snaps: Vec<SnapshotMeta> = (0..90)
            .map(|i| s(&format!("s{i:02}"), base + i as f64 * day, "p"))
            .collect();
        let now = base + 90.0 * day;
        let pol = |w, m| Policy {
            retention_count: Some(7),
            retention_days: None,
            keep_daily: 0,
            keep_weekly: w,
            keep_monthly: m,
            keep_yearly: 0,
        };
        let plain = select_expired(&snaps, pol(0, 0), now);
        assert_eq!(plain.len(), 83);
        let gfs = select_expired(&snaps, pol(4, 2), now);
        assert!(gfs.len() < plain.len());
        // 최신 스냅샷은 항상 남고, 오래된 것 대부분은 여전히 지워진다
        assert!(!gfs.contains(&"s89".to_string()));
        let kept = snaps.iter().filter(|x| !gfs.contains(&x.id)).count();
        assert!((9..=13).contains(&kept), "{kept}");
    }
}
