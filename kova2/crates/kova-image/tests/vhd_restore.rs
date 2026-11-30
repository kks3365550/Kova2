//! 파괴적 볼륨 복원 흐름을 실제 가상 디스크(VHD)에서 시험한다.
//!
//! 디스크를 만들고 지우는 시험이라 기본 `cargo test` 에서는 건너뛴다(`#[ignore]`).
//! 관리자 권한 Windows 에서 `KOVA_VHD_TEST=1 cargo test -p kova-image --test vhd_restore -- --ignored` 로 돌린다
//! (GitHub Actions 의 windows 러너가 이 조건을 만족한다). 시스템 볼륨은 어떤 경우에도 건드리지 않는다.
#![cfg(windows)]

use kova_image::volume_restore::{
    confirmation_phrase, restore_image_to_volume, volume_info, VolumeError,
};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

const IMAGE: &[u8] = include_bytes!("fixtures/py_small.qblk");

fn enabled() -> bool {
    std::env::var("KOVA_VHD_TEST").as_deref() == Ok("1")
}

fn diskpart(script: &str, dir: &Path) -> String {
    let f = dir.join(format!("dp_{}.txt", std::process::id()));
    fs::write(&f, script).unwrap();
    let out = Command::new("diskpart").arg("/s").arg(&f).output().unwrap();
    let _ = fs::remove_file(&f);
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn free_letter() -> char {
    ('R'..='Z')
        .find(|c| !Path::new(&format!("{c}:\\")).exists())
        .expect("빈 드라이브 문자가 없음")
}

/// 만들어 붙인 VHD. 버려질 때 반드시 분리한다.
struct Vhd {
    file: PathBuf,
    dir: PathBuf,
    letter: char,
}

impl Vhd {
    fn create(dir: &Path, mb: u64) -> Vhd {
        let file = dir.join("kova_test.vhd");
        let letter = free_letter();
        let out = diskpart(
            &format!(
                "create vdisk file=\"{}\" maximum={mb} type=expandable\nselect vdisk file=\"{}\"\nattach vdisk\ncreate partition primary\nformat fs=ntfs quick label=KOVATEST\nassign letter={letter}\nexit\n",
                file.display(),
                file.display()
            ),
            dir,
        );
        let v = Vhd {
            file,
            dir: dir.to_path_buf(),
            letter,
        };
        // 마운트가 끝날 때까지 잠시 기다린다
        for _ in 0..50 {
            if Path::new(&format!("{letter}:\\")).exists() {
                return v;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        panic!("가상 디스크 {letter}: 가 나타나지 않음\n{out}");
    }

    fn root(&self) -> String {
        format!("{}:\\", self.letter)
    }
}

impl Drop for Vhd {
    fn drop(&mut self) {
        diskpart(
            &format!(
                "select vdisk file=\"{}\"\ndetach vdisk\nexit\n",
                self.file.display()
            ),
            &self.dir,
        );
    }
}

/// 이미지가 필요로 하는 바이트 수와, 파일로 복원한 기대 결과(클러스터 단위로 비교하기 위해).
fn expected(dir: &Path, image: &Path) -> (u64, usize, Vec<u8>) {
    let want = dir.join("want.img");
    let (h, _) =
        kova_image::restore::restore_image_to_file(image, &want, &AtomicBool::new(false), &|_| {})
            .unwrap();
    (
        h.total_clusters * h.cluster_size as u64,
        h.cluster_size as usize,
        fs::read(&want).unwrap(),
    )
}

#[test]
#[ignore = "가상 디스크를 만든다. KOVA_VHD_TEST=1 과 관리자 권한이 필요"]
fn destructive_restore_to_a_real_virtual_disk() {
    if !enabled() {
        eprintln!("KOVA_VHD_TEST!=1 이라 건너뜀");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("p.qblk");
    fs::write(&image, IMAGE).unwrap();
    let (need, cluster, want) = expected(tmp.path(), &image);
    let vhd_mb = (need >> 20) + 48;
    let vhd = Vhd::create(tmp.path(), vhd_mb);
    let info = volume_info(vhd.letter).expect("볼륨 정보");
    assert_eq!(info.label, "KOVATEST");
    let phrase = confirmation_phrase(&info);
    let cancel = AtomicBool::new(false);

    // 이 파일이 거부된 시도들에서는 남아 있어야 한다.
    let marker = format!("{}marker.txt", vhd.root());
    fs::write(&marker, b"keep me").unwrap();

    // 1) 확인 문구가 틀리면 거부하고 아무것도 쓰지 않는다.
    let e = restore_image_to_volume(&image, vhd.letter, "wrong phrase", &[], &cancel, &|_| {})
        .unwrap_err();
    assert!(matches!(e, VolumeError::Refused(_)), "{e}");
    assert_eq!(fs::read(&marker).unwrap(), b"keep me");

    // 2) 시스템 드라이브는 문구가 맞아도 거부한다.
    let sys = std::env::var("SystemDrive")
        .ok()
        .and_then(|s| s.chars().next())
        .unwrap_or('C');
    let e = restore_image_to_volume(&image, sys, "C: x 0", &[], &cancel, &|_| {}).unwrap_err();
    assert!(matches!(e, VolumeError::Refused(_)), "{e}");

    // 3) 보호 목록에 든 드라이브는 문구가 맞아도 거부한다.
    let e = restore_image_to_volume(&image, vhd.letter, &phrase, &[vhd.letter], &cancel, &|_| {})
        .unwrap_err();
    assert!(matches!(e, VolumeError::Refused(_)), "{e}");
    assert_eq!(fs::read(&marker).unwrap(), b"keep me");

    // 4) 이미지가 대상 볼륨 안에 있으면 거부한다.
    let inside = PathBuf::from(format!("{}p.qblk", vhd.root()));
    fs::write(&inside, IMAGE).unwrap();
    let e =
        restore_image_to_volume(&inside, vhd.letter, &phrase, &[], &cancel, &|_| {}).unwrap_err();
    assert!(matches!(e, VolumeError::Refused(_)), "{e}");
    assert_eq!(fs::read(&marker).unwrap(), b"keep me");
    fs::remove_file(&inside).unwrap();

    // 5) 올바른 조건이면 실제로 복원한다(검증 → 잠금 → 마운트 해제 → 기록).
    let (_, stats) = restore_image_to_volume(&image, vhd.letter, &phrase, &[], &cancel, &|_| {})
        .unwrap_or_else(|e| panic!("복원 실패: {e}"));
    assert!(stats.clusters > 0);

    // 장치를 직접 읽어, 이미지가 쓴 클러스터가 기대한 내용과 같은지 비교한다.
    let mut dev = fs::File::open(format!(r"\\.\{}:", vhd.letter)).expect("장치 열기");
    let mut buf = vec![0u8; cluster];
    let mut compared = 0u64;
    for exp in want.chunks(cluster) {
        if exp.len() < cluster {
            break;
        }
        dev.read_exact(&mut buf).expect("장치 읽기");
        if exp.iter().any(|&b| b != 0) {
            assert_eq!(buf.as_slice(), exp, "{compared}번째 비교 클러스터 불일치");
            compared += 1;
        }
    }
    assert!(compared > 0, "비교한 클러스터가 없음");
}
