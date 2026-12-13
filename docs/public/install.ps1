# SPDX-License-Identifier: GPL-3.0-or-later
#
# Install Volant on Windows: the controller, which carries the agents it uploads to managed hosts.
#
#   irm https://volant.sh/install.ps1 | iex
#
# Environment:
#   VOLANT_VERSION   release tag to install, such as v0.1.0-alpha.14 (default: the newest release
#                    that has a Windows build)
#   VOLANT_HOME      where releases are unpacked (default: %LOCALAPPDATA%\volant)
#   VOLANT_BIN_DIR   where volant.exe and volant-playbook.exe go (default: %LOCALAPPDATA%\volant\bin)
#
# It runs in Windows PowerShell 5.1 and PowerShell 7 with no administrator rights. It writes to
# those two directories and adds the bin directory to the user Path, never to the machine Path.

# The script block keeps the variables and preferences below out of the session that runs `iex`.
# A failure throws: `exit` would close that session.
& {
    $ErrorActionPreference = 'Stop'
    # Windows PowerShell 5.1 downloads many times slower while it draws a progress bar.
    $ProgressPreference = 'SilentlyContinue'

    $repo = 'lorica-labs/volant'
    $target = 'x86_64-pc-windows-msvc'
    $archive = "volant-$target.zip"
    $homeDir = if ($env:VOLANT_HOME) { $env:VOLANT_HOME } else { Join-Path $env:LOCALAPPDATA 'volant' }
    $binDir = if ($env:VOLANT_BIN_DIR) { $env:VOLANT_BIN_DIR } else { Join-Path $env:LOCALAPPDATA 'volant\bin' }

    function Show-Step($message) { Write-Host "volant-install: $message" }

    function Get-Download($url, $file) {
        try {
            Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $file
        } catch {
            throw "volant-install: error: download failed: $url ($($_.Exception.Message))"
        }
    }

    # wsl.exe writes its errors to standard error, which Windows PowerShell 5.1 turns into a
    # terminating error under the preference above.
    function Test-Wsl {
        $ErrorActionPreference = 'Continue'
        & wsl.exe @args *> $null
        $LASTEXITCODE -eq 0
    }

    # The registry holds the native architecture: $env:PROCESSOR_ARCHITECTURE is the one the
    # current PowerShell was built for, which is AMD64 on an ARM machine that emulates it.
    $arch = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
    if ($arch -ne 'AMD64') {
        throw "volant-install: error: unsupported architecture: $arch. Volant ships an x86_64 Windows build only."
    }

    # Windows PowerShell 5.1 may offer only TLS 1.0 and 1.1, which GitHub refuses.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $tag = $env:VOLANT_VERSION
    if (-not $tag) {
        # Every release so far is a pre-release, which GitHub's "latest" skips, and the older ones
        # have no Windows build: take the newest release that has one.
        $releases = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$repo/releases?per_page=30"
        $release = $releases | Where-Object { $_.assets | Where-Object name -EQ $archive } | Select-Object -First 1
        if (-not $release) { throw "volant-install: error: could not find a release of $repo with a Windows build" }
        $tag = $release.tag_name
    }

    $url = "https://github.com/$repo/releases/download/$tag/$archive"
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "volant-install-$([guid]::NewGuid())"
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Show-Step "downloading Volant $tag for $target"
        Get-Download $url "$tmp\$archive"
        Get-Download "$url.sha256" "$tmp\$archive.sha256"

        $expected = ((Get-Content -Raw "$tmp\$archive.sha256").Trim() -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash -Algorithm SHA256 "$tmp\$archive").Hash.ToLowerInvariant()
        if ($expected -ne $actual) {
            throw "volant-install: error: checksum mismatch for ${archive}: expected $expected, got $actual"
        }

        # Each release is unpacked in a directory of its own, so going back to an older one is a
        # matter of setting VOLANT_VERSION. The zip holds its files at its root.
        $dest = Join-Path $homeDir $tag
        New-Item -ItemType Directory -Force -Path $homeDir, $binDir | Out-Null
        if (Test-Path -LiteralPath $dest) { Remove-Item -LiteralPath $dest -Recurse -Force }
        Expand-Archive -LiteralPath "$tmp\$archive" -DestinationPath $dest
        if (-not (Test-Path -LiteralPath "$dest\volant.exe")) {
            throw "volant-install: error: $archive holds no volant.exe"
        }
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    # A junction needs no rights. Delete() on it removes the junction and leaves its target.
    $current = Join-Path $homeDir 'current'
    $old = Get-Item -LiteralPath $current -Force -ErrorAction SilentlyContinue
    if ($old) { $old.Delete() }
    New-Item -ItemType Junction -Path $current -Target $dest | Out-Null

    # A symbolic link needs administrator rights or developer mode, so the binaries are copied.
    foreach ($exe in 'volant.exe', 'volant-playbook.exe') {
        Copy-Item -LiteralPath "$dest\$exe" -Destination (Join-Path $binDir $exe) -Force
    }

    # The whole output is read before the first line is taken: PowerShell 7 stops a native
    # command as soon as `Select-Object -First 1` has its line, and the exit code is then lost.
    $output = & (Join-Path $binDir 'volant.exe') --version
    if ($LASTEXITCODE -ne 0) { throw "volant-install: error: $binDir\volant.exe --version failed" }
    $version = $output | Select-Object -First 1
    Show-Step "installed $version in $dest"

    # The user Path is read and written raw, so entries such as %USERPROFILE%\bin keep their
    # variables, and as REG_EXPAND_SZ, the type Windows gives it.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    try {
        $userPath = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        $entries = $userPath -split ';' | Where-Object { $_ } |
            ForEach-Object { [Environment]::ExpandEnvironmentVariables($_).TrimEnd('\') }
        if ($entries -notcontains $binDir.TrimEnd('\')) {
            $key.SetValue('Path', (($userPath.TrimEnd(';') + ";$binDir").TrimStart(';')), 'ExpandString')
            # Setting a variable through .NET tells Explorer that the environment changed, so the
            # terminals it starts from now on see the new Path.
            [Environment]::SetEnvironmentVariable('VOLANT_INSTALL', '1', 'User')
            [Environment]::SetEnvironmentVariable('VOLANT_INSTALL', $null, 'User')
            $env:Path = "$env:Path;$binDir"
            Show-Step "added $binDir to your user Path: terminals that were already open need a restart to find volant"
        }
    } finally {
        $key.Close()
    }

    if (-not (Get-Command wsl.exe -ErrorAction SilentlyContinue) -or -not (Test-Wsl --status)) {
        Show-Step 'WSL is not installed: run `wsl --install` to use connection local and the commands Volant runs on the controller'
    } elseif (-not (Test-Wsl --list --quiet)) {
        Show-Step 'WSL has no Linux distribution: run `wsl --install -d Ubuntu` to use connection local and the commands Volant runs on the controller'
    }
}
