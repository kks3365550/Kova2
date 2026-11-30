#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
slint::include_modules!();

mod disk_image;
mod ipc;
mod picker;
mod profiles;
mod restore;
mod settings;
mod tray;
mod updater;
mod util;

#[cfg(test)]
mod tests;

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

fn main() -> Result<(), slint::PlatformError> {
    kova_core::applog::install_panic_hook(kova_service::default_config_dir(), "Kova 앱");
    // 앱은 키를 읽지 않는다(키 폴더는 SYSTEM·관리자 전용): 암호화 저장소의 목록·찾아보기는 평문 매니페스트로,
    // 내용(블롭)이 필요한 복원·복구 훈련은 서비스에 맡긴다
    kova_core::repocrypto::install_service_only_provider();

    // 관리자 권한으로 다시 실행된 업데이트 설치 도우미: 설치하고 결과를 파일에 적은 뒤 끝낸다
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--install-update") {
        let (text, installed) =
            updater::do_install().unwrap_or_else(|e| (format!("설치하지 않음: {e}"), false));
        if let Some(f) = args.get(i + 1) {
            let _ = std::fs::write(f, updater::encode_install_result(installed, &text));
        }
        return Ok(());
    }

    // 앱이 둘 뜨면 클릭이 엉키고 서비스 연결도 겹치므로, 이미 떠 있으면 그 창을 앞으로 가져오고 끝낸다
    // 관리자 권한 재시작으로 뜬 앱: 먼저 떠 있던 일반 권한 앱이 끝날 때까지 잠시 기다리고, 잠금 해제 상태를 이어받는다
    let relaunched = args.iter().any(|a| a == "--elevated-relaunch");
    util::consume_unlock_handoff(&args);
    util::auto_unlock_if_remembered();
    #[cfg(windows)]
    if relaunched {
        let mut got = false;
        for _ in 0..50 {
            if tray::single_instance() {
                got = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        if !got {
            return Ok(());
        }
    } else if !tray::single_instance() {
        return Ok(());
    }
    #[cfg(not(windows))]
    let _ = relaunched;

    let w = MainWindow::new()?;
    w.set_app_version(env!("CARGO_PKG_VERSION").into());
    w.set_is_admin(util::is_elevated());
    let weak_admin = w.as_weak();
    w.on_restart_as_admin(move || {
        if util::relaunch_elevated() {
            let _ = slint::quit_event_loop();
        } else if let Some(w) = weak_admin.upgrade() {
            w.set_pick_error("관리자 권한 승인이 취소되어 그대로 사용합니다".into());
        }
    });
    // 관리자 전용 동작이 거절되면(서비스 오류) 위쪽 안내 띠를 "방금 누른 동작" 문구로 바꿔 눈에 띄게 한다
    let admin_timer = slint::Timer::default();
    {
        let weak = w.as_weak();
        admin_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(400),
            move || {
                if util::take_need_admin() {
                    if let Some(w) = weak.upgrade() {
                        w.set_admin_needed(true);
                    }
                }
            },
        );
    }
    w.on_cancel_job(ipc::cancel_job);

    let banner_gen: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    profiles::wire(&w, &banner_gen);
    restore::wire(&w, &banner_gen);
    disk_image::wire(&w);
    settings::wire(&w);
    updater::wire(&w);
    picker::wire(&w);

    ipc::spawn_ipc(w.as_weak(), banner_gen);
    let _tray_handle = tray::setup_tray(&w);

    // --tray: 로그인 자동 실행용. 창을 띄우지 않고 트레이로만 시작하며, 창을 닫아도 종료하지 않는다(트레이 "종료"로 끝낸다)
    if std::env::args().any(|a| a == "--tray") {
        slint::run_event_loop_until_quit()
    } else {
        let _ = w.show();
        w.run()
    }
}
