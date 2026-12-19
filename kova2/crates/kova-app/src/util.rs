//! 공통 포맷·경로·잠금·상태 도우미.
use crate::{AlertRow, DriveRow};
use kova_core::config::ConfigStore;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// 이번 실행에서 마스터 비밀번호로 잠금을 푼 상태인가.
static UNLOCKED: AtomicBool = AtomicBool::new(false);

pub(crate) const LOCKED_MSG: &str =
    "마스터 비밀번호로 잠겨 있습니다. 환경설정 > '보안 & 보호' 탭에서 잠금을 먼저 해제하세요";

/// 꺼져 있으면 켜고 true, 이미 켜져 있으면(진행 중) false.
pub(crate) fn try_begin(flag: &AtomicBool) -> bool {
    flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

/// 진행 중 플래그: 선택 창·스캔이 끝나기 전에 같은 동작을 다시 시작하지 않게 한다(스레드 간 공유).
#[derive(Clone, Default)]
pub(crate) struct BusyGate(Arc<AtomicBool>);

pub(crate) struct GateGuard(BusyGate);

impl Drop for GateGuard {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl BusyGate {
    /// 비어 있으면 진행 중으로 바꾸고 true, 이미 진행 중이면 false.
    pub(crate) fn try_begin(&self) -> bool {
        self.0
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
    pub(crate) fn end(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
    /// 비어 있으면 진행 중으로 바꾸고 자동 해제 가드를 돌려준다.
    pub(crate) fn lock(&self) -> Option<GateGuard> {
        self.try_begin().then(|| GateGuard(self.clone()))
    }
}

/// 마스터 비밀번호가 설정돼 있고 아직 풀지 않았으면 true.
pub(crate) fn app_locked() -> bool {
    kova_core::applock::is_set(&kova_service::default_config_dir())
        && !UNLOCKED.load(Ordering::SeqCst)
}

pub(crate) fn set_unlocked(v: bool) {
    UNLOCKED.store(v, Ordering::SeqCst);
}

pub(crate) fn lock_status() -> String {
    if !kova_core::applock::is_set(&kova_service::default_config_dir()) {
        String::new()
    } else if app_locked() {
        "잠김: 마스터 비밀번호를 넣고 [잠금 해제]를 누르세요".into()
    } else {
        "해제됨: 이번 실행 동안 잠긴 동작을 할 수 있습니다".into()
    }
}

/// 시작 마법사용 폴더 위치. 문서·사진 등은 OneDrive로 옮겨져 있으면 그쪽을 쓴다.
pub(crate) fn known_folder(kind: &str) -> String {
    let home = std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let pick = |names: &[&str]| -> String {
        for n in names {
            let p = home.join(n);
            if p.is_dir() {
                return p.to_string_lossy().into_owned();
            }
        }
        home.join(names[names.len() - 1])
            .to_string_lossy()
            .into_owned()
    };
    match kind {
        "documents" => pick(&["OneDrive\\Documents", "OneDrive\\문서", "Documents"]),
        "pictures" => pick(&["OneDrive\\Pictures", "OneDrive\\사진", "Pictures"]),
        "desktop" => pick(&["OneDrive\\Desktop", "OneDrive\\바탕 화면", "Desktop"]),
        "downloads" => pick(&["Downloads"]),
        // 저장 위치 제안: 다른 드라이브가 있으면 그쪽, 없으면 내 폴더 안
        "backup" => {
            for l in 'D'..='Z' {
                let root = format!("{l}:\\");
                if Path::new(&root).exists() {
                    return format!("{root}Kova백업");
                }
            }
            home.join("Kova백업").to_string_lossy().into_owned()
        }
        "restore" => home
            .join("Desktop")
            .join("Kova 복원")
            .to_string_lossy()
            .into_owned(),
        _ => String::new(),
    }
}

/// 제외 패턴 목록(`;` 구분)에 새 패턴을 덧붙이되, 이미 있는 패턴은 대소문자 구분 없이 건너뛴다.
pub(crate) fn merge_patterns(current: &str, add: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for p in current.split(';').chain(add.split(';')) {
        let p = p.trim();
        if !p.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(p)) {
            out.push(p);
        }
    }
    out.join(";")
}

/// 알림 한 줄 요약: 길면 앞부분만 보이고 "…"로 줄인다(전체는 행을 눌러 펼친다).
pub(crate) fn shorten_alert(s: &str) -> String {
    const MAX: usize = 90;
    if s.chars().count() <= MAX {
        return s.to_string();
    }
    let head: String = s.chars().take(MAX).collect();
    format!("{}… (눌러서 펼치기)", head.trim_end())
}

/// 용량 표시: 1GB 이상이면 GB, 아니면 MB.
pub(crate) fn human_mb(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1024.0 {
        format!("{:.1}GB", mb / 1024.0)
    } else {
        format!("{mb:.1}MB")
    }
}

/// 바이트 크기를 B / KB / MB / GB 단위로 읽기 쉽게 바꾼다.
pub(crate) fn fmt_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2}GB", b / GB)
    } else if b >= MB {
        format!("{:.1}MB", b / MB)
    } else if b >= KB {
        format!("{:.1}KB", b / KB)
    } else {
        format!("{bytes}B")
    }
}

pub(crate) fn chrono_fmt(ts: f64) -> String {
    // 외부 의존 없이 "N분/시간/일 전"으로 표시
    let secs = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
        - ts)
        .max(0.0) as u64;
    match secs {
        0..=59 => "방금".into(),
        60..=3599 => format!("{}분 전", secs / 60),
        3600..=86399 => format!("{}시간 전", secs / 3600),
        _ => format!("{}일 전", secs / 86400),
    }
}

/// 작업 종류(서비스 kind 문자열)를 화면에 보일 이름으로 바꾼다. "image:C" 같은 내부 표기를 그대로 보이지 않는다.
pub(crate) fn kind_label(kind: &str) -> String {
    match kind {
        k if k == "verify" || k.starts_with("verify:") => "무결성 검사".into(),
        "gc" => "저장소 정리".into(),
        k if k.starts_with("delsnap") => "스냅샷 삭제".into(),
        k if k.starts_with("image_inc") => match k.strip_prefix("image_inc:") {
            Some(d) if !d.is_empty() => format!("{d}: 드라이브 증분 이미지 백업"),
            _ => "디스크 증분 이미지 백업".into(),
        },
        k if k.starts_with("image") => match k.strip_prefix("image:") {
            Some(d) if !d.is_empty() => format!("{d}: 드라이브 이미지 백업"),
            _ => "디스크 이미지 백업".into(),
        },
        _ => "백업".into(),
    }
}

/// 현재 Windows 시스템 드라이브 문자(기본 'C').
pub(crate) fn system_drive_letter() -> char {
    std::env::var("SystemDrive")
        .ok()
        .and_then(|s| s.chars().next())
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('C')
}

/// 저장소 경로가 놓인 드라이브의 여유 공간 문구와 사용률(%)을 구한다.
pub(crate) fn repo_drive_usage(main_repo: &str) -> (String, i32) {
    let trimmed = main_repo.trim();
    if trimmed.is_empty() {
        return (String::new(), 0);
    }
    let path = Path::new(trimmed);
    let target = path.ancestors().find(|p| p.exists()).unwrap_or(path);
    let Some((total, avail)) = kova_core::diskspace::usage(target) else {
        return (String::new(), 0);
    };
    let used = total.saturating_sub(avail);
    let pct = ((used as f64 * 100.0 / total as f64).round() as i32).clamp(0, 100);
    let free = format!("{:.1} GB 여유", avail as f64 / 1_073_741_824.0);
    (free, pct)
}

/// 홈 화면의 "내 드라이브와 백업 보관함": 존재하는 드라이브별 사용률. 백업 저장소가 있는 드라이브를 표시한다.
pub(crate) fn drive_rows() -> Vec<DriveRow> {
    let store = ConfigStore::new(kova_service::default_config_dir());
    let repos: Vec<String> = store
        .profiles()
        .iter()
        .map(|p| p.repo_dir.to_uppercase())
        .collect();
    let sys_letter = system_drive_letter();
    let gb = |b: u64| format!("{:.1} GB", b as f64 / 1_073_741_824.0);
    let mut v = Vec::new();
    for l in b'C'..=b'Z' {
        let root = format!("{}:\\", l as char);
        if !Path::new(&root).exists() {
            continue;
        }
        let Some((total, avail)) = kova_core::diskspace::usage(Path::new(&root)) else {
            continue;
        };
        let used = total.saturating_sub(avail);
        let ch = l as char;
        v.push(DriveRow {
            name: format!("{ch}:").into(),
            pct: (used as f64 * 100.0 / total as f64).round() as i32,
            used: gb(used).into(),
            free: gb(avail).into(),
            repo: repos.iter().any(|r| r.starts_with(&format!("{ch}:"))),
            sys: ch.eq_ignore_ascii_case(&sys_letter),
        });
    }
    v
}

/// 직전과 같으면 None(화면을 건드리지 않음), 달라졌으면 Some(새 값)을 돌려주고 기억한다.
pub(crate) fn changed_only<T: PartialEq + Clone>(
    last: &mut Option<Vec<T>>,
    new: Vec<T>,
) -> Option<Vec<T>> {
    if last.as_ref() == Some(&new) {
        None
    } else {
        *last = Some(new.clone());
        Some(new)
    }
}

/// 이력 DB 가 이미 있을 때만 연다(조회만 하므로 없는 저장소 폴더·DB 를 새로 만들지 않는다).
pub(crate) fn open_history_if_exists(repo: &Path) -> Option<kova_core::history::History> {
    if !repo.join("metadata.db").is_file() {
        return None;
    }
    kova_core::history::History::open(repo).ok()
}

/// 프로파일 ID, 저장소 경로, 스냅샷 ID, 또는 "default"로부터 올바른 프로파일 ID를 찾는다.
pub(crate) fn resolve_profile_id(store: &ConfigStore, target: &str) -> Option<String> {
    let t = target.trim();
    if t.is_empty() {
        return store.profiles().first().map(|p| p.id.clone());
    }
    // 1. 직접 프로파일 ID 일치
    if store.get(t).is_some() {
        return Some(t.to_string());
    }
    let profiles = store.profiles();
    // 2. 저장소 경로 일치
    if let Some(p) = profiles.iter().find(|p| p.repo_dir.eq_ignore_ascii_case(t)) {
        return Some(p.id.clone());
    }
    // 3. 스냅샷 ID 일치 (파일 직접 확인 또는 History DB)
    for p in &profiles {
        let repo = std::path::PathBuf::from(&p.repo_dir);
        let snap_json = repo.join("snapshots").join(format!("{t}.json"));
        let snap_enc = repo.join("snapshots").join(format!("{t}.json.enc"));
        if snap_json.exists() || snap_enc.exists() {
            if let Ok(cas) = kova_engine::storage::CasStorage::new(&repo) {
                if let Ok(m) = cas.load_manifest(t) {
                    if let Some(ref pid) = m.profile_id {
                        if store.get(pid).is_some() {
                            return Some(pid.clone());
                        }
                    }
                }
            }
            if let Some(h) = open_history_if_exists(&repo) {
                if let Ok(snaps) = h.list_snapshots() {
                    if let Some(s) = snaps.iter().find(|s| s.id == t) {
                        if !s.profile_id.is_empty() && store.get(&s.profile_id).is_some() {
                            return Some(s.profile_id.clone());
                        }
                    }
                }
            }
            return Some(p.id.clone());
        }
        if let Some(h) = open_history_if_exists(&repo) {
            if let Ok(snaps) = h.list_snapshots() {
                if let Some(s) = snaps.iter().find(|s| s.id == t) {
                    if !s.profile_id.is_empty() && store.get(&s.profile_id).is_some() {
                        return Some(s.profile_id.clone());
                    }
                    return Some(p.id.clone());
                }
            }
        }
    }
    // 4. "default" 키워드 일치
    if t.eq_ignore_ascii_case("default") {
        return profiles.first().map(|p| p.id.clone());
    }
    None
}

pub(crate) fn profile_name(id: &str) -> String {
    let store = ConfigStore::new(kova_service::default_config_dir());
    let resolved = resolve_profile_id(&store, id).unwrap_or_else(|| id.to_string());
    store
        .get(&resolved)
        .map(|p| p.name)
        .unwrap_or_else(|| id.to_string())
}

/// 저장소 정리 버튼이 넘긴 값(프로파일 ID, 저장소 경로, 빈 값=첫 프로파일)을 실제 프로파일 ID로 바꾼다.
/// 잠겨 있거나 해당 프로파일이 없으면 서비스에 보내지 않고 이유를 돌려준다.
pub(crate) fn gc_target(locked: bool, store: &ConfigStore, target: &str) -> Result<String, String> {
    if locked {
        return Err(LOCKED_MSG.into());
    }
    resolve_profile_id(store, target).ok_or_else(|| {
        "정리할 백업 프로파일을 찾지 못했습니다. 먼저 홈에서 백업을 설정하세요".to_string()
    })
}

pub(crate) fn alert_rows() -> Vec<AlertRow> {
    let mut v = kova_core::alerts::AlertLog::new(&kova_service::default_config_dir()).list();
    v.reverse();
    v.into_iter()
        .map(|a| {
            let name = profile_name(&a.profile_id);
            AlertRow {
                when: chrono_fmt(a.at).into(),
                level: a.level.into(),
                message: shorten_alert(&format!("{name}: {}", a.message)).into(),
                full: format!("{name}: {}", a.message).into(),
                ack: a.acknowledged,
            }
        })
        .collect()
}

/// 기본 브라우저로 주소를 연다(셸 해석 없이 rundll32 사용).
pub(crate) fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = url;
    }
}

/// 윈도우 알림(토스트)을 띄운다. 제목·내용은 환경 변수로 넘겨 스크립트에 끼어들지 못하게 한다. 실패해도 조용히 넘어간다.
pub(crate) fn toast(title: &str, body: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const SCRIPT: &str = "$t=$env:KOVA_TOAST_T;$b=$env:KOVA_TOAST_B;\
[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;\
$x=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02);\
$n=$x.GetElementsByTagName('text');\
$n.Item(0).AppendChild($x.CreateTextNode($t))|Out-Null;\
$n.Item(1).AppendChild($x.CreateTextNode($b))|Out-Null;\
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($x))";
        let (t, b) = (
            title.to_string(),
            body.chars().take(200).collect::<String>(),
        );
        std::thread::spawn(move || {
            let _ = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
                .env("KOVA_TOAST_T", t)
                .env("KOVA_TOAST_B", b)
                .creation_flags(0x0800_0000)
                .status();
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (title, body);
    }
}

/// 관리자 권한 실행을 사용자가 UAC 에서 거절했을 때 도우미가 돌려주는 종료 코드(ERROR_CANCELLED).
#[cfg(windows)]
const ELEVATION_DECLINED: i32 = 1223;

/// `run_elevated_wait` 결과.
#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ElevatedExit {
    /// 실행해서 끝났다(종료 코드).
    Code(i32),
    /// 사용자가 관리자 권한 확인을 거절했다.
    Declined,
}

/// PowerShell 작은따옴표 문자열 안에 넣을 수 있게 `'` 를 두 번 쓴다.
#[cfg(windows)]
pub(crate) fn ps_single_quote_escape(s: &str) -> String {
    s.replace('\'', "''")
}

/// `PowerShell Start-Process -Verb RunAs` 로 보낼 명령줄(승인 거절은 종료 코드 1223 으로 구분한다).
#[cfg(windows)]
pub(crate) fn elevated_start_command(file: &str, args: &str) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'; try {{ $p = Start-Process -FilePath '{}' -ArgumentList '{}' -Verb RunAs -PassThru -Wait }} catch {{ exit {ELEVATION_DECLINED} }}; exit $p.ExitCode",
        ps_single_quote_escape(file),
        ps_single_quote_escape(args)
    )
}

/// 프로그램을 관리자 권한으로 실행하고 끝날 때까지 기다린다. 업데이트 설치·WinPE ISO 제작이 같은 경로를 쓴다.
/// 앱이 이미 관리자 권한이면 확인 창도 보조 PowerShell 도 없이 바로 실행하고, 아니면 UAC 확인을 한 번 띄운다.
/// `args` 는 명령줄 그대로의 문자열이다(경로는 큰따옴표로 감싼다).
#[cfg(windows)]
pub(crate) fn run_elevated_wait(file: &Path, args: &str) -> Result<ElevatedExit, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if is_elevated() {
        let st = std::process::Command::new(file)
            .raw_arg(args)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| e.to_string())?;
        return Ok(ElevatedExit::Code(st.code().unwrap_or(-1)));
    }
    let cmd = elevated_start_command(&file.to_string_lossy(), args);
    let st = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| e.to_string())?;
    match st.code() {
        Some(ELEVATION_DECLINED) => Ok(ElevatedExit::Declined),
        Some(c) => Ok(ElevatedExit::Code(c)),
        None => Err("관리자 권한 실행 결과를 알 수 없습니다".into()),
    }
}

/// 일반 권한 앱이 관리자 전용 동작을 눌러 서비스가 거절했는가(화면 타이머가 가져가 안내 띠를 강조한다).
static NEED_ADMIN: AtomicBool = AtomicBool::new(false);

/// 서비스 오류가 "관리자 권한 필요"이고 지금 앱이 일반 권한이면 표시해 둔다.
pub(crate) fn note_privilege_error(message: &str) {
    if kova_ipc::is_privilege_error(message) && !is_elevated() {
        NEED_ADMIN.store(true, Ordering::SeqCst);
    }
}

/// 표시가 있었으면 true 를 돌려주고 지운다.
pub(crate) fn take_need_admin() -> bool {
    NEED_ADMIN.swap(false, Ordering::SeqCst)
}

/// 지금 프로세스가 관리자 권한(상승된 토큰)으로 실행 중인가. Windows 가 아니면 true.
#[cfg(windows)]
pub(crate) fn is_elevated() -> bool {
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(process: isize, access: u32, token: *mut isize) -> i32;
        fn GetTokenInformation(
            token: isize,
            class: i32,
            info: *mut u32,
            len: u32,
            ret_len: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn CloseHandle(h: isize) -> i32;
    }
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION: i32 = 20;
    let mut tok: isize = 0;
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return false;
        }
        let mut elevated: u32 = 0;
        let mut ret: u32 = 0;
        let ok = GetTokenInformation(tok, TOKEN_ELEVATION, &mut elevated, 4, &mut ret);
        CloseHandle(tok);
        ok != 0 && elevated != 0
    }
}

#[cfg(not(windows))]
pub(crate) fn is_elevated() -> bool {
    true
}

/// 관리자 권한 재시작 때 "이미 잠금을 푼 상태"를 넘기는 일회용 표식 파일(현재 사용자 임시 폴더, 60초 안에 한 번만 유효).
const HANDOFF_FLAG: &str = "--unlock-handoff";
const HANDOFF_TTL_SECS: u64 = 60;

fn handoff_path() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("kova_unlock_{}.tok", std::process::id()))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 새로 뜬 관리자 앱: 표식 파일이 신선하면(60초 이내) 잠금을 푼 상태로 이어받고, 파일은 바로 지운다.
pub(crate) fn consume_unlock_handoff(args: &[String]) {
    let Some(i) = args.iter().position(|a| a == HANDOFF_FLAG) else {
        return;
    };
    let Some(path) = args.get(i + 1).map(std::path::PathBuf::from) else {
        return;
    };
    let text = std::fs::read_to_string(&path).ok();
    let _ = std::fs::remove_file(&path);
    let fresh = text
        .and_then(|t| t.trim().parse::<u64>().ok())
        .is_some_and(|t| now_secs().saturating_sub(t) <= HANDOFF_TTL_SECS);
    if fresh && is_elevated() {
        set_unlocked(true);
    }
}

/// UAC 승인 한 번으로 이 앱을 관리자 권한으로 다시 띄운다. 성공하면 true(호출한 쪽은 곧 종료해야 한다).
/// 잠금을 이미 풀었다면 새 앱이 이어받아 비밀번호를 다시 묻지 않는다. 승인을 취소하면 false.
#[cfg(windows)]
pub(crate) fn relaunch_elevated() -> bool {
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            verb: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let mut params = String::from("--elevated-relaunch");
    if std::env::args().any(|a| a == "--tray") {
        params.push_str(" --tray");
    }
    let mut token = None;
    if kova_core::applock::is_set(&kova_service::default_config_dir()) && !app_locked() {
        let p = handoff_path();
        if std::fs::write(&p, now_secs().to_string()).is_ok() {
            params.push_str(&format!(" {HANDOFF_FLAG} \"{}\"", p.display()));
            token = Some(p);
        }
    }
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let par = wide(&params);
    let r = unsafe {
        ShellExecuteW(
            0,
            verb.as_ptr(),
            file.as_ptr(),
            par.as_ptr(),
            std::ptr::null(),
            1,
        )
    };
    let ok = r > 32;
    if !ok {
        if let Some(p) = token {
            let _ = std::fs::remove_file(p);
        }
    }
    ok
}

#[cfg(not(windows))]
pub(crate) fn relaunch_elevated() -> bool {
    false
}

/// "이 PC에서 기억": 현재 마스터 비밀번호의 지문을 Windows 사용자 계정 키(DPAPI)로 암호화해 사용자 폴더에 둔다.
/// 비밀번호를 바꾸거나 해제하면 지문이 달라져 저절로 무효가 되고, 다른 Windows 계정에서는 풀 수 없다.
fn remember_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)?;
    Some(base.join("Kova2").join("remember_unlock.bin"))
}

#[repr(C)]
struct DataBlob {
    len: u32,
    data: *mut u8,
}

#[cfg(windows)]
fn dpapi(protect: bool, input: &[u8]) -> Option<Vec<u8>> {
    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            input: *const DataBlob,
            desc: *const u16,
            entropy: *const DataBlob,
            reserved: *const u8,
            prompt: *const u8,
            flags: u32,
            out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            input: *const DataBlob,
            desc: *mut u16,
            entropy: *const DataBlob,
            reserved: *const u8,
            prompt: *const u8,
            flags: u32,
            out: *mut DataBlob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(h: *mut u8) -> *mut u8;
    }
    let inb = DataBlob {
        len: input.len() as u32,
        data: input.as_ptr() as *mut u8,
    };
    let mut out = DataBlob {
        len: 0,
        data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &inb,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &inb,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                &mut out,
            )
        }
    };
    if ok == 0 || out.data.is_null() {
        return None;
    }
    let v = unsafe { std::slice::from_raw_parts(out.data, out.len as usize).to_vec() };
    unsafe {
        LocalFree(out.data);
    }
    Some(v)
}

#[cfg(not(windows))]
fn dpapi(_protect: bool, _input: &[u8]) -> Option<Vec<u8>> {
    None
}

/// "이 PC에서 기억"이 켜져 있고 현재 비밀번호와 맞는가.
pub(crate) fn remember_enabled() -> bool {
    let (Some(path), Some(fp)) = (
        remember_path(),
        kova_core::applock::fingerprint(&kova_service::default_config_dir()),
    ) else {
        return false;
    };
    std::fs::read(path)
        .ok()
        .and_then(|b| dpapi(false, &b))
        .is_some_and(|plain| plain == fp.as_bytes())
}

/// 시작할 때 "이 PC에서 기억"이 켜져 있으면 잠금을 푼 상태로 시작한다.
pub(crate) fn auto_unlock_if_remembered() {
    if remember_enabled() {
        set_unlocked(true);
    }
}

/// "이 PC에서 기억"을 켜거나 끈다. 켜려면 먼저 잠금을 푼 상태여야 한다.
pub(crate) fn set_remember(on: bool) -> Result<(), String> {
    let Some(path) = remember_path() else {
        return Err("사용자 폴더를 찾지 못했습니다".into());
    };
    if !on {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    if app_locked() {
        return Err(LOCKED_MSG.into());
    }
    let fp = kova_core::applock::fingerprint(&kova_service::default_config_dir())
        .ok_or("마스터 비밀번호가 설정돼 있지 않습니다")?;
    let enc = dpapi(true, fp.as_bytes()).ok_or("Windows 보호 저장에 실패했습니다")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("저장하지 못했습니다: {e}"))?;
    }
    std::fs::write(&path, enc).map_err(|e| format!("저장하지 못했습니다: {e}"))
}
