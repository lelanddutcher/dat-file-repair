# Installs a DATfix Windows release and checks that it works. The release workflow runs it on a
# clean GitHub machine; it also runs on any Windows PC that has no DATfix installed.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File windows-smoke.ps1 -Dist <dir> -Version <v>
#
# Needs Rust and a full ffmpeg on PATH: they make a test recording (`write_smoke_clip` in
# crates/canon-dat/tests/synthetic.rs; no real recording goes to GitHub) and check the repaired
# file. The installed app itself runs with only its bundled ffmpeg.
param([Parameter(Mandatory = $true)][string]$Dist, [Parameter(Mandatory = $true)][string]$Version)
$ErrorActionPreference = 'Stop'
function Step($t) { Write-Output ''; Write-Output "== $t" }
function Check($ok, $t) { if (-not $ok) { throw "FAILED: $t" }; Write-Output "ok: $t" }
$Dist = (Resolve-Path $Dist).Path
$repo = Split-Path -Parent $PSScriptRoot
$work = Join-Path ([IO.Path]::GetTempPath()) ("datfix-smoke-" + [Guid]::NewGuid().ToString('N'))
$in = Join-Path $work 'in'
New-Item -ItemType Directory $work, $in | Out-Null
$ffmpeg = (Get-Command ffmpeg).Source
$ffprobe = (Get-Command ffprobe).Source
# A dry run (0.0.0-dev+sha) names the files only; the app keeps the version in package.json.
$appVersion = (Get-Content (Join-Path $repo 'app\package.json') -Raw | ConvertFrom-Json).version

function CheckRepair($file) {
  $ErrorActionPreference = 'Continue'  # PowerShell 5.1 turns stderr lines into errors
  $errors = & $ffmpeg -v error -i $file -f null - 2>&1
  $ErrorActionPreference = 'Stop'
  Check (-not $errors) "ffmpeg decodes it without a message $errors"
  $frames = [int]"$(& $ffprobe -v error -count_frames -select_streams v:0 -show_entries stream=nb_read_frames -of csv=p=0 $file)".Trim(',')
  Check ($frames -eq 239) "$frames of 239 whole frames recovered"
  $v = [double]"$(& $ffprobe -v error -select_streams v:0 -show_entries stream=duration -of csv=p=0 $file)".Trim(',')
  $s = [double]"$(& $ffprobe -v error -select_streams a:0 -show_entries stream=duration -of csv=p=0 $file)".Trim(',')
  Check ([Math]::Abs($v - $s) -le 0.04) "sound ($s s) and picture ($v s) agree within one frame"
}

Step 'Make a recording cut off in its last frame, and a healthy clip'
& $ffmpeg -v error -y -f lavfi -i testsrc2=s=640x360:r=25:d=9.6 -c:v libx265 `
  -x265-params keyint=1:bframes=0:log-level=error -pix_fmt yuv420p -tag:v hvc1 (Join-Path $work 'source.mp4')
Check ($LASTEXITCODE -eq 0) 'made the test picture'
$env:DATFIX_SMOKE_DIR = $work
Push-Location $repo
$ErrorActionPreference = 'Continue'
cargo test --locked -p canon-dat --test synthetic write_smoke_clip 2>&1 | ForEach-Object { "$_" } | Select-Object -Last 4
$rc = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
Pop-Location
Check ($rc -eq 0) 'made the test recording'
Move-Item (Join-Path $work 'cut.DAT'), (Join-Path $work 'healthy.MP4') $in
$dat = Join-Path $in 'cut.DAT'
$datHash = (Get-FileHash $dat).Hash

Step 'Install the setup .exe silently'
$setup = Join-Path $Dist "DATfix_${Version}_windows_x64-setup.exe"
$p = Start-Process -Wait -PassThru $setup -ArgumentList '/S'
Check ($p.ExitCode -eq 0) 'setup exit code 0'
$dir = Join-Path $env:LOCALAPPDATA 'DATfix'
foreach ($f in 'datfix-app.exe', 'ffmpeg.exe', 'ffprobe.exe', 'WinSparkle.dll', 'uninstall.exe') { Check (Test-Path "$dir\$f") "installed $f" }
$app = Get-Item "$dir\datfix-app.exe"
Check ($app.VersionInfo.ProductVersion -like "$appVersion*") "app version $($app.VersionInfo.ProductVersion)"
& "$dir\ffmpeg.exe" -hide_banner -version | Select-Object -First 1
Check ($LASTEXITCODE -eq 0) 'the bundled ffmpeg runs'

Step 'Start the app'
$a = Start-Process -PassThru $app.FullName
Start-Sleep 15
$a.Refresh()
Check (-not $a.HasExited) 'the app is still running after 15 seconds'
Check ($a.MainWindowTitle -like '*DATfix*') "the window is open (title '$($a.MainWindowTitle)')"
Stop-Process -Id $a.Id -Force
Start-Sleep 2

Step 'Repair the recording in the app, with only the bundled ffmpeg'
$oldPath = $env:Path
$env:Path = 'C:\Windows\System32'
$env:DATFIX_DEV_AUTORUN = @{ job = @{ roots = @($dat); start = $true; pauseMs = 300 } } | ConvertTo-Json -Compress -Depth 4
$env:DATFIX_DEV_JOB_DIR = Join-Path $work 'job'
$log = Join-Path $work 'app.txt'
$a = Start-Process -PassThru $app.FullName -RedirectStandardOutput $log
for ($i = 0; $i -lt 90 -and -not (Select-String $log -Pattern '"final"' -Quiet); $i++) { Start-Sleep 1 }
Stop-Process -Id $a.Id -Force -ErrorAction SilentlyContinue
$env:Path = $oldPath
Remove-Item Env:DATFIX_DEV_AUTORUN, Env:DATFIX_DEV_JOB_DIR
Get-Content $log
Check (Select-String $log -SimpleMatch -Pattern '{"final":{"Recovered":1}}' -Quiet) 'the app reports the recording as recovered'
$fixed = @(Get-ChildItem $in -Filter '*_repaired*')
Check ($fixed.Count -eq 1) 'one repaired file'
CheckRepair $fixed[0].FullName
Check ((Get-FileHash $dat).Hash -eq $datHash) 'the .DAT was not changed'

Step 'Repair it with the command-line tool'
$cli = Join-Path $work 'cli'
Expand-Archive (Join-Path $Dist "datfix-cli-${Version}-x86_64-pc-windows-msvc.zip") $cli
$out = Join-Path $work 'cli.mp4'
$ErrorActionPreference = 'Continue'
& "$cli\datfix.exe" repair $dat --reference (Join-Path $in 'healthy.MP4') --output $out 2>&1 | ForEach-Object { "$_" }
$rc = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
Check ($rc -eq 0) 'datfix repair exit code 0'
CheckRepair $out

Step 'Uninstall'
Start-Process -Wait "$dir\uninstall.exe" -ArgumentList '/S'
for ($i = 0; $i -lt 30 -and (Test-Path $app.FullName); $i++) { Start-Sleep 1 }
Check (-not (Test-Path $app.FullName)) 'the app is gone'

Step 'Install and remove the .msi'
$msi = Join-Path $Dist "DATfix_${Version}_windows_x64_en-US.msi"
foreach ($mode in '/i', '/x') {
  $p = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @($mode, "`"$msi`"", '/qn', '/norestart')
  Check ($p.ExitCode -eq 0) "msiexec $mode exit code 0"
  # The .msi reuses the folder of an earlier setup .exe install when the registry still names it.
  $found = @("$env:ProgramFiles\DATfix", $dir | Where-Object { Test-Path "$_\datfix-app.exe" })
  Check (($found.Count -eq 1) -eq ($mode -eq '/i')) "app folder after ${mode}: '$found'"
}
Remove-Item -Recurse -Force $work
Write-Output ''; Write-Output 'windows smoke test passed'
