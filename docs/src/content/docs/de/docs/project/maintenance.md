---
sourceHash: 974cbfe1dd53
title: Wartung und Fortbestand
description: Wie oft Volant erscheint, welcher ansible-core-Version es folgt und was aus Ihren Playbooks wird, wenn Sie wechseln oder das Projekt endet.
---

Diese Seite zeigt, worauf Sie sich verlassen können, wenn Sie Ihre Playbooks mit Volant ausführen, und was eine Rückkehr zu `ansible-playbook` kostet.

## Wer daran arbeitet

Volant hat einen Maintainer und einen regelmäßigen externen Mitwirkenden. Jede Änderung, auch die des Maintainers, geht über einen Pull Request und die gesamte CI, bevor sie `main` erreicht. Ein zweiter Maintainer mit Merge-Rechten ist ein Ziel für 2027.

## Wie oft es erscheint

Volant ist im Beta-Stadium. Zwischen September und Dezember 2026 sind dreizehn Versionen erschienen. Jede wird von release-plz vorbereitet und von cargo-dist gebaut, mit einer Prüfsummendatei und einer Herkunftsbescheinigung (provenance attestation) für jedes Archiv. Das [Änderungsprotokoll](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) nennt, was jede Version geändert hat.

Bevor eine Änderung gemergt wird, führt die CI die Testsuite auf Linux und macOS aus, startet Playbooks über SSH gegen echte Container, baut den statischen musl-Controller und vergleicht die Ausgabe der Engine mit Aufzeichnungen aus ansible-core. Die Seite [Tests](/de/docs/project/tests/) beschreibt jeden dieser Schritte.

Solange Volant im Beta-Stadium ist, kann sich eine Kommandozeilenoption oder eine `[volant]`-Einstellung zwischen zwei Versionen noch ändern, und das Änderungsprotokoll sagt es dann. Ein Playbook, das unter Volant ein anderes Ergebnis liefert als unter `ansible-playbook`, ist ein Fehler, in jeder Version.

## Welcher ansible-core-Version es folgt

Jedes Verhalten wird gegen ansible-core 2.22.1 gemessen, und die [Support-Matrix](/de/docs/reference/parity/) zeigt das Ergebnis Zeile für Zeile. Erscheint eine neue Minor-Version von ansible-core, wechselt eine neue Volant-Version dorthin, und ihre Release Notes sagen, was sich ändert ([Entscheidung 0013](/de/docs/decisions/0013-ansible-core-2-22-as-reference/)). Um das Verhalten zu behalten, mit dem ein Projekt getestet wurde, bleiben Sie bei der Volant-Version, mit der es getestet wurde: [`volant lock`](/de/docs/reference/cli/lock/) hält sie fest. Eine Versionswahl pro Projekt ist geplant ([Entscheidung 0010](/de/docs/decisions/0010-core-version-profiles/)), aber noch nicht gebaut.

## Zurück zu ansible-playbook

Ihre Playbooks, Rollen, Inventare und Ihre `ansible.cfg` bleiben einfache Ansible-Dateien. Volant fügt keine eigene Syntax hinzu, und ansible-core ignoriert einen `[volant]`-Abschnitt in `ansible.cfg`. Alles, was unter Volant läuft, läuft also auch unter `ansible-playbook`.

Volant schreibt nur dann Dateien in ein Projekt, wenn Sie es verlangen: `volant.lock`, wenn Sie [`volant lock`](/de/docs/reference/cli/lock/) ausführen, und Laufaufzeichnungen, wenn Sie den [Aufzeichnungs-Callback](/de/docs/start/switch-without-risk/) einschalten. Beide lassen sich löschen.

Wenn Sie die [`ansible-*`-Befehlsnamen](/de/docs/start/ansible-command-names/) installiert haben, entfernt `volant shims remove` sie, und Ihre Skripte erreichen wieder ansible-core. Sonst ist nichts rückgängig zu machen.

## Wenn das Projekt endet

Volant steht unter GPL-3.0-or-later. Der Quellcode, die auf crates.io veröffentlichten Crates und die Release-Archive bleiben verfügbar, und jeder darf den Code forken, mit `cargo build` bauen und eigene Versionen veröffentlichen. Da Ihre Playbooks nie von Volant abhingen, ist der schlimmste Fall der oben beschriebene: Sie führen wieder `ansible-playbook` aus.

## Sicherheit und Mithilfe

Melden Sie eine Sicherheitslücke so, wie [SECURITY.md](https://github.com/lorica-labs/volant/blob/main/SECURITY.md) es beschreibt, nicht in einem öffentlichen Issue. Um zu helfen, führen Sie [`volant check`](/de/docs/reference/cli/check/) auf Ihrem eigenen Repository aus und öffnen ein Issue für jedes Playbook, das sich anders verhält, oder übernehmen ein Issue aus der [Roadmap](/de/docs/project/roadmap/).
