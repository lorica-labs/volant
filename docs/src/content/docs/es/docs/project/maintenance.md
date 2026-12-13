---
sourceHash: 8d36a6c386a3
title: Mantenimiento y continuidad
description: Con qué frecuencia publica Volant, qué versión de ansible-core sigue y qué pasa con sus playbooks si lo deja o si el proyecto se detiene.
---

Esta página explica con qué puede contar si ejecuta sus playbooks con Volant y cuánto cuesta volver a `ansible-playbook`.

## Quién trabaja en él

Volant tiene un mantenedor y un colaborador externo habitual. Cada cambio, también los del mantenedor, pasa por una pull request y toda la CI antes de llegar a `main`. Sumar un segundo mantenedor con permiso para fusionar es un objetivo para 2027.

## Con qué frecuencia publica

Volant está en beta. Entre septiembre y diciembre de 2026 salieron trece versiones. Cada una la prepara release-plz y la construye cargo-dist, con un archivo de sumas de comprobación y una atestación de procedencia para cada archivo. El [registro de cambios](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) indica qué cambió en cada versión.

Antes de fusionar un cambio, la CI ejecuta la batería de pruebas en Linux y macOS, lanza playbooks por SSH contra contenedores reales, construye el controlador estático musl y compara la salida del motor con grabaciones hechas con ansible-core. La página [Pruebas](/es/docs/project/tests/) describe cada uno de estos pasos.

Mientras Volant esté en beta, una opción de línea de comandos o un ajuste `[volant]` todavía puede cambiar entre versiones, y el registro de cambios lo indica cuando ocurre. Un playbook que da otro resultado con Volant que con `ansible-playbook` es un error, sea cual sea la versión.

## Qué versión de ansible-core sigue

Cada comportamiento se mide contra ansible-core 2.19.12, y la [matriz de soporte](/es/docs/reference/parity/) muestra el resultado fila por fila. Una versión posterior de ansible-core llegará como un perfil nuevo, elegido con `[volant] core_version` (vea la [decisión 0010](/es/docs/decisions/0010-core-version-profiles/)), así que un proyecto conserva el comportamiento con el que se probó hasta que pida el nuevo. Hoy 2.19 es el único perfil.

## Volver a ansible-playbook

Sus playbooks, roles, inventarios y su `ansible.cfg` siguen siendo archivos de Ansible normales. Volant no añade sintaxis propia, y ansible-core ignora una sección `[volant]` en `ansible.cfg`, así que todo lo que funciona con Volant funciona también con `ansible-playbook`.

Volant solo escribe archivos en un proyecto cuando usted se lo pide: `volant.lock` cuando ejecuta [`volant lock`](/es/docs/reference/cli/lock/), y grabaciones de ejecuciones cuando activa el [callback de grabación](/es/docs/start/switch-without-risk/). Ambos se pueden borrar.

Si instaló los [nombres de comando `ansible-*`](/es/docs/start/ansible-command-names/), `volant shims remove` los quita y sus scripts vuelven a llegar a ansible-core. No hay nada más que deshacer.

## Si el proyecto se detiene

Volant tiene licencia GPL-3.0-or-later. El código fuente, los crates publicados en crates.io y los archivos de cada versión siguen disponibles, y cualquiera puede hacer un fork del código, construirlo con `cargo build` y publicar sus propias versiones. Como sus playbooks nunca dependieron de Volant, el peor caso es el descrito arriba: vuelve a ejecutar `ansible-playbook`.

## Seguridad y ayuda

Informe de una vulnerabilidad como explica [SECURITY.md](https://github.com/lorica-labs/volant/blob/main/SECURITY.md), no en una issue pública. Para ayudar, ejecute [`volant check`](/es/docs/reference/cli/check/) en su propio repositorio y abra una issue por cada playbook que se comporte de otra forma, o tome una issue de la [hoja de ruta](/es/docs/project/roadmap/).
