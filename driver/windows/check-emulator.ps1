# 이 윈도우 PC 에서 안드로이드 에뮬레이터를 설치 없이 돌릴 수 있는지 본다.
#
#   powershell -ExecutionPolicy Bypass -File check-emulator.ps1             # 기능 상태 + accel-check
#   powershell -ExecutionPolicy Bypass -File check-emulator.ps1 -BootTest   # 가속 없이 실제 부팅까지
#
# 같은 폴더에 아래 압축 파일이 있으면 알아서 %TEMP% 에 풀어 쓴다 (없으면 그 단계만 건너뛴다):
#   emulator-windows_x64-*.zip       에뮬레이터 (accel-check · 부팅)
#   platform-tools-*windows*.zip     adb (부팅 완료 확인)
#   x86-*.zip / x86_64-*.zip         시스템 이미지 (부팅)
# 이미 풀어 둔 폴더가 있으면 -EmulatorDir · -SystemImageDir 로 가리킨다.
# 풀린 파일은 %LOCALAPPDATA%\emu-check 에 남는다. 다 보면 지워도 된다.
#
# 관리자 권한이 없어도 돈다. 아무것도 설치하거나 켜지 않는다. 결과는 화면과 같은 폴더의
# check-emulator-<컴퓨터>-<시각>.txt 에 남는다.
#
# 판정 근거는 셋이다.
#   1. 윈도우 기능 상태 (Win32_OptionalFeature, 관리자 불필요)
#   2. 에뮬레이터 스스로의 판정 (emulator -accel-check). -EmulatorDir 을 주면 돈다
#   3. 가속 없이 실제로 부팅해 보는 시간 (-BootTest). 이미지 폴더가 있어야 한다
param(
    [string]$EmulatorDir = "",
    [string]$SystemImageDir = "",
    [switch]$BootTest,
    [int]$BootTimeoutSec = 900
)
$ErrorActionPreference = "Continue"
$ProgressPreference = "SilentlyContinue"
# 에뮬레이터는 AVD 를 만들 드라이브에 약 7.4 GB 가 비어 있어야 시작한다
# (2026-12-16 실측: 데이터 영역을 800 MB 로 줄여도 "need 7372.80 MB" 로 멈췄다).
$NeedFreeGB = 7.5
# %TEMP% 에 풀지 않는다. 2026-12-16 시험 PC 에서 %TEMP% 에 풀어 둔 에뮬레이터 파일 390개 중
# 365개가 어느새 사라졌다(실행 중이라 잠겨 있던 25개만 남았다). 누가 지웠는지는 못 밝혔다.
$work = Join-Path $env:LOCALAPPDATA "emu-check"
New-Item -ItemType Directory -Force $work | Out-Null

# 옆에 둔 압축 파일을 푼다. $marker(풀린 뒤 생길 파일)가 이미 있으면 건너뛴다.
# 에뮬레이터와 adb 는 같은 sdk 폴더에 풀린다 (sdk\emulator, sdk\platform-tools).
function Unpack([string]$pattern, [string]$name, [string]$marker) {
    $dest = Join-Path $work $name
    if ($marker -ne "" -and (Test-Path (Join-Path $dest $marker))) { return $dest }
    $zip = Get-ChildItem -Path $PSScriptRoot -Filter $pattern -File -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $zip) { if (Test-Path $dest) { return $dest } else { return $null } }
    Write-Host "  $($zip.Name) 을 푸는 중..."   # Write-Output 이면 반환값에 섞인다
    Expand-Archive -Path $zip.FullName -DestinationPath $dest -Force
    return $dest
}
$stamp = Get-Date -Format "yyyyMMdd-HHmm"
$report = Join-Path $PSScriptRoot "check-emulator-$env:COMPUTERNAME-$stamp.txt"
function Say([string]$s) { Write-Output $s; Add-Content -Path $report -Value $s -Encoding UTF8 }

Say "# 안드로이드 에뮬레이터 점검 · $env:COMPUTERNAME · $(Get-Date -Format 'yyyy-MM-dd HH:mm')"
Say ""

# ── 1. 기계와 윈도우 기능 ──
$os = Get-CimInstance Win32_OperatingSystem
$cs = Get-CimInstance Win32_ComputerSystem
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Say "OS            : $($os.Caption) $($os.Version)"
Say "CPU           : $($cpu.Name.Trim())"
Say "메모리        : $([math]::Round($cs.TotalPhysicalMemory/1GB)) GB"
Get-PSDrive -PSProvider FileSystem | Where-Object { $_.Free -ne $null } | ForEach-Object {
    Say ("빈 디스크 $($_.Name):   : {0} GB" -f [math]::Round($_.Free/1GB))
}
Say "관리자 세션   : $admin"
Say "BIOS 가상화   : $($cpu.VirtualizationFirmwareEnabled)   (하이퍼바이저가 이미 돌고 있으면 False 로 보일 수 있다)"
Say "하이퍼바이저  : $($cs.HypervisorPresent)"

$states = @{ 1 = "켜짐"; 2 = "꺼짐"; 3 = "없음" }
$features = @{}
Get-CimInstance Win32_OptionalFeature -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -in @("HypervisorPlatform", "Microsoft-Hyper-V", "VirtualMachinePlatform") } |
    ForEach-Object { $features[$_.Name] = [int]$_.InstallState }
foreach ($n in @("HypervisorPlatform", "Microsoft-Hyper-V", "VirtualMachinePlatform")) {
    $v = if ($features.ContainsKey($n)) { $states[$features[$n]] } else { "알 수 없음" }
    Say ("{0,-24}: {1}" -f $n, $v)
}
$whpx = $features["HypervisorPlatform"] -eq 1
Say ""

$avdDrive = (Split-Path -Qualifier $env:TEMP)
$avdFree = [math]::Round((Get-PSDrive ($avdDrive.TrimEnd(':'))).Free/1GB, 1)
Say "AVD 자리 빈 공간: $avdFree GB ($avdDrive, 에뮬레이터가 요구하는 것은 약 $NeedFreeGB GB)"
Say ""

if ($EmulatorDir -eq "") {
    $u = Unpack "emulator-windows_x64-*.zip" "sdk" "emulator\emulator.exe"
    if ($u -and (Test-Path "$u\emulator\emulator.exe")) { $EmulatorDir = "$u\emulator" }
}
if ($EmulatorDir -ne "" -and (Test-Path (Join-Path $EmulatorDir "emulator.exe"))) {
    $pt = Unpack "platform-tools*windows*.zip" "sdk" "platform-tools\adb.exe"   # 에뮬레이터 옆
}
if ($BootTest -and $SystemImageDir -eq "") {
    # Android 9(x86-28) 은 에뮬레이터 37 에서 부팅 직후 커널 패닉(goldfish_dma_mmap)이 난다 (2026-12-16 실측).
    # x86_64 최신 이미지를 먼저 고른다.
    $u = Unpack "x86_64-*.zip" "image" ""
    if (-not $u) { $u = Unpack "x86-*.zip" "image" "" }
    if ($u) {
        $img = Get-ChildItem $u -Recurse -Filter system.img -File | Select-Object -First 1
        if ($img) { $SystemImageDir = $img.DirectoryName }
    }
}

# 풀린 에뮬레이터가 온전한가. 실행 파일이 빠져 있으면 "can't find the emulator executable" 로 끝난다
if ($EmulatorDir -ne "" -and (Test-Path (Join-Path $EmulatorDir "emulator.exe"))) {
    $qemu = Get-ChildItem (Join-Path $EmulatorDir "qemu") -Recurse -Filter "qemu-system-*.exe" -File -ErrorAction SilentlyContinue
    Say "에뮬레이터 폴더 : $EmulatorDir (qemu 실행 파일 $($qemu.Count)개, 정상은 8개)"
    if ($qemu.Count -lt 8) { Say "  경고: qemu 실행 파일이 빠져 있다. 백신이나 정리 도구가 지웠을 수 있다." }
    Say ""
}

# ── 2. 에뮬레이터 스스로의 판정 ──
$accel = $null
if ($EmulatorDir -ne "") {
    $exe = Join-Path $EmulatorDir "emulator.exe"
    if (Test-Path $exe) {
        Say "## emulator -accel-check"
        $out = & $exe -accel-check 2>&1
        $accel = $LASTEXITCODE
        $out | ForEach-Object { Say "  $_" }
        Say "  종료 코드 $accel (0 이면 가속 가능)"
        Say ""
    } else {
        Say "emulator.exe 가 $EmulatorDir 에 없다 - accel-check 를 건너뛴다"
    }
}

# ── 3. 실제 부팅 ──
if ($BootTest) {
    if ($EmulatorDir -eq "" -or $SystemImageDir -eq "") {
        Say "-BootTest 에는 -EmulatorDir 와 -SystemImageDir(system.img 가 든 폴더)가 필요하다"
    } else {
        $root = Join-Path $work "run-$stamp"
        $avd = Join-Path $root "avd"
        New-Item -ItemType Directory -Force "$avd\t.avd" | Out-Null
        $abi = (Get-Content (Join-Path $SystemImageDir "source.properties") | Where-Object { $_ -like "SystemImage.Abi=*" }) -replace "SystemImage.Abi=", ""
        if (-not $abi) { $abi = "x86" }
        $arch = switch ($abi) { "arm64-v8a" { "arm64" } "armeabi-v7a" { "arm" } default { $abi } }
        "path=$avd\t.avd" | Set-Content "$avd\t.ini" -Encoding ASCII
        # 에뮬레이터는 시스템 이미지를 SDK 폴더 안의 정해진 자리에서만 찾는다.
        # 이미지가 다른 곳에 있으면 그 자리에 정션을 건다 (관리자 권한 불필요).
        $sdk = Split-Path $EmulatorDir
        $link = Join-Path $sdk "system-images\android-check\default\$abi"
        if (-not (Test-Path $link)) {
            New-Item -ItemType Directory -Force (Split-Path $link) | Out-Null
            New-Item -ItemType Junction -Path $link -Target $SystemImageDir | Out-Null
        }
        $env:ANDROID_SDK_ROOT = $sdk
        $env:ANDROID_HOME = $sdk
        @(
            "abi.type=$abi", "hw.cpu.arch=$arch", "image.sysdir.1=system-images\android-check\default\$abi\",
            "hw.ramSize=2048", "hw.lcd.width=720", "hw.lcd.height=1280", "hw.lcd.density=320",
            "disk.dataPartition.size=800M", "hw.gpu.enabled=yes", "hw.gpu.mode=swiftshader_indirect"
        ) | Set-Content "$avd\t.avd\config.ini" -Encoding ASCII
        $env:ANDROID_AVD_HOME = $avd
        # 에뮬레이터 37 부터 -accel off 를 거부한다. 이 변수를 줘야 소프트웨어(TCG)로 돈다
        # (2026-12-16 실측: "Software CPU emulation (-accel off) is not supported").
        $env:ANDROID_I_WANT_MY_TCG = "yes"
        $adb = Join-Path (Split-Path $EmulatorDir) "platform-tools\adb.exe"
        # accel-check 가 통과하면 가속(WHPX)으로, 아니면 소프트웨어로 부팅해 본다
        $accelArg = if ($accel -eq 0) { "on" } else { "off" }
        $mode = if ($accel -eq 0) { "가속(WHPX)으로" } else { "가속 없이" }
        Say "## $mode 부팅 ($abi, 최대 $BootTimeoutSec 초)"
        $log = Join-Path $root "emulator.log"
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $p = Start-Process (Join-Path $EmulatorDir "emulator.exe") -PassThru -WindowStyle Hidden `
            -ArgumentList "-avd t -accel $accelArg -no-window -no-audio -no-snapshot -no-boot-anim -gpu swiftshader_indirect -port 5584 -wipe-data -verbose" `
            -RedirectStandardOutput $log -RedirectStandardError "$log.err"
        $result = "시간 초과"
        while ($sw.Elapsed.TotalSeconds -lt $BootTimeoutSec) {
            Start-Sleep 5
            if ($p.HasExited) { $result = "에뮬레이터가 스스로 끝났다 (아래 log 참고)"; break }
            if (Test-Path $adb) {
                # adb 가 기기를 잡고 응답하지 않는 일이 있어 10 초 안에 답이 없으면 다음 차례로 넘긴다
                $j = Start-Job { & $using:adb -s emulator-5584 shell getprop sys.boot_completed 2>$null }
                $b = if (Wait-Job $j -Timeout 10) { (Receive-Job $j) -join "" } else { "" }
                Remove-Job $j -Force
                if ($b.Trim() -eq "1") { $result = "부팅 완료"; break }
            }
        }
        Say ("  {0} - {1:N0} 초" -f $result, $sw.Elapsed.TotalSeconds)
        # 느린 것과 멈춘 것을 가른다: 소프트웨어 에뮬레이션이 돌고 있다면 qemu 의 CPU 시간이
        # 경과 시간과 비슷하게 늘어난다. 거의 0 이면 부팅이 진행되지 않은 것이다.
        $q = Get-Process qemu-system* -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($q) {
            Say ("  qemu CPU 사용 {0:N0} 초 / 경과 {1:N0} 초" -f $q.CPU, $sw.Elapsed.TotalSeconds)
            # 2026-12-16 실측(Windows Server 2025 · Hyper-V 켜짐 · 에뮬레이터 37.4.3): QEMU 메인 루프까지
            # 올라온 뒤 20 분 동안 CPU 2 초. 소프트웨어 에뮬레이션이 실행되지 않고 멈춰 있었다.
            # WHPX 에서는 게스트 CPU 시간이 qemu 프로세스에 잡히지 않으므로 가속 없을 때만 본다
            if ($accelArg -eq "off" -and $result -eq "시간 초과" -and $q.CPU -lt $sw.Elapsed.TotalSeconds * 0.05) { $result = "멈춤 - 가속 없이는 진행하지 않는다" }
        }
        if (-not (Test-Path $adb)) { Say "  (platform-tools\adb.exe 가 에뮬레이터 폴더 옆에 없어 부팅 완료를 못 잰다)" }
        # 마지막 줄은 대개 설정 목록이라 쓸모가 없다. 오류 줄을 먼저 보이고, 로그 전체는 결과 파일 옆에 남긴다.
        $bad = Get-Content $log, "$log.err" -ErrorAction SilentlyContinue | Where-Object { $_ -match "ERROR|FATAL|WARNING|cannot|failed" }
        if ($bad) { $bad | Select-Object -Last 8 | ForEach-Object { Say "  log: $_" } }
        else { Get-Content $log, "$log.err" -Tail 3 -ErrorAction SilentlyContinue | ForEach-Object { Say "  log: $_" } }
        $keep = Join-Path $PSScriptRoot "emulator-$env:COMPUTERNAME-$stamp.log"
        Get-Content $log, "$log.err" -ErrorAction SilentlyContinue | Set-Content $keep -Encoding UTF8
        Say "  에뮬레이터 로그 전체: $keep"
        if (-not $p.HasExited) {
            if (Test-Path $adb) { $j = Start-Job { & $using:adb -s emulator-5584 emu kill 2>$null }; Wait-Job $j -Timeout 10 | Out-Null; Start-Sleep 3 }
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
            Get-Process qemu-system* -ErrorAction SilentlyContinue | Stop-Process -Force
        }
        Remove-Item $root -Recurse -Force -ErrorAction SilentlyContinue
        Say ""
        $bootResult = $result
    }
}

# ── 판정 ──
Say "## 판정"
if ($avdFree -lt $NeedFreeGB) {
    Say "디스크 부족 - $avdDrive 에 $NeedFreeGB GB 가 비어 있어야 에뮬레이터가 시작한다 (지금 $avdFree GB)."
}
if ($accel -eq 0) {
    Say "가속 가능 - 에뮬레이터를 파일만 복사해 돌릴 수 있다."
} elseif ($whpx) {
    Say "WHPX 는 켜져 있다. -EmulatorDir 로 accel-check 까지 돌려 확정할 것."
} else {
    Say "가속 불가 - 'Windows 하이퍼바이저 플랫폼'(HypervisorPlatform) 기능이 꺼져 있다."
    Say "  켜려면 관리자 권한과 재부팅이 필요하다 (이 스크립트는 켜지 않는다):"
    Say "    Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -All"
    Say "  못 켜면: 가속 없는 부팅(-BootTest 로 시간 확인) 또는 KVM 서버의 에뮬레이터를 화면만 받아 쓰기."
}
if ($bootResult) { Say "$mode 부팅: $bootResult (위 시간 참고)" }
Say ""
Say "풀어 둔 파일은 $work 에 있다. 다 봤으면 지워도 된다."
Say "결과 파일: $report"
