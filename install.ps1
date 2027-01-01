# Installs the latest Soffy release on Windows:
#
#   irm https://raw.githubusercontent.com/aliakbarazizi/soffy/main/install.ps1 | iex
#
# Downloads the installer and runs it without questions. Soffy is installed for
# the current user, so no administrator rights are needed.
#
# To download from somewhere other than the latest release, set
# $env:SOFFY_DOWNLOAD_BASE first.

# Everything is inside one block: a download that stopped halfway runs
# nothing, and the settings below do not leak into your PowerShell session.
& {
  $ErrorActionPreference = 'Stop'
  # Windows PowerShell draws a progress bar that makes downloads many times slower.
  $ProgressPreference = 'SilentlyContinue'
  [Net.ServicePointManager]::SecurityProtocol =
    [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

  if (-not [Environment]::Is64BitOperatingSystem) { throw 'Soffy needs 64-bit Windows.' }

  $base = 'https://github.com/aliakbarazizi/soffy/releases/latest/download'
  if ($env:SOFFY_DOWNLOAD_BASE) { $base = $env:SOFFY_DOWNLOAD_BASE.TrimEnd('/') }
  $file = 'Soffy-win-x64.exe'
  $installer = Join-Path ([IO.Path]::GetTempPath()) ("Soffy-Setup-{0}.exe" -f [guid]::NewGuid().ToString('N'))

  Write-Host "Downloading $file ..."
  Invoke-WebRequest -Uri "$base/$file" -OutFile $installer -UseBasicParsing
  try {
    Write-Host 'Installing ...'
    $setup = Start-Process -FilePath $installer -ArgumentList '/S' -Wait -PassThru
    if ($setup.ExitCode -ne 0) { throw "The installer ended with code $($setup.ExitCode)." }
  } finally {
    Remove-Item $installer -Force -ErrorAction SilentlyContinue
  }
  Write-Host 'Soffy is installed. Open it from the Start menu.'
}
