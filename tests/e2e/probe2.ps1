<#
.SYNOPSIS
  Installs Glint with its setup program and checks, on a real Windows, that it takes File Explorer's place when asked
  and gives it back: folders, drives, This PC, the Recycle Bin, Win+E and the windows that other programs have File
  Explorer open, by the switch in Settings and by uninstalling.

  It changes the Windows account it runs in (it installs, uninstalls and sets what folders open with), so it is for a
  PC that is thrown away afterwards: the setup workflow's, or a virtual machine. It refuses a PC that has Glint.

.PARAMETER Setup
  The setup program to try.

.PARAMETER Out
  Where the log and the pictures go.

.EXAMPLE
  powershell -STA -File tests\e2e\setup.ps1 -Setup Glint-setup.exe -Out out
#>
param(
    [Parameter(Mandatory = $true)][string]$Setup,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Only = ''
)

# As run.ps1 does: UI Automation needs Windows PowerShell 5.1 in a single-threaded apartment.
if ($PSVersionTable.PSEdition -eq 'Core' -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
    & "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -STA -NoProfile -ExecutionPolicy Bypass -File $PSCommandPath -Setup $Setup -Out $Out -Only $Only
    exit $LASTEXITCODE
}

. (Join-Path $PSScriptRoot 'lib\Harness.ps1')
. (Join-Path $PSScriptRoot 'lib\App.ps1')

$setupExe = (Resolve-Path -LiteralPath $Setup).Path
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$script:E2E.Results = (Resolve-Path -LiteralPath $Out).Path
$script:E2E.Log = Join-Path $script:E2E.Results 'setup.log'
$dir = Join-Path $env:LOCALAPPDATA 'Glint'
$exe = Join-Path $dir 'Glint.exe'
$classes = 'HKCU:\Software\Classes'
$recycleBin = '{645FF040-5081-101B-9F08-00AA002F954E}'
$thisPc = '{20D04FE0-3AEA-1069-A2D8-08002B30309D}'
$winE = "$classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command"
# What a double-click runs, by whose it is.
$places = [ordered]@{
    'a folder'        = "$classes\Directory\shell"
    'a drive'         = "$classes\Drive\shell"
    'This PC'         = "$classes\CLSID\$thisPc\shell"
    'the Recycle Bin' = "$classes\CLSID\$recycleBin\shell"
}
if ((Test-Path -LiteralPath $exe) -or @(Test-OtherGlintRunning).Count -gt 0) { throw 'This PC has Glint: the trial is for one that is thrown away afterwards.' }

function Get-Default {
    param([string]$Key)
    if (-not (Test-Path -LiteralPath $Key)) { return '(none)' }
    $value = (Get-Item -LiteralPath $Key).GetValue('')
    if ($null -eq $value) { return '(none)' }
    return "$value"
}

# What folders, drives and the rest open with, Win+E, and what programs name, in one line to compare.
function Get-Standing {
    $said = foreach ($name in $places.Keys) { "$name=" + (Get-Default $places[$name]) }
    $verbs = foreach ($verb in 'Directory\shell\open', 'Directory\shell\explore', 'Drive\shell\open', 'Folder\shell\explore') { "$verb=" + (Get-Default "$classes\$verb\command") }
    return (@($said) + ("Win+E=" + (Get-Default $winE)) + @($verbs)) -join '; '
}

function Get-ExplorerWindows { return @([GlintE2E.Win]::WindowsOfClass('CabinetWClass') | Where-Object { $_.Visible }) }

# The installed Glint, whose process a second start hands over to.
function Find-Glint {
    $p = @(Get-Process -Name 'Glint' -ErrorAction SilentlyContinue | Sort-Object StartTime)
    if ($p.Count -gt 0) { $script:E2E.Pid = $p[0].Id; $script:E2E.Process = $p[0] }
    return ($p.Count -gt 0)
}

function Save-Picture {
    param([string]$Name)
    $w = Get-MainWindow
    if ($w) { [void][GlintE2E.Win]::Capture($w.Handle, (Join-Path $script:E2E.Results "$Name.png")) }
}

# Has Windows open `$Target` as a double-click does, or by the verb a program names, of the class `$Of` when it names one
# too, and waits for Glint to have it in a tab called `$Tab`. File Explorer opens no window, not even for a moment.
function Assert-OpensInGlint {
    param([string]$Target, [string]$Tab, [string]$Verb = '', [string]$Of = '')
    $called = (@($Target, $Verb, $Of) | Where-Object { $_ }) -join ', '
    Assert-NoExplorer { Assert-Equal ([GlintE2E.Win]::Run($Target, $Verb, $Of)) 0 "Windows runs $called" } $Tab $called
}

# Waits for Glint to have what `$Open` opens in a tab called `$Tab`, while File Explorer opens no window. With `$Twice` it is
# opened once more when nothing came of the first time: Firefox passes over the first click after it came to the front.
function Assert-NoExplorer {
    param([scriptblock]$Open, [string]$Tab, [string]$Called, [switch]$Twice)
    $before = @([GlintE2E.Win]::WindowsOfClass('CabinetWClass') | ForEach-Object { $_.Handle })
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    & $Open
    $there = 0; $came = @()
    # Also for a moment after Glint has it, for one of File Explorer's to come up beside it.
    while ($clock.ElapsedMilliseconds -lt $(if ($there) { $there + 1500 } else { 20000 })) {
        $came += @([GlintE2E.Win]::WindowsOfClass('CabinetWClass') | Where-Object { $before -notcontains $_.Handle } | ForEach-Object { $_.Title })
        if (-not $there -and (Get-TabTitle) -like $Tab) { $there = $clock.ElapsedMilliseconds }
        if ($Twice -and -not $there -and $clock.ElapsedMilliseconds -gt 8000) {
            $Twice = $false
            $script:Notes += "$Called`: nothing came of the first click"
            & $Open
        }
        Start-Sleep -Milliseconds 20
    }
    Assert-True ($there -gt 0) "$Called opens in Glint, in a tab called $Tab (it shows '$(Get-TabTitle)')"
    Assert-Equal $came.Count 0 "and File Explorer opens no window ($(@($came | Select-Object -Unique) -join ', '))"
}

# The folder that files are shown in, and the name of one of them, with a letter that only Vietnamese has.
$shown = Join-Path $env:LOCALAPPDATA 'glint-trial shown'
$picture = [string][char]0x1EA2 + 'nh Zalo.txt'

# Has `$Open` show something the way another program does, by starting File Explorer itself, and waits for Glint to have it
# in a tab called `$Tab`, in front, with `$Selected` selected. No window of File Explorer's is left.
function Assert-ShownInGlint {
    param([scriptblock]$Open, [string]$Tab, [string]$Selected = '', [string]$Called)
    $before = @(Get-ExplorerWindows | ForEach-Object { $_.Handle })
    $theirs = { @(Get-ExplorerWindows | Where-Object { $before -notcontains $_.Handle }) }
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    & $Open
    # How long one of File Explorer's windows could be seen, looked at every few milliseconds.
    $seen = 0; $last = $clock.ElapsedMilliseconds; $there = 0
    while ($clock.ElapsedMilliseconds -lt 20000) {
        $now = $clock.ElapsedMilliseconds
        if (@(& $theirs | Where-Object { [GlintE2E.Win]::Seen($_.Handle) }).Count -gt 0) { $seen += $now - $last }
        $last = $now
        if ($now -gt 300 -and (Get-TabTitle) -like $Tab) { $there = $now; break }
        Start-Sleep -Milliseconds 5
    }
    Assert-True ($there -gt 0) "$Called opens in Glint, in a tab called $Tab (it shows '$(Get-TabTitle)')"
    if ($Selected) { Assert-Eventually { Test-SelectedIs $Selected } "with $Selected selected" 10 }
    Assert-Eventually { @(Get-AppWindows | Where-Object { $_.Handle -eq [GlintE2E.Win]::Foreground() }).Count -gt 0 } 'Glint is in front' 5
    Assert-Eventually { @(& $theirs).Count -eq 0 } 'and no window of File Explorer''s is left' 15
    Assert-Eventually { @(Get-AppWindows | Where-Object { $_.Handle -eq [GlintE2E.Win]::Foreground() }).Count -gt 0 } 'with Glint still in front' 5
    $script:Notes += "$Called`: in Glint after $there ms, File Explorer's window seen for about $seen ms"
}

# Downloads a file with a real browser (lib\browser.mjs), presses its button that shows the file in its folder, and in Edge
# the one for the folder itself.
function Assert-BrowserShows {
    param([string]$Kind)
    $file = [string][char]0x1EA2 + "nh $Kind.bin"
    $download = Join-Path $env:USERPROFILE "Downloads\$file"
    $work = Join-Path $env:TEMP "glint-trial-$Kind"
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    $driver = Start-Process -FilePath (Get-Command node).Source -ArgumentList "`"$PSScriptRoot\lib\browser.mjs`" $Kind `"$work`" `"$file`"" -PassThru -WindowStyle Hidden
    try {
        Assert-Eventually { (Test-Path "$work\ready.json") -or (Test-Path "$work\failed.txt") } 'the browser has the file' 150
        if (Test-Path "$work\failed.txt") {
            [void][GlintE2E.Win]::CaptureScreen((Join-Path $script:E2E.Results "browser-$Kind.png"))
            throw (Get-Content "$work\failed.txt" -Raw)
        }
        $at = Get-Content "$work\ready.json" -Raw | ConvertFrom-Json
        $window = @([GlintE2E.Win]::TopWindows(0) | Where-Object { $_.Visible -and $_.Class -in 'Chrome_WidgetWin_1', 'MozillaWindowClass' -and ($_.Right - $_.Left) -gt 500 })[0]
        Assert-True $window 'the browser has a window'
        $press = {
            param($Button)
            Assert-True ([GlintE2E.Win]::Focus($window.Handle)) 'the browser is in front'
            [GlintE2E.Win]::MoveTo($Button.x, $Button.y)
            Start-Sleep -Milliseconds 1200
            $under = [System.Windows.Automation.AutomationElement]::FromPoint((New-Object System.Windows.Point $Button.x, $Button.y)).Current
            Write-Log "  pressed in ${Kind}: $($under.ControlType.ProgrammaticName) '$($under.Name)' of $((Get-Process -Id $under.ProcessId).Name), at $($Button.x),$($Button.y)"
            [GlintE2E.Win]::Click($Button.x, $Button.y, $false)
        }
        $elsewhere = {
            Set-Foreground
            Open-Path "$env:SystemRoot\Web"
            Assert-Eventually { (Get-TabTitle) -eq 'Web' } 'Glint shows another folder' 10
        }
        & $elsewhere
        Assert-NoExplorer { & $press $at } 'Downloads' "a download, shown by $Kind" -Twice
        Assert-Eventually { Test-SelectedIs $file } "with $file selected" 10
        Assert-Eventually { @(Get-AppWindows | Where-Object { $_.Handle -eq [GlintE2E.Win]::Foreground() }).Count -gt 0 } 'and Glint is in front' 5
        Save-Picture "browser-$Kind"
        if ($at.PSObject.Properties['folder'] -and $at.folder) {
            & $elsewhere
            Assert-NoExplorer { & $press $at.folder } 'Downloads' "the downloads folder, opened by $Kind" -Twice
        }
    }
    finally {
        Set-Content -LiteralPath (Join-Path $work 'quit') -Value 'x'
        if (-not $driver.WaitForExit(10000)) { $driver.Kill() }
        Remove-Item -LiteralPath $download -ErrorAction SilentlyContinue
    }
}

# Has `$Open` open a window of File Explorer's that stays there, seen, and closes it.
function Assert-StaysInExplorer {
    param([scriptblock]$Open, [string]$Called)
    $before = @(Get-ExplorerWindows | ForEach-Object { $_.Handle })
    $theirs = { @(Get-ExplorerWindows | Where-Object { $before -notcontains $_.Handle }) }
    & $Open
    Assert-Eventually { @(& $theirs).Count -gt 0 } "$Called opens a window of File Explorer's" 20
    # Longer than Glint takes to read one and close it.
    Start-Sleep -Seconds 6
    $left = @(& $theirs)
    Assert-Equal $left.Count 1 'which stays'
    Assert-True ([GlintE2E.Win]::Seen($left[0].Handle)) 'and can be seen'
    [GlintE2E.Win]::Close($left[0].Handle)
    Assert-Eventually { @(& $theirs).Count -eq 0 } 'and is closed by hand' 10
}

function Get-Switch { return (Find-El -Type Button -Name 'Use Glint as the main file explorer') }

# Presses the one switch in Settings, under Windows, which leaves Settings closed.
function Switch-MainExplorer {
    Send-Key 'ctrl+,'
    Assert-Eventually { Get-SettingsDialog } 'Ctrl+, opens Settings' 10
    $sections = Find-El -Type Tab -Name 'Settings sections'
    $page = Find-El -Type TabItem -Name 'Windows' -Root $sections
    Assert-True $page 'Settings has a page called Windows'
    # On a small screen the page's name can be below the edge of the list, where a click doesn't reach it.
    $r = Get-Rect $page
    $all = Get-Rect $sections
    $wheel = 0
    while ($r.B -gt $all.B -and $wheel -lt 20) {
        [GlintE2E.Win]::Wheel(($all.L + 40), ($all.T + 60), -1)
        Start-Sleep -Milliseconds 150
        $page = Find-El -Type TabItem -Name 'Windows' -Root $sections
        $r = Get-Rect $page
        $wheel++
    }
    Invoke-Click $page
    Assert-Eventually { Get-Switch } 'the page has the switch' 10
    Start-Sleep -Milliseconds 600
    Save-Picture 'settings-windows'
    Invoke-Click (Get-Switch)
}

function Close-Settings {
    Send-Key 'escape'
    Assert-Eventually { -not (Get-SettingsDialog) } 'Escape closes Settings'
}

Add-Check 'install' 'the setup program installs Glint, and changes nothing of File Explorer''s by itself' {
    $p = Start-Process -FilePath $setupExe -ArgumentList '/S' -PassThru
    $null = $p.Handle
    Assert-True ($p.WaitForExit(120000)) 'the setup program ends'
    Assert-Equal $p.ExitCode 0 'without an error'
    foreach ($file in 'Glint.exe', 'rg.exe', 'fd.exe', 'uninstall.exe') { Assert-True (Test-Path -LiteralPath (Join-Path $dir $file)) "$file is installed" }
    Assert-Equal (Get-Standing) $script:Before 'folders open with what they did'
}

Add-Check 'explorer-before' 'until Glint is told to take its place, File Explorer opens what programs have it open' {
    Assert-StaysInExplorer { Start-Process explorer.exe -ArgumentList "`"$env:SystemRoot\Web`"" } 'explorer.exe with a folder'
}

Add-Check 'question' 'the first start asks whether to take File Explorer''s place; agreeing takes all of it' {
    [void](Start-Process -FilePath $exe -PassThru)
    Assert-Eventually { (Find-Glint) -and (Get-MainWindow) } 'Glint shows its window' 60
    Assert-Eventually { Find-El -Type Button -Name 'Use Glint' } 'it asks' 30
    Assert-True (Find-El -Type Button -Name 'Keep File Explorer') 'and can be told no'
    Start-Sleep -Milliseconds 700
    Save-Picture 'question'
    Invoke-Click (Find-El -Type Button -Name 'Use Glint')
    foreach ($name in $places.Keys) { Assert-Eventually { (Get-Default $places[$name]) -eq 'Glint' } "$name opens with Glint" 10 }
    Assert-Eventually { (Get-Default $winE) -like "*$exe*" } 'Win+E runs it' 10
}

Add-Check 'folder' 'Windows opens a folder in Glint' { Assert-OpensInGlint "$env:SystemRoot\Web" 'Web' }
Add-Check 'drive' 'Windows opens a drive in Glint' { Assert-OpensInGlint 'C:\' '*C:*' }
Add-Check 'this-pc' 'Windows opens This PC in Glint' { Assert-OpensInGlint "::$thisPc" 'This PC' }
Add-Check 'recycle-bin' 'Windows opens the Recycle Bin in Glint' { Assert-OpensInGlint "::$recycleBin" 'Recycle Bin' }

Add-Check 'named-verbs' 'so does a program that names how: to open it, to explore it, or that as any folder (Edge)' {
    foreach ($way in @('open', ''), @('explore', ''), @('explore', 'Folder')) {
        Open-Path "$env:SystemRoot\Web"
        Assert-Eventually { (Get-TabTitle) -eq 'Web' } 'Glint shows another folder' 10
        Assert-OpensInGlint "$env:SystemRoot\System32" 'System32' $way[0] $way[1]
    }
    Assert-OpensInGlint 'C:\' '*C:*' 'open'
}

Add-Check 'win-e' 'Win+E brings Glint, not File Explorer' {
    $before = @(Get-ExplorerWindows).Count
    $main = Get-MainWindow
    Assert-True ((Get-TabTitle) -ne 'This PC') 'Glint shows something else than what Win+E opens'
    # Out of the way first: another window is in front.
    $other = Start-Process -FilePath "$env:SystemRoot\System32\cmd.exe" -ArgumentList '/k title other' -PassThru
    try {
        Assert-Eventually { [GlintE2E.Win]::Foreground() -ne $main.Handle } 'another window is in front' 10
        Start-Sleep -Milliseconds 700
        $front = [GlintE2E.Win]::Foreground()
        Assert-True ($front -ne [IntPtr]::Zero -and $front -ne $main.Handle) 'and stays there'
        [GlintE2E.Win]::Chord([uint16[]]@(0x5B, 0x45))
        Assert-Eventually { (Find-Glint) -and (@(Get-AppWindows | Where-Object { $_.Handle -eq [GlintE2E.Win]::Foreground() }).Count -gt 0) } 'Glint comes to the front' 15
        Assert-Eventually { (Get-TabTitle) -eq 'This PC' } 'with This PC' 10
        Start-Sleep -Seconds 1
        Assert-Equal @(Get-ExplorerWindows).Count $before 'and File Explorer opens no window'
    }
    finally { if (-not $other.HasExited) { $other.Kill() } }
}

Add-Check 'select' 'a program that has File Explorer show a file (explorer.exe /select) shows it in Glint' {
    New-Item -ItemType Directory -Force -Path $shown | Out-Null
    foreach ($name in 'a first.txt', $picture, 'z last.txt') { Set-Content -LiteralPath (Join-Path $shown $name) -Value 'x' }
    # File Explorer doesn't select the file in a folder that it shows for the first time, without Glint either, so there
    # is nothing for Glint to read then: the folder is what it can show.
    $turn = 0
    foreach ($name in 'a first.txt', $picture, 'z last.txt') {
        $turn++
        Open-Path "$env:SystemRoot\Web"
        Assert-Eventually { (Get-TabTitle) -eq 'Web' } 'Glint shows another folder' 10
        $file = Join-Path $shown $name
        $selected = if ($turn -gt 1) { $name } else { '' }
        Assert-ShownInGlint { Start-Process explorer.exe -ArgumentList "/select,`"$file`"" } 'glint-trial shown' $selected "explorer.exe /select, time $turn"
    }
    Save-Picture 'select'
}

Add-Check 'show-in-folder' 'so does one that asks Windows for it' {
    Open-Path "$env:SystemRoot\Web"
    Assert-Eventually { (Get-TabTitle) -eq 'Web' } 'Glint shows another folder' 10
    $file = Join-Path $shown 'a first.txt'
    Assert-ShownInGlint { [void][GlintE2E.Win]::ShowInFolder($file) } 'glint-trial shown' 'a first.txt' 'SHOpenFolderAndSelectItems'
}

# This trial runs as administrator, and the Glint that it started with it; programs on a PC mostly don't.
Add-Check 'fewer-rights' 'a Glint that runs as administrator takes folders from the programs that don''t' {
    [void](Find-Glint)
    $first = $script:E2E.Pid
    Write-Log "  first: $first, $([GlintE2E.Win]::Describe([GlintE2E.Win]::Foreground()).Title)"
    $code = [GlintE2E.Win]::RunWithFewerRights("cmd /c whoami /groups > C:\Users\Public\who.txt"); Start-Sleep 3; Write-Log "  cmd: $code"; Get-Content C:\Users\Public\who.txt -ErrorAction SilentlyContinue | Select-String 'Administrators|Label' | ForEach-Object { Write-Log "  who: $_" }
    foreach ($place in @('System32', 'Web')) {
        Assert-NoExplorer { Assert-Equal ([GlintE2E.Win]::RunWithFewerRights("`"$exe`" `"$env:SystemRoot\$place`"")) 0 "Glint is run on $place" } $place "$place, from a program with fewer rights"
        Assert-Eventually { @(Get-Process -Name 'Glint' -ErrorAction SilentlyContinue).Count -eq 1 } 'no second Glint is left running' 15
        Assert-Equal @(Get-Process -Name 'Glint')[0].Id $first 'the one that ran has the folder'
    }
}

Add-Check 'explorer-folder' 'a program that starts File Explorer on a folder, or on none, gets Glint' {
    Assert-ShownInGlint { Start-Process explorer.exe -ArgumentList "`"$env:SystemRoot\Web`"" } 'Web' '' 'explorer.exe with a folder'
    Assert-ShownInGlint { Start-Process explorer.exe } 'This PC' '' 'explorer.exe alone'
}

Add-Check 'explorer-stays' 'what Glint can''t show stays in File Explorer, and so does what Glint is told to open there' {
    Assert-StaysInExplorer { Start-Process "$env:SystemRoot\System32\control.exe" } 'Control Panel'
    # Glint is asked first for these, and hands them on without getting them back.
    $controlPanel = '::{26EE0668-A00A-44D7-9371-BEB064C98683}'
    Assert-StaysInExplorer { [void][GlintE2E.Win]::Run($controlPanel, 'explore', 'Folder') } 'Control Panel, explored'
    Assert-StaysInExplorer { Start-Process $exe -ArgumentList 'shell:Libraries' } 'the libraries, which Glint is started with'
    Set-Foreground
    Open-Path $shown
    Assert-Eventually { (Get-TabTitle) -eq 'glint-trial shown' } 'Glint shows a folder' 10
    Assert-StaysInExplorer {
        Send-Key 'ctrl+k'
        Assert-Eventually { Find-El -Type Group -Name 'Command palette' } 'Ctrl+K opens the palette' 10
        Send-Text 'Open in File Explorer'
        Start-Sleep -Milliseconds 800
        Send-Key 'enter'
    } 'Open in File Explorer'
    Set-Foreground
    Assert-StaysInExplorer {
        Invoke-Click (Get-Row 'a first.txt') -Right
        Assert-Eventually { Get-OpenMenu -Name 'Item menu' } 'a right-click on a file opens its menu'
        Send-Text 'Show in File Explorer'
        Start-Sleep -Milliseconds 800
        Send-Key 'enter'
    } 'Show in File Explorer'
    Set-Foreground
}

# What a person does most often with a download. Each browser is a real one, clicked with the mouse.
foreach ($browser in 'chrome', 'edge', 'firefox') {
    Add-Check "browser-$browser" "a download is shown in Glint from the browser ($browser)" ([scriptblock]::Create("Assert-BrowserShows '$browser'"))
}

Add-Check 'meters' 'the sidebar says how busy the PC is' {
    Assert-Eventually { Find-El -Type Group -Name 'PC status' } 'the sidebar has the lines' 10
    $said = { @(Find-Els -Type Group -Root (Find-El -Type Group -Name 'PC status') | ForEach-Object { $_.Current.Name }) }
    Assert-Eventually { @(& $said | Where-Object { $_ -match '^CPU \d+%' }).Count -eq 1 } 'the processor has a number' 15
    Assert-Eventually { @(& $said | Where-Object { $_ -match '^RAM ' }).Count -eq 1 } 'so has the memory'
    $script:Notes += 'meters: ' + ((& $said) -join ' | ')
    Save-Picture 'meters'
}

Add-Check 'f8' 'F8 puts a file in the Recycle Bin' {
    $arena = Join-Path $env:TEMP 'glint-setup-trial'
    New-Item -ItemType Directory -Force -Path $arena | Out-Null
    $file = Join-Path $arena 'thrown away.txt'
    Set-Content -LiteralPath $file -Value 'x'
    Open-Path $arena
    Assert-Eventually { Test-RowsShown @('thrown away.txt') } 'the list shows the file' 10
    Select-Row 'thrown away.txt'
    Send-Key 'f8'
    Assert-Eventually { -not (Test-Path -LiteralPath $file) } 'the file leaves the folder' 10
    $bin = (New-Object -ComObject Shell.Application).Namespace(10)
    Assert-Eventually { @($bin.Items() | Where-Object { $_.Name -like 'thrown away*' }).Count -eq 1 } 'and is in the Recycle Bin' 10
}

Add-Check 'switch-off' 'the switch in Settings gives everything back to File Explorer, and takes it again' {
    Switch-MainExplorer
    Assert-Eventually { (Get-Standing) -eq $script:Before } "everything is as it was: $($script:Before)" 10
    Start-Sleep -Milliseconds 500
    Assert-StaysInExplorer { Start-Process explorer.exe -ArgumentList "`"$env:SystemRoot\Web`"" } 'explorer.exe with a folder'
    Set-Foreground
    Invoke-Click (Get-Switch)
    foreach ($name in $places.Keys) { Assert-Eventually { (Get-Default $places[$name]) -eq 'Glint' } "$name opens with Glint again" 10 }
    Close-Settings
}

Add-Check 'uninstall' 'uninstalling gives everything back too' {
    [void](Start-Process -FilePath (Join-Path $dir 'uninstall.exe') -ArgumentList '/S' -PassThru)
    # It goes on from a copy of itself.
    Assert-Eventually { -not (Test-Path -LiteralPath $exe) } 'Glint.exe is gone' 60
    Assert-Eventually { (Get-Standing) -eq $script:Before } "everything is as it was: $($script:Before)" 20
    Assert-Equal @(Test-OtherGlintRunning).Count 0 'no Glint runs'
}

$script:Notes = @()
$script:Before = Get-Standing
Write-Log "before: $($script:Before)"
# The harness starts no app here, so none that ends stops the run.
foreach ($check in $script:Checks) { $check.EndsApp = $true }
foreach ($check in @($script:Checks | Where-Object { $Only.Split('+') -contains $_.Name })) {
    Invoke-Checks -Only @($check.Name)
    $done = @($script:Results | Where-Object { $_.Name -eq $check.Name })[-1]
    if ($done.Status -ne 'PASS') { $script:Notes += 'standing after ' + $check.Name + ': ' + (Get-Standing) }
}

Write-Host '==== results ===='
$lines = @($script:Results | ForEach-Object { '{0,-5} {1,-12} {2,5}s  {3}' -f $_.Status, $_.Name, $_.Seconds, $_.Detail }) + $script:Notes
$lines | ForEach-Object { Write-Host $_ }
Set-Content -LiteralPath (Join-Path $script:E2E.Results 'results.txt') -Value $lines -Encoding UTF8
if (@($script:Results | Where-Object { $_.Status -eq 'FAIL' }).Count -gt 0) { exit 1 }
exit 0
