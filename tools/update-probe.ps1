# Spielt Updates mit der echten EXE durch, gegen einen eigenen Server auf diesem PC. Dauert etwa eine Minute, Fenster gehen kurz auf.
# Vorher in WSL: bash tools/testbauten.sh <Ordner>, dann: powershell -ExecutionPolicy Bypass -File tools\update-probe.ps1 <Ordner>
param([Parameter(Mandatory)][string]$O)
$ErrorActionPreference = 'Stop'
$O = (Resolve-Path $O).Path
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public class W {
 [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr d, uint f);
 [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out R r);
 [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
 [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
 delegate bool E(IntPtr h, IntPtr l);
 [DllImport("user32.dll")] static extern bool EnumWindows(E e, IntPtr l);
 public struct R { public int L, T, Re, U; }
 public static IntPtr Fenster(uint pid) { IntPtr aus = IntPtr.Zero;
  EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p != pid) return true;
   var a = new StringBuilder(99); GetWindowTextW(h, a, 99); if (a.ToString() == "Ableton Sync") { aus = h; return false; } return true; }, IntPtr.Zero); return aus; } }
'@
[void][W]::SetProcessDPIAware()
$Platz = "$O\programm"; $exe = "$Platz\AbletonSync.exe"; $U = "$Platz\AbletonSync-update"; $G = "$O\github"
if (Test-Path $Platz) { Remove-Item $Platz -Recurse -Force }
if (Test-Path $G) { Remove-Item $G -Recurse -Force }
[void](mkdir "$Platz\daten", "$O\projekte" -Force)
$env:ABLETON_SYNC_UPDATE_TEST = 'http://127.0.0.1:8098'
Remove-Item Env:ABLETON_SYNC_DATEN -ErrorAction SilentlyContinue
$script:schlecht = 0
function Pruefe($was, $gut) { if ($gut) { "  gut     $was" } else { "  FEHLER  $was"; $script:schlecht++ } }
function Release($v, $summe) {
  [void](mkdir "$G\download\v$v" -Force); Copy-Item "$O\$v.exe" "$G\download\v$v\AbletonSync.exe" -Force
  if (-not $summe) { $summe = (Get-FileHash "$O\$v.exe" -Algorithm SHA256).Hash.ToLower() }
  [IO.File]::WriteAllText("$G\download\v$v\SHA256SUMS", "$summe  AbletonSync.exe`n")
  [IO.File]::WriteAllText("$G\latest", "{`"tag_name`":`"v$v`",`"assets`":[{`"name`":`"AbletonSync.exe`",`"size`":$((Get-Item "$O\$v.exe").Length)}]}") }
function Ist($v) { (Get-FileHash $exe).Hash -eq (Get-FileHash "$O\$v.exe").Hash }
# Nach dem Beenden haelt Windows eine EXE manchmal noch kurz fest
function Kopie($von, $nach) { foreach ($i in 1..50) { try { if (Test-Path $nach) { Remove-Item $nach -Force }; Copy-Item $von $nach; return } catch { Start-Sleep -m 100 } }; throw "$nach ist belegt" }
function Laufend { @(Get-Process AbletonSync -ErrorAction SilentlyContinue | Where-Object { try { $_.MainModule.FileName -like "$Platz\*" } catch { $false } }) }
function Stand { try { [IO.File]::ReadAllText("$U\stand.json") | ConvertFrom-Json } catch { $null } }
function Warte($was, $f, $s = 20) { $t = Get-Date; while (-not (& $f)) { if (((Get-Date) - $t).TotalSeconds -gt $s) { Pruefe "$was (nicht innerhalb von $s s)" $false; return }; Start-Sleep -m 100 }; Pruefe $was $true }
function Zu { foreach ($p in Laufend) { $h = [W]::Fenster($p.Id); if ($h -ne 0) { [void][W]::PostMessageW($h, 0x10, 0, 0); if ($p.WaitForExit(6000)) { continue } }; $p.Kill(); $p.WaitForExit() } }
function Bild($n) { $h = [W]::Fenster((Laufend)[0].Id); $r = New-Object W+R; [void][W]::GetClientRect($h, [ref]$r); $b = New-Object Drawing.Bitmap $r.Re, $r.U; $g = [Drawing.Graphics]::FromImage($b); $dc = $g.GetHdc(); [void][W]::PrintWindow($h, $dc, 3); $g.ReleaseHdc($dc); $b.Save("$O\$n.png") }
function Einstellungen { (Get-FileHash "$Platz\daten\einstellungen.json").Hash + (Get-FileHash "$Platz\daten\eigenes.txt").Hash }
[IO.File]::WriteAllText("$Platz\daten\einstellungen.json", ('{"konto":{"server":"http://127.0.0.1:8099","login":"dani@test.de","uid":"dani"},"ordner":["' + "$O\projekte".Replace('\', '\\') + '"],"wahl":["Lied Project"]}'))
[IO.File]::WriteAllText("$Platz\daten\eigenes.txt", 'bleibt')
$vorher = Einstellungen
Copy-Item "$O\1.0.0.exe" $exe
$s = Start-Process "$O\updateserver.exe" "8098 `"$G`"" -PassThru -WindowStyle Hidden
$n = Start-Process "$O\testserver.exe" '8099 zugang' -PassThru -WindowStyle Hidden
try {
"1 Falsche Pruefsumme"
Release '1.0.1' ('0' * 64)
$p = Start-Process $exe -PassThru; Start-Sleep 5
Pruefe 'nichts geladen, nichts vorgemerkt' (-not (Test-Path "$U\geladen.*") -and -not (Stand).bereit)
Zu; Pruefe 'Programm unveraendert' (Ist '1.0.0')
"2 Neue Version: im Hintergrund geladen, beim naechsten Start eingespielt"
Release '1.0.1'
$p = Start-Process $exe -PassThru
Warte 'geladen und geprueft' { (Stand).bereit.version -eq '1.0.1' }
Pruefe 'laufendes Programm nicht angetastet' ((Ist '1.0.0') -and -not $p.HasExited)
Start-Sleep 1; Bild 'bereit'; Zu
Pruefe 'beim Beenden passiert nichts' (Ist '1.0.0')
$p = Start-Process $exe -PassThru
Warte 'neue Version liegt am selben Platz' { Ist '1.0.1' }
Warte 'alter Aufruf beendet, genau ein Programm laeuft' { $p.HasExited -and (Laufend).Count -eq 1 }
Start-Sleep -m 700; Bild 'aktualisiert'
Warte 'neue Version gilt als gut' { (Stand).probe -eq $null }
Pruefe 'alte Version aufgehoben' ((Get-FileHash "$U\AbletonSync-1.0.0.exe").Hash -eq (Get-FileHash "$O\1.0.0.exe").Hash)
Pruefe 'Einstellungen und eigene Dateien unveraendert' ((Einstellungen) -eq $vorher)
Zu
"3 Neue Version stuerzt beim Start ab"
Release '1.0.2'
$p = Start-Process $exe -PassThru
Warte 'geladen' { (Stand).bereit.version -eq '1.0.2' }
Zu; $p = Start-Process $exe -PassThru
Warte 'als unbrauchbar gemerkt' { (Stand).gesperrt -contains '1.0.2' }
Pruefe 'vorige Version ist wieder da' (Ist '1.0.1')
Start-Sleep 2; Pruefe 'und laeuft' ((Laufend).Count -eq 1); Bild 'zurueck'
Start-Sleep 3; Pruefe 'wird nicht noch einmal geladen' (-not (Stand).bereit -and -not (Test-Path "$U\geladen.exe")); Zu
"4 Zwei Fehlstarts ohne Aufsicht: geht selbst zurueck"
Copy-Item "$O\1.0.0.exe" "$U\AbletonSync-1.0.0.exe" -Force
[IO.File]::WriteAllText("$U\stand.json", '{"probe":{"von":"1.0.0","auf":"1.0.1","starts":2}}')
Remove-Item "$G\latest"
$p = Start-Process $exe '--still' -PassThru
Warte 'vorige Version liegt am Platz' { Ist '1.0.0' }
Warte 'und laeuft allein' { $p.HasExited -and (Laufend).Count -eq 1 }
Zu
"5 Harte Abbrueche mitten im Einspielen"
$kaputt = 0; $alt = 0; $neu = 0
foreach ($ms in 0, 60, 150, 300, 450, 600, 700, 800, 900, 1000, 1200, 1500) {
  Zu; Kopie "$O\1.0.0.exe" $exe; Kopie "$O\1.0.1.exe" "$U\geladen.exe"
  [IO.File]::WriteAllText("$U\stand.json", '{"bereit":{"version":"1.0.1","sha256":"' + (Get-FileHash "$O\1.0.1.exe").Hash.ToLower() + '"}}')
  $p = Start-Process $exe -PassThru; Start-Sleep -m $ms
  Get-Process AbletonSync, geladen -ErrorAction SilentlyContinue | Where-Object { try { $_.MainModule.FileName -like "$Platz\*" } catch { $false } } | ForEach-Object { try { $_.Kill(); $_.WaitForExit() } catch {} }
  if (Ist '1.0.0') { $alt++ } elseif (Ist '1.0.1') { $neu++ } else { $kaputt++ } }
Pruefe "immer ein ganzes Programm am Platz ($alt mal alt, $neu mal neu, $kaputt mal kaputt)" ($kaputt -eq 0 -and $alt -gt 0 -and $neu -gt 0)
$p = Start-Process $exe -PassThru
Warte 'startet danach, am Ende laeuft die neue' { (Ist '1.0.1') -and (Laufend).Count -eq 1 -and (Stand).probe -eq $null }
Pruefe 'Einstellungen und eigene Dateien unveraendert' ((Einstellungen) -eq $vorher)
} finally {
Zu; foreach ($x in $s, $n) { if (-not $x.HasExited) { $x.Kill() } }; & "$O\testserver.exe" 8099 aufraeumen
Remove-Item Env:ABLETON_SYNC_UPDATE_TEST }
if ($script:schlecht) { "$($script:schlecht) Fehler"; exit 1 } else { 'Alles gut' }
