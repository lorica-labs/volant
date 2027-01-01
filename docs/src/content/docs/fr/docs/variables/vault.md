---
sourceHash: 4d0e1e8e020c
title: Vault
description: Comment Volant lit les données d'Ansible Vault, d'où il tire les mots de passe, et pourquoi ils ne quittent jamais le processus du contrôleur.
---

Volant lit et écrit les formats vault 1.1 et 1.2 d'ansible-core 2.22.1. Les résultats, les messages d'erreur et les codes de sortie correspondent à ceux d'ansible-core.

## D'où viennent les mots de passe

| Source | Remarques |
|---|---|
| `-J`, `--ask-vault-pass` | Demandé sur le terminal, sans écho. |
| `--vault-password-file`, `--vault-pass-file` | Un fichier, ou un exécutable qui affiche le mot de passe. Répétable. |
| `--vault-id LABEL@SOURCE` | La source est un fichier, un exécutable ou `prompt`. Répétable. |
| `[defaults] vault_password_file`, `vault_identity_list` | La même chose, depuis `ansible.cfg`. |
| `ANSIBLE_VAULT_PASSWORD_FILE`, `ANSIBLE_VAULT_IDENTITY_LIST` | La même chose, depuis l'environnement. |

Chaque mot de passe est essayé sur chaque valeur chiffrée, quel que soit son label. `vault_id_match` (`ANSIBLE_VAULT_ID_MATCH`) change cela : seul le mot de passe placé sous le label de la valeur est essayé. Comme dans ansible-core, toute valeur non vide l'active, `0` et `False` compris.

Un mot de passe donné sans label, et un en-tête `1.1`, sont sous le label de `vault_identity` (`ANSIBLE_VAULT_IDENTITY`), `default` si rien n'est réglé.

## Ce qui est déchiffré

- Les valeurs `!vault` en ligne dans un playbook ou un fichier de variables. Elles se chargent sous forme chiffrée et se déchiffrent quand un modèle les lit. Une valeur déchiffrée garde la confiance qu'ansible-core lui accorde.
- Les fichiers entièrement chiffrés : `vars_files`, `include_vars`, et les fichiers `group_vars` et `host_vars`. Un fichier chiffré qui ne peut pas être lu échoue avec le message d'ansible-core.
- Les filtres `vault` et `unvault`, les tests `vault_encrypted` et `vaulted_file`, et le lookup `unvault`.
- Un `src` chiffré de `copy`, `template` et `script`, et une archive chiffrée d'`unarchive`. L'exécution la déchiffre dans un répertoire temporaire privé avant que le plugin ne la lise. `decrypt: false` sur `copy` ou `unarchive` garde le texte chiffré.

Une valeur `!vault` qu'aucun secret n'ouvre fait échouer la tâche qui utilise son contenu, avec les trois blocs qu'ansible-core affiche. `debug: var=x` se termine avec 2, avec la cause à la ligne où la valeur est écrite. La lire n'est pas l'utiliser : `is vault_encrypted` est vrai et `type_debug` donne `VaultExceptionMarker`, pour une variable de l'hôte courant comme pour une variable lue à travers `hostvars`. Comme dans ansible-core, le filtre `unvault` ouvre quand même une telle valeur avec son propre secret, et un secret qui ne l'ouvre pas échoue avec `Unable to decrypt` et la cause à la valeur.

## Les secrets restent sur le contrôleur

Un mot de passe vault vit en mémoire dans le processus du contrôleur. Il n'est jamais écrit dans une ligne de commande, dans l'environnement d'un processus fils, dans un journal, dans un résultat ni dans le lien avec l'agent. Les mots de passe de connexion et d'élévation de privilèges suivent la même règle, et [Connexions](/fr/docs/hosts/connections/#types-de-connexion) explique comment le mot de passe SSH parvient à `ssh`.

Les filtres, tests et lookups qui s'exécutent en Python ne voient jamais le mot de passe vault. Ceux de vault s'exécutent pour cette raison dans le processus du contrôleur. Voir [Filtres, tests et lookups qui nécessitent Python](/fr/docs/variables/templating/#filtres-tests-et-lookups-qui-nécessitent-python).

Une valeur revenue d'un hôte géré n'est jamais déchiffrée avec les secrets de l'exécution, et n'est jamais rendue de nouveau comme modèle. Voir [Les valeurs venues des hôtes ne sont jamais rendues comme modèles](/fr/docs/variables/templating/#les-valeurs-venues-des-hôtes-ne-sont-jamais-rendues-comme-modèles).

## Les secrets sont masqués dans la sortie

Comme ansible-core 2.22, Volant remplace chaque secret qu'il connaît par `$REDACTED$` dans tout ce que le run affiche : lignes de tâche, avertissements, erreurs, lignes de `-v`, fichier `log_path` et résultats que reçoivent les plugins de callback. Un secret est masqué partout où il apparaît, y compris au milieu d'un mot, quelle que soit sa longueur. Les variables gardent la vraie valeur : un résultat enregistré, un `when` ou un `assert` la voient telle quelle.

Ces valeurs sont des secrets :

- le texte d'une valeur `!vault` une fois déchiffrée, et chaque chaîne et chaque nombre d'un fichier chiffré (fichiers de variables, `include_vars`, fichiers de tâches) ;
- les mots de passe du vault, les mots de passe de connexion et d'élévation (`-k`, `-K`, `ansible_password`, `ansible_become_password`), la réponse à un `vars_prompt` privé et à un `pause` avec `echo: false` ;
- la valeur passée au filtre `register_secret`, le secret et le texte des filtres `vault` et `unvault`, et ce que renvoient les lookups `unvault` et `password` ;
- la valeur d'une option de module marquée `no_log`, une fois le module exécuté. Le résultat garde cette valeur ;
- la valeur d'une option marquée `no_log` dans le `meta/argument_specs.yml` d'un rôle, une fois les arguments du rôle vérifiés ;
- chaque chaîne sous `secrets` dans les fichiers que liste `_ANSIBLE_SECRETS_INPUT_FILES`, séparés par des virgules. Un fichier contient `{version: 1, secrets: [...]}` en YAML ou en JSON ; un fichier exécutable est lancé et sa sortie lue à sa place. `volant playbook`, `volant adhoc` et `volant console` les lisent avant d'afficher quoi que ce soit, et un fichier qu'ils ne peuvent pas lire arrête l'exécution avec l'erreur d'ansible-core, qui ne montre jamais de valeur.

Le filtre `mask_secrets` masque les secrets d'un texte construit à la main : `{{ message | mask_secrets }}`, ou `mask_secrets(mask_placeholder='***')` pour un autre texte de remplacement.

Une valeur est masquée à partir du moment où elle devient un secret : un nom de tâche qui montre une option `no_log` avant que son module tourne l'affiche. Une valeur dérivée d'un secret, comme sa forme base64, un hash ou un morceau, n'est pas masquée. Un secret court ou courant masque chaque endroit où il apparaît : un `yes` chiffré change chaque `yes` de la sortie en `$REDACTED$`.

## Chiffrer et afficher des fichiers

`volant vault encrypt`, `decrypt` et `view` travaillent sur les mêmes fichiers qu'`ansible-vault` : un fichier chiffré par l'un est lu par l'autre, avec l'id par défaut comme avec un label.

- `encrypt` remplace chaque fichier par son texte vault et `decrypt` par son texte en clair. Les deux laissent le résultat en mode `0600` et n'affichent rien ; sur un terminal, ils écrivent `Encryption successful` ou `Decryption successful` sur l'erreur standard. Un fichier sans saut de ligne final revient sans saut de ligne.
- L'en-tête est `$ANSIBLE_VAULT;1.1;AES256` pour l'id `default` et `$ANSIBLE_VAULT;1.2;AES256;LABEL` pour un autre. `--vault-id LABEL@SOURCE` fixe le label, et `vault_identity` le fixe pour un mot de passe qui n'en a pas. Avec plusieurs `--vault-id`, `--encrypt-vault-id` (ou `vault_encrypt_identity`, `ANSIBLE_VAULT_ENCRYPT_IDENTITY`) choisit celui qui chiffre ; sans lui, la commande sort avec le code 5.
- `--output FILE` écrit à cet endroit et laisse la source intacte, `--output -` écrit sur la sortie standard, et sans nom de fichier, ou avec `-`, la commande lit l'entrée standard.
- `view` affiche le texte en clair de chaque fichier. Sur un terminal, il passe par le pager : `PAGER`, sinon `ANSIBLE_PAGER`, sinon `[defaults] pager`, sinon `less`.
- Sans aucune source de mot de passe, la commande le demande. `encrypt` le demande deux fois, comme `New Vault password: ` et `Confirm New Vault password: `.
- Chaque chiffrement tire un sel aléatoire. `vault_encrypt_salt` (`ANSIBLE_VAULT_ENCRYPT_SALT`) le fixe, y compris pour `edit`, `rekey`, `encrypt_string` et le filtre `vault`.
- `-v` affiche le fichier de configuration utilisé et `-vv` la version. Les lignes supplémentaires de `-vvvv` ne sont pas affichées.

## Créer, modifier et rechiffrer des fichiers

`volant vault create`, `edit` et `rekey` travaillent sur les mêmes fichiers qu'`ansible-vault`.

- `create` prend un seul nom de fichier. Il refuse avec le code de sortie 5 sauf si la sortie standard est un terminal ou si `--skip-tty-check` est donné, et avec le code de sortie 1 quand le fichier existe. Un répertoire manquant est créé, avec un avertissement. L'éditeur peut laisser le fichier vide : le résultat est un fichier vault valide qui contient un texte vide.
- `edit` déchiffre chaque fichier, ouvre l'éditeur et chiffre le résultat avec le secret qui a ouvert le fichier et le label qu'il avait. Quand le texte n'a pas changé, le fichier n'est pas réécrit. Un fichier modifié garde son mode.
- L'éditeur est `EDITOR`, sinon `ANSIBLE_EDITOR`, sinon `[defaults] editor`, sinon `vi`, découpé en mots comme le ferait un shell, avec le nom du fichier ajouté. Son statut de sortie n'est pas regardé, comme dans ansible-vault.
- L'éditeur travaille sur une copie en mode `0600` dans un répertoire privé sous `ANSIBLE_LOCAL_TEMP` (`[defaults] local_tmp`, sinon `~/.ansible/tmp`). La copie est écrasée puis supprimée à chaque sortie, y compris avec un éditeur en échec et avec SIGTERM ou SIGHUP. Ctrl-C va à l'éditeur.
- `rekey` déchiffre chaque fichier avec les anciens secrets et le réécrit avec le nouveau, en gardant son mode. Le nouveau secret vient de `--new-vault-password-file`, de `--new-vault-id LABEL@SOURCE`, ou des invites `New Vault password: ` et `Confirm New Vault password: `. Il affiche `Rekey successful` sur l'erreur standard, quelle que soit la sortie standard.

## Chiffrer des chaînes

`volant vault encrypt_string` transforme une valeur en bloc `!vault |` pour un fichier de variables. Chaque ligne du texte chiffré est indentée de dix espaces, et chaque bloc se termine par un saut de ligne :

```yaml
mykey: !vault |
          $ANSIBLE_VAULT;1.1;AES256
          66313561363937653234366564623639...
```

- `-n NAME` nomme la chaîne placée au même rang et `--stdin-name NAME` nomme l'entrée standard. Sans nom, le bloc commence par `!vault |`. `--vault-id LABEL@SOURCE` donne un en-tête `1.2` avec le label.
- Sans chaîne, ou avec `-`, le texte est lu sur l'entrée standard jusqu'à la fin. Une entrée vide sort avec le code 5.
- Avec plus d'une chaîne, l'erreur standard porte une ligne de commentaire par chaîne, et une note quand il y a moins de noms que de chaînes. La sortie standard ne contient que les blocs.
- `-p` demande un nom de variable, puis la chaîne, qui n'est pas affichée à la frappe sauf si `--show-input` est donné. Il ne peut pas être combiné avec la lecture de l'entrée standard.
- Sur un terminal, `Encryption successful` va sur l'erreur standard avant les blocs.
- `--output FILE` écrit les blocs dans le fichier, en mode `0600`.

## Limites connues

- L'argument `wrap_object` du filtre `vault` est refusé comme non encore pris en charge. Son argument `salt` fonctionne comme dans Ansible : le même sel donne toujours le même texte.
- À `-vvvvv`, `vault view`, `decrypt` et `rekey` n'affichent pas la trace d'ansible-core pour chaque secret essayé (`Trying secret FileVaultSecret(...) for vault_id=...`). Les secrets sont essayés dans le même ordre.

La [page de la ligne de commande](/fr/docs/reference/cli/#vault) donne les options.
