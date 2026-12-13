---
sourceHash: 85db844db76a
title: Volant sous Windows
description: Ce qu'un contrôleur Windows lance dans WSL, quelle distribution il choisit, et comment il distingue un script d'un fichier de données.
---

Un contrôleur Windows joint seul les hôtes Linux par `ssh`. Quelques éléments doivent tourner sur une machine Linux à côté de lui, et WSL est cette machine : les commandes qu'un playbook lance sur le contrôleur, et l'agent derrière `connection: local`. Une exécution qui n'a besoin d'aucun d'eux fonctionne sans WSL.

## Ce qui tourne dans WSL

- `lookup('pipe', ...)`, sous la forme `/bin/sh -c` dans la distribution.
- Un script d'inventaire, un script de mot de passe vault, et un `--vault-password-file` ou un `--connection-password-file` qui est un script.
- Un hôte local : `connection: local`, le `localhost` implicite et `delegate_to: localhost`. [`local` sur un contrôleur Windows](/fr/docs/hosts/connections/#local-sur-un-contrôleur-windows) le décrit.
- Le helper Python, qui construit les modules Python et lance les filtres, lookups et plugins d'action que seul ansible-core possède. [Modules Python](#modules-python) le décrit.
- `volant doc` et `volant config`, qui lancent les programmes d'ansible-core avec l'interpréteur du helper. Un argument qui est un chemin Windows est traduit.

Installez WSL avec `wsl --install`. Sans WSL, ou sans distribution installée, une tâche qui en a besoin échoue avec un message qui nomme ce qui avait besoin de WSL et comment l'installer, et l'exécution se termine avec le code 2. Un hôte local est injoignable à la place. Une exécution qui a besoin du helper Python s'arrête avec ce message avant sa première connexion.

## Quelle distribution

`VOLANT_WSL_DISTRO` nomme la distribution, puis `wsl_distro` dans la section `[volant]` d'`ansible.cfg`. Sans l'un ni l'autre, Volant prend celle que WSL marque par défaut, que `wsl -l -v` signale par un `*`. Un nom que WSL ne connaît pas échoue avec un message qui le dit.

Volant lance un programme avec `wsl.exe -d <distro> --cd <dir> -e <programme>`. Le programme tourne sous l'utilisateur par défaut de la distribution, sans shell de connexion, donc votre profil de shell n'est pas lu, et il ne reçoit aucune variable d'environnement du contrôleur. Une distribution arrêtée met 5 à 6 secondes à démarrer à sa première utilisation. Les appels suivants prennent environ un dixième de seconde.

## Où garder vos playbooks

Avec `volant.exe`, gardez le playbook, ses rôles et son inventaire sur un lecteur Windows. Un arbre gardé dans la distribution et donné sous la forme `\\wsl.localhost\<distro>\...` ou `\\wsl$\<distro>\...` fonctionne, mais Windows lit chacun de ses fichiers à travers le partage de fichiers de WSL, qui est lent pour beaucoup de petits fichiers. Sur une machine, un play avec quatre rôles a pris ainsi plusieurs secondes de plus que depuis un lecteur Windows.

Si vos playbooks vivent déjà dans la distribution, lancez-y la version Linux de Volant et gardez l'arbre sur le disque propre de la distribution. Les programmes dans WSL lisent un lecteur Windows à travers `/mnt/<drive>`, qui est lent pour eux de la même façon. Le [helper Python](#modules-python) lit aussi votre projet à travers `/mnt/<drive>`, gardez donc son interpréteur et vos collections dans la distribution.

## Scripts et chemins

Windows n'a pas de bit d'exécution, et WSL montre chaque fichier sous `/mnt/<lecteur>` comme exécutable, donc ni l'un ni l'autre ne distingue un script d'un fichier de données. Sous Windows, un fichier de mot de passe ou une source d'inventaire est exécuté quand ses deux premiers octets sont `#!`, et lu comme donnée sinon. ansible-core sous Linux décide d'après le bit d'exécution. Le script tourne dans la distribution par sa ligne d'interpréteur.

Le répertoire de travail et le chemin du script sont traduits selon les règles de WSL : `C:\Users\me\play` devient `/mnt/c/Users/me/play`, et un chemin sous `\\wsl$\<distro>` ou `\\wsl.localhost\<distro>` est le chemin Linux qu'il contient. Un chemin qu'aucune règle ne couvre est demandé à `wslpath`. Le script voit son chemin traduit comme son propre nom, son code de sortie est rapporté comme sous Linux, et sa sortie standard et sa sortie d'erreur restent séparées.

## Modules Python

ansible-core ne tourne pas sous Windows, donc le helper Python tourne dans la distribution, sous un interpréteur Linux qui a ansible-core 2.19.12. Cet interpréteur est le [runtime géré](#le-runtime-géré-dans-wsl) de Volant, installé dans la distribution au premier besoin ou par `volant runtime install`, comme sous Linux. `VOLANT_PYTHON` en désigne un autre par son chemin Linux, par exemple `/home/me/venv/bin/python3`, ou par `wsl:<distro>:<path>` pour un interpréteur d'une autre distribution. Après le runtime, Volant essaie le `python3` de la distribution. Un `python3` du `PATH` Windows n'est jamais utilisé. Le Python d'Ubuntu 22.04 est un 3.10, plus ancien que le 3.11 dont ansible-core 2.19 a besoin, et c'est pourquoi le runtime apporte le sien.

L'interpréteur lit le code du helper depuis un pipe : Windows limite une ligne de commande à 32 767 caractères, et ce code est plus long. Les chemins que lit le helper sont traduits selon les règles ci-dessus : les répertoires du playbook et des rôles avec leurs `library/` et `module_utils/`, `ANSIBLE_CONFIG`, `ANSIBLE_COLLECTIONS_PATH` et toute autre variable `ANSIBLE_*` faite de chemins Windows (une liste entrée par entrée, jointe par `:`), les variables de play qui contiennent un chemin du contrôleur comme `playbook_dir` et `role_path`, et le `src` d'un plugin d'action. Vos variables `ANSIBLE_*` parviennent au helper, et aucune autre variable du contrôleur. Un fichier que le helper renvoie pour l'envoyer à un hôte est lu à travers `\\wsl.localhost\<distro>`.

Le helper lit votre projet à travers `/mnt/<lecteur>`, plus lent que le disque propre de la distribution : sur une machine, lire ainsi 1 500 petits fichiers a pris 68 fois plus de temps que depuis Windows. Gardez l'interpréteur et vos collections dans la distribution. Avec la distribution déjà démarrée, le helper a démarré et construit `ping` en 0,4 à 0,5 seconde sur cette machine. Une exécution suivante vérifie dans la distribution, en un seul appel, les fichiers à partir desquels une [union conservée](/fr/docs/internals/python/#le-cache-de-lunion) a été construite. Ce même appel vérifie ce que Volant a appris du runtime lors d'une exécution précédente, qu'il garde dans `%LOCALAPPDATA%\volant\cache\wsl-runtime.json`. Une exécution dont l'union est conservée lance `wsl.exe` une fois avant sa première tâche, et une exécution qui construit son union le lance deux fois, dont une pour le helper. Si le runtime a changé ou a été supprimé depuis, Volant interroge à nouveau la distribution.

## Le runtime géré dans WSL

`volant runtime` agit sur le runtime de la distribution. Il se trouve dans `~/.local/share/volant/runtime` là-bas, ou dans `$XDG_DATA_HOME/volant/runtime` quand la distribution le définit, et occupe environ 155 Mo du disque de la distribution. Les téléchargements, les vérifications d'empreintes, le dépaquetage, l'installation par pip et le verrou d'installation tournent tous dans la distribution, avec ses `curl` ou `wget`, `tar` et `sha256sum` : Windows ne télécharge rien. Le build correspond à la bibliothèque C de la distribution, glibc ou musl, et à son architecture, avec les mêmes épinglages que sous Linux. Sur une machine, avec la distribution démarrée, une installation neuve a pris 5,4 secondes.

`volant runtime pack` écrit l'archive au chemin Windows que vous donnez, et `volant runtime install --from` en lit une depuis un chemin Windows. `volant runtime status` nomme la distribution et montre les chemins qu'elle contient. `--extras` installe ses jeux de wheels dans le runtime de la distribution ; un hôte WinRM ou PSRP demande donc ici aussi `volant runtime install --extras windows`. `--collections` installe dans le répertoire `collections` du runtime, dans la distribution : Volant le lit par `\\wsl.localhost\<distro>` et le helper le lit sur place. Sous Windows, un lien de l'archive d'une collection est installé comme une copie du fichier qu'il désigne, et un lien vers un répertoire est laissé de côté.

Une distribution sans `curl` ni `wget`, sans `tar`, avec un home qu'elle ne peut pas écrire ou un disque plein échoue avec le message du programme qui a échoué et le nom de la distribution. Pour supprimer le runtime, lancez `volant runtime remove --all`, ou supprimez `~/.local/share/volant/runtime` dans la distribution.
