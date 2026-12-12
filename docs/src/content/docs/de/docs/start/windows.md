---
sourceHash: cc10251daf0d
title: Volant unter Windows
description: Was ein Windows-Controller in WSL startet, welche Distribution er wählt und wie er ein Skript von einer Datendatei unterscheidet.
---

Ein Windows-Controller erreicht Linux-Hosts selbst über `ssh`. Einiges muss auf einer Linux-Maschine neben ihm laufen, und WSL ist diese Maschine: die Befehle, die ein Playbook auf dem Controller ausführt, und der Agent hinter `connection: local`. Ein Lauf, der nichts davon braucht, funktioniert ohne WSL.

## Was in WSL läuft

- `lookup('pipe', ...)`, als `/bin/sh -c` in der Distribution.
- Ein Inventarskript, ein Vault-Passwortskript sowie ein `--vault-password-file` oder `--connection-password-file`, das ein Skript ist.
- Ein lokaler Host: `connection: local`, der implizite `localhost` und `delegate_to: localhost`. [`local` auf einem Windows-Controller](/de/docs/hosts/connections/#local-auf-einem-windows-controller) beschreibt ihn.

Installieren Sie WSL mit `wsl --install`. Ohne WSL oder ohne installierte Distribution schlägt eine Aufgabe, die es braucht, mit einer Meldung fehl, die nennt, was WSL brauchte und wie es zu installieren ist, und der Lauf endet mit Exit-Status 2. Ein lokaler Host ist stattdessen nicht erreichbar.

## Welche Distribution

`VOLANT_WSL_DISTRO` nennt die Distribution, danach `wsl_distro` im Abschnitt `[volant]` der `ansible.cfg`. Ohne beides nimmt Volant die, die WSL als Standard markiert und die `wsl -l -v` mit einem `*` zeigt. Ein Name, den WSL nicht kennt, schlägt mit einer Meldung fehl, die das sagt.

Volant startet ein Programm mit `wsl.exe -d <distro> --cd <dir> -e <programm>`. Das Programm läuft als Standardbenutzer der Distribution, ohne Login-Shell, Ihr Shell-Profil wird also nicht gelesen, und es erhält keine Umgebungsvariablen des Controllers. Eine Distribution, die nicht läuft, braucht bei der ersten Nutzung 5 bis 6 Sekunden zum Start. Spätere Aufrufe dauern etwa eine Zehntelsekunde.

## Skripte und Pfade

Windows hat kein Ausführungsbit, und WSL zeigt jede Datei unter `/mnt/<laufwerk>` als ausführbar, also kann keines von beiden ein Skript von einer Datendatei unterscheiden. Unter Windows wird eine Passwortdatei oder eine Inventarquelle ausgeführt, wenn ihre ersten zwei Bytes `#!` sind, und sonst als Daten gelesen. ansible-core unter Linux entscheidet nach dem Ausführungsbit. Das Skript läuft in der Distribution über seine Interpreterzeile.

Das Arbeitsverzeichnis und der Pfad des Skripts werden nach den Regeln von WSL übersetzt: `C:\Users\me\play` ist `/mnt/c/Users/me/play`, und ein Pfad unter `\\wsl$\<distro>` oder `\\wsl.localhost\<distro>` ist der Linux-Pfad darin. Ein Pfad, den keine Regel abdeckt, wird bei `wslpath` erfragt. Das Skript sieht seinen übersetzten Pfad als eigenen Namen, sein Exit-Status wird wie unter Linux gemeldet, und Standardausgabe und Standardfehler bleiben getrennt.
