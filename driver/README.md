# Rust 드라이버 — Appium 없이 안드로이드를 조작한다

Appium(UiAutomator2) 자리를 대신하는 Rust 드라이버다. 호스트 쪽 CLI와 기기 쪽 에이전트가 모두 Rust이고,
Java 소스·JDK·`d8` 없이 `cargo` 하나로 빌드된다.

**목표는 Appium보다 2배 이상 빠른 것이다.** 아래 [실측](#실측)이 그 기준이다.

## 어떻게 도나

```
호스트: heimdall-driver ──adb forward──▶ 기기: @heimdall-agent (추상 유닉스 소켓)
                                            │
            app_process -cp boot.dex heimdall.Boot  libheimdall_agent.so
                                            │  System.load → Java_heimdall_Boot_run
                                            ▼
                                  Rust 에이전트 (jni-sys) ── UiAutomation
```

- **`dexgen`**: 576바이트짜리 dex 한 개를 Rust로 직접 쓴다. 클래스 `heimdall.Boot` 하나에
  `main(String[])`이 있고, 이 `main`은 에이전트 `.so`를 `System.load`한 뒤 네이티브 `run`을 부른다.
  `cli/build.rs`가 빌드할 때 이 dex를 만들어 바이너리에 넣는다. 그래서 Java 도구가 필요 없다.
  `dexdump`가 있으면 테스트(`dexdump_accepts_it`)가 런타임과 같은 구조 검사를 해 본다.
- **`agent`**: 안드로이드용 `cdylib`이다. `app_process`가 런타임을 모두 준비해 주므로(`uiautomator`·scrcpy와
  같은 길), 에이전트는 메인 Looper만 준비하고 `UiAutomation`에 **한 번** 붙은 채 요청을 받는다.
  주고받는 형식은 JSON 한 줄씩이다.
- **`cli`**(`heimdall-driver`): 에이전트를 올리고(`start`), 요청을 보내고(`call`), Appium과 견준다(`bench`).
- **`xtask`**: NDK를 찾아 에이전트를 빌드한다.

## 왜 빠른가

| | Appium (UiAutomator2) | Rust 에이전트 |
|---|---|---|
| 요청 경로 | 클라이언트 → Appium(Node) HTTP → adb forward → 기기의 UiAutomator2 서버 HTTP | 호스트 → adb forward → 기기 소켓에 JSON 한 줄 |
| 찾기 전에 | 매번 `waitForIdle`(화면이 500ms 조용해질 때까지) | 기다리지 않는다. 캐시된 트리를 곧바로 읽는다(0.5ms) |
| 탭 + 찾기 | 찾기와 누르기가 HTTP 두 번이고, 같은 글자에 UiSelector를 최대 네 번 보낸다 | `tapOn` 한 번 |
| 세션 | 서버 apk 확인·기동 | `app_process` 기동 |

빨리 읽는 대가는 정확성으로 막는다. 동작(탭·키·스와이프·입력)을 하기 직전에 **화면 지문**(보이는 노드의
글자·아이디·위치·체크/선택/포커스 상태의 해시)을 떠 둔다. 동작 뒤에는 지문이 바뀔 때까지 10ms 간격으로
보고(최대 1.5초), 그다음 30ms 조용해질 때까지 기다린다. 화면을 여는 탭은 새 화면이 늦게 뜨는 동안 이전
화면을 그대로 두는데, 이 장치가 없으면 다음 찾기가 떠나는 화면에서 같은 글자를 잡을 수 있다.
아무것도 바꾸지 않는 탭은 이 1.5초를 한 번 낸다.

글자를 고르는 규칙은 Studio 러너와 같다(Maestro 규칙). 글자나 설명이 똑같거나, 정규식으로 **통째로**
맞으면 된다. 입력은 `ACTION_SET_TEXT`로 넣으므로 한글이 그대로 들어간다.

## 쓰는 법

```bash
rustup target add aarch64-linux-android x86_64-linux-android
cargo xtask agent                      # 두 ABI 모두. NDK 는 ANDROID_NDK_HOME 또는 $ANDROID_HOME/ndk
cargo build --release -p heimdall-driver

# 기기는 항상 이름으로 고른다. 꽂혀 있는 폰에 잘못 깔리지 않게 하려는 것이다
target/release/heimdall-driver --serial emulator-5560 start
target/release/heimdall-driver --serial emulator-5560 call '{"op":"tapOn","text":"Network & internet"}'
target/release/heimdall-driver --serial emulator-5560 stop
```

| op | 인자 | 답 |
|---|---|---|
| `ping` | | 에이전트 판 |
| `dump` | | `UiNode[]`. 서버 `device.UiNode`와 같은 모양이다 |
| `find` | `text` 또는 `id`, `timeout`(ms, 기본 0) | 처음 맞는 노드, 없으면 `null` |
| `tapOn` | `text` 또는 `id`, `timeout`(기본 5000) | 누른 노드. 없으면 오류 |
| `tap` | `x`, `y` | |
| `swipe` | `from:[x,y]`, `to:[x,y]`, `ms` | |
| `setText` | `text`, `timeout` | 포커스된 입력칸을 바꾼다. 칸이 생길 때까지 기다린다 |
| `key` | `code`(안드로이드 키코드, 4 = 뒤로) | |
| `settle` | `quiet`, `max` | |
| `quit` | | 에이전트가 UiAutomation을 놓고 끝난다 |

답에는 `us`(에이전트 안에서 걸린 마이크로초)가 붙는다.

**UiAutomation은 기기 전체에 하나만 붙는다.** 에이전트가 떠 있으면 Appium·Maestro·`uiautomator dump`가
붙지 못하고, 반대도 마찬가지다. 다른 갈래를 쓰기 전에 `stop`한다. `bench`는 이 순서를 스스로 지킨다.

## 실측

`heimdall-driver --serial <id> --rounds N bench`는 같은 기기에서 같은 시나리오(설정 앱: 화면 둘을 들어갔다
나오기, 화면 트리 읽기, 검색칸에 한글 입력, 뒤로 두 번)를 Appium과 Rust로 각각 돌린다. Appium 쪽은 Studio의
`appium.ts`가 단계마다 보내는 호출을 **그대로** 보낸다. 판도 운영 이미지와 같다(Appium 2.19.0 +
UiAutomator2 4.2.3, 같은 capabilities). 라운드마다 설정 앱을 새로 띄우며, 이 초기화 시간은 재지 않는다.
애니메이션은 운영 기기처럼 꺼 둔다.

2026-12-15, Mac(Apple Silicon) 에뮬레이터 Android 16(API 36) arm64, 단계별 중앙값:

| 측정 | Appium | Rust | 배수 |
|---|---|---|---|
| 1차 — 5라운드, 조용함 80ms | 8,882ms | 3,157ms | **2.8×** |
| 2차 — 10라운드, 조용함 30ms | 12,368ms | 3,074ms | **4.0×** |
| 세션 시작(1차 / 2차) | 1,773 / 1,700ms | 358 / 198ms | **5.0× / 8.6×** |
| 화면 트리 읽기(2차) | 784ms | 4.9ms | 160× |

Appium 쪽 숫자는 두 측정 사이에 크게 흔들렸다. Rust 쪽은 거의 같았다. 뒤로가기 한 번만 놓고 보면 Rust가
더 느린데(≈300ms 대 130~300ms), 이는 Rust가 화면이 실제로 바뀔 때까지 기다리기 때문이다. Appium은
그 기다림을 다음 찾기에서 500ms씩 낸다. 그래서 단계 하나가 아니라 시나리오 합계로 비교한다.

## 아직 없는 것

- Studio 러너의 네 번째 갈래로 붙이는 일. 지금은 CLI와 벤치까지다.
- 홈서버의 x86_64 에뮬레이터에서의 실측. 빌드는 되지만, 운영 기기를 건드리지 않으려고 아직 돌리지 않았다.
- 스크롤해서 찾기(`scrollIntoView`), 길게 누르기, 앱 실행·초기화.
- adb 바이너리 대신 adb 통신 규약을 직접 쓰는 일. 지금은 `adb` 명령을 부른다.
- 웹(Playwright 자리). CDP를 직접 쓰는 `cdp` 크레이트로 따로 만든다.

## 윈도우에서 에뮬레이터를 쓸 수 있나 — `windows/check-emulator.ps1`

설치 없이(파일 복사만으로) 안드로이드 에뮬레이터가 도는 PC 인지 본다. 관리자 권한이 필요 없고 아무것도 켜지 않는다.
옆에 공식 압축 파일(emulator · platform-tools · x86 시스템 이미지)을 두면 `%LOCALAPPDATA%\emu-check` 에 풀어 쓴다.

```powershell
powershell -ExecutionPolicy Bypass -File check-emulator.ps1            # 윈도우 기능 · accel-check
powershell -ExecutionPolicy Bypass -File check-emulator.ps1 -BootTest  # 가속 없이 실제 부팅까지
```

2026-12-16 실측(Windows Server 2025 · Ryzen 7 4700U · Hyper-V 켜짐 · 에뮬레이터 37.4.3):

| 하이퍼바이저 플랫폼 | accel-check | 부팅 |
|---|---|---|
| 꺼짐 | 6 | 가속 없이 띄우면 QEMU 가 20 분 동안 진행하지 않는다 — **못 쓴다** |
| 켬(관리자 + 재부팅) | 0 | Android 16(x86_64) 첫 부팅 183 초 · 설정 열기·UI 덤프·스크린샷 동작 |

WHPX 를 켤 수 있는 PC 라면 파일 복사만으로 에뮬레이터를 쓸 수 있다. 그 밖에 알아낸 것:

- Android 9(x86-28) 이미지는 부팅을 마친 직후 `goldfish_dma_mmap` 커널 패닉이 난다(GPU 모드와 무관). 키트는 Android 16 을 쓴다.
- adb 포트는 5555~5586 안이어야 한다. 밖이면 `device` 로 잡혀도 `shell` 이 응답하지 않는다.
- WHPX 에서는 게스트 CPU 시간이 qemu 프로세스에 잡히지 않는다(진행 판정에 못 쓴다).
- 에뮬레이터 37 은 `ANDROID_I_WANT_MY_TCG=yes` 가 없으면 `-accel off` 를 거부한다.
- 데이터 파티션 크기와 상관없이 AVD 자리에 약 7.2 GB 가 비어 있어야 시작한다.
- 시스템 이미지는 SDK 폴더 안 `system-images\…` 자리에서만 찾는다(스크립트가 정션을 건다).
- `%TEMP%` 에 풀어 둔 실행 파일이 사라진 PC 가 있었다. 그래서 `%LOCALAPPDATA%` 에 푼다.
