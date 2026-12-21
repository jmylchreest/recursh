# Only run inside the disposable Secret Service session in secret-service.sh.
$ErrorActionPreference = 'Stop'
Import-Module PSReadLine
$script = recursh init powershell | Out-String
if ($LASTEXITCODE -ne 0) { throw "PowerShell integration unavailable" }
Invoke-Expression $script
foreach ($chord in 'Ctrl+r','Alt+r') {
    if (!(Get-PSReadLineKeyHandler -Chord $chord)) { throw "Missing $chord" }
}
$command = 'Write-Output "café synthetic"'
$fields = @($command, '/work', '', 'test', $env:RECURSH_SESSION,
    $PSVersionTable.PSVersion, [Environment]::ProcessPath, 10, 20, 0)
$null = Invoke-RecurshHook capture ($fields -join [char]0)
if ((Invoke-RecurshHook suggest 'Write-Out') -cne $command) { throw "Suggestion mismatch" }
$env:RECURSH_PRIVATE = '1'
if (Invoke-RecurshHook suggest 'Write-Out') { throw "Private completion" }
Remove-Item Env:RECURSH_PRIVATE
$event = recursh history --json --limit 1 | ConvertFrom-Json
if ($event.shell -ne 'powershell' -or $event.command -cne $command) { throw "Capture mismatch" }
Write-Output "PowerShell bindings, capture and suggestions passed"
