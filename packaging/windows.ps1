# Makes the file for Windows: the program, which is its own installer.
#   powershell -ExecutionPolicy Bypass -File packaging\windows.ps1
# Needs Rust (stable-x86_64-pc-windows-msvc), the Visual Studio build tools, and
# WinFsp with its "Developer" part (INSTALLLEVEL=1000) for the library it's
# linked with. Whoever uses the program needs none of these.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
# No paths of this computer in the program.
$at = $env:USERPROFILE
$env:RUSTFLAGS = "--remap-path-prefix=$at=/build --remap-path-prefix=$($at -replace '\\','/')=/build"
# The same for the libraries in C, which name their files in what they check.
$env:CFLAGS_x86_64_pc_windows_msvc = "/d1trimfile:$at\"
cargo +stable-x86_64-pc-windows-msvc build --release --bin teleshelf --target x86_64-pc-windows-msvc
if ($LASTEXITCODE) { throw 'It could not be built.' }
$v = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
$from = Join-Path $target 'x86_64-pc-windows-msvc\release\teleshelf.exe'
# "setup" in its name makes it offer to install itself.
$to = Join-Path $target "teleshelf-$v-setup-windows-x86_64.exe"
Copy-Item $from $to -Force
# Nothing about this computer or its owner goes along.
$text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($to))
foreach ($w in @($at, ($at -replace '\\', '/'), (git config user.email)) | Where-Object { $_ }) {
    $wide = -join ($w.ToCharArray() | ForEach-Object { "$_`0" })
    if ($text.IndexOf($w, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or $text.IndexOf($wide, [StringComparison]::OrdinalIgnoreCase) -ge 0) { Remove-Item $to; throw 'There is something personal in the program. It stays here.' }
}
Write-Output $to
