# PowerShell 7 and PSReadLine
if (-not (Get-Module PSReadLine)) { return }
$global:RecurshPath = (Get-Command recursh -CommandType Application | Select-Object -First 1).Source
& $global:RecurshPath __hook initialize
if ($LASTEXITCODE -ne 0) { return }
$env:RECURSH_SESSION = [guid]::NewGuid().ToString()
function global:Invoke-RecurshHook([string]$Mode, [string]$Text) {
    $p = [Diagnostics.Process]::new()
    $p.StartInfo.FileName = $global:RecurshPath
    $p.StartInfo.Arguments = "__hook $Mode --shell powershell"
    $p.StartInfo.UseShellExecute = $false
    $p.StartInfo.RedirectStandardInput = $true
    $p.StartInfo.RedirectStandardOutput = $true
    $p.StartInfo.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    $p.StartInfo.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    try {
        $null = $p.Start()
        $p.StandardInput.Write($Text)
        $p.StandardInput.Close()
        $value = $p.StandardOutput.ReadToEnd()
        $p.WaitForExit()
        if ($p.ExitCode -eq 0) { return $value }
    } finally { $p.Dispose() }
}
if (!$global:RecurshOriginalPrompt) {
    $global:RecurshOriginalPrompt = $function:prompt
    $global:RecurshLast = (Get-History -Count 1).Id
}
function global:prompt {
    $ok = $?
    $promptText = & $global:RecurshOriginalPrompt
    $item = Get-History -Count 1
    if ($item -and $item.Id -ne $global:RecurshLast -and $global:RecurshCwd -and
        !$global:RecurshPrivate -and !(Test-Path Env:RECURSH_PRIVATE) -and $item.CommandLine -notmatch '^\s') {
        $start = ([DateTimeOffset]$item.StartExecutionTime).ToUnixTimeMilliseconds()*1000
        $end = ([DateTimeOffset]$item.EndExecutionTime).ToUnixTimeMilliseconds()*1000
        $fields = @($item.CommandLine, $global:RecurshCwd, '', [Environment]::MachineName, $env:RECURSH_SESSION,
            $PSVersionTable.PSVersion, [Environment]::ProcessPath, $start, $end, [int](!$ok))
        $null = Invoke-RecurshHook capture ($fields -join [char]0)
    }
    $global:RecurshLast = $item.Id
    $global:RecurshCwd = $PWD.Path
    $global:RecurshPrivate = Test-Path Env:RECURSH_PRIVATE
    return $promptText
}
function global:Invoke-RecurshSearch {
    $line = ''; $cursor = 0
    [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line,[ref]$cursor)
    $hit = Invoke-RecurshHook select $line
    if ($hit) { [Microsoft.PowerShell.PSConsoleReadLine]::Replace(0,$line.Length,$hit) }
}
Set-PSReadLineKeyHandler -Chord Ctrl+r -ScriptBlock { Invoke-RecurshSearch }

function global:Invoke-RecurshComplete {
    if (Test-Path Env:RECURSH_PRIVATE) { return }
    $line = ''; $cursor = 0
    [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line,[ref]$cursor)
    if (!$line) { return }
    $hit = Invoke-RecurshHook suggest $line
    if ($hit) { [Microsoft.PowerShell.PSConsoleReadLine]::Replace(0,$line.Length,$hit) }
}
Set-PSReadLineKeyHandler -Chord Alt+r -ScriptBlock { Invoke-RecurshComplete }
