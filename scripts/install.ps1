# Installs the standalone native Romulus CLI (`rom.exe`) from a GitHub Release archive on Windows.
# Needs only PowerShell 5.1+; zero Node.js, npm, or compiler.
#
#   irm https://raw.githubusercontent.com/lucasram20/Romulus/main/scripts/install.ps1 | iex
#
# Environment:
#   T3CODE_CHANNEL           release train to follow: stable, nightly, or preview
#                            (default: stable; also honors ROM_CHANNEL)
#   T3CODE_VERSION           exact version to install (overrides channel; also honors ROM_VERSION)
#   ROM_HOME                 Romulus data directory (default: ~\.rom; also honors T3CODE_HOME)
#   T3CODE_INSTALL_BIN_DIR   where rom.cmd is linked (default: ~\.local\bin; also honors ROM_INSTALL_BIN_DIR)
#   T3CODE_RELEASE_BASE_URL  mirror for releases/download (default: GitHub; also honors ROM_RELEASE_BASE_URL)
#
# The archive is unpacked into $ROM_HOME\runtime\versions\<version>, the
# same layout `rom service install` uses, so the service reuses this download.
$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$repo = "lucasram20/Romulus"
$baseUrl = if ($env:ROM_RELEASE_BASE_URL) {
  $env:ROM_RELEASE_BASE_URL.TrimEnd("/")
} elseif ($env:T3CODE_RELEASE_BASE_URL) {
  $env:T3CODE_RELEASE_BASE_URL.TrimEnd("/")
} else {
  "https://github.com/$repo/releases/download"
}
$t3Home = if ($env:ROM_HOME) { $env:ROM_HOME } elseif ($env:T3CODE_HOME) { $env:T3CODE_HOME } else { Join-Path $HOME ".rom" }
$binDir = if ($env:ROM_INSTALL_BIN_DIR) {
  $env:ROM_INSTALL_BIN_DIR
} elseif ($env:T3CODE_INSTALL_BIN_DIR) {
  $env:T3CODE_INSTALL_BIN_DIR
} else {
  Join-Path $HOME ".local\bin"
}
# Absolute, so PATH never gets a folder that changes with the working directory.
$binDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($binDir)

function Fail([string] $message) {
  Write-Error "rom install: $message"
  exit 1
}

function Resolve-RomBinary([string] $rootDir) {
  $candidates = @(
    (Join-Path $rootDir "rom.exe"),
    (Join-Path $rootDir "bin\rom.exe"),
    (Join-Path $rootDir "t3.exe"),
    (Join-Path $rootDir "bin\t3.exe")
  )
  foreach ($candidate in $candidates) {
    if (Test-Path -LiteralPath $candidate -PathType Leaf) {
      return $candidate
    }
  }
  return $null
}

$terminal = -not [Console]::IsErrorRedirected -and $env:TERM -ne "dumb"
$interactive = $terminal -and $Host.UI.SupportsVirtualTerminal
if ($interactive) {
  # Legacy code pages may support ANSI escapes but not the logo or bar glyphs.
  $glyphs = -join [char[]](0x2588, 0x2580, 0x2584, 0x25A0, 0x00B7)
  $encoding = [Console]::Error.Encoding
  $interactive = $encoding.GetString($encoding.GetBytes($glyphs)) -eq $glyphs
}
$esc = [char]27
$reset = $bold = $muted = $accent = $green = ""
if ($interactive -and -not $env:NO_COLOR) {
  $reset = "$esc[0m"; $bold = "$esc[1m"; $muted = "$esc[2m"
  $accent = "$esc[94m"; $green = "$esc[32m"
}
function Step([string] $message) {
  if ($interactive) { [Console]::Error.Write("`r$esc[2K  $muted$message$reset") }
  else { [Console]::Error.WriteLine("  $message") }
}
function Draw-Download([long] $bytes, [long] $total) {
  if (-not $interactive) { return }
  $columns = [Console]::WindowWidth
  if ($columns -le 0) { $columns = 80 }
  if ($total -gt 0 -and $columns -ge 9) {
    $percent = [Math]::Min(100, [Math]::Floor($bytes * 100.0 / $total))
    $width = [Math]::Min(32, $columns - 8)
    $filled = [int][Math]::Floor($percent * $width / 100)
    $bar = ([string][char]0x25A0) * $filled
    $rest = ([string][char]0x00B7) * ($width - $filled)
    $sizes = ("  {0:F1} / {1:F1} MB" -f ($bytes / 1MB), ($total / 1MB))
    if ($width + 7 + $sizes.Length -ge $columns) { $sizes = "" }
    [Console]::Error.Write(("`r$esc[2K  $accent$bar$reset$muted$rest$reset {0,3}%" -f $percent) + "$muted$sizes$reset")
  } else {
    $line = if ($columns -ge 32) { "  Downloading  {0:F1} MB" -f ($bytes / 1MB) } else { "  {0:F1} MB" -f ($bytes / 1MB) }
    [Console]::Error.Write("`r$esc[2K" + $line.Substring(0, [Math]::Min($line.Length, $columns - 1)))
  }
}
# Waits 1, 2, then 4 s before retrying a 408, 429, 5xx, or network error (status 0).
# Retry-After is ignored so a throttled GitHub cannot stall the install for minutes.
function Wait-Retry([int] $status, [int] $attempt) {
  if ($attempt -ge 4 -or ($status -ge 400 -and $status -lt 500 -and $status -ne 408 -and $status -ne 429)) { return $false }
  Start-Sleep -Seconds ([Math]::Pow(2, $attempt - 1))
  return $true
}
function Invoke-Retrying([scriptblock] $request) {
  for ($attempt = 1; ; $attempt++) {
    try { return & $request }
    catch { if (-not (Wait-Retry ([int]$_.Exception.Response.StatusCode) $attempt)) { throw } }
  }
}
function Fetch([string] $uri, [string] $destination, [switch] $progress) {
  if (-not $progress -or -not $interactive) {
    $ProgressPreference = if ($progress -and $terminal) { "Continue" } else { "SilentlyContinue" }
    Invoke-Retrying { Invoke-WebRequest -Uri $uri -OutFile $destination -UseBasicParsing }
    return
  }
  Add-Type -AssemblyName System.Net.Http
  $client = New-Object System.Net.Http.HttpClient
  $response = $source = $file = $null
  try {
    for ($attempt = 1; ; $attempt++) {
      try { $response = $client.GetAsync($uri, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult() }
      catch { if (Wait-Retry 0 $attempt) { continue } throw }
      if ($response.IsSuccessStatusCode -or -not (Wait-Retry ([int]$response.StatusCode) $attempt)) { break }
      $response.Dispose()
    }
    $response.EnsureSuccessStatusCode() | Out-Null
    $source = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
    $file = [IO.File]::Create($destination)
    $buffer = New-Object byte[] 65536
    $bytes = 0L
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Draw-Download 0 $response.Content.Headers.ContentLength
    while (($count = $source.Read($buffer, 0, $buffer.Length)) -gt 0) {
      $file.Write($buffer, 0, $count)
      $bytes += $count
      if ($clock.ElapsedMilliseconds -ge 100) {
        Draw-Download $bytes $response.Content.Headers.ContentLength
        $clock.Restart()
      }
    }
    Draw-Download $bytes $bytes
    [Console]::Error.WriteLine()
  } finally {
    if ($file) { $file.Dispose() }
    if ($source) { $source.Dispose() }
    if ($response) { $response.Dispose() }
    $client.Dispose()
  }
}
if ($interactive) {
  # Block characters are constructed so this file also loads correctly in PowerShell 5.1.
  $mark = @(
    "  _#####_   ",
    " #########  ",
    " ##  ##  ## ",
    "  ####  ##  ",
    "  ^#####^   "
  )
  [Console]::Error.WriteLine()
  for ($i = 0; $i -lt $mark.Length; $i++) {
    $row = $mark[$i].Replace('#', [char]0x2588).Replace('^', [char]0x2580).Replace('_', [char]0x2584)
    $label = if ($i -eq 1) { "     ${bold}Romulus$reset" } elseif ($i -eq 2) { "     ${muted}CLI installer$reset" } else { "" }
    [Console]::Error.WriteLine("  $bold$row$reset$label")
  }
  [Console]::Error.WriteLine()
}
Step "Finding your release..."

# PROCESSOR_ARCHITEW6432 bypasses WOW64 emulation; 5.1 hosts can lack RuntimeInformation's required .NET version.
$rawArch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
$arch = switch ($rawArch) {
  "AMD64" { "x64" }
  "ARM64" { "arm64" }
  default { Fail "unsupported architecture $rawArch" }
}

$channel = if ($env:ROM_CHANNEL) { $env:ROM_CHANNEL } elseif ($env:T3CODE_CHANNEL) { $env:T3CODE_CHANNEL } else { "stable" }
$explicitVersion = if ($env:ROM_VERSION) { $env:ROM_VERSION } else { $env:T3CODE_VERSION }
$version = $explicitVersion
if (-not $version) {
  $tagPattern = switch ($channel) {
    "stable" { '^v\d+\.\d+\.\d+$' }
    "nightly" { '^v\d+\.\d+\.\d+-nightly\.\d+(?:\.\d+)*$' }
    "preview" { '^v\d+\.\d+\.\d+-preview\.\d+(?:\.\d+)*$' }
    default { Fail "T3CODE_CHANNEL must be stable, nightly, or preview" }
  }
  if ($channel -eq "stable") {
    # release.yml marks only plain stable releases latest. This is a github.com
    # page, so it is not cut off by a page of newer nightlies or the API quota.
    $release = Invoke-Retrying { Invoke-RestMethod -Uri "https://github.com/$repo/releases/latest" -Headers @{ "User-Agent" = "rom-install"; "Accept" = "application/json" } }
    $tag = ($release | Where-Object { $_.tag_name -match $tagPattern }).tag_name
  } else {
    $tag = $null
    for ($page = 1; -not $tag -and $page -le 10; $page++) {
      $releases = Invoke-Retrying { Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases?per_page=100&page=$page" -Headers @{ "User-Agent" = "rom-install" } }
      $tag = ($releases | Where-Object { -not $_.draft -and $_.tag_name -match $tagPattern } | Select-Object -First 1).tag_name
      if (-not $releases) { break }
    }
  }
  if (-not $tag) { Fail "could not find a $channel release; set T3CODE_VERSION" }
  $version = $tag.Substring(1)
}
if ($version -match '-preview\.') {
  Write-Warning "Romulus $version is a preview build. Preview builds are cut by maintainers from unreleased branches to exercise the release pipeline. They can be broken, receive no fixes, and are never offered as updates. Set T3CODE_CHANNEL=stable (the default) for a supported build."
  if ($channel -ne "preview" -and -not $explicitVersion) {
    Fail "refusing a preview build that was not explicitly requested"
  }
}

$candidateArchives = @(
  "rom-$version-win32-$arch.zip",
  "rom-$version-windows-$arch.zip",
  "t3-$version-win32-$arch.zip"
)
$versionsDir = Join-Path $t3Home "runtime\versions"
$targetDir = Join-Path $versionsDir $version
$marker = Join-Path $targetDir ".install-complete"
$shim = Join-Path $binDir "rom.cmd"

# Detect an existing Romulus CLI installation managed by this home so upgrades are reported cleanly.
$previousVersion = $null
if (Test-Path -LiteralPath $shim) {
  try {
    $existingShim = [System.IO.File]::ReadAllText($shim, [System.Text.Encoding]::UTF8)
    if ($existingShim -match '^@echo off\r?\n"([^"]+)" %\*\s*$') {
      $detectedTarget = [System.IO.Path]::GetFullPath($Matches[1])
      $ownedPrefixProbe = [System.IO.Path]::GetFullPath($versionsDir).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
      if ($detectedTarget.StartsWith($ownedPrefixProbe, [System.StringComparison]::OrdinalIgnoreCase)) {
        $relTarget = $detectedTarget.Substring($ownedPrefixProbe.Length)
        if ($relTarget -match '^([^\\/]+)\\(?:bin\\)?(?:rom|t3)\.exe$') {
          $previousVersion = $Matches[1]
        }
      }
    }
  } catch {
    $previousVersion = $null
  }
}

$cachedBin = if (Test-Path $marker) { Resolve-RomBinary $targetDir } else { $null }
if ((Test-Path $marker) -and ((Get-Content $marker -Raw).Trim() -eq $version) -and $cachedBin) {
  if ($previousVersion -and $previousVersion -ne $version) {
    Step "Version $version is already downloaded; updating from $previousVersion."
  } else {
    Step "Version $version is already downloaded."
  }
} else {
  New-Item -ItemType Directory -Force -Path $versionsDir | Out-Null
  $staging = Join-Path $versionsDir (".staging-" + [System.IO.Path]::GetRandomFileName())
  New-Item -ItemType Directory -Path $staging | Out-Null
  try {
    if ($interactive) { [Console]::Error.Write("`r$esc[2K") }
    if ($previousVersion -and $previousVersion -ne $version) {
      [Console]::Error.WriteLine("  ${muted}Updating$reset Romulus $previousVersion to $bold$version$reset`n")
    } else {
      [Console]::Error.WriteLine("  ${muted}Installing$reset Romulus $bold$version$reset`n")
    }
    Step "Downloading..."
    $sumsPath = Join-Path $staging "SHA256SUMS"
    try {
      Fetch "$baseUrl/v$version/SHA256SUMS" $sumsPath
    } catch {
      $status = $null
      if ($_.Exception.Response) { $status = $_.Exception.Response.StatusCode.value__ }
      if ($status -eq 404) {
        Fail "Romulus $version has no release archive for win32-$arch; see https://github.com/$repo/releases"
      }
      throw
    }

    $sumsLines = Get-Content $sumsPath
    $archive = $null
    $expectedLine = $null
    foreach ($candidate in $candidateArchives) {
      $match = $sumsLines | Where-Object { $_ -match "\s\*?$([regex]::Escape($candidate))$" } | Select-Object -First 1
      if ($match) {
        $archive = $candidate
        $expectedLine = $match
        break
      }
    }
    if (-not $archive -or -not $expectedLine) {
      Fail "Romulus $version has no release archive for win32-$arch listed in SHA256SUMS"
    }

    $archivePath = Join-Path $staging $archive
    Fetch "$baseUrl/v$version/$archive" $archivePath -progress

    Step "Verifying the download..."
    $expected = ($expectedLine -split "\s+")[0].ToLowerInvariant()
    $actual = (Get-FileHash -Algorithm SHA256 $archivePath).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { Fail "checksum mismatch for $archive" }

    Step "Extracting Romulus..."
    $extractDir = Join-Path $staging "extract"
    New-Item -ItemType Directory -Force -Path $extractDir | Out-Null
    # The archive module reads the global preference, not the caller's local scope.
    $savedProgress = $global:ProgressPreference
    try {
      $global:ProgressPreference = "SilentlyContinue"
      Expand-Archive -Path $archivePath -DestinationPath $extractDir -Force
    } finally { $global:ProgressPreference = $savedProgress }

    # Support both flat native archives (`rom.exe` at root) and wrapped top-level folders.
    $topEntries = @(Get-ChildItem -LiteralPath $extractDir -Force)
    $sourceDir = $extractDir
    if ($topEntries.Count -eq 1 -and $topEntries[0].PSIsContainer) {
      $sourceDir = $topEntries[0].FullName
    }
    Get-ChildItem -LiteralPath $sourceDir -Force | Move-Item -Destination $staging
    Remove-Item $extractDir, $archivePath, $sumsPath -Recurse -Force

    $stagedBin = Resolve-RomBinary $staging
    if (-not $stagedBin) { Fail "downloaded archive did not contain a rom.exe executable" }
    & $stagedBin --version | Out-Null
    if ($LASTEXITCODE -ne 0) { Fail "the downloaded executable does not run" }
    Set-Content -Path (Join-Path $staging ".install-complete") -Value $version -NoNewline

    if (Test-Path $targetDir) { Remove-Item $targetDir -Recurse -Force }
    Move-Item $staging $targetDir
  } catch {
    if (Test-Path $staging) { Remove-Item $staging -Recurse -Force }
    throw
  }
}

$targetBin = Resolve-RomBinary $targetDir
if (-not $targetBin) { Fail "could not locate the installed rom.exe executable in $targetDir" }

Step "Setting up the rom command..."
New-Item -ItemType Directory -Force -Path $binDir | Out-Null
# Replace only a shim that runs a version in this home; never the desktop app's or another rom.
if (Test-Path -LiteralPath $shim) {
  $existingTarget = ""
  # The shim is UTF-8 without a BOM; Windows PowerShell 5.1 reads files as ANSI by default.
  # Only a shim exactly as written here counts; a user's wrapper that also runs rom.exe does not.
  $existing = [System.IO.File]::ReadAllText($shim, [System.Text.Encoding]::UTF8)
  if ($existing -match '^@echo off\r?\n"([^"]+)" %\*\s*$') { $existingTarget = $Matches[1] }
  # Full paths, so a target like versions\..\other cannot pass as ours.
  $ownedPrefix = [System.IO.Path]::GetFullPath($versionsDir).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
  if ($existingTarget) { $existingTarget = [System.IO.Path]::GetFullPath($existingTarget) }
  # Exactly <version>\{bin\}(rom|t3).exe, never another program inside a version.
  $owned = $existingTarget.StartsWith($ownedPrefix, [System.StringComparison]::OrdinalIgnoreCase) -and
    ($existingTarget.Substring($ownedPrefix.Length) -match '^[^\\/]+\\(?:bin\\)?(?:rom|t3)\.exe$')
  if (-not $owned) {
    Fail "another rom is already at $shim. Remove it and run this again, or run $targetBin directly."
  }
}
# UTF-8 without a BOM: cmd.exe reads the shim as-is, and ASCII would corrupt
# non-ASCII characters in the user's home path.
[System.IO.File]::WriteAllText($shim, "@echo off`r`n`"$targetBin`" %*", (New-Object System.Text.UTF8Encoding $false))
# Pruning keeps what this shim points at; a background service cannot see $binDir otherwise.
$launchers = Join-Path $t3Home "runtime\launchers"
$shimPath = (Resolve-Path -LiteralPath $shim).Path
if (-not ((Test-Path $launchers) -and ((Get-Content $launchers) -contains $shimPath))) {
  [System.IO.File]::AppendAllText($launchers, "$shimPath`r`n", (New-Object System.Text.UTF8Encoding $false))
}
if ($interactive) { [Console]::Error.Write("`r$esc[2K") }
if ($previousVersion -and $previousVersion -ne $version) {
  [Console]::Error.WriteLine("  ${green}Updated Romulus $previousVersion to $version$reset`n")
} else {
  [Console]::Error.WriteLine("  ${green}Installed Romulus $version$reset`n")
}
if ($binDir.Contains(";")) {
  # PATH would split the folder at the `;`, so name the command in full instead.
  Write-Host "  Run ${bold}& '$($shim.Replace("'", "''"))'$reset to get started.`n"
} else {
  # Either side may end in a separator. Trim only here: a drive root keeps its `\` for Join-Path.
  $added = ($env:PATH -split ";" | ForEach-Object { $_.TrimEnd('\', '/') }) -notcontains $binDir.TrimEnd('\', '/')
  # `irm | iex` runs in the user's own session, so rom works in this window right away.
  # Last, so it never shadows another rom.
  if ($added) { $env:Path = "$env:Path;$binDir" }
  # A rom earlier on PATH runs instead, so name this one in full.
  $first = Get-Command rom -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($first -and [System.IO.Path]::GetFullPath($first.Source) -ne [System.IO.Path]::GetFullPath($shimPath)) {
    Write-Host "  Another rom at $($first.Source) runs first, so run ${bold}& '$($shim.Replace("'", "''"))'$reset to use this one.`n"
  } elseif ($added) {
    Write-Host "  Run ${bold}rom$reset to get started. For new windows, add $binDir to your PATH.`n"
  } else {
    Write-Host "  Run ${bold}rom$reset to use Romulus here, or ${bold}rom up$reset to use it from your other devices.`n"
  }
}
