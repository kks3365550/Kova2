# 제3자 구성요소 고지 / Third-party notices

Kova2 본체는 [MIT 라이선스](LICENSE)입니다. 아래 구성요소는 각자의 라이선스를 따릅니다.

## Slint (화면 라이브러리)


**Made with Slint.** 이 프로그램의 화면은 [Slint](https://slint.dev/)로 만들었습니다. Slint는 **Slint Royalty-free Desktop, Mobile, and Web Applications License v2.0** 조건으로 사용합니다. 이 라이선스는 데스크톱 앱에서 무료로 쓸 수 있고, 앱을 배포하는 곳(이 저장소)에 Slint를 썼다는 표시를 요구합니다. 라이선스 전문은 <https://slint.dev/terms-and-conditions> 에 있습니다.

Slint 크레이트: `slint`, `slint-build`, `slint-macros`, `i-slint-*`

## 오픈소스 의존 라이브러리

Rust 크레이트 약 680개를 사용합니다. 대부분 MIT, Apache-2.0, BSD, Zlib, Unicode-3.0 라이선스입니다. 전체 목록은 `kova2/Cargo.lock`, 각 라이선스 전문은 각 크레이트의 소스에서 확인할 수 있습니다.

- `option-ext`는 MPL-2.0입니다. 소스는 <https://crates.io/crates/option-ext> 에 있고 Kova2는 이를 수정하지 않았습니다.
- `r-efi`는 MIT 또는 Apache-2.0 또는 LGPL-2.1+ 중 선택할 수 있으며 Kova2는 MIT/Apache-2.0 조건으로 씁니다.

## 상표

Windows, Google Drive, GitHub, Amazon S3 등은 각 소유자의 상표이며 Kova2는 이들과 제휴하거나 승인받지 않았습니다.
