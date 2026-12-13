---
sourceHash: 85db844db76a
title: Volant en Windows
description: Qué ejecuta un controlador Windows en WSL, qué distribución elige y cómo distingue un script de un archivo de datos.
---

Un controlador Windows llega por sí solo a los hosts Linux por `ssh`. Algunas cosas tienen que ejecutarse en una máquina Linux a su lado, y WSL es esa máquina: los comandos que un playbook ejecuta en el controlador y el agente detrás de `connection: local`. Una ejecución que no necesita ninguno de ellos funciona sin WSL.

## Qué se ejecuta en WSL

- `lookup('pipe', ...)`, como `/bin/sh -c` en la distribución.
- Un script de inventario, un script de contraseña de vault y un `--vault-password-file` o `--connection-password-file` que sea un script.
- Un host local: `connection: local`, el `localhost` implícito y `delegate_to: localhost`. [`local` en un controlador Windows](/es/docs/hosts/connections/#local-en-un-controlador-windows) lo describe.
- El helper de Python, que construye los módulos de Python y ejecuta los filtros, lookups y plugins de acción que solo tiene ansible-core. [Módulos de Python](#módulos-de-python) lo describe.
- `volant doc` y `volant config`, que ejecutan los programas de ansible-core con el intérprete del helper. Un argumento que es una ruta de Windows se traduce.

Instala WSL con `wsl --install`. Sin WSL, o sin ninguna distribución instalada, una tarea que lo necesita falla con un mensaje que nombra qué necesitaba WSL y cómo instalarlo, y la ejecución termina con el código 2. Un host local queda inalcanzable en su lugar. Una ejecución que necesita el helper de Python se detiene con ese mensaje antes de su primera conexión.

## Qué distribución

`VOLANT_WSL_DISTRO` nombra la distribución, después `wsl_distro` en la sección `[volant]` de `ansible.cfg`. Sin ninguno de los dos, Volant usa la que WSL marca como predeterminada, que `wsl -l -v` muestra con un `*`. Un nombre que WSL no conoce falla con un mensaje que lo dice.

Volant inicia un programa con `wsl.exe -d <distro> --cd <dir> -e <programa>`. El programa se ejecuta como el usuario predeterminado de la distribución, sin shell de inicio de sesión, así que no se lee tu perfil de shell, y no recibe ninguna variable de entorno del controlador. Una distribución que no está en marcha tarda de 5 a 6 segundos en arrancar en su primer uso. Las llamadas siguientes tardan una décima de segundo aproximadamente.

## Dónde guardar tus playbooks

Con `volant.exe`, guarda el playbook, sus roles y su inventario en una unidad de Windows. Un árbol guardado dentro de la distribución y dado como `\\wsl.localhost\<distro>\...` o `\\wsl$\<distro>\...` funciona, pero Windows lee cada uno de sus archivos a través del recurso compartido de archivos de WSL, que es lento con muchos archivos pequeños. En una máquina, un play con cuatro roles tardó así varios segundos más que desde una unidad de Windows.

Si tus playbooks ya viven dentro de la distribución, ejecuta allí la compilación de Linux de Volant y deja el árbol en el disco propio de la distribución. Los programas dentro de WSL leen una unidad de Windows a través de `/mnt/<drive>`, que es lento para ellos de la misma manera. El [helper de Python](#módulos-de-python) también lee tu proyecto a través de `/mnt/<drive>`, así que mantén su intérprete y tus colecciones dentro de la distribución.

## Scripts y rutas

Windows no tiene bit de ejecución, y WSL muestra cada archivo bajo `/mnt/<unidad>` como ejecutable, así que ninguno de los dos distingue un script de un archivo de datos. En Windows, un archivo de contraseña o una fuente de inventario se ejecuta cuando sus dos primeros bytes son `#!`, y se lee como datos en otro caso. ansible-core en Linux decide por el bit de ejecución. El script se ejecuta en la distribución mediante su línea de intérprete.

El directorio de trabajo y la ruta del script se traducen con las reglas de WSL: `C:\Users\me\play` es `/mnt/c/Users/me/play`, y una ruta bajo `\\wsl$\<distro>` o `\\wsl.localhost\<distro>` es la ruta Linux que contiene. Una ruta que ninguna regla cubre se pregunta a `wslpath`. El script ve su ruta traducida como su propio nombre, su código de salida se informa como en Linux, y su salida estándar y su salida de error se mantienen separadas.

## Módulos de Python

ansible-core no funciona en Windows, así que el helper de Python se ejecuta en la distribución, con un intérprete Linux que tenga ansible-core 2.19.12. Ese intérprete es el [runtime gestionado](#el-runtime-gestionado-en-wsl) de Volant, que se instala en la distribución la primera vez que hace falta o con `volant runtime install`, como en Linux. `VOLANT_PYTHON` indica otro por su ruta Linux, como `/home/me/venv/bin/python3`, o como `wsl:<distro>:<path>` para un intérprete de otra distribución. Después del runtime, Volant prueba el `python3` de la distribución. Un `python3` del `PATH` de Windows nunca se usa. El Python de Ubuntu 22.04 es la 3.10, anterior a la 3.11 que necesita ansible-core 2.19, y por eso el runtime trae el suyo.

El intérprete lee el código del helper desde un pipe: Windows limita una línea de comandos a 32.767 caracteres, y ese código es más largo. Las rutas que lee el helper se traducen con las reglas de arriba: los directorios del playbook y de los roles con sus `library/` y `module_utils/`, `ANSIBLE_CONFIG`, `ANSIBLE_COLLECTIONS_PATH` y cualquier otra variable `ANSIBLE_*` hecha de rutas de Windows (una lista entrada por entrada, unida con `:`), las variables de play que guardan una ruta del controlador, como `playbook_dir` y `role_path`, y el `src` de un plugin de acción. Tus variables `ANSIBLE_*` llegan al helper, y ninguna otra variable del controlador. Un archivo que el helper devuelve para subirlo se lee a través de `\\wsl.localhost\<distro>`.

El helper lee tu proyecto a través de `/mnt/<unidad>`, que es más lento que el disco propio de la distribución: en una máquina, leer así 1.500 archivos pequeños tardó 68 veces más que leerlos desde Windows. Mantén el intérprete y tus colecciones dentro de la distribución. Con la distribución ya en marcha, el helper arrancó y construyó `ping` en 0,4 a 0,5 segundos en esa máquina. Una ejecución posterior comprueba dentro de la distribución, en una sola llamada, los archivos con los que se construyó una [union guardada](/es/docs/internals/python/#la-caché-de-la-union). Esa misma llamada comprueba lo que Volant supo del runtime en una ejecución anterior, que guarda en `%LOCALAPPDATA%\volant\cache\wsl-runtime.json`. Una ejecución con la union guardada arranca `wsl.exe` una vez antes de su primera tarea, y una que construye su union lo arranca dos veces, una de ellas para el helper. Si el runtime cambió o se eliminó desde entonces, Volant vuelve a preguntar a la distribución.

## El runtime gestionado en WSL

`volant runtime` actúa sobre el runtime de la distribución. Vive allí en `~/.local/share/volant/runtime`, o en `$XDG_DATA_HOME/volant/runtime` cuando la distribución lo define, y ocupa unos 155 MB del disco de la distribución. Las descargas, las comprobaciones de hash, el desempaquetado, la instalación con pip y el bloqueo de instalación se ejecutan todos en la distribución, con sus `curl` o `wget`, `tar` y `sha256sum`: Windows no descarga nada. La compilación corresponde a la biblioteca C de la distribución, glibc o musl, y a su arquitectura, con los mismos pines que en Linux. En una máquina, con la distribución ya en marcha, una instalación nueva tardó 5,4 segundos.

`volant runtime pack` escribe el archivo en la ruta de Windows que indiques, y `volant runtime install --from` lee uno desde una ruta de Windows. `volant runtime status` nombra la distribución y muestra las rutas que contiene. `--extras` instala sus conjuntos de wheels en el runtime de la distribución, así que un host WinRM o PSRP también necesita `volant runtime install --extras windows` aquí. `--collections` instala en el directorio `collections` del runtime, dentro de la distribución: Volant lo lee a través de `\\wsl.localhost\<distro>` y el helper lo lee en su sitio. En Windows, un enlace del archivo de una colección se instala como copia del fichero al que apunta, y un enlace a un directorio se omite.

Una distribución sin `curl` ni `wget`, sin `tar`, con un home en el que no puede escribir o con el disco lleno falla con el mensaje del programa que falló y el nombre de la distribución. Para eliminar el runtime, ejecuta `volant runtime remove --all`, o borra `~/.local/share/volant/runtime` dentro de la distribución.
