#Requires -Version 5.1
<#
.SYNOPSIS
    Records a manual test session of AI-DNS 2: every action, the system state before and after it,
    the differences, the AI-DNS logs and the tester's notes.

.DESCRIPTION
    Runs from an administrator PowerShell window, because ai-dns-cli changes the system only when
    started elevated. Everything is written to tests\manual\sessions\<time>\, see TESTING.md.

.PARAMETER Cli
    Path to ai-dns-cli.exe. By default the release build of this repository, then the debug build,
    then the installed copy.

.PARAMETER SelfTest
    Takes one state snapshot, reports the parts that could not be read and exits. Changes nothing
    and writes nothing.

.EXAMPLE
    .\tests\manual\Start-TestSession.ps1
#>
[CmdletBinding()]
param([string] $Cli, [switch] $SelfTest)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false) } catch { Write-Verbose 'Console encoding is fixed by the host.' }

$dataRoot = Join-Path $env:ProgramData 'AI-DNS'
$legacyRoot = Join-Path $env:ProgramData 'AIDNS'
$policyValues = @(
    @('HKLM:\SOFTWARE\Policies\Google\Chrome', 'DnsOverHttpsMode'), @('HKLM:\SOFTWARE\Policies\Google\Chrome', 'BuiltInDnsClientEnabled'),
    @('HKLM:\SOFTWARE\Policies\Chromium', 'DnsOverHttpsMode'), @('HKLM:\SOFTWARE\Policies\Chromium', 'BuiltInDnsClientEnabled'),
    @('HKLM:\SOFTWARE\Policies\Microsoft\Edge', 'DnsOverHttpsMode'), @('HKLM:\SOFTWARE\Policies\Microsoft\Edge', 'BuiltInDnsClientEnabled'),
    @('HKLM:\SOFTWARE\Policies\BraveSoftware\Brave', 'DnsOverHttpsMode'), @('HKLM:\SOFTWARE\Policies\BraveSoftware\Brave', 'BuiltInDnsClientEnabled'),
    @('HKLM:\SOFTWARE\Policies\Mozilla\Firefox\DNSOverHTTPS', 'Enabled'), @('HKLM:\SOFTWARE\Policies\Mozilla\Firefox\DNSOverHTTPS', 'Locked')
)
$toolPattern = 'winws|goodbyedpi|ciadpi|byedpi|spoofdpi|zapret|openvpn|wireguard|amneziawg|v2ray|nekoray|hiddify|outline|happ|clash|sing-box|xray|warp|dnscrypt|adguard|yogadns|acrylic'

function Write-JournalLine {
    param([Parameter(Mandatory)] [AllowEmptyString()] [string] $Text)
    $line = '{0:yyyy-MM-dd HH:mm:ss} {1}' -f (Get-Date), $Text
    [IO.File]::AppendAllText($journal, $line + [Environment]::NewLine, [Text.UTF8Encoding]::new($true))
}

function Get-SafeValue {
    param([Parameter(Mandatory)] [scriptblock] $Reader)
    try { return & $Reader } catch { return "<error: $($_.Exception.Message)>" }
}

function Get-RegistryText {
    param([Parameter(Mandatory)] [string] $Key, [Parameter(Mandatory)] [string] $Name)
    $item = Get-Item -LiteralPath $Key -ErrorAction SilentlyContinue
    if ($null -eq $item) { return '' }
    return [string]$item.GetValue($Name, '')
}

function Get-NetworkSnapshot {
    $hostsPath = Join-Path $env:SystemRoot 'System32\drivers\etc\hosts'
    [ordered]@{
        Time      = (Get-Date).ToString('o')
        Adapters  = Get-SafeValue {
            @(Get-NetAdapter | Sort-Object ifIndex | ForEach-Object {
                $guid = [string]$_.InterfaceGuid
                $binding = @(Get-NetAdapterBinding -Name ([WildcardPattern]::Escape($_.Name)) -ComponentID ms_tcpip6 -ErrorAction SilentlyContinue) | Select-Object -First 1
                [ordered]@{
                    Name        = $_.Name
                    Description = $_.InterfaceDescription
                    Guid        = $guid
                    Status      = [string]$_.Status
                    DnsV4       = @(Get-DnsClientServerAddress -InterfaceIndex $_.ifIndex -AddressFamily IPv4 -ErrorAction SilentlyContinue | ForEach-Object { $_.ServerAddresses })
                    DnsV6       = @(Get-DnsClientServerAddress -InterfaceIndex $_.ifIndex -AddressFamily IPv6 -ErrorAction SilentlyContinue | ForEach-Object { $_.ServerAddresses })
                    StaticV4    = Get-RegistryText "HKLM:\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\$guid" 'NameServer'
                    StaticV6    = Get-RegistryText "HKLM:\SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters\Interfaces\$guid" 'NameServer'
                    IPv6        = if ($null -ne $binding) { [bool]$binding.Enabled } else { $null }
                }
            })
        }
        Routes    = Get-SafeValue {
            @(Get-NetRoute -DestinationPrefix '0.0.0.0/0', '::/0' -ErrorAction SilentlyContinue |
                ForEach-Object { '{0} via {1} if {2} ({3}) metric {4}' -f $_.DestinationPrefix, $_.NextHop, $_.ifIndex, $_.InterfaceAlias, $_.RouteMetric })
        }
        Nrpt      = Get-SafeValue {
            @(Get-DnsClientNrptRule -ErrorAction SilentlyContinue | ForEach-Object {
                [ordered]@{ Name = $_.Name; Namespace = @($_.Namespace); NameServers = @($_.NameServers | ForEach-Object { "$_" }); Comment = $_.Comment }
            })
        }
        Doh       = Get-SafeValue {
            if ($null -eq (Get-Command Get-DnsClientDohServerAddress -ErrorAction SilentlyContinue)) { return 'not supported' }
            @(Get-DnsClientDohServerAddress -ErrorAction SilentlyContinue | ForEach-Object {
                [ordered]@{ Address = $_.ServerAddress; Template = $_.DohTemplate; Fallback = $_.AllowFallbackToUdp; AutoUpgrade = $_.AutoUpgrade }
            })
        }
        Policies  = @(foreach ($pair in $policyValues) {
            $item = Get-ItemProperty -LiteralPath $pair[0] -Name $pair[1] -ErrorAction SilentlyContinue
            [ordered]@{ Path = "$($pair[0])\$($pair[1])"; Value = if ($null -ne $item) { [string]$item.($pair[1]) } else { '<none>' } }
        })
        Hosts     = Get-SafeValue {
            [ordered]@{
                Sha256 = (Get-FileHash -LiteralPath $hostsPath -Algorithm SHA256).Hash
                Lines  = @([IO.File]::ReadAllLines($hostsPath) | Where-Object { $_.Trim() -and -not $_.TrimStart().StartsWith('#') -or $_.StartsWith('# AIDNS') })
            }
        }
        DataDir   = Get-SafeValue {
            if (-not (Test-Path -LiteralPath $dataRoot)) { return 'absent' }
            @(Get-ChildItem -LiteralPath $dataRoot -Recurse -Force -File | ForEach-Object { '{0} {1}' -f $_.FullName.Substring($dataRoot.Length), $_.Length })
        }
        Ledger    = Get-SafeValue { $path = Join-Path $dataRoot 'ledger.json'; if (Test-Path -LiteralPath $path) { [IO.File]::ReadAllText($path) } else { 'absent' } }
        Settings  = Get-SafeValue { $path = Join-Path $dataRoot 'settings.json'; if (Test-Path -LiteralPath $path) { [IO.File]::ReadAllText($path) } else { 'absent' } }
        Legacy    = Get-SafeValue {
            if (-not (Test-Path -LiteralPath $legacyRoot)) { return 'absent' }
            @(Get-ChildItem -LiteralPath $legacyRoot -Force | ForEach-Object { $_.Name })
        }
        Task      = Get-SafeValue {
            $task = Get-ScheduledTask -TaskPath '\AI-DNS\' -TaskName 'Autostart' -ErrorAction SilentlyContinue
            if ($null -eq $task) { 'absent' } else { [string]$task.State }
        }
        Processes = Get-SafeValue { @(Get-Process | Where-Object { $_.ProcessName -match $toolPattern } | ForEach-Object { $_.ProcessName } | Sort-Object -Unique) }
        Services  = Get-SafeValue {
            @(Get-Service | Where-Object { $_.Name -match 'zapret|winws|goodbye|windivert|warp|adguard|dnscrypt' } | ForEach-Object { '{0} {1}' -f $_.Name, $_.Status })
        }
    }
}

function Save-Snapshot {
    param([Parameter(Mandatory)] $Snapshot, [Parameter(Mandatory)] [string] $Path)
    [IO.File]::WriteAllText($Path, (ConvertTo-Json -InputObject $Snapshot -Depth 6), [Text.UTF8Encoding]::new($false))
}

function Write-SnapshotDiff {
    param([Parameter(Mandatory)] $Before, [Parameter(Mandatory)] $After, [Parameter(Mandatory)] [string] $Path)

    $lines = [Collections.Generic.List[string]]::new()
    foreach ($section in @($Before.Keys | Where-Object { $_ -ne 'Time' })) {
        $old = @((ConvertTo-Json -InputObject $Before[$section] -Depth 6) -split "`r?`n")
        $new = @((ConvertTo-Json -InputObject $After[$section] -Depth 6) -split "`r?`n")
        $changes = @(Compare-Object -ReferenceObject $old -DifferenceObject $new)
        if ($changes.Count -eq 0) { continue }
        $lines.Add("== $section")
        foreach ($change in $changes) { $lines.Add(('{0} {1}' -f $(if ($change.SideIndicator -eq '<=') { '-' } else { '+' }), $change.InputObject.Trim())) }
    }
    if ($lines.Count -eq 0) { $lines.Add('No differences.') }
    [IO.File]::WriteAllLines($Path, $lines.ToArray(), [Text.UTF8Encoding]::new($false))
    return $lines.Count
}

function Read-TesterNote {
    param([Parameter(Mandatory)] [string] $Prompt)
    Write-Host ''
    Write-Host "  $Prompt" -ForegroundColor Cyan
    Write-Host '  > ' -NoNewline -ForegroundColor Cyan
    $text = [Console]::ReadLine()
    if ($null -eq $text) { return '' }
    return $text.Trim()
}

if ($SelfTest) {
    $snapshot = Get-NetworkSnapshot
    $broken = @($snapshot.Keys | Where-Object { (ConvertTo-Json -InputObject $snapshot[$_] -Depth 6) -match '\\u003cerror: |<error: ' })
    foreach ($section in $broken) { Write-Host "$section : $($snapshot[$section])" }
    if ($broken.Count -gt 0) { exit 1 }
    Write-Host "Snapshot read completely: $($snapshot.Keys.Count) sections."
    exit 0
}

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Cli) {
    $Cli = @(
        (Join-Path $repo 'target\release\ai-dns-cli.exe'),
        (Join-Path $repo 'target\debug\ai-dns-cli.exe'),
        (Join-Path $env:ProgramFiles 'AI-DNS\ai-dns-cli.exe')
    ) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}
if (-not $Cli -or -not (Test-Path -LiteralPath $Cli)) { throw 'ai-dns-cli.exe not found; build it or pass -Cli.' }
$window = Join-Path (Split-Path -Parent $Cli) 'AI-DNS.exe'
$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Start this script from an administrator PowerShell window.'
}
$session = Join-Path $PSScriptRoot ('sessions\{0:yyyyMMdd_HHmmss}' -f (Get-Date))
$null = New-Item -ItemType Directory -Path $session -Force
$journal = Join-Path $session 'journal.txt'
$null = Start-Transcript -LiteralPath (Join-Path $session 'transcript.txt')
$actions = [ordered]@{
    '1' = @{ Label = 'enable';             Arguments = @('enable') }
    '2' = @{ Label = 'status';             Arguments = @('status') }
    '3' = @{ Label = 'disable';            Arguments = @('disable') }
    '4' = @{ Label = 'update';             Arguments = @('update') }
    '5' = @{ Label = 'enable --test-only'; Arguments = @('enable', '--test-only') }
    '6' = @{ Label = 'enable --dry-run';   Arguments = @('enable', '--dry-run') }
    '7' = @{ Label = 'disable --dry-run';  Arguments = @('disable', '--dry-run') }
    '8' = @{ Label = 'disable --full';     Arguments = @('disable', '--full') }
    '9' = @{ Label = 'window';             Arguments = @() }
}

Write-JournalLine "Session started. Windows $([Environment]::OSVersion.Version), $(& $Cli --version), $Cli"
$commit = & git -C $repo log -1 --format='%h %s'
$dirty = @(& git -C $repo status --porcelain).Count -gt 0
Write-JournalLine "Git: $commit$(if ($dirty) { ' (uncommitted changes)' })"
Save-Snapshot (Get-NetworkSnapshot) (Join-Path $session '00-initial.json')
$note = Read-TesterNote 'Опишите обстановку перед тестом (VPN, zapret, какая сеть):'
Write-JournalLine "Tester: $note"

$step = 0
while ($true) {
    Write-Host ''
    Write-Host '  AI-DNS: тестовая сессия' -ForegroundColor DarkCyan
    Write-Host "  $session" -ForegroundColor DarkGray
    foreach ($key in $actions.Keys) { Write-Host ('  {0}  {1}' -f $key, $actions[$key].Label) }
    Write-Host '  N  Заметка'
    Write-Host '  0  Завершить'
    $choice = (Read-TesterNote 'Выбор:').ToUpperInvariant()
    if ($choice -eq '0') { break }
    if ($choice -eq 'N') {
        Write-JournalLine "Tester: $(Read-TesterNote 'Заметка:')"
        continue
    }
    if (-not $actions.Contains($choice)) { continue }

    $step++
    $action = $actions[$choice]
    $folder = Join-Path $session ('{0:D2}-{1}' -f $step, ($action.Label -replace '[^A-Za-z]+', '-'))
    $null = New-Item -ItemType Directory -Path (Join-Path $folder 'logs') -Force
    $before = Get-NetworkSnapshot
    Save-Snapshot $before (Join-Path $folder 'before.json')
    Write-JournalLine "Step $step started: $($action.Label)"

    $logsBefore = @(Get-ChildItem -LiteralPath (Join-Path $dataRoot 'logs') -Filter *.log -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
    $clock = [Diagnostics.Stopwatch]::StartNew()
    if ($action.Label -eq 'window') {
        $process = Start-Process -FilePath $window -PassThru
        $null = $process.Handle
        $process.WaitForExit()
        $code = $process.ExitCode
    } else {
        & $Cli --language ru @($action.Arguments)
        $code = $LASTEXITCODE
    }
    Get-ChildItem -LiteralPath (Join-Path $dataRoot 'logs') -Filter *.log -ErrorAction SilentlyContinue |
        Where-Object { $logsBefore -notcontains $_.FullName } |
        ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $folder 'logs') }
    Write-JournalLine ('Step {0} finished: exit code {1} after {2:N1} s' -f $step, $code, $clock.Elapsed.TotalSeconds)

    $after = Get-NetworkSnapshot
    Save-Snapshot $after (Join-Path $folder 'after.json')
    $diffLines = Write-SnapshotDiff $before $after (Join-Path $folder 'diff.txt')
    Write-JournalLine "Step $step differences: $diffLines lines, see $(Split-Path -Leaf $folder)\diff.txt"
    Write-Host ''
    Write-Host "  Код завершения $code. Различия: $(Join-Path $folder 'diff.txt')" -ForegroundColor Green
    Write-JournalLine "Tester: $(Read-TesterNote 'Что вы увидели? Открываются ли сервисы в браузере? (Enter: пропустить)')"
}

Save-Snapshot (Get-NetworkSnapshot) (Join-Path $session '99-final.json')
Write-JournalLine 'Session finished.'
$null = Stop-Transcript
Write-Host ''
Write-Host "  Сессия сохранена: $session" -ForegroundColor Green
