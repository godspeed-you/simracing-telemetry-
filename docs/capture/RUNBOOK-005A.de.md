# SPEC-005A – Tests am Gaming-PC (Kandidat v0.0.4)

Für den Owner. Alles läuft in einer **normalen PowerShell ohne Administrator**.
`simtel.exe` liest drei benannte Speicherbereiche des Spiels nur lesend; es
schreibt nichts ins Spiel, installiert nichts und ändert keine Firewall-Regel.
Rust, Node.js oder eine Entwicklungsumgebung werden nicht gebraucht.

Der Kandidat ist **keine validierte Version**. Was hier gemessen wird, entscheidet
über die Gates A-N01 bis A-N05 (`docs/specifications/SPEC-005A.md`).

Rohaufnahmen (`.straw`) enthalten Fahrername und Fahrzeug-IDs aus dem Spiel. Sie
bleiben lokal und werden nur privat auf think3 übertragen, nie hochgeladen.

## 0. Vorbereitung (einmal)

1. Das Windows-Artefakt aus dem genannten CI-Lauf herunterladen und nach
   `C:\Simtel-004` entpacken (v0.0.3 in `C:\Simtel` nicht überschreiben).
2. Prüfsumme mit der mitgeteilten vergleichen und Version prüfen:

   ```powershell
   cd C:\Simtel-004
   Get-FileHash .\simtel.exe -Algorithm SHA256
   .\simtel.exe --version
   .\simtel.exe acevo-abi
   New-Item -ItemType Directory -Force C:\Simtel-Captures\005a | Out-Null
   ```

   `acevo-abi` zeigt das ABI-Ledger und die dekodierten Kanäle. Stimmt die
   Prüfsumme nicht: abbrechen und melden.
3. Spielversion aus dem Hauptmenü notieren. Keinen anderen AC-Titel parallel
   starten. Mindestens 15 GiB frei auf `C:`.
4. Für die Notizen genügt eine Textdatei `C:\Simtel-Captures\005a\notizen.txt`:
   pro Test Startzeit (Uhr), Strecke, Fahrzeug, was wann geändert wurde.

Jede Aufnahme endet von selbst nach `--seconds`. Früher beenden: **Strg+C im
PowerShell-Fenster** (die Datei wird ordentlich abgeschlossen). Das Fenster
nicht einfach schließen.

## 1. Live-Dashboard (Gate A-N04) – zuerst

```powershell
cd C:\Simtel-004
.\simtel.exe serve --source acevo --record C:\Simtel-Captures\005a\live
```

Der Server darf **vor** dem Spiel gestartet werden. Im Browser am PC
`http://127.0.0.1:8080/` öffnen.

Erwartet, der Reihe nach:

| Schritt | Anzeige oben links | Erwartung |
|---|---|---|
| Server läuft, Spiel aus | `LIVE` · `waiting` · `REC` | Hinweis „Waiting for the simulator", Werte `—` mit „waiting for game" |
| Spiel im Hauptmenü | `waiting` (oder `live`, bitte notieren) | keine Fahrwerte |
| Im Cockpit, Motor an | `live` | Speed, Drehzahl, Gang, Gas, Bremse bewegen sich wie im Spiel-HUD |
| Stehen, Gas antippen | | Gasbalken folgt; Speed 0 bleibt eine gültige 0 (kein „stale") |
| R, N, 1. Gang einlegen | | Gang zeigt `R`, `N`, `1` |
| Vollgas im 1./2. Gang, harte Bremsung | | bitte notieren, ob TC/ABS im HUD regeln (die Eingriffe werden aufgezeichnet; ein Widget dafür gibt es noch nicht) |
| Pause (Esc) | `stale` nach ca. 0,5 s | Werte bleiben stehen und sind als nicht aktuell markiert |
| Weiterfahren | `live` | Werte laufen wieder |
| Spiel beenden | `disconnected` nach ca. 2 s | Hinweis „The simulator is gone", letzte Werte „game disconnected". Läuft ein weiteres Telemetrie-Tool (z. B. SimHub, CrewChief), bleibt die Anzeige stattdessen auf `stale` – das ist kein Fehler, bitte notieren, welche Tools liefen |
| Spiel neu starten, wieder ins Cockpit | `live` | läuft ohne Neustart des Servers weiter |

Die Karte (Track Map) bleibt absichtlich „unavailable"; Rundenzeiten, Delta und
Referenzen gibt es live noch nicht.

Bitte notieren bzw. als Screenshot **nach** der Fahrt sichern: 3 bis 5
Vergleichspunkte HUD ↔ Dashboard (Geschwindigkeit, Gang, Drehzahl), jede
Abweichung, jeden falschen Zustand. Diagnose sichern, solange der Server läuft
(zweites PowerShell-Fenster):

```powershell
Invoke-RestMethod http://127.0.0.1:8080/api/v1/diagnostics |
  ConvertTo-Json -Depth 10 | Set-Content C:\Simtel-Captures\005a\diag-live.json
```

Beenden mit Strg+C. Erwartet: `simtel serve: stopped cleanly`.

**Tablet im WLAN** (optional in diesem Schritt, Pflicht erst in SPEC-005C):

```powershell
ipconfig | Select-String IPv4          # private Adresse des PCs, z. B. 192.168.x.y
.\simtel.exe serve --source acevo --lan --bind 192.168.x.y:8080 --record C:\Simtel-Captures\005a\live
```

Fragt Windows nach einer Firewall-Freigabe, entscheiden Sie selbst (nur
„Private Netzwerke"). Am Tablet `http://192.168.x.y:8080/` öffnen und die im
PowerShell-Fenster angezeigte vierstellige Viewer-PIN eingeben. Die PIN nicht
weitergeben und nicht in Screenshots zeigen.

**Fehler** (bitte melden, nicht umgehen): Server beendet sich; `unsupported`
bei Spielversion 0.10.2; Werte ohne Markierung eingefroren; Werte im Dashboard,
obwohl das Spiel aus ist; `REC stopped` ohne dass das Größenlimit erreicht
wurde; spürbare Ruckler im Spiel, die ohne simtel nicht auftreten.

Meldet der Server `unsupported` wegen einer **neuen Spielversion**: so lassen,
die Rohaufnahme läuft weiter. Nur zum Testen kann mit
`--accept-untested-build` trotzdem dekodiert werden (alles „unverified").

## 2. Setup-Kalibrierung (Brake Bias, TC, ABS) – ca. 4 Minuten

Ziel: Einstellungen von Eingriffen unterscheiden. Im Stand beginnen.

```powershell
.\simtel.exe raw-record --out C:\Simtel-Captures\005a\11-setup.straw --hz 200 --seconds 300 --max-mib 1024
```

Ablauf (jeweils Uhrzeit oder Sekunde seit Start notieren, nach jeder Änderung
mindestens 5 s warten):

1. 10 s stehen, nichts ändern.
2. Brake Bias: Ausgangswert → +2 % → +5 % → zurück zum Ausgangswert.
3. TC: Ausgangsstufe → eine Stufe höher → zwei Stufen niedriger → zurück.
4. ABS: genauso.
5. Losfahren: zwei kräftige Bremsungen bis ins ABS, zweimal im 1./2. Gang
   Vollgas bis die TC regelt. Dazwischen einige Sekunden normal fahren.
6. HUD-Screenshot der Elektronik-Seite **nach** der Aufnahme.

## 3. Mehrere Fahrzeuge – 5 bis 10 Minuten

Offline-Rennen oder Training mit KI-Gegnern (mindestens 5).

```powershell
.\simtel.exe raw-record --out C:\Simtel-Captures\005a\12-ai.straw --hz 100 --seconds 600 --max-mib 2048
```

Notieren: Anzahl der Fahrzeuge, eigene Startposition, Zeitpunkt eines Überholens
und eines Kamerawechsels auf ein anderes Fahrzeug (falls möglich).

## 4. Lebenszyklus – mit dem Live-Server

Server **vor** dem Spiel starten und durchlaufen lassen:

```powershell
.\simtel.exe serve --source acevo --record C:\Simtel-Captures\005a\lifecycle
```

Reihenfolge, jeweils Uhrzeit und angezeigten Zustand notieren: Spiel aus →
Spielstart → Hauptmenü → Session laden → fahren (30 s) → Pause → weiter →
Setup-Menü öffnen und schließen → zurück an die Box → Respawn/Reset auf der
Strecke → Replay im Spiel ansehen (falls vorhanden) → andere Session oder
Strecke laden → Spiel beenden → Spiel neu starten → wieder fahren.

Danach `diag-lifecycle.json` wie in Schritt 1 sichern und mit Strg+C beenden.

## 5. Höhere Abtastraten – je 60 Sekunden, fahrend

```powershell
.\simtel.exe raw-record --out C:\Simtel-Captures\005a\14-rate200.straw --hz 200 --seconds 60 --max-mib 512
.\simtel.exe raw-record --out C:\Simtel-Captures\005a\14-rate333.straw --hz 333 --seconds 60 --max-mib 512
.\simtel.exe raw-record --out C:\Simtel-Captures\005a\14-rate500.straw --hz 500 --seconds 60 --max-mib 512
```

Die Ausgabe am Ende (JSON) bitte je Lauf in die Notizen kopieren. Entscheidend
sind `tick_interval` (p50/p95/p99/max), `overruns` und `lost_observations`,
nicht die angeforderte Rate. Fällt im Spiel etwas auf (Ruckeln), notieren und
die 500-Hz-Aufnahme weglassen.

## 6. Jede Aufnahme prüfen

```powershell
Get-ChildItem C:\Simtel-Captures\005a -Recurse -Filter *.straw | ForEach-Object {
  .\simtel.exe raw-inspect $_.FullName --json | Set-Content ($_.FullName + ".inspect.json")
  "{0}  exit {1}" -f $_.Name, $LASTEXITCODE
  Get-FileHash $_.FullName -Algorithm SHA256 | Format-List Hash
}
```

`exit 0` = jede Frame-Prüfsumme stimmt. `exit 1` = Datei beschädigt: trotzdem
mitliefern und melden.

## 7. Ressourcenmessung (Gate A-N05, vorläufig)

Skript einmal in die PowerShell kopieren:

```powershell
function Measure-Simtel($Name, $Seconds = 60) {
  $cores = (Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors
  $rows = @(); $p = Get-Process simtel -ErrorAction Stop; $cpu0 = $p.TotalProcessorTime.TotalSeconds
  for ($i = 0; $i -lt $Seconds; $i++) {
    Start-Sleep -Seconds 1
    $p = Get-Process simtel; $cpu1 = $p.TotalProcessorTime.TotalSeconds
    $rows += [pscustomobject]@{ t = $i; cpu_pct_one_core = [math]::Round(100 * ($cpu1 - $cpu0), 2)
      working_set_mib = [math]::Round($p.WorkingSet64 / 1MB, 1); private_mib = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
      threads = $p.Threads.Count; handles = $p.HandleCount }
    $cpu0 = $cpu1
  }
  $rows | Export-Csv "C:\Simtel-Captures\005a\res-$Name.csv" -NoTypeInformation
  Invoke-RestMethod http://127.0.0.1:8080/api/v1/diagnostics | ConvertTo-Json -Depth 10 |
    Set-Content "C:\Simtel-Captures\005a\res-$Name-diag.json"
  "{0}: CPU {1:N2} % eines Kerns (Mittel), Private {2:N1} MiB (Max), {3} Kerne" -f $Name,
    ($rows.cpu_pct_one_core | Measure-Object -Average).Average, ($rows.private_mib | Measure-Object -Maximum).Maximum, $cores
}
```

Sechs Läufe zu je 60 s; den Server jeweils im ersten Fenster starten, das
Skript im zweiten:

| Name | Server-Aufruf | Zustand |
|---|---|---|
| `idle` | `serve --source acevo` | Spiel aus |
| `acq` | `serve --source acevo` | fahren, kein Browser |
| `acq-rec` | `serve --source acevo --record C:\Simtel-Captures\005a\res` | fahren, kein Browser |
| `acq-1client` | `serve --source acevo` | fahren, ein Browser (Drive) |
| `acq-3clients` | `serve --source acevo` | fahren, drei Browser-Tabs/Geräte |
| `rec-3clients` | `serve --source acevo --record C:\Simtel-Captures\005a\res` | fahren, drei Browser |

```powershell
Measure-Simtel idle      # usw. mit dem jeweiligen Namen
```

Zum Schluss einmal die Dauer des Beendens messen: Strg+C drücken und die Zeit
bis `stopped cleanly` notieren (erwartet deutlich unter 5 s).

## 8. Einfluss auf das Spiel (gepaarte Messung, vorläufig)

Endgültig entschieden wird das in SPEC-005C. Für einen ersten belastbaren
Vergleich: gleiche Strecke, gleiches Fahrzeug, gleiche Tageszeit/Wetter,
gleiche Grafikeinstellungen, jeweils dieselben ca. 3 Minuten fahren (am besten
ein gespeichertes Replay des Spiels abspielen, damit die Szene identisch ist).
Frametimes mit dem Werkzeug Ihrer Wahl aufzeichnen (z. B. PresentMon,
CapFrameX oder MSI Afterburner; simtel misst das nicht selbst).

Reihenfolge **A B C A B C A B C** (drei Wiederholungen, abwechselnd):

- A: Spiel ohne simtel
- B: `serve --source acevo` (ohne Aufnahme, ein Browser)
- C: `serve --source acevo --record ...` und drei Browser

Je Lauf mittlere FPS sowie Frametime p50/p95/p99 notieren oder die Logdatei
mitliefern. Ohne diese gepaarten Läufe wird keine Aussage „kein messbarer
Einfluss" gemacht.

## 9. Rückgabe

```powershell
Compress-Archive C:\Simtel-Captures\005a C:\Simtel-Captures\Simtel-005a.zip   # oder 7-Zip
Get-FileHash C:\Simtel-Captures\Simtel-005a.zip -Algorithm SHA256
```

Archiv privat nach think3 übertragen, in
`/home/<user>/git/.simracing-inputs/spec005a/archives/` (nicht ins Git-Repo,
kein Cloud-Upload). Dazu: Spielversion, Windows-Version (`winver`), die
Notizdatei, HUD-Screenshots und – wenn vorhanden – die MoTeC-Dateien
(`.ld`/`.ldx`) derselben Fahrten.

## Was als Fehler zählt

- `simtel.exe` startet nicht ohne Administratorrechte oder verlangt eine Installation.
- Eine der drei Regionen ist bei laufender Session dauerhaft `unavailable`.
- `raw-inspect` meldet `issue` bei einer regulär beendeten Aufnahme.
- `lost_observations` größer 0 ohne erkennbaren Grund (volle Platte, Limit).
- Das Dashboard zeigt Werte, die dem HUD widersprechen, oder Werte ohne Spiel.
- Der Server reagiert nach Spielende/-neustart nicht mehr oder muss neu gestartet werden.
- Beenden dauert länger als 5 s oder hinterlässt einen laufenden Prozess
  (`Get-Process simtel`).
