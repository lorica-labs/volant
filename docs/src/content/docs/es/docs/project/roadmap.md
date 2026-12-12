---
sourceHash: 34b2f5b61265
title: Hoja de ruta
description: Hacia qué trabaja Volant, versión por versión, y por dónde empezar a colaborar.
---

Volant está en fase pre-alfa. El [tablero de la hoja de ruta de Volant](https://github.com/orgs/lorica-labs/projects/1) contiene el plan como issues de GitHub, agrupadas por hito. Cada issue dice qué construir, cómo se comporta ansible-core 2.19.12, cómo comprobar el resultado y por dónde empezar en el código, de modo que cualquiera puede tomar una. El [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) registra lo que se publicó de verdad.

## Lo que viene

| Hito | Qué aporta |
|---|---|
| [Trabajo interno](https://github.com/lorica-labs/volant/milestone/9) | Funciones del ejecutor más cortas, tablas declarativas, uso de memoria |
| [Dispositivos de red](https://github.com/lorica-labs/volant/milestone/8) | network_cli, netconf y httpapi, paramiko_ssh y los demás callbacks de salida estándar |
| [Controlador Windows](https://github.com/lorica-labs/volant/milestone/6) | `volant.exe`, el motor en Windows |
| [Hosts Windows](https://github.com/lorica-labs/volant/milestone/7) | winrm, psrp, runas y los módulos de PowerShell |
| [Más allá de ansible-playbook](https://github.com/lorica-labs/volant/milestone/13) | Funciones opcionales que ansible-playbook no tiene: planificar y aplicar, reanudar, ejecuciones que sobreviven a una conexión perdida, un flujo de eventos documentado |

Ya disponible: el conjunto de comandos (`volant adhoc`, `vault`, `inventory` y los nombres de comando `ansible-*`), el cambio seguro (grabar, reproducir y `volant.lock`), las conexiones de contenedores, y `volant galaxy`, `volant pull` y `volant console` en Rust. El [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) indica qué versión trajo cada uno.

[Parity gaps](https://github.com/lorica-labs/volant/milestone/12) enumera las diferencias con ansible-core encontradas hasta ahora. No están ligadas a ninguna versión y cualquiera de ellas se puede corregir en cualquier momento. [Parity gaps, third pass](https://github.com/lorica-labs/volant/milestone/14) reúne las medidas en octubre de 2026: un playbook que con Volant da otro resultado, otro código de salida u otra salida.

## Tomar una issue

Comenta en la issue antes de empezar, para que dos personas no hagan el mismo trabajo. `size/S` es más o menos un día, `size/M` unos días, `size/L` una semana o más, y `good first issue` marca un comienzo suave. [CONTRIBUTING.md](https://github.com/lorica-labs/volant/blob/main/CONTRIBUTING.md) explica la configuración y las comprobaciones.

¿Falta algo que te bloquea? [Abre una solicitud de funcionalidad](https://github.com/lorica-labs/volant/issues/new?template=feature.yml) o inicia un hilo en [Discussions](https://github.com/lorica-labs/volant/discussions).
