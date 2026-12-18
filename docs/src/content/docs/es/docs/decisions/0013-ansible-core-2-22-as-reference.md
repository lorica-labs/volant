---
sourceHash: a1087c63978b
title: "Pasar la referencia de compatibilidad a ansible-core 2.22"
description: "Registro de decisión 0013."
sidebar:
  label: "0013 · Referencia 2.22"
  order: 13
---

| Estado | Fecha |
|---|---|
| aceptada | 2026-12-16 |

## Contexto

La [decisión 0002](/es/docs/decisions/0002-ansible-core-2-19-as-reference/) tomó ansible-core 2.19 como referencia y dejó el paso a una versión más nueva para una decisión posterior. ansible-core 2.22.1 es ahora la última versión publicada. El 2026-12-13 se rehicieron con ella todas las grabaciones: 196 cambiaron, y 234 de las 741 pruebas de referencia fallaban frente a ella.

La [decisión 0010](/es/docs/decisions/0010-core-version-profiles/) prevé elegir la versión por proyecto. Esa opción no se ha construido, y mantener dos referencias al día cuesta un segundo juego de grabaciones y un conmutador por cada diferencia.

## Decisión

Volant reproduce el comportamiento de ansible-core 2.22.1. Cualquier diferencia es un error. Las grabaciones, la página de paridad y el runtime gestionado usan esa versión.

Hay una sola referencia a la vez. Cuando sale una nueva versión menor de ansible-core, más o menos cada seis meses, la referencia pasa a ella, y las notas de esa versión de Volant lo dicen y enumeran lo que cambia para los usuarios.

Los perfiles siguen siendo un plan ([#928](https://github.com/lorica-labs/volant/issues/928)). Hasta que existan, `core_version` es `2.22` en `volant.lock`.

## Consecuencias

- Un intérprete indicado con `VOLANT_PYTHON` necesita ansible-core 2.22 y, por tanto, Python 3.13. El runtime gestionado tiene ambos.
- Un playbook que depende de lo que cambió 2.20, 2.21 o 2.22 se comporta en Volant como en ansible-core 2.22. El apéndice de la [decisión 0010](/es/docs/decisions/0010-core-version-profiles/) enumera esos cambios.
- Un `volant.lock` escrito para 2.19 se señala como distinto hasta que se vuelve a escribir, y una grabación de ansible-core 2.19 se reproduce con el aviso de que está fuera del perfil.
- Las cifras de la [página de rendimiento](/es/docs/project/performance/) se midieron frente a ansible-core 2.19.12 y así lo indican.
