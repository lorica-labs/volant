---
sourceHash: a1087c63978b
title: "Die Kompatibilitätsreferenz auf ansible-core 2.22 umstellen"
description: "Entscheidungsprotokoll 0013."
sidebar:
  label: "0013 · Referenz 2.22"
  order: 13
---

| Status | Datum |
|---|---|
| akzeptiert | 2026-12-16 |

## Kontext

[Entscheidung 0002](/de/docs/decisions/0002-ansible-core-2-19-as-reference/) machte ansible-core 2.19 zur Referenz und überließ den Wechsel auf ein neueres Core einer späteren Entscheidung. ansible-core 2.22.1 ist jetzt die neueste Version. Am 2026-12-13 wurden alle Aufzeichnungen damit neu erstellt: 196 änderten sich, und 234 der 741 Referenztests schlugen dagegen fehl.

[Entscheidung 0010](/de/docs/decisions/0010-core-version-profiles/) plant eine Versionswahl pro Projekt. Diese Wahl ist nicht gebaut, und zwei Referenzen aktuell zu halten kostet einen zweiten Satz Aufzeichnungen und einen Schalter pro Unterschied.

## Entscheidung

Volant bildet das Verhalten von ansible-core 2.22.1 nach. Jede Abweichung ist ein Bug. Die Aufzeichnungen, die Paritätsseite und die verwaltete Runtime verwenden alle diese Version.

Es gibt immer nur eine Referenz. Erscheint eine neue Minor-Version von ansible-core, etwa alle sechs Monate, wechselt die Referenz dorthin. Die Release Notes dieser Volant-Version sagen es und nennen, was sich für Nutzer ändert.

Profile bleiben ein Plan ([#928](https://github.com/lorica-labs/volant/issues/928)). Bis es sie gibt, ist `core_version` in `volant.lock` `2.22`.

## Folgen

- Ein über `VOLANT_PYTHON` benannter Interpreter braucht ansible-core 2.22 und damit Python 3.13. Die verwaltete Runtime hat beides.
- Ein Playbook, das von einer Änderung in 2.20, 2.21 oder 2.22 abhängt, verhält sich unter Volant wie unter ansible-core 2.22. Der Anhang von [Entscheidung 0010](/de/docs/decisions/0010-core-version-profiles/) listet diese Änderungen.
- Eine für 2.19 geschriebene `volant.lock` wird als abweichend gemeldet, bis sie neu geschrieben ist. Eine Aufzeichnung von ansible-core 2.19 wird mit der Warnung wiedergegeben, dass sie außerhalb des Profils liegt.
- Die Zahlen auf der [Performance-Seite](/de/docs/project/performance/) wurden gegen ansible-core 2.19.12 gemessen, und die Seite sagt das.
