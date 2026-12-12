---
sourceHash: cc10251daf0d
title: Volant en Windows
description: Qué ejecuta un controlador Windows en WSL, qué distribución elige y cómo distingue un script de un archivo de datos.
---

Un controlador Windows llega por sí solo a los hosts Linux por `ssh`. Algunas cosas tienen que ejecutarse en una máquina Linux a su lado, y WSL es esa máquina: los comandos que un playbook ejecuta en el controlador y el agente detrás de `connection: local`. Una ejecución que no necesita ninguno de ellos funciona sin WSL.

## Qué se ejecuta en WSL

- `lookup('pipe', ...)`, como `/bin/sh -c` en la distribución.
- Un script de inventario, un script de contraseña de vault y un `--vault-password-file` o `--connection-password-file` que sea un script.
- Un host local: `connection: local`, el `localhost` implícito y `delegate_to: localhost`. [`local` en un controlador Windows](/es/docs/hosts/connections/#local-en-un-controlador-windows) lo describe.

Instala WSL con `wsl --install`. Sin WSL, o sin ninguna distribución instalada, una tarea que lo necesita falla con un mensaje que nombra qué necesitaba WSL y cómo instalarlo, y la ejecución termina con el código 2. Un host local queda inalcanzable en su lugar.

## Qué distribución

`VOLANT_WSL_DISTRO` nombra la distribución, después `wsl_distro` en la sección `[volant]` de `ansible.cfg`. Sin ninguno de los dos, Volant usa la que WSL marca como predeterminada, que `wsl -l -v` muestra con un `*`. Un nombre que WSL no conoce falla con un mensaje que lo dice.

Volant inicia un programa con `wsl.exe -d <distro> --cd <dir> -e <programa>`. El programa se ejecuta como el usuario predeterminado de la distribución, sin shell de inicio de sesión, así que no se lee tu perfil de shell, y no recibe ninguna variable de entorno del controlador. Una distribución que no está en marcha tarda de 5 a 6 segundos en arrancar en su primer uso. Las llamadas siguientes tardan una décima de segundo aproximadamente.

## Scripts y rutas

Windows no tiene bit de ejecución, y WSL muestra cada archivo bajo `/mnt/<unidad>` como ejecutable, así que ninguno de los dos distingue un script de un archivo de datos. En Windows, un archivo de contraseña o una fuente de inventario se ejecuta cuando sus dos primeros bytes son `#!`, y se lee como datos en otro caso. ansible-core en Linux decide por el bit de ejecución. El script se ejecuta en la distribución mediante su línea de intérprete.

El directorio de trabajo y la ruta del script se traducen con las reglas de WSL: `C:\Users\me\play` es `/mnt/c/Users/me/play`, y una ruta bajo `\\wsl$\<distro>` o `\\wsl.localhost\<distro>` es la ruta Linux que contiene. Una ruta que ninguna regla cubre se pregunta a `wslpath`. El script ve su ruta traducida como su propio nombre, su código de salida se informa como en Linux, y su salida estándar y su salida de error se mantienen separadas.
