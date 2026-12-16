---
sourceHash: a1087c63978b
title: "Passer la référence de compatibilité à ansible-core 2.22"
description: "Fiche de décision 0013."
sidebar:
  label: "0013 · Référence 2.22"
  order: 13
---

| Statut | Date |
|---|---|
| accepté | 2026-12-16 |

## Contexte

La [décision 0002](/fr/docs/decisions/0002-ansible-core-2-19-as-reference/) a pris ansible-core 2.19 comme référence et laissé le passage à une version plus récente à une décision ultérieure. ansible-core 2.22.1 est aujourd'hui la dernière version publiée. Le 2026-12-13, tous les enregistrements ont été refaits avec elle : 196 ont changé, et 234 des 741 tests de référence échouaient face à elle.

La [décision 0010](/fr/docs/decisions/0010-core-version-profiles/) prévoit un choix de version par projet. Ce choix n'a pas été réalisé, et tenir deux références à jour demande un second jeu d'enregistrements et un commutateur par différence.

## Décision

Volant reproduit le comportement d'ansible-core 2.22.1. Toute différence est un bug. Les enregistrements, la page de parité et le runtime géré utilisent tous cette version.

Il n'y a qu'une référence à la fois. Quand une nouvelle version mineure d'ansible-core sort, environ tous les six mois, la référence passe à celle-ci, et les notes de cette version de Volant le disent et listent ce qui change pour les utilisateurs.

Les profils restent un projet ([#928](https://github.com/lorica-labs/volant/issues/928)). Tant qu'ils n'existent pas, `core_version` vaut `2.22` dans `volant.lock`.

## Conséquences

- Un interpréteur désigné par `VOLANT_PYTHON` a besoin d'ansible-core 2.22, donc de Python 3.13. Le runtime géré a les deux.
- Un playbook qui dépend de ce que 2.20, 2.21 ou 2.22 a changé se comporte sous Volant comme sous ansible-core 2.22. L'annexe de la [décision 0010](/fr/docs/decisions/0010-core-version-profiles/) liste ces changements.
- Un `volant.lock` écrit pour 2.19 est signalé comme différent tant qu'il n'est pas réécrit, et un enregistrement d'ansible-core 2.19 se rejoue avec un avertissement : il est hors profil.
- Les chiffres de la [page performance](/fr/docs/project/performance/) ont été mesurés face à ansible-core 2.19.12 et le disent.
