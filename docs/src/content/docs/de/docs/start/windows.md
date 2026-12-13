---
sourceHash: 85db844db76a
title: Volant unter Windows
description: Was ein Windows-Controller in WSL startet, welche Distribution er wählt und wie er ein Skript von einer Datendatei unterscheidet.
---

Ein Windows-Controller erreicht Linux-Hosts selbst über `ssh`. Einiges muss auf einer Linux-Maschine neben ihm laufen, und WSL ist diese Maschine: die Befehle, die ein Playbook auf dem Controller ausführt, und der Agent hinter `connection: local`. Ein Lauf, der nichts davon braucht, funktioniert ohne WSL.

## Was in WSL läuft

- `lookup('pipe', ...)`, als `/bin/sh -c` in der Distribution.
- Ein Inventarskript, ein Vault-Passwortskript sowie ein `--vault-password-file` oder `--connection-password-file`, das ein Skript ist.
- Ein lokaler Host: `connection: local`, der implizite `localhost` und `delegate_to: localhost`. [`local` auf einem Windows-Controller](/de/docs/hosts/connections/#local-auf-einem-windows-controller) beschreibt ihn.
- Der Python-Helfer, der Python-Module baut und die Filter, Lookups und Action-Plugins ausführt, die nur ansible-core hat. [Python-Module](#python-module) beschreibt ihn.
- `volant doc` und `volant config`, die die Programme von ansible-core mit dem Interpreter des Helfers ausführen. Ein Argument, das ein Windows-Pfad ist, wird übersetzt.

Installieren Sie WSL mit `wsl --install`. Ohne WSL oder ohne installierte Distribution schlägt eine Aufgabe, die es braucht, mit einer Meldung fehl, die nennt, was WSL brauchte und wie es zu installieren ist, und der Lauf endet mit Exit-Status 2. Ein lokaler Host ist stattdessen nicht erreichbar. Ein Lauf, der den Python-Helfer braucht, endet mit dieser Meldung vor seiner ersten Verbindung.

## Welche Distribution

`VOLANT_WSL_DISTRO` nennt die Distribution, danach `wsl_distro` im Abschnitt `[volant]` der `ansible.cfg`. Ohne beides nimmt Volant die, die WSL als Standard markiert und die `wsl -l -v` mit einem `*` zeigt. Ein Name, den WSL nicht kennt, schlägt mit einer Meldung fehl, die das sagt.

Volant startet ein Programm mit `wsl.exe -d <distro> --cd <dir> -e <programm>`. Das Programm läuft als Standardbenutzer der Distribution, ohne Login-Shell, Ihr Shell-Profil wird also nicht gelesen, und es erhält keine Umgebungsvariablen des Controllers. Eine Distribution, die nicht läuft, braucht bei der ersten Nutzung 5 bis 6 Sekunden zum Start. Spätere Aufrufe dauern etwa eine Zehntelsekunde.

## Wo Ihre Playbooks liegen sollten

Mit `volant.exe` legen Sie das Playbook, seine Rollen und sein Inventar auf ein Windows-Laufwerk. Ein Baum, der in der Distribution liegt und als `\\wsl.localhost\<distro>\...` oder `\\wsl$\<distro>\...` angegeben wird, funktioniert, aber Windows liest jede seiner Dateien über die WSL-Dateifreigabe, und die ist bei vielen kleinen Dateien langsam. Auf einem Rechner brauchte ein Play mit vier Rollen so einige Sekunden länger als von einem Windows-Laufwerk.

Wenn Ihre Playbooks schon in der Distribution liegen, führen Sie dort den Linux-Build von Volant aus und lassen den Baum auf der eigenen Platte der Distribution. Programme in WSL lesen ein Windows-Laufwerk über `/mnt/<drive>`, und das ist für sie auf dieselbe Weise langsam. Der [Python-Helfer](#python-module) liest Ihr Projekt ebenfalls über `/mnt/<drive>`, also behalten Sie seinen Interpreter und Ihre Collections in der Distribution.

## Skripte und Pfade

Windows hat kein Ausführungsbit, und WSL zeigt jede Datei unter `/mnt/<laufwerk>` als ausführbar, also kann keines von beiden ein Skript von einer Datendatei unterscheiden. Unter Windows wird eine Passwortdatei oder eine Inventarquelle ausgeführt, wenn ihre ersten zwei Bytes `#!` sind, und sonst als Daten gelesen. ansible-core unter Linux entscheidet nach dem Ausführungsbit. Das Skript läuft in der Distribution über seine Interpreterzeile.

Das Arbeitsverzeichnis und der Pfad des Skripts werden nach den Regeln von WSL übersetzt: `C:\Users\me\play` ist `/mnt/c/Users/me/play`, und ein Pfad unter `\\wsl$\<distro>` oder `\\wsl.localhost\<distro>` ist der Linux-Pfad darin. Ein Pfad, den keine Regel abdeckt, wird bei `wslpath` erfragt. Das Skript sieht seinen übersetzten Pfad als eigenen Namen, sein Exit-Status wird wie unter Linux gemeldet, und Standardausgabe und Standardfehler bleiben getrennt.

## Python-Module

ansible-core läuft nicht unter Windows, daher läuft der Python-Helfer in der Distribution, unter einem Linux-Interpreter mit ansible-core 2.19.12. Dieser Interpreter ist Volants [verwaltete Runtime](#die-verwaltete-runtime-in-wsl), die beim ersten Bedarf oder mit `volant runtime install` in der Distribution installiert wird, wie unter Linux. `VOLANT_PYTHON` nennt einen anderen über seinen Linux-Pfad, etwa `/home/me/venv/bin/python3`, oder als `wsl:<distro>:<path>` für einen Interpreter in einer anderen Distribution. Nach der Runtime versucht Volant das `python3` der Distribution. Ein `python3` im Windows-`PATH` wird nie benutzt. Das Python von Ubuntu 22.04 ist 3.10, älter als die 3.11, die ansible-core 2.19 braucht, deshalb bringt die Runtime ihr eigenes mit.

Der Interpreter liest den Quelltext des Helfers aus einer Pipe: Windows begrenzt eine Befehlszeile auf 32.767 Zeichen, und der Quelltext ist länger. Die Pfade, die der Helfer liest, werden nach den Regeln oben übersetzt: die Verzeichnisse des Playbooks und der Rollen mit ihren `library/` und `module_utils/`, `ANSIBLE_CONFIG`, `ANSIBLE_COLLECTIONS_PATH` und jede andere `ANSIBLE_*`-Variable aus Windows-Pfaden (eine Liste Eintrag für Eintrag, mit `:` verbunden), die Play-Variablen, die einen Controller-Pfad enthalten, wie `playbook_dir` und `role_path`, und das `src` eines Action-Plugins. Ihre `ANSIBLE_*`-Variablen erreichen den Helfer, keine andere Variable des Controllers. Eine Datei, die der Helfer zum Hochladen zurückgibt, wird über `\\wsl.localhost\<distro>` gelesen.

Der Helfer liest Ihr Projekt über `/mnt/<Laufwerk>`, was langsamer ist als die eigene Platte der Distribution: Auf einem Rechner dauerte das Lesen von 1.500 kleinen Dateien auf diesem Weg 68-mal so lange wie von Windows aus. Halten Sie den Interpreter und Ihre Collections in der Distribution. Bei bereits laufender Distribution startete der Helfer auf diesem Rechner und baute `ping` in 0,4 bis 0,5 Sekunden. Ein späterer Lauf prüft die Dateien, aus denen eine [aufbewahrte Union](/de/docs/internals/python/#der-union-cache) gebaut wurde, in der Distribution, mit einem Aufruf. Derselbe Aufruf prüft, was Volant bei einem früheren Lauf über die Runtime erfahren hat und in `%LOCALAPPDATA%\volant\cache\wsl-runtime.json` aufbewahrt. Ein Lauf mit aufbewahrter Union startet `wsl.exe` vor seinem ersten Task einmal, ein Lauf, der seine Union baut, zweimal, einmal davon für den Helfer. Hat sich die Runtime seitdem geändert oder wurde sie entfernt, fragt Volant die Distribution erneut.

## Die verwaltete Runtime in WSL

`volant runtime` arbeitet mit der Runtime in der Distribution. Sie liegt dort in `~/.local/share/volant/runtime`, oder in `$XDG_DATA_HOME/volant/runtime`, wenn die Distribution es setzt, und belegt etwa 155 MB auf der Platte der Distribution. Die Downloads, die Hash-Prüfungen, das Entpacken, die pip-Installation und die Installationssperre laufen alle in der Distribution, mit deren `curl` oder `wget`, `tar` und `sha256sum`: Windows lädt nichts herunter. Der Build passt zur C-Bibliothek der Distribution, glibc oder musl, und zu ihrer Architektur, mit denselben Pins wie unter Linux. Auf einem Rechner mit bereits laufender Distribution dauerte eine frische Installation 5,4 Sekunden.

`volant runtime pack` schreibt das Archiv an den Windows-Pfad, den Sie angeben, und `volant runtime install --from` liest eines von einem Windows-Pfad. `volant runtime status` nennt die Distribution und zeigt die Pfade darin. `--extras` installiert seine Wheel-Sets in die Laufzeit in der Distribution, also braucht ein WinRM- oder PSRP-Host auch hier `volant runtime install --extras windows`. `--collections` installiert in das Verzeichnis `collections` der Laufzeit in der Distribution: Volant liest es über `\\wsl.localhost\<distro>`, der Helfer liest es an Ort und Stelle. Unter Windows wird ein Link im Archiv einer Collection als Kopie der Datei installiert, auf die er zeigt, und ein Link auf ein Verzeichnis wird ausgelassen.

Eine Distribution ohne `curl` oder `wget`, ohne `tar`, mit einem Home, das sie nicht beschreiben kann, oder mit voller Platte schlägt mit der Meldung des Programms fehl, das gescheitert ist, und mit dem Namen der Distribution. Um die Runtime zu entfernen, führen Sie `volant runtime remove --all` aus, oder löschen Sie `~/.local/share/volant/runtime` in der Distribution.
