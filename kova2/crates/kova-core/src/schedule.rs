//! 스케줄 판정 (core/scheduler.py `_should_run_profile` 이식). 시각을 인자로 받는 순수 함수라
//! 서비스 틱·시험 어디서나 같은 결과를 낸다. 시스템이 꺼져 있던 동안 놓친 백업은
//! last_run 이 마지막 도래 시각보다 앞서 있으면 켜지는 즉시 따라잡는다.
use crate::config::Profile;
use chrono::{DateTime, Datelike, Local, TimeZone, Timelike, Weekday};

pub const MAX_AUTO_RETRIES: u32 = 3;
pub const RETRY_COOLDOWN_SEC: f64 = 1800.0;

pub fn retry_count(p: &Profile) -> u32 {
    p.extra
        .get("retry_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32
}

/// `now` 시점에 이 프로파일의 자동 백업을 시작해야 하는가.
pub fn should_run(p: &Profile, now: DateTime<Local>) -> bool {
    if !p.auto_backup_enabled {
        return false;
    }
    let now_ts = now.timestamp() as f64;

    // 실패 직후 재시도 (최대 횟수 제한). 한도를 넘으면 정상 스케줄을 따른다.
    if p.last_status == "failed"
        && retry_count(p) < MAX_AUTO_RETRIES
        && now_ts - p.last_run.unwrap_or(0.0) >= RETRY_COOLDOWN_SEC
    {
        return true;
    }
    schedule_due(p, now)
}

/// 정기 일정(재시도 제외)상 지금 돌 차례인가. 자동 백업이 꺼져 있으면 false.
pub fn is_schedule_due(p: &Profile, now: DateTime<Local>) -> bool {
    p.auto_backup_enabled && schedule_due(p, now)
}

/// 정기 일정으로 시작하는 실행이면 재시도 횟수를 0 으로 되돌린다(실패가 이어져도 다음 정기 실행 뒤 다시 재시도하도록).
/// 서비스가 자동 실행을 시작할 때 last_run·last_status 를 바꾸기 전에 호출한다. 초기화했으면 true.
pub fn reset_retry_if_scheduled(p: &mut Profile, now: DateTime<Local>) -> bool {
    if retry_count(p) == 0 || !is_schedule_due(p, now) {
        return false;
    }
    p.extra.insert("retry_count".into(), 0.into());
    true
}

fn schedule_due(p: &Profile, now: DateTime<Local>) -> bool {
    let now_ts = now.timestamp() as f64;
    let Some(last) = p.last_run.filter(|l| *l > 0.0) else {
        return true;
    };
    let elapsed = now_ts - last;
    match p.schedule_type.as_str() {
        // 0 이하(또는 숫자가 아님)는 거부: 0 이면 서비스 틱(30초)마다 백업이 돈다
        "interval_hours" => match p.schedule_value.trim().parse::<f64>() {
            Ok(h) if h.is_finite() && h > 0.0 => elapsed >= h * 3600.0,
            _ => false,
        },
        "daily" => {
            let Some((h, m)) = p.schedule_value.split_once(':').and_then(|(h, m)| {
                Some((h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?))
            }) else {
                return false;
            };
            // 같은 시간 안의 빠른 실패·재시도로 재발동하는 루프 방지
            if elapsed < 3600.0 {
                return false;
            }
            let Some(target) = now
                .date_naive()
                .and_hms_opt(h, m, 0)
                .and_then(|t| Local.from_local_datetime(&t).earliest())
            else {
                return false;
            };
            let effective = if now >= target {
                target
            } else {
                let prev_day = now.date_naive() - chrono::Duration::days(1);
                let Some(prev) = prev_day
                    .and_hms_opt(h, m, 0)
                    .and_then(|t| Local.from_local_datetime(&t).earliest())
                else {
                    return false;
                };
                prev
            };
            last < effective.timestamp() as f64
        }
        "weekly" => {
            if elapsed < 3600.0 {
                return false;
            }
            let (days_part, time_part) = match p.schedule_value.split_once('@') {
                Some((d, t)) => (d, t),
                None => ("MON", p.schedule_value.as_str()),
            };
            let days = parse_weekdays(days_part);
            if days.is_empty() {
                return false;
            }
            let Some((h, m)) = parse_hm(time_part) else {
                return false;
            };
            // 지난 7일 안에서 가장 최근에 도래한 예정 시각을 찾아, 그 뒤로 돈 적이 없으면 따라잡는다
            // (예정 요일에 꺼져 있다가 다음 날 켜져도 그 주 몫을 실행)
            let latest = (0..7i64).find_map(|back| {
                let day = now.date_naive() - chrono::Duration::days(back);
                if !days.contains(&day.weekday()) {
                    return None;
                }
                let t = day
                    .and_hms_opt(h, m, 0)
                    .and_then(|t| Local.from_local_datetime(&t).earliest())?;
                (t <= now).then_some(t)
            });
            let Some(target) = latest else {
                return false;
            };
            last < target.timestamp() as f64
        }
        "monthly" => {
            if elapsed < 3600.0 {
                return false;
            }
            let (day_part, time_part) = match p.schedule_value.split_once('@') {
                Some((d, t)) => (d, t),
                None => ("1", p.schedule_value.as_str()),
            };
            let Ok(day) = day_part.trim().parse::<u32>() else {
                return false;
            };
            if !(1..=28).contains(&day) {
                return false;
            }
            let Some((h, m)) = parse_hm(time_part) else {
                return false;
            };
            let Some(target_date) = clamped_ymd(now.year(), now.month(), day) else {
                return false;
            };
            let Some(target) = target_date
                .and_hms_opt(h, m, 0)
                .and_then(|t| Local.from_local_datetime(&t).earliest())
            else {
                return false;
            };
            let effective = if now >= target {
                target
            } else {
                let (py, pm) = if now.month() == 1 {
                    (now.year() - 1, 12)
                } else {
                    (now.year(), now.month() - 1)
                };
                let Some(prev_date) = clamped_ymd(py, pm, day) else {
                    return false;
                };
                let Some(prev) = prev_date
                    .and_hms_opt(h, m, 0)
                    .and_then(|t| Local.from_local_datetime(&t).earliest())
                else {
                    return false;
                };
                prev
            };
            last < effective.timestamp() as f64
        }
        _ => false,
    }
}

/// 다음 정기 백업 예정 시각. 자동 백업이 꺼져 있거나 일정을 읽을 수 없으면 None.
/// 이미 도래해 곧 실행될 차례(`schedule_due`)면 `now` 를 돌려준다. 재시도는 세지 않는다.
pub fn next_run_at(p: &Profile, now: DateTime<Local>) -> Option<DateTime<Local>> {
    if !p.auto_backup_enabled {
        return None;
    }
    if schedule_due(p, now) {
        return Some(now);
    }
    let at = |date: chrono::NaiveDate, h: u32, m: u32| {
        date.and_hms_opt(h, m, 0)
            .and_then(|t| Local.from_local_datetime(&t).earliest())
    };
    match p.schedule_type.as_str() {
        "interval_hours" => {
            let h: f64 = p.schedule_value.trim().parse().ok()?;
            if !(h.is_finite() && h > 0.0) {
                return None;
            }
            let last = p.last_run.filter(|l| *l > 0.0)?;
            Local.timestamp_opt((last + h * 3600.0) as i64, 0).single()
        }
        "daily" => {
            let (h, m) = parse_hm(&p.schedule_value)?;
            (0..=1i64).find_map(|d| {
                let t = at(now.date_naive() + chrono::Duration::days(d), h, m)?;
                (t > now).then_some(t)
            })
        }
        "weekly" => {
            let (days_part, time_part) = match p.schedule_value.split_once('@') {
                Some((d, t)) => (d, t),
                None => ("MON", p.schedule_value.as_str()),
            };
            let days = parse_weekdays(days_part);
            if days.is_empty() {
                return None;
            }
            let (h, m) = parse_hm(time_part)?;
            (0..=7i64).find_map(|d| {
                let date = now.date_naive() + chrono::Duration::days(d);
                if !days.contains(&date.weekday()) {
                    return None;
                }
                let t = at(date, h, m)?;
                (t > now).then_some(t)
            })
        }
        "monthly" => {
            let (day_part, time_part) = match p.schedule_value.split_once('@') {
                Some((d, t)) => (d, t),
                None => ("1", p.schedule_value.as_str()),
            };
            let day: u32 = day_part.trim().parse().ok()?;
            if !(1..=28).contains(&day) {
                return None;
            }
            let (h, m) = parse_hm(time_part)?;
            let this = at(clamped_ymd(now.year(), now.month(), day)?, h, m)?;
            if this > now {
                return Some(this);
            }
            let (ny, nm) = if now.month() == 12 {
                (now.year() + 1, 1)
            } else {
                (now.year(), now.month() + 1)
            };
            at(clamped_ymd(ny, nm, day)?, h, m)
        }
        _ => None,
    }
}

/// 사람이 읽는 예정 시각: "곧 시작", "오늘 02:00", "내일 02:00", "12월 3일 02:00".
pub fn next_run_label(t: DateTime<Local>, now: DateTime<Local>) -> String {
    if t <= now {
        return "곧 시작".into();
    }
    let days = (t.date_naive() - now.date_naive()).num_days();
    let hm = format!("{:02}:{:02}", t.hour(), t.minute());
    match days {
        0 => format!("오늘 {hm}"),
        1 => format!("내일 {hm}"),
        _ => format!("{}월 {}일 {hm}", t.month(), t.day()),
    }
}

/// 자동 백업이 켜진 프로파일 중 가장 이른 예정 시각 문구. 없으면 빈 문자열.
pub fn next_backup_summary(profiles: &[Profile], now: DateTime<Local>) -> String {
    profiles
        .iter()
        .filter_map(|p| next_run_at(p, now))
        .min()
        .map(|t| next_run_label(t, now))
        .unwrap_or_default()
}

/// `next_backup_summary` 를 지금 시각으로 부른다.
pub fn next_backup_summary_now(profiles: &[Profile]) -> String {
    next_backup_summary(profiles, Local::now())
}

fn clamped_ymd(year: i32, month: u32, day: u32) -> Option<chrono::NaiveDate> {
    let mut d = day.min(31);
    while d >= 1 {
        if let Some(date) = chrono::NaiveDate::from_ymd_opt(year, month, d) {
            return Some(date);
        }
        d -= 1;
    }
    None
}

fn parse_hm(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.split_once(':')?;
    Some((h.trim().parse().ok()?, m.trim().parse().ok()?))
}

fn parse_weekdays(s: &str) -> Vec<Weekday> {
    s.split(',')
        .filter_map(|tok| match tok.trim().to_ascii_uppercase().as_str() {
            "MON" | "월" => Some(Weekday::Mon),
            "TUE" | "화" => Some(Weekday::Tue),
            "WED" | "수" => Some(Weekday::Wed),
            "THU" | "목" => Some(Weekday::Thu),
            "FRI" | "금" => Some(Weekday::Fri),
            "SAT" | "토" => Some(Weekday::Sat),
            "SUN" | "일" => Some(Weekday::Sun),
            _ => None,
        })
        .collect()
}

/// 노트북이 AC 전원 없이 배터리로 구동 중이면 true. 데스크톱이거나 확인 실패면 false.
pub fn is_on_battery() -> bool {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemPowerStatus {
            ac_line_status: u8,
            battery_flag: u8,
            battery_life_percent: u8,
            system_status_flag: u8,
            battery_life_time: u32,
            battery_full_life_time: u32,
        }
        extern "system" {
            fn GetSystemPowerStatus(lp: *mut SystemPowerStatus) -> i32;
        }
        let mut st = SystemPowerStatus {
            ac_line_status: 255,
            battery_flag: 0,
            battery_life_percent: 255,
            system_status_flag: 0,
            battery_life_time: 0,
            battery_full_life_time: 0,
        };
        let ok = unsafe { GetSystemPowerStatus(&mut st) };
        ok != 0 && st.ac_line_status == 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 정기 유지보수 작업(Deep Scrub, GC)을 `now` 시점에 실행해야 하는가.
/// `interval_days == 0`이면 비활성. `last_at`이 없으면 기준 시각(`baseline`)으로부터 경과를 계산한다.
pub fn should_run_maintenance(
    last_at: Option<f64>,
    baseline: Option<f64>,
    interval_days: u32,
    now: DateTime<Local>,
) -> bool {
    if interval_days == 0 {
        return false;
    }
    let Some(ref_ts) = last_at.or(baseline).filter(|t| *t > 0.0) else {
        return false;
    };
    let elapsed = now.timestamp() as f64 - ref_ts;
    elapsed >= (interval_days as f64) * 86_400.0
}

/// 마지막으로 백업이 성공한 시각. 성공 시각을 따로 기록해 두었으면 그것을, 없으면 마지막 실행이 성공이었을 때의 그 시각을 쓴다.
pub fn last_success_at(p: &Profile) -> Option<f64> {
    p.extra
        .get("last_success_at")
        .and_then(|v| v.as_f64())
        .or(if p.last_status == "success" {
            p.last_run
        } else {
            None
        })
        .filter(|t| *t > 0.0)
}

/// 마지막 백업 성공 후 `warn_days` 일 넘게 지났으면 지난 일수를 돌려준다(성공 기록이 아직 없거나 `warn_days == 0` 이면 None).
pub fn stale_days(p: &Profile, now: DateTime<Local>, warn_days: u32) -> Option<u64> {
    if warn_days == 0 {
        return None;
    }
    let t = last_success_at(p)?;
    let days = ((now.timestamp() as f64 - t) / 86_400.0).floor();
    (days >= warn_days as f64).then_some(days as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .earliest()
            .unwrap()
    }
    fn prof(kind: &str, val: &str, last: Option<DateTime<Local>>) -> Profile {
        let mut p = Profile::new("p", "P");
        p.auto_backup_enabled = true;
        p.schedule_type = kind.into();
        p.schedule_value = val.into();
        p.last_run = last.map(|t| t.timestamp() as f64);
        p
    }

    #[test]
    fn disabled_never_runs_and_first_run_is_immediate() {
        let mut p = prof("interval_hours", "12", None);
        assert!(should_run(&p, at(2026, 11, 11, 9, 0)));
        p.auto_backup_enabled = false;
        assert!(!should_run(&p, at(2026, 11, 11, 9, 0)));
    }

    #[test]
    fn interval_hours() {
        let last = at(2026, 11, 11, 0, 0);
        let p = prof("interval_hours", "12", Some(last));
        assert!(!should_run(&p, at(2026, 11, 11, 11, 59)));
        assert!(should_run(&p, at(2026, 11, 11, 12, 0)));
        assert!(!should_run(
            &prof("interval_hours", "abc", Some(last)),
            at(2026, 12, 1, 0, 0)
        ));
    }

    #[test]
    fn daily_runs_once_after_target_and_catches_up_missed() {
        let p = prof("daily", "03:00", Some(at(2026, 11, 10, 3, 1)));
        assert!(!should_run(&p, at(2026, 11, 11, 2, 59)), "목표 시각 전");
        assert!(should_run(&p, at(2026, 11, 11, 3, 0)));
        // 하루 종일 꺼져 있다가 저녁에 켜져도 오늘 몫을 따라잡는다
        assert!(should_run(&p, at(2026, 11, 11, 21, 0)));
        // 오늘 이미 돌았으면 다시 안 돈다
        let done = prof("daily", "03:00", Some(at(2026, 11, 11, 3, 5)));
        assert!(!should_run(&done, at(2026, 11, 11, 21, 0)));
        // 빠른 재발동 방지: 방금(1시간 미만) 돌았으면 안 돈다
        let just = prof("daily", "03:00", Some(at(2026, 11, 11, 2, 40)));
        assert!(!should_run(&just, at(2026, 11, 11, 3, 10)));
        assert!(!should_run(
            &prof("daily", "25x", Some(at(2026, 11, 1, 0, 0))),
            at(2026, 11, 11, 9, 0)
        ));
    }

    #[test]
    fn failed_backup_retries_after_cooldown_up_to_limit() {
        let last = at(2026, 11, 11, 10, 0);
        let mut p = prof("interval_hours", "24", Some(last));
        p.last_status = "failed".into();
        assert!(!should_run(&p, at(2026, 11, 11, 10, 29)));
        assert!(should_run(&p, at(2026, 11, 11, 10, 30)));
        p.extra.insert("retry_count".into(), 3.into());
        assert!(
            !should_run(&p, at(2026, 11, 11, 10, 30)),
            "한도 초과 시 정상 스케줄을 따름"
        );
        assert!(should_run(&p, at(2026, 11, 12, 10, 0)));
    }

    #[test]
    fn retry_count_resets_on_scheduled_run_and_zero_interval_is_rejected() {
        let last = at(2026, 11, 11, 10, 0);
        let mut p = prof("interval_hours", "24", Some(last));
        p.last_status = "failed".into();
        p.extra.insert("retry_count".into(), 3.into());
        // 정기 시각 전에는 재시도 횟수를 그대로 둔다
        assert!(!reset_retry_if_scheduled(&mut p, at(2026, 11, 11, 12, 0)));
        assert_eq!(retry_count(&p), 3);
        // 정기 실행 시각이 되면 0 으로 → 그 실행이 실패해도 다시 재시도할 수 있다
        assert!(reset_retry_if_scheduled(&mut p, at(2026, 11, 12, 10, 0)));
        assert_eq!(retry_count(&p), 0);
        p.last_run = Some(at(2026, 11, 12, 10, 0).timestamp() as f64);
        assert!(should_run(&p, at(2026, 11, 12, 10, 30)), "재시도 재개");
        // 자동 백업이 꺼져 있으면 초기화하지 않는다
        let mut off = prof("interval_hours", "1", Some(last));
        off.auto_backup_enabled = false;
        off.extra.insert("retry_count".into(), 3.into());
        assert!(!reset_retry_if_scheduled(&mut off, at(2026, 12, 1, 0, 0)));
        // 0 이하 주기는 거부(틱마다 백업 방지)
        for v in ["0", "-1", "0.0", "NaN", "inf"] {
            assert!(
                !should_run(
                    &prof("interval_hours", v, Some(last)),
                    at(2026, 11, 11, 10, 1)
                ),
                "{v}"
            );
        }
    }

    #[test]
    fn maintenance_runs_after_interval_days_and_respects_zero() {
        let base = at(2026, 11, 1, 3, 0).timestamp() as f64;
        assert!(!should_run_maintenance(
            None,
            None,
            7,
            at(2026, 11, 10, 3, 0)
        ));
        assert!(!should_run_maintenance(
            None,
            Some(base),
            0,
            at(2026, 11, 20, 3, 0)
        ));
        assert!(!should_run_maintenance(
            None,
            Some(base),
            7,
            at(2026, 11, 7, 23, 59)
        ));
        assert!(should_run_maintenance(
            None,
            Some(base),
            7,
            at(2026, 11, 8, 3, 0)
        ));
        let verified = at(2026, 11, 8, 3, 5).timestamp() as f64;
        assert!(!should_run_maintenance(
            Some(verified),
            Some(base),
            7,
            at(2026, 11, 14, 23, 0)
        ));
        assert!(should_run_maintenance(
            Some(verified),
            Some(base),
            7,
            at(2026, 11, 15, 3, 5)
        ));
    }

    #[test]
    fn weekly_and_monthly_schedules_match_expected_times() {
        // 2026-11-16 은 월요일(Mon), 2026-11-17 은 화요일(Tue)
        // 직전 예정(수 11/11 03:00) 몫은 이미 돌았다
        let prev = at(2026, 11, 11, 3, 5);
        let w = prof("weekly", "MON,WED@03:00", Some(prev));
        assert!(!should_run(&w, at(2026, 11, 16, 2, 59)));
        assert!(should_run(&w, at(2026, 11, 16, 3, 0)));
        // 월요일 몫을 놓쳤으면 화요일에 켜져도 따라잡는다(모듈 주석과 같은 규칙)
        assert!(
            should_run(&w, at(2026, 11, 17, 10, 0)),
            "놓친 월요일 따라잡기"
        );
        // 월요일 몫을 이미 돌았으면 화요일(예정 없음)에는 돌지 않는다
        let w_done = prof("weekly", "MON,WED@03:00", Some(at(2026, 11, 16, 3, 5)));
        assert!(
            !should_run(&w_done, at(2026, 11, 17, 10, 0)),
            "화요일은 제외"
        );
        assert!(should_run(&w_done, at(2026, 11, 18, 3, 0)));

        let w_kr = prof("weekly", "월,수@03:00", Some(prev));
        assert!(should_run(&w_kr, at(2026, 11, 16, 4, 0)));

        let m = prof("monthly", "15@02:30", Some(at(2026, 10, 15, 2, 35)));
        assert!(!should_run(&m, at(2026, 11, 14, 23, 59)));
        assert!(should_run(&m, at(2026, 11, 15, 2, 30)));
        // 15일에 꺼져 있다가 18일에 켜져도 이번 달 몫을 따라잡는다
        assert!(should_run(&m, at(2026, 11, 18, 9, 0)));
        let m_done = prof("monthly", "15@02:30", Some(at(2026, 11, 15, 2, 35)));
        assert!(!should_run(&m_done, at(2026, 11, 18, 9, 0)));
    }

    #[test]
    fn stale_days_uses_last_success_and_respects_threshold() {
        let now = Local.with_ymd_and_hms(2026, 11, 22, 12, 0, 0).unwrap();
        let day = 86_400.0;
        let mut p = Profile::new("p", "P");
        assert_eq!(stale_days(&p, now, 3), None);
        p.last_status = "success".into();
        p.last_run = Some(now.timestamp() as f64 - 2.0 * day);
        assert_eq!(stale_days(&p, now, 3), None);
        p.last_run = Some(now.timestamp() as f64 - 5.0 * day);
        assert_eq!(stale_days(&p, now, 3), Some(5));
        assert_eq!(stale_days(&p, now, 0), None);
        // 최근 시도가 실패여도 마지막 성공 시각 기준으로 센다
        p.last_status = "failed".into();
        p.last_run = Some(now.timestamp() as f64 - 0.1 * day);
        p.extra.insert(
            "last_success_at".into(),
            (now.timestamp() as f64 - 4.0 * day).into(),
        );
        assert_eq!(stale_days(&p, now, 3), Some(4));
    }

    #[test]
    fn daily_and_monthly_catch_up_missed_previous_occurrence_before_next_target() {
        // daily: 어제 03:00 몫을 놓친 채 오늘 02:00(오늘 03:00 이전)에 켜지면 즉시 따라잡아야 한다
        let d_missed = prof("daily", "03:00", Some(at(2026, 11, 9, 3, 5)));
        assert!(
            should_run(&d_missed, at(2026, 11, 11, 2, 0)),
            "놓친 어제 daily 따라잡기"
        );
        // 어제 03:00 몫을 이미 돌았으면 오늘 02:00 에는 돌지 않는다
        let d_done = prof("daily", "03:00", Some(at(2026, 11, 10, 3, 5)));
        assert!(!should_run(&d_done, at(2026, 11, 11, 2, 0)));

        // monthly: 10월 15일 02:30 몫을 놓친 채 11월 10일(11월 15일 이전)에 켜지면 따라잡는다
        let m_missed = prof("monthly", "15@02:30", Some(at(2026, 9, 15, 2, 35)));
        assert!(
            should_run(&m_missed, at(2026, 11, 10, 9, 0)),
            "놓친 지난달 monthly 따라잡기"
        );
        // 연도 경계(1월 -> 전년 12월)도 올바르게 판정한다
        let m_year_missed = prof("monthly", "15@02:30", Some(at(2026, 11, 15, 2, 35)));
        assert!(
            should_run(&m_year_missed, at(2027, 1, 5, 9, 0)),
            "놓친 전년 12월 monthly 따라잡기"
        );
        let m_year_done = prof("monthly", "15@02:30", Some(at(2026, 12, 15, 2, 35)));
        assert!(!should_run(&m_year_done, at(2027, 1, 5, 9, 0)));
    }

    #[test]
    fn next_run_is_the_next_planned_time_in_plain_words() {
        let now = at(2026, 11, 30, 10, 0); // 월요일
        let done = Some(at(2026, 11, 30, 2, 0));
        // 매일 02:00: 오늘 02:00 은 이미 지났으니 내일
        let d = prof("daily", "02:00", done);
        let t = next_run_at(&d, now).unwrap();
        assert_eq!(t, at(2026, 12, 1, 2, 0));
        assert_eq!(next_run_label(t, now), "내일 02:00");
        // 매일 23:30: 오늘 안
        let d = prof("daily", "23:30", done);
        assert_eq!(
            next_run_label(next_run_at(&d, now).unwrap(), now),
            "오늘 23:30"
        );
        // 매주 금요일: 12월 4일
        let w = prof("weekly", "FRI@03:00", done);
        let t = next_run_at(&w, now).unwrap();
        assert_eq!(t, at(2026, 12, 4, 3, 0));
        assert_eq!(next_run_label(t, now), "12월 4일 03:00");
        // 매월 15일: 이번 달 15일이 지났으면 다음 달
        let m = prof("monthly", "15@01:00", done);
        assert_eq!(next_run_at(&m, now).unwrap(), at(2026, 12, 15, 1, 0));
        // 간격: 마지막 + 12시간
        let i = prof("interval_hours", "12", Some(at(2026, 11, 30, 8, 0)));
        assert_eq!(next_run_at(&i, now).unwrap(), at(2026, 11, 30, 20, 0));
    }

    #[test]
    fn next_run_handles_overdue_disabled_and_bad_schedules() {
        let now = at(2026, 11, 30, 10, 0);
        // 한 번도 안 돌았으면 곧 시작
        let p = prof("daily", "02:00", None);
        assert_eq!(
            next_run_label(next_run_at(&p, now).unwrap(), now),
            "곧 시작"
        );
        // 꺼져 있으면 없음
        let mut off = prof("daily", "02:00", Some(at(2026, 11, 30, 2, 0)));
        off.auto_backup_enabled = false;
        assert!(next_run_at(&off, now).is_none());
        // 읽을 수 없는 일정은 없음
        let bad = prof("weekly", "XYZ@03:00", Some(at(2026, 11, 30, 2, 0)));
        assert!(next_run_at(&bad, now).is_none());
        // 여러 프로파일 중 가장 이른 것
        let a = prof("daily", "23:30", Some(at(2026, 11, 30, 2, 0)));
        let b = prof("daily", "02:00", Some(at(2026, 11, 30, 2, 0)));
        assert_eq!(next_backup_summary(&[a, b], now), "오늘 23:30");
        assert_eq!(next_backup_summary(&[], now), "");
    }
}
