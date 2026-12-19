# Brings a newer release of the original Craft app into this repo as ONE commit by you.
#
#   powershell -ExecutionPolicy Bypass -File scripts\update-upstream.ps1            # latest release
#   powershell -ExecutionPolicy Bypass -File scripts\update-upstream.ps1 v1.2.3     # a chosen release
#   powershell -ExecutionPolicy Bypass -File scripts\update-upstream.ps1 -Check     # only say what is new
#
# It applies the difference between the upstream version in UPSTREAM and the new one on top of
# your code. No upstream commit enters the history, so no upstream author becomes a contributor.
# Never use `git merge upstream/...` or `git pull upstream` here: those do bring the authors in.
#
# Upstream's .github is ignored (this repo has its own CI). Nothing is pushed.
param([string]$Version, [switch]$Check)

$ErrorActionPreference = 'Stop'

function Invoke-Git {
    $out = & git @args
    if ($LASTEXITCODE -ne 0) { throw "git $($args -join ' ') failed (exit $LASTEXITCODE)" }
    $out
}

Set-Location (Invoke-Git -C $PSScriptRoot rev-parse --show-toplevel)

$info = @{}
foreach ($line in Get-Content UPSTREAM) {
    if ($line -match '^(url|version|commit)\s*=\s*(\S+)\s*$') { $info[$Matches[1]] = $Matches[2] }
}
foreach ($key in 'url', 'version', 'commit') {
    if (-not $info[$key]) { throw "UPSTREAM has no '$key = ...' line" }
}
$url = $info.url

if (-not $Version) {
    $Version = Invoke-Git ls-remote --tags --refs $url 'v*' |
        ForEach-Object { ($_ -split 'refs/tags/')[1] } |
        Where-Object { $_ -match '^v\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Substring(1) } |
        Select-Object -Last 1
    if (-not $Version) { throw "no vX.Y.Z release tag found at $url" }
}

Write-Host "This repo is based on $($info.version); chosen release: $Version"
if ($Version -eq $info.version) { Write-Host 'Already up to date.'; exit 0 }

# A release can be OLDER than this repo: the first import came from upstream's main branch.
# Going to it would undo newer code, so it is refused.
if ($info.version -match '^v\d+\.\d+\.\d+$' -and $Version -match '^v\d+\.\d+\.\d+$') {
    $older = [version]$Version.Substring(1) -lt [version]$info.version.Substring(1)
    $why = "it is older than $($info.version)"
}
else {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $repo = $url -replace '^https://github\.com/', '' -replace '\.git$', ''
    $cmp = Invoke-RestMethod -UseBasicParsing "https://api.github.com/repos/$repo/compare/$($info.commit)...$Version"
    $older = $cmp.behind_by -gt 0
    $why = "it lacks $($cmp.behind_by) upstream commits this repo already has"
}
if ($older) { Write-Host "Nothing to do: $Version is no update, $why. Wait for a newer release."; exit 0 }
Write-Host "$Version is newer and can be imported."
if ($Check) { exit 0 }

if (Invoke-Git status --porcelain) { throw 'Commit or stash your changes first.' }

Invoke-Git fetch --quiet --no-tags --depth 1 $url $info.commit
$old = Invoke-Git rev-parse 'FETCH_HEAD^{commit}'
Invoke-Git fetch --quiet --no-tags --depth 1 $url "refs/tags/$Version"
$new = Invoke-Git rev-parse 'FETCH_HEAD^{commit}'

# The new version's files, but with the old version's .github, so .github shows no difference.
$index = Join-Path (Invoke-Git rev-parse --absolute-git-dir) 'update-upstream.index'
try {
    $env:GIT_INDEX_FILE = $index
    Invoke-Git read-tree $new
    Invoke-Git rm -r -f --quiet --cached --ignore-unmatch -- .github
    if (Invoke-Git ls-tree $old .github) { Invoke-Git read-tree --prefix=.github/ "${old}:.github" }
    $tree = Invoke-Git write-tree
}
finally {
    Remove-Item Env:GIT_INDEX_FILE -ErrorAction SilentlyContinue
    if (Test-Path $index) { Remove-Item $index }
}

# A throwaway commit that only carries the difference; --no-commit keeps it out of the history.
$change = Invoke-Git -c user.name=update -c user.email=update@localhost commit-tree $tree -p $old -m update
& git cherry-pick --no-commit $change
$clean = $LASTEXITCODE -eq 0
$conflicts = @(Invoke-Git diff --name-only --diff-filter=U)
if (-not $clean -and $conflicts.Count -eq 0) { throw 'git could not apply the update; see the message above.' }

$text = "url = $url`nversion = $Version`ncommit = $new`n"
[IO.File]::WriteAllText((Join-Path (Get-Location) 'UPSTREAM'), $text)
Invoke-Git add UPSTREAM

$message = "Update to upstream $Version"
if ($conflicts.Count) {
    Write-Host "`n$($conflicts.Count) file(s) changed on both sides and need your decision:"
    $conflicts | ForEach-Object { Write-Host "  $_" }
    Write-Host "`nFix them, then:  git add -A ; git commit -m `"$message`""
    Write-Host 'To give up instead:  git reset --hard HEAD'
    exit 1
}
Invoke-Git commit --quiet -m $message
Write-Host "`nCommitted `"$message`". Build and test it, then push."
