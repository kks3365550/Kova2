//! Windows 기본 폴더·파일 선택 창(rfd).
use crate::util::BusyGate;
use crate::{MainWindow, PickBus};
use slint::ComponentHandle;

/// 선택한 경로들을 ';' 로 이어 한 칸에 넣는다(폴더 여러 개 선택용).
pub(crate) fn join_picked(paths: &[std::path::PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(";")
}

/// 확장자가 없는 저장 경로에 기본 확장자를 붙인다(이미 확장자가 있으면 그대로).
pub(crate) fn with_default_ext(path: &std::path::Path, ext: &str) -> std::path::PathBuf {
    if ext.is_empty() || path.extension().is_some() {
        path.to_path_buf()
    } else {
        path.with_extension(ext)
    }
}

/// Windows 기본 폴더/파일 선택 창(탐색기와 같은 창)을 바로 띄운다. PowerShell·C# 컴파일을 거치지 않아 즉시 뜬다.
/// 취소하면 빈 문자열을 돌려준다. 호출 스레드에서 창이 닫힐 때까지 기다리므로 화면 스레드가 아닌 곳에서 부른다.
pub(crate) fn pick_path(kind: &str) -> Result<String, String> {
    use rfd::FileDialog;
    let picked: Vec<std::path::PathBuf> = match kind {
        "folder" => FileDialog::new()
            .set_title("폴더 선택")
            .pick_folder()
            .into_iter()
            .collect(),
        "folders" => FileDialog::new()
            .set_title("폴더 선택 (여러 개 선택 가능)")
            .pick_folders()
            .unwrap_or_default(),
        "qblk-open" => FileDialog::new()
            .add_filter("Kova 이미지 (*.qblk;*.qblk.enc)", &["qblk", "enc"])
            .add_filter("모든 파일", &["*"])
            .pick_file()
            .into_iter()
            .collect(),
        "qblk-save" => FileDialog::new()
            .add_filter("Kova 이미지 (*.qblk)", &["qblk"])
            .save_file()
            .map(|p| with_default_ext(&p, "qblk"))
            .into_iter()
            .collect(),
        "img-save" => FileDialog::new()
            .add_filter("디스크 이미지", &["img", "raw", "vhd", "vhdx", "bin"])
            .save_file()
            .map(|p| with_default_ext(&p, "img"))
            .into_iter()
            .collect(),
        _ => FileDialog::new()
            .add_filter("디스크 이미지", &["img", "raw", "bin", "vhd"])
            .add_filter("모든 파일", &["*"])
            .pick_file()
            .into_iter()
            .collect(),
    };
    Ok(join_picked(&picked))
}

/// '찾아보기' 결과를 어디에 어떻게 넣을지. 대상 이름(target)은 main.slint 의 browse 호출 쪽에서 정한다.
#[derive(Debug, PartialEq)]
pub(crate) enum PickPlan {
    /// 취소(빈 결과)·대상 없음: 기존 값을 그대로 둔다.
    Keep,
    /// 선택 창을 못 열었다: pick-error 에 표시하고 기존 값은 그대로 둔다.
    Error(String),
    /// 백업 편집 원본 목록에 더한다(form-add).
    FormAdd(String),
    /// target 이 같은 PathField 입력 칸에 넣는다(PickBus).
    Field(String, String),
}

/// 선택 결과와 대상 이름으로 반영 방법을 정한다(순수 함수).
pub(crate) fn pick_plan(target: &str, res: Result<String, String>) -> PickPlan {
    match res {
        Err(e) => PickPlan::Error(format!("선택 창을 열지 못했습니다: {e}")),
        Ok(p) if p.trim().is_empty() => PickPlan::Keep,
        Ok(p) => match target {
            "form-add" => PickPlan::FormAdd(p),
            "" => PickPlan::Keep,
            t => PickPlan::Field(t.to_string(), p),
        },
    }
}

/// UI 스레드에서 선택 결과를 반영한다. 오류가 아니면 이전 오류 표시는 지운다.
pub(crate) fn apply_pick(w: &MainWindow, plan: PickPlan) {
    let err = match &plan {
        PickPlan::Error(e) => e.clone(),
        _ => String::new(),
    };
    w.set_pick_error(err.into());
    match plan {
        PickPlan::FormAdd(p) => w.invoke_form_add(p.into()),
        PickPlan::Field(t, p) => {
            let bus = w.global::<PickBus>();
            bus.set_target(t.into());
            bus.set_value(p.into());
            bus.set_seq(bus.get_seq().wrapping_add(1));
        }
        PickPlan::Keep | PickPlan::Error(_) => {}
    }
}

pub(crate) fn wire(w: &MainWindow) {
    // 선택 창은 별도 스레드에서 열어 앱 창이 멈추지 않게 하고, 결과는 UI 스레드에서 넣는다
    let weak = w.as_weak();
    let gate = BusyGate::default();
    w.on_browse(move |k, target| {
        if !gate.try_begin() {
            return; // 이미 선택 창이 떠 있다
        }
        let (weak, gate) = (weak.clone(), gate.clone());
        let (kind, target) = (k.to_string(), target.to_string());
        std::thread::spawn(move || {
            let plan = pick_plan(&target, pick_path(&kind));
            let _ = slint::invoke_from_event_loop(move || {
                gate.end();
                if let Some(w) = weak.upgrade() {
                    apply_pick(&w, plan);
                }
            });
        });
    });
}
