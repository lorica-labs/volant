---
sourceHash: 974cbfe1dd53
title: Maintenance et pérennité
description: À quel rythme Volant sort, quelle version d'ansible-core il suit, et ce que deviennent vos playbooks si vous partez ou si le projet s'arrête.
---

Cette page dit sur quoi vous pouvez compter si vous lancez vos playbooks avec Volant, et ce que coûte un retour à `ansible-playbook`.

## Qui travaille dessus

Volant a un mainteneur et un contributeur extérieur régulier. Chaque changement, ceux du mainteneur compris, passe par une pull request et toute la CI avant d'arriver sur `main`. Accueillir un second mainteneur avec le droit de fusion est un objectif pour 2027.

## À quel rythme il sort

Volant est en bêta. Treize versions sont sorties entre septembre et décembre 2026. Chacune est préparée par release-plz et construite par cargo-dist, avec un fichier de sommes de contrôle et une attestation de provenance pour chaque archive. Le [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) dit ce que chaque version a changé.

Avant qu'un changement soit fusionné, la CI lance la suite de tests sur Linux et macOS, exécute des playbooks en SSH sur de vrais conteneurs, construit le contrôleur statique musl et compare la sortie du moteur avec des enregistrements faits sous ansible-core. La page [Tests](/fr/docs/project/tests/) décrit chacune de ces étapes.

Tant que Volant est en bêta, une option de ligne de commande ou un réglage `[volant]` peut encore changer d'une version à l'autre, et le changelog le signale. Un playbook qui donne un autre résultat sous Volant que sous `ansible-playbook` est un bug, quelle que soit la version.

## Quelle version d'ansible-core il suit

Chaque comportement est mesuré contre ansible-core 2.22.1, et la [matrice de support](/fr/docs/reference/parity/) montre le résultat ligne par ligne. Quand une nouvelle version mineure d'ansible-core sort, une nouvelle version de Volant passe à celle-ci, et ses notes disent ce qui change ([décision 0013](/fr/docs/decisions/0013-ansible-core-2-22-as-reference/)). Pour garder le comportement avec lequel un projet a été testé, restez sur la version de Volant qui l'a testé : [`volant lock`](/fr/docs/reference/cli/lock/) l'enregistre. Un choix de version par projet est prévu ([décision 0010](/fr/docs/decisions/0010-core-version-profiles/)) mais n'existe pas encore.

## Revenir à ansible-playbook

Vos playbooks, rôles, inventaires et votre `ansible.cfg` restent de simples fichiers Ansible. Volant n'ajoute aucune syntaxe à lui, et ansible-core ignore une section `[volant]` dans `ansible.cfg` : tout ce qui tourne sous Volant tourne aussi sous `ansible-playbook`.

Volant n'écrit de fichiers dans un projet que si vous le lui demandez : `volant.lock` quand vous lancez [`volant lock`](/fr/docs/reference/cli/lock/), et des enregistrements de runs quand vous activez le [callback d'enregistrement](/fr/docs/start/switch-without-risk/). Les deux peuvent être supprimés.

Si vous avez installé les [noms de commande `ansible-*`](/fr/docs/start/ansible-command-names/), `volant shims remove` les retire et vos scripts retrouvent ansible-core. Il n'y a rien d'autre à défaire.

## Si le projet s'arrête

Volant est sous GPL-3.0-or-later. Le code source, les crates publiées sur crates.io et les archives des versions restent disponibles, et chacun peut forker le code, le construire avec `cargo build` et publier ses propres versions. Comme vos playbooks n'ont jamais dépendu de Volant, le pire cas est celui décrit plus haut : vous relancez `ansible-playbook`.

## Sécurité et aide

Signalez une vulnérabilité comme l'explique [SECURITY.md](https://github.com/lorica-labs/volant/blob/main/SECURITY.md), pas dans une issue publique. Pour aider, lancez [`volant check`](/fr/docs/reference/cli/check/) sur votre propre dépôt et ouvrez une issue pour tout playbook qui se comporte autrement, ou prenez une issue de la [feuille de route](/fr/docs/project/roadmap/).
