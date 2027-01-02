param([string]$Setup, [string]$Out, [string]$Only)
# The setup program run by hand, as administrator: its pages, pressed to the end, where Glint is started.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]
function Show($p) { Get-CimInstance Win32_Process -Filter "ProcessId=$p" | ForEach-Object { "$($_.Name) $($_.CommandLine)" } }
Write-Host "as administrator: $(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators'))"
$p = Start-Process -FilePath (Resolve-Path $Setup) -PassThru
$clock = [Diagnostics.Stopwatch]::StartNew(); $last = ''
while ($clock.Elapsed.TotalSeconds -lt 90 -and -not $p.HasExited) {
    Start-Sleep -Milliseconds 700
    $w = $A::RootElement.FindFirst('Children', (New-Object System.Windows.Automation.PropertyCondition $A::ProcessIdProperty, $p.Id))
    if (-not $w) { continue }
    $b = $w.FindFirst('Descendants', (New-Object System.Windows.Automation.AndCondition (New-Object System.Windows.Automation.PropertyCondition $A::AutomationIdProperty, '1'), (New-Object System.Windows.Automation.PropertyCondition $A::ControlTypeProperty, ([System.Windows.Automation.ControlType]::Button))))
    if (-not $b -or -not $b.Current.IsEnabled) { continue }
    $boxes = @($w.FindAll('Descendants', (New-Object System.Windows.Automation.PropertyCondition $A::ControlTypeProperty, ([System.Windows.Automation.ControlType]::CheckBox))) | ForEach-Object { $_.Current.Name }) -join ' | '
    Write-Host "press '$($b.Current.Name)' of '$($w.Current.Name)' [$boxes]"
    $b.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}
Write-Host "the setup program ended: $($p.HasExited) $($p.ExitCode)"
$g = $null
for ($i = 0; $i -lt 40 -and -not $g; $i++) { Start-Sleep -Milliseconds 500; $g = Get-CimInstance Win32_Process -Filter "Name='Glint.exe'" | Select-Object -First 1 }
if (-not $g) { Write-Host 'FAIL  no Glint was started'; exit 1 }
Start-Sleep 4
$g = @(Get-CimInstance Win32_Process -Filter "Name='Glint.exe'")
foreach ($one in $g) { Write-Host "Glint $($one.ProcessId): $($one.CommandLine); started by $($one.ParentProcessId): $(Show $one.ParentProcessId); window '$((Get-Process -Id $one.ProcessId).MainWindowTitle)'" }
Write-Host "the desktop's explorer: $((Get-Process explorer | ForEach-Object Id) -join ', ')"
Write-Host 'PASS  Glint was started'
