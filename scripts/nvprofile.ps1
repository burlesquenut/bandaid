# NVIDIA's shader heap for bandaid (larp-dilih's fix for 0x887A0005 device-removed crashes on NVIDIA cards):
# `bandaid.exe nvprofile` puts a larger shader heap (2048 MiB on cards with 12 GB or more, 1024 MiB below) into
# the driver's profile for bandaid.exe. Writing the driver's settings needs administrator rights, so where the
# command says so (exit code 2) the player is asked once and Windows asks for the rights.
#
#   -Once   launch.ps1: only until it is settled on this PC (nvprofile-checked.txt in bandaid's folder): set,
#           nothing to do (not an NVIDIA driver), or the player was asked, whatever the answer.
#
# Exit codes of `bandaid.exe nvprofile`: 0 set, 1 failed, 2 needs administrator rights, 3 nothing to do here.
# LARP_NVPROFILE=0 skips all of it. The setting is the user's driver configuration: it stays until the profile
# "larp" is deleted (NVIDIA Profile Inspector or NVIDIA's own settings program).
param([Parameter(Mandatory)][string]$Exe, [switch]$Once)
$here = Split-Path -Parent $PSScriptRoot
$mark = Join-Path $here 'nvprofile-checked.txt'
if ($env:LARP_NVPROFILE -eq '0') { return }
if ($Once -and (Test-Path $mark)) { return }

function Invoke-Nvprofile([bool]$elevated) {
    try {
        if ($elevated) {
            $p = Start-Process -FilePath $Exe -ArgumentList 'nvprofile' -Verb RunAs -WindowStyle Hidden -Wait -PassThru
        } else {
            $p = Start-Process -FilePath $Exe -ArgumentList 'nvprofile' -NoNewWindow -Wait -PassThru
        }
        return $p.ExitCode
    } catch {
        return -1   # Windows' question about the rights was cancelled
    }
}

$code = Invoke-Nvprofile $false
$asked = $false
if ($code -eq 2) {
    $asked = $true
    Write-Host ''
    Write-Host 'bandaid works best on NVIDIA cards with a larger driver shader heap (it avoids "device removed" crashes).'
    $answer = Read-Host 'Setting it needs administrator rights once; Windows will ask. Set it now? (Y/n)'
    if ($answer -notmatch '^\s*[nN]') { $code = Invoke-Nvprofile $true }
}
switch ($code) {
    0 { Write-Host 'NVIDIA shader heap: set (from the next start of the game).' }
    3 { }
    2 { Write-Host 'NVIDIA shader heap: not set (no administrator rights). configure.cmd asks again.' }
    default { Write-Host "NVIDIA shader heap: not set (code $code). configure.cmd tries again." }
}
if ($asked -or $code -eq 0 -or $code -eq 3) { Set-Content -Path $mark -Encoding ascii -Value "$code" }
