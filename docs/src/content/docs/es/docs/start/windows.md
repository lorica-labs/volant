---
sourceHash: 1ab93c67f794
title: Volant en Windows
description: Qué ejecuta un controlador Windows en WSL, qué distribución elige y cómo distingue un script de un archivo de datos.
---

Un controlador Windows llega por sí solo a los hosts Linux por `ssh`. Algunas cosas tienen que ejecutarse en una máquina Linux a su lado, y WSL es esa máquina: los comandos que un playbook ejecuta en el controlador y el agente detrás de `connection: local`. Una ejecución que no necesita ninguno de ellos funciona sin WSL.

## Qué se ejecuta en WSL

- `lookup('pipe', ...)`, como `/bin/sh -c` en la distribución.
- Un script de inventario, un script de contraseña de vault y un `--vault-password-file` o `--connection-password-file` que sea un script.
- Un host local: `connection: local`, el `localhost` implícito y `delegate_to: localhost`. [`local` en un controlador Windows](/es/docs/hosts/connections/#local-en-un-controlador-windows) lo describe.
- El helper de Python, que construye los módulos de Python y ejecuta los filtros, lookups y plugins de acción que solo tiene ansible-core. [Módulos de Python](#módulos-de-python) lo describe.

Instala WSL con `wsl --install`. Sin WSL, o sin ninguna distribución instalada, una tarea que lo necesita falla con un mensaje que nombra qué necesitaba WSL y cómo instalarlo, y la ejecución termina con el código 2. Un host local queda inalcanzable en su lugar. Una ejecución que necesita el helper de Python se detiene con ese mensaje antes de su primera conexión.

## Qué distribución

`VOLANT_WSL_DISTRO` nombra la distribución, después `wsl_distro` en la sección `[volant]` de `ansible.cfg`. Sin ninguno de los dos, Volant usa la que WSL marca como predeterminada, que `wsl -l -v` muestra con un `*`. Un nombre que WSL no conoce falla con un mensaje que lo dice.

Volant inicia un programa con `wsl.exe -d <distro> --cd <dir> -e <programa>`. El programa se ejecuta como el usuario predeterminado de la distribución, sin shell de inicio de sesión, así que no se lee tu perfil de shell, y no recibe ninguna variable de entorno del controlador. Una distribución que no está en marcha tarda de 5 a 6 segundos en arrancar en su primer uso. Las llamadas siguientes tardan una décima de segundo aproximadamente.

## Scripts y rutas

Windows no tiene bit de ejecución, y WSL muestra cada archivo bajo `/mnt/<unidad>` como ejecutable, así que ninguno de los dos distingue un script de un archivo de datos. En Windows, un archivo de contraseña o una fuente de inventario se ejecuta cuando sus dos primeros bytes son `#!`, y se lee como datos en otro caso. ansible-core en Linux decide por el bit de ejecución. El script se ejecuta en la distribución mediante su línea de intérprete.

El directorio de trabajo y la ruta del script se traducen con las reglas de WSL: `C:\Users\me\play` es `/mnt/c/Users/me/play`, y una ruta bajo `\\wsl$\<distro>` o `\\wsl.localhost\<distro>` es la ruta Linux que contiene. Una ruta que ninguna regla cubre se pregunta a `wslpath`. El script ve su ruta traducida como su propio nombre, su código de salida se informa como en Linux, y su salida estándar y su salida de error se mantienen separadas.

## Módulos de Python

ansible-core no funciona en Windows, así que el helper de Python se ejecuta en la distribución, con un intérprete Linux que tenga ansible-core 2.19.12. Pon en `VOLANT_PYTHON` su ruta Linux, como `/home/me/venv/bin/python3`, o `wsl:<distro>:<path>` para un intérprete de otra distribución. Sin `VOLANT_PYTHON`, Volant prueba el `python3` de la distribución. Un `python3` del `PATH` de Windows nunca se usa. El runtime gestionado todavía no se instala en Windows, y el Python de Ubuntu 22.04 es la 3.10, anterior a la 3.11 que necesita ansible-core 2.19.

El intérprete lee el código del helper desde un pipe: Windows limita una línea de comandos a 32.767 caracteres, y ese código es más largo. Las rutas que lee el helper se traducen con las reglas de arriba: los directorios del playbook y de los roles con sus `library/` y `module_utils/`, `ANSIBLE_CONFIG`, `ANSIBLE_COLLECTIONS_PATH` y cualquier otra variable `ANSIBLE_*` hecha de rutas de Windows (una lista entrada por entrada, unida con `:`), las variables de play que guardan una ruta del controlador, como `playbook_dir` y `role_path`, y el `src` de un plugin de acción. Tus variables `ANSIBLE_*` llegan al helper, y ninguna otra variable del controlador. Un archivo que el helper devuelve para subirlo se lee a través de `\\wsl.localhost\<distro>`.

El helper lee tu proyecto a través de `/mnt/<unidad>`, que es más lento que el disco propio de la distribución: en una máquina, leer así 1.500 archivos pequeños tardó 68 veces más que leerlos desde Windows. Mantén el intérprete y tus colecciones dentro de la distribución. Con la distribución ya en marcha, el helper arrancó y construyó `ping` en 0,4 a 0,5 segundos en esa máquina. Una ejecución posterior comprueba dentro de la distribución, en una sola llamada, los archivos con los que se construyó una [union guardada](/es/docs/internals/python/#la-caché-de-la-union).
