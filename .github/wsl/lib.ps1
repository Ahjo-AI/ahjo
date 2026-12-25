$ErrorActionPreference = 'Continue'
$PSNativeCommandUseErrorActionPreference = $false
$env:WSL_UTF8 = '1'
$D = 'Ubuntu-24.04'
$Out = 'C:\check'; New-Item -ItemType Directory -Force $Out | Out-Null
$Guest = '/mnt/' + $env:GITHUB_WORKSPACE.Substring(0,1).ToLower() + $env:GITHUB_WORKSPACE.Substring(2).Replace('\','/') + '/.github/wsl/guest.sh'
$Dist = '/mnt/c/dist'
function Guest($step, $dist = $Dist, $user = '', $arg = '') {
  "== $step $arg"
  $a = @('-d', $D); if ($user) { $a += @('-u', $user) }
  $a += @('--cd', '~', '--', 'bash', $Guest, $step, $dist, '/mnt/c/check'); if ($arg) { $a += $arg }
  & wsl.exe @a 2>&1 | ForEach-Object { "$_" }
}
function Start-Guest($program) {
  Start-Process wsl.exe -WindowStyle Hidden -ArgumentList @('-d', $D, '--cd', '~', '--', 'bash', $Guest, 'app', $Dist, '/mnt/c/check', $program)
}
function Shot($name) {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $b = [Windows.Forms.SystemInformation]::VirtualScreen
  $i = New-Object Drawing.Bitmap $b.Width, $b.Height
  $g = [Drawing.Graphics]::FromImage($i)
  try { $g.CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size); $i.Save("$Out\$name.png") } catch { "FAIL shot-$name`: $_" }
  "shot $name $($b.Width)x$($b.Height)"
  Get-Process | Where-Object MainWindowTitle | ForEach-Object { "  window: $($_.Name): $($_.MainWindowTitle)" }
}
function Setup-Linux {
  wsl.exe --version
  $t = Get-Date
  wsl.exe --install -d $D --no-launch
  "installed Ubuntu in $([int]((Get-Date) - $t).TotalSeconds) s"
  Guest root -user root
  wsl.exe --terminate $D
  Guest before
  Guest swarm-no-bd
  Guest bd
  Guest swarm
  Guest state
}
