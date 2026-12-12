---
sourceHash: cc10251daf0d
title: Volant sous Windows
description: Ce qu'un contrôleur Windows lance dans WSL, quelle distribution il choisit, et comment il distingue un script d'un fichier de données.
---

Un contrôleur Windows joint seul les hôtes Linux par `ssh`. Quelques éléments doivent tourner sur une machine Linux à côté de lui, et WSL est cette machine : les commandes qu'un playbook lance sur le contrôleur, et l'agent derrière `connection: local`. Une exécution qui n'a besoin d'aucun d'eux fonctionne sans WSL.

## Ce qui tourne dans WSL

- `lookup('pipe', ...)`, sous la forme `/bin/sh -c` dans la distribution.
- Un script d'inventaire, un script de mot de passe vault, et un `--vault-password-file` ou un `--connection-password-file` qui est un script.
- Un hôte local : `connection: local`, le `localhost` implicite et `delegate_to: localhost`. [`local` sur un contrôleur Windows](/fr/docs/hosts/connections/#local-sur-un-contrôleur-windows) le décrit.

Installez WSL avec `wsl --install`. Sans WSL, ou sans distribution installée, une tâche qui en a besoin échoue avec un message qui nomme ce qui avait besoin de WSL et comment l'installer, et l'exécution se termine avec le code 2. Un hôte local est injoignable à la place.

## Quelle distribution

`VOLANT_WSL_DISTRO` nomme la distribution, puis `wsl_distro` dans la section `[volant]` d'`ansible.cfg`. Sans l'un ni l'autre, Volant prend celle que WSL marque par défaut, que `wsl -l -v` signale par un `*`. Un nom que WSL ne connaît pas échoue avec un message qui le dit.

Volant lance un programme avec `wsl.exe -d <distro> --cd <dir> -e <programme>`. Le programme tourne sous l'utilisateur par défaut de la distribution, sans shell de connexion, donc votre profil de shell n'est pas lu, et il ne reçoit aucune variable d'environnement du contrôleur. Une distribution arrêtée met 5 à 6 secondes à démarrer à sa première utilisation. Les appels suivants prennent environ un dixième de seconde.

## Scripts et chemins

Windows n'a pas de bit d'exécution, et WSL montre chaque fichier sous `/mnt/<lecteur>` comme exécutable, donc ni l'un ni l'autre ne distingue un script d'un fichier de données. Sous Windows, un fichier de mot de passe ou une source d'inventaire est exécuté quand ses deux premiers octets sont `#!`, et lu comme donnée sinon. ansible-core sous Linux décide d'après le bit d'exécution. Le script tourne dans la distribution par sa ligne d'interpréteur.

Le répertoire de travail et le chemin du script sont traduits selon les règles de WSL : `C:\Users\me\play` devient `/mnt/c/Users/me/play`, et un chemin sous `\\wsl$\<distro>` ou `\\wsl.localhost\<distro>` est le chemin Linux qu'il contient. Un chemin qu'aucune règle ne couvre est demandé à `wslpath`. Le script voit son chemin traduit comme son propre nom, son code de sortie est rapporté comme sous Linux, et sa sortie standard et sa sortie d'erreur restent séparées.
