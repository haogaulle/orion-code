<#
PROTOTYPE probe: worktrees kept in one central folder, a workspace being a
folder of directory junctions to them. Builds a throwaway repo + worktree +
workspace under %TEMP%, then checks how git, ripgrep, Claude Code and Codex
behave when they work through the junction. Nothing in the app is touched.

Usage (PowerShell 5.1 or 7, from the repo root):
  powershell -ExecutionPolicy Bypass -File scripts/proto/linked-workspace.ps1
  ... -SkipClaude / -SkipCodex   skip an agent (each agent run costs a few cents)

It prints a summary table and writes report.md into the temp folder.
#>
param([switch]$SkipClaude, [switch]$SkipCodex)

$ErrorActionPreference = 'Continue'
$Marker = 'ORION_MARKER_42'
$Edited = 'EDITED_BY_AGENT'
$root = Join-Path ([IO.Path]::GetTempPath()) ('orion-link-proto-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$repo = Join-Path $root 'repos\app'
$wtReal = Join-Path $root 'worktrees\app\feat'
$ws = Join-Path $root 'workspaces\demo'
$link = Join-Path $ws 'app'
$realFile = Join-Path $wtReal 'src\marker.txt'

function Fwd([string]$p) { ($p -replace '\\', '/').TrimEnd('/') }

$results = New-Object System.Collections.Generic.List[object]
function Rec($id, $check, $result, $detail) {
    $detail = (($detail | Out-String) -replace '\s+', ' ').Trim()
    if ($detail.Length -gt 160) { $detail = $detail.Substring(0, 160) + '...' }
    $results.Add([pscustomobject]@{ Id = $id; Check = $check; Result = $result; Detail = $detail })
    $color = @{ PASS = 'Green'; FAIL = 'Red'; INFO = 'Cyan'; SKIP = 'DarkGray' }[$result]
    Write-Host ("[{0}] {1} {2} - {3}" -f $result, $id, $check, $detail) -ForegroundColor $color
}

function Run-Git {
    $out = & git @args 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) { throw "git $($args -join ' ') failed: $out" }
    $out
}

function Reset-File { Run-Git -C $wtReal checkout -- src/marker.txt | Out-Null }
function File-Edited { (Get-Content -Raw $realFile) -match $Edited }

# ---------------------------------------------------------------- setup
Write-Host "Prototype folder: $root" -ForegroundColor Yellow
New-Item -ItemType Directory -Force -Path (Join-Path $repo 'src'), $ws, (Split-Path $wtReal) | Out-Null
Set-Content -Path (Join-Path $repo 'src\marker.txt') -Value "hello $Marker" -Encoding Ascii
Run-Git -C $repo init -q -b main | Out-Null
Run-Git -C $repo add . | Out-Null
Run-Git -C $repo -c user.name=t -c user.email=t@t commit -q -m init | Out-Null
Run-Git -C $repo worktree add -q -b feat (Fwd $wtReal) main | Out-Null

# L1: junction (no privilege needed)
try {
    New-Item -ItemType Junction -Path $link -Target $wtReal -ErrorAction Stop | Out-Null
    $lt = (Get-Item $link -Force).LinkType
    Rec 'L1' 'create junction without admin' 'PASS' "LinkType=$lt"
} catch {
    Rec 'L1' 'create junction without admin' 'FAIL' $_.Exception.Message
    Write-Host 'Cannot continue without a junction.' -ForegroundColor Red
    exit 1
}

# L2: would a directory symlink work here? (informational)
$sym = Join-Path $ws 'app-symlink'
try {
    New-Item -ItemType SymbolicLink -Path $sym -Target $wtReal -ErrorAction Stop | Out-Null
    Rec 'L2' 'directory symlink allowed' 'INFO' 'yes (Developer Mode or admin is on)'
    (Get-Item $sym -Force).Delete()
} catch {
    Rec 'L2' 'directory symlink allowed' 'INFO' "no: $($_.Exception.Message)"
}

# ---------------------------------------------------------------- git
$st = & git -C (Fwd $link) status --porcelain 2>&1
if ($LASTEXITCODE -eq 0) { Rec 'G1' 'git status through junction' 'PASS' 'exit 0' } else { Rec 'G1' 'git status through junction' 'FAIL' $st }
$br = & git -C (Fwd $link) rev-parse --abbrev-ref HEAD 2>&1
if ("$br" -eq 'feat') { Rec 'G2' 'branch seen through junction' 'PASS' $br } else { Rec 'G2' 'branch seen through junction' 'FAIL' $br }
$top = & git -C (Fwd $link) rev-parse --show-toplevel 2>&1
$kind = if ((Fwd "$top") -ieq (Fwd $link)) { 'the junction path' } elseif ((Fwd "$top") -ieq (Fwd $wtReal)) { 'the real worktree path' } else { 'another path' }
Rec 'G3' 'git --show-toplevel via junction' 'INFO' "$kind : $top"

# ---------------------------------------------------------------- ripgrep
$rg = Get-Command rg -ErrorAction SilentlyContinue
if ($rg) {
    Push-Location $ws
    $plain = & rg -l $Marker 2>&1
    $follow = & rg -l --follow $Marker 2>&1
    Pop-Location
    Rec 'R1' 'rg from workspace root (no --follow)' ($(if ("$plain" -match 'marker') { 'PASS' } else { 'FAIL' })) "out: $plain"
    Rec 'R2' 'rg from workspace root (--follow)' ($(if ("$follow" -match 'marker') { 'PASS' } else { 'FAIL' })) "out: $follow"
} else {
    Rec 'R1' 'rg from workspace root' 'SKIP' 'rg not on PATH (Claude uses its bundled copy; see C1)'
}

# ---------------------------------------------------------------- VS Code
$rel = @{ folders = @(@{ path = 'app' }); settings = @{} } | ConvertTo-Json -Depth 4
$abs = @{ folders = @(@{ path = (Fwd $wtReal); name = 'app' }); settings = @{} } | ConvertTo-Json -Depth 4
Set-Content -Path (Join-Path $ws 'via-junction.code-workspace') -Value $rel -Encoding UTF8
Set-Content -Path (Join-Path $ws 'via-real-path.code-workspace') -Value $abs -Encoding UTF8
Rec 'V1' 'VS Code (manual)' 'INFO' "open both .code-workspace files in $(Fwd $ws); Source Control should show one repo 'app' on 'feat'"

# ---------------------------------------------------------------- Claude Code
function Invoke-Claude([string]$prompt, [string[]]$addDirs) {
    $a = @('-p', '--output-format', 'text', '--permission-mode', 'acceptEdits', '--disallowedTools', 'Bash')
    foreach ($d in $addDirs) { $a += @('--add-dir', $d) }
    Push-Location $ws
    try { $out = $prompt | & claude @a 2>&1 | ForEach-Object { "$_" } } finally { Pop-Location }
    ($out -join ' ')
}

$claude = Get-Command claude -ErrorAction SilentlyContinue
if ($SkipClaude -or -not $claude) {
    Rec 'C*' 'Claude Code' 'SKIP' $(if ($SkipClaude) { '-SkipClaude' } else { 'claude not on PATH' })
} else {
    Write-Host 'Running Claude Code probes (each takes ~10-30 s)...' -ForegroundColor Yellow
    $o = Invoke-Claude "Use only the Grep tool, with no path argument, to search the current working directory for the exact text $Marker. Reply with only the path of the matching file, or NOT_FOUND if Grep returns nothing." @()
    Rec 'C1' 'Claude Grep from workspace root' ($(if ($o -match 'marker\.txt') { 'PASS' } else { 'FAIL' })) $o

    $o = Invoke-Claude "Use only the Glob tool with the pattern **/marker.txt in the current working directory. Reply with only the matched path(s), or NOT_FOUND if Glob returns nothing." @()
    Rec 'C2' 'Claude Glob from workspace root' ($(if ($o -match 'marker\.txt') { 'PASS' } else { 'FAIL' })) $o

    $o = Invoke-Claude "Use only the Grep tool with its path argument set to app to search for the exact text $Marker. Reply with only the path of the matching file, or NOT_FOUND." @()
    Rec 'C3' 'Claude Grep with path=app (into junction)' ($(if ($o -match 'marker\.txt') { 'PASS' } else { 'FAIL' })) $o

    $edit = "Use the Edit tool to replace the text $Marker with $Edited in the file app/src/marker.txt (relative to the current directory). Do not use Bash. Reply DONE, or FAILED: <reason>."
    Reset-File
    $o = Invoke-Claude $edit @()
    Rec 'C4' 'Claude edit via junction, no --add-dir' ($(if (File-Edited) { 'PASS' } else { 'FAIL' })) $o
    Reset-File
    $o = Invoke-Claude $edit @((Fwd $wtReal))
    Rec 'C5' 'Claude edit via junction, --add-dir real path' ($(if (File-Edited) { 'PASS' } else { 'FAIL' })) $o
    Reset-File
}

# ---------------------------------------------------------------- Codex
function Invoke-Codex([string]$prompt, [string[]]$roots) {
    $last = Join-Path $root ('codex-' + [guid]::NewGuid().ToString('N').Substring(0, 6) + '.txt')
    $a = @('exec', '--skip-git-repo-check', '-c', 'sandbox_mode=workspace-write', '-c', 'approval_policy=never')
    if ($roots.Count -gt 0) {
        $list = ($roots | ForEach-Object { "'$_'" }) -join ','
        $a += @('-c', "sandbox_workspace_write.writable_roots=[$list]")
    }
    if ($script:codexHasLast) { $a += @('--output-last-message', (Fwd $last)) }
    $a += '-'
    Push-Location $ws
    try { $out = $prompt | & codex @a 2>&1 | ForEach-Object { "$_" } } finally { Pop-Location }
    if ($script:codexHasLast -and (Test-Path $last)) { (Get-Content -Raw $last) } else { ($out | Select-Object -Last 5) -join ' ' }
}

$codex = Get-Command codex -ErrorAction SilentlyContinue
if ($SkipCodex -or -not $codex) {
    Rec 'X*' 'Codex' 'SKIP' $(if ($SkipCodex) { '-SkipCodex' } else { 'codex not on PATH' })
} else {
    $script:codexHasLast = ((& codex exec --help 2>&1 | Out-String) -match 'output-last-message')
    Write-Host 'Running Codex probes (each takes ~10-60 s)...' -ForegroundColor Yellow
    $o = Invoke-Codex "Find which file under the current directory contains the exact text $Marker. Search however you normally would. Reply with only its relative path, or NOT_FOUND." @()
    Rec 'X1' 'Codex search from workspace root' ($(if ($o -match 'marker\.txt') { 'PASS' } else { 'FAIL' })) $o

    $edit = "In the file app/src/marker.txt (relative to the current directory) replace the text $Marker with $Edited. Reply DONE, or FAILED: <reason>."
    Reset-File
    $o = Invoke-Codex $edit @()
    Rec 'X2' 'Codex edit via junction (workspace-write)' ($(if (File-Edited) { 'PASS' } else { 'FAIL' })) $o
    Reset-File
    $o = Invoke-Codex $edit @((Fwd $wtReal))
    Rec 'X3' 'Codex edit via junction + writable_roots' ($(if (File-Edited) { 'PASS' } else { 'FAIL' })) $o
    Reset-File
}

# ---------------------------------------------------------------- report
$ver = "PowerShell $($PSVersionTable.PSVersion); $(& git --version)"
if ($claude) { $ver += "; claude $(& claude --version 2>&1)" }
if ($codex) { $ver += "; $(& codex --version 2>&1)" }
$md = @("# Linked-workspace probe", "", $ver, "", "| Id | Check | Result | Detail |", "|---|---|---|---|")
foreach ($r in $results) { $md += "| $($r.Id) | $($r.Check) | $($r.Result) | $($r.Detail -replace '\|', '/') |" }
$report = Join-Path $root 'report.md'
Set-Content -Path $report -Value $md -Encoding UTF8

Write-Host ''
$results | Format-Table -AutoSize -Wrap Id, Check, Result, Detail
Write-Host "Report: $(Fwd $report)" -ForegroundColor Yellow
Write-Host "Clean up afterwards (rmdir does not follow junctions):  cmd /c rmdir /s /q `"$root`"" -ForegroundColor DarkGray
