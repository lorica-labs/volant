---
sourceHash: 34b2f5b61265
title: Roadmap
description: Woran Volant arbeitet, Release für Release, und wo Sie einsteigen können.
---

Volant ist in der Pre-Alpha-Phase. Das [Volant-Roadmap-Board](https://github.com/orgs/lorica-labs/projects/1) hält den Plan als GitHub-Issues fest, nach Meilenstein gruppiert. Jedes Issue sagt, was zu bauen ist, wie sich ansible-core 2.19.12 verhält, wie das Ergebnis zu prüfen ist und wo im Code man anfängt, sodass jeder eines übernehmen kann. Das [Changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) hält fest, was tatsächlich ausgeliefert wurde.

## Was als Nächstes kommt

| Meilenstein | Was er bringt |
|---|---|
| [Interne Arbeit](https://github.com/lorica-labs/volant/milestone/9) | Kürzere Executor-Funktionen, deklarative Tabellen, Speicherverbrauch |
| [Netzwerkgeräte](https://github.com/lorica-labs/volant/milestone/8) | network_cli, netconf und httpapi, paramiko_ssh und die anderen stdout-Callbacks |
| [Windows-Controller](https://github.com/lorica-labs/volant/milestone/6) | `volant.exe`, die Engine unter Windows |
| [Windows-Hosts](https://github.com/lorica-labs/volant/milestone/7) | winrm, psrp, runas und die PowerShell-Module |
| [Mehr als ansible-playbook](https://github.com/lorica-labs/volant/milestone/13) | Optionale Funktionen, die ansible-playbook nicht hat: planen und anwenden, Läufe fortsetzen, Läufe, die eine verlorene Verbindung überstehen, ein dokumentierter Ereignisstrom |

Bereits ausgeliefert: die Befehlssuite (`volant adhoc`, `vault`, `inventory` und die Befehlsnamen `ansible-*`), der sichere Umstieg (aufzeichnen, abspielen und `volant.lock`), Container-Verbindungen sowie `volant galaxy`, `volant pull` und `volant console` in Rust. Das [Changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) nennt das Release, das jedes davon gebracht hat.

[Paritätslücken](https://github.com/lorica-labs/volant/milestone/12) listet die bisher gefundenen Unterschiede zu ansible-core auf. Sie sind an kein Release gebunden, und jede kann jederzeit behoben werden. [Paritätslücken, dritter Durchgang](https://github.com/lorica-labs/volant/milestone/14) sammelt die im Oktober 2026 gemessenen: ein Playbook, das unter Volant ein anderes Ergebnis, einen anderen Exit-Code oder eine andere Ausgabe liefert.

## Ein Issue übernehmen

Kommentieren Sie das Issue, bevor Sie anfangen, damit nicht zwei Personen dieselbe Arbeit machen. `size/S` ist etwa ein Tag, `size/M` einige Tage, `size/L` eine Woche oder mehr, und `good first issue` markiert einen sanften Einstieg. [CONTRIBUTING.md](https://github.com/lorica-labs/volant/blob/main/CONTRIBUTING.md) behandelt die Einrichtung und die Prüfungen.

Fehlt Ihnen etwas, das Sie blockiert? [Eröffnen Sie eine Feature-Anfrage](https://github.com/lorica-labs/volant/issues/new?template=feature.yml) oder starten Sie einen Thread in den [Discussions](https://github.com/lorica-labs/volant/discussions).
