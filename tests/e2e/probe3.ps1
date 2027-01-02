param([string]$Setup, [string]$Out, [string]$Only)
# The setup program run by hand, as administrator: its pages, pressed to the end, where Glint is started.
Add-Type -TypeDefinition @'
using System; using System.Text; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class W {
  delegate bool P(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder b, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder b, int n);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static string Text(IntPtr h) { var b = new StringBuilder(300); GetWindowText(h, b, 300); return b.ToString(); }
  public static IntPtr[] Of(int pid) { var l = new List<IntPtr>(); EnumWindows((h, x) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) l.Add(h); return true; }, IntPtr.Zero); return l.ToArray(); }
  public static bool Ready(IntPtr h) { return h != IntPtr.Zero && IsWindowVisible(h) && IsWindowEnabled(h); }
  public static void Click(IntPtr h) { PostMessage(h, 0xF5, IntPtr.Zero, IntPtr.Zero); }
  public static string Class(IntPtr h) { var b = new StringBuilder(300); GetClassName(h, b, 300); return b.ToString(); }
}
'@
function Show($p) { Get-CimInstance Win32_Process -Filter "ProcessId=$p" | ForEach-Object { "$($_.Name) $($_.CommandLine)" } }
Write-Host "as administrator: $(([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators'))"
$p = Start-Process -FilePath (Resolve-Path $Setup) -PassThru
$clock = [Diagnostics.Stopwatch]::StartNew(); $last = ''
$n = 0
while ($clock.Elapsed.TotalSeconds -lt 60 -and -not $p.HasExited) {
    Start-Sleep -Milliseconds 800
    foreach ($w in [W]::Of($p.Id)) {
        $b = [W]::GetDlgItem($w, 1)
        if ($n++ -lt 6) { Write-Host "window $([W]::Class($w)) '$([W]::Text($w))' button '$([W]::Text($b))' ready $([W]::Ready($b))" }
        if ([W]::Ready($b)) { Write-Host "press '$([W]::Text($b))'"; [W]::Click($b) }
    }
}
if ($n -eq 0) { Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'setup|glint|nsis' } | ForEach-Object { Write-Host "running: $($_.ProcessId) $($_.Name) $($_.CommandLine)" } }
Write-Host "the setup program ended: $($p.HasExited) $($p.ExitCode)"
$g = $null
for ($i = 0; $i -lt 40 -and -not $g; $i++) { Start-Sleep -Milliseconds 500; $g = Get-CimInstance Win32_Process -Filter "Name='Glint.exe'" | Select-Object -First 1 }
if (-not $g) { Write-Host 'FAIL  no Glint was started'; exit 1 }
Start-Sleep 4
$g = @(Get-CimInstance Win32_Process -Filter "Name='Glint.exe'")
foreach ($one in $g) { Write-Host "Glint $($one.ProcessId): $($one.CommandLine); started by $($one.ParentProcessId): $(Show $one.ParentProcessId); window '$((Get-Process -Id $one.ProcessId).MainWindowTitle)'" }
Write-Host "the desktop's explorer: $((Get-Process explorer | ForEach-Object Id) -join ', ')"
Write-Host 'PASS  Glint was started'
