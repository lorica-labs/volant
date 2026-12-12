---
sourceHash: 34b2f5b61265
title: Feuille de route
description: Ce vers quoi travaille Volant, version par version, et où reprendre le travail.
---

Volant est en pré-alpha. Le [tableau de la feuille de route de Volant](https://github.com/orgs/lorica-labs/projects/1) contient le plan sous forme d'issues GitHub, regroupées par jalon. Chaque issue dit quoi construire, comment se comporte ansible-core 2.19.12, comment vérifier le résultat, et par où commencer dans le code : n'importe qui peut donc en prendre une. Le [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) consigne ce qui a réellement été livré.

## La suite

| Jalon | Ce qu'il apporte |
|---|---|
| [Travail interne](https://github.com/lorica-labs/volant/milestone/9) | Fonctions d'exécution plus courtes, tables déclaratives, consommation de mémoire |
| [Équipements réseau](https://github.com/lorica-labs/volant/milestone/8) | network_cli, netconf et httpapi, paramiko_ssh et les autres callbacks de sortie standard |
| [Contrôleur Windows](https://github.com/lorica-labs/volant/milestone/6) | `volant.exe`, le moteur sous Windows |
| [Hôtes Windows](https://github.com/lorica-labs/volant/milestone/7) | winrm, psrp, runas et les modules PowerShell |
| [Au-delà d'ansible-playbook](https://github.com/lorica-labs/volant/milestone/13) | Des fonctions facultatives qu'ansible-playbook n'a pas : planifier puis appliquer, reprendre une exécution, survivre à une connexion perdue, un flux d'événements documenté |

Déjà livré : la suite de commandes (`volant adhoc`, `vault`, `inventory` et les noms de commande `ansible-*`), le basculement sûr (enregistrer, rejouer et `volant.lock`), les connexions de conteneurs, et `volant galaxy`, `volant pull` et `volant console` en Rust. Le [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) dit quelle version a apporté chacun.

[Écarts de parité](https://github.com/lorica-labs/volant/milestone/12) liste les différences avec ansible-core trouvées jusqu'ici. Elles ne sont liées à aucune version, et chacune peut être corrigée à tout moment. [Écarts de parité, troisième passe](https://github.com/lorica-labs/volant/milestone/14) regroupe celles mesurées en octobre 2026 : un playbook qui donne sous Volant un autre résultat, un autre code de sortie ou une autre sortie.

## Prendre une issue

Commentez l'issue avant de commencer, pour que deux personnes ne fassent pas le même travail. `size/S` représente environ un jour, `size/M` quelques jours, `size/L` une semaine ou plus, et `good first issue` marque un début en douceur. [CONTRIBUTING.md](https://github.com/lorica-labs/volant/blob/main/CONTRIBUTING.md) couvre la mise en place et les vérifications.

Il manque quelque chose qui vous bloque ? [Ouvrez une demande de fonctionnalité](https://github.com/lorica-labs/volant/issues/new?template=feature.yml) ou lancez un fil dans les [Discussions](https://github.com/lorica-labs/volant/discussions).
