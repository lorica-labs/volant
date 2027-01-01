---
title: Vault
description: How Volant reads Ansible Vault data, where it gets the passwords, and why they never leave the controller process.
---

Volant reads and writes the vault 1.1 and 1.2 formats of ansible-core 2.22.1. The results, error messages and exit codes match ansible-core.

## Where the passwords come from

| Source | Notes |
|---|---|
| `-J`, `--ask-vault-pass` | Asked on the terminal, echo off. |
| `--vault-password-file`, `--vault-pass-file` | A file, or an executable that prints the password. Repeatable. |
| `--vault-id LABEL@SOURCE` | The source is a file, an executable or `prompt`. Repeatable. |
| `[defaults] vault_password_file`, `vault_identity_list` | The same, from `ansible.cfg`. |
| `ANSIBLE_VAULT_PASSWORD_FILE`, `ANSIBLE_VAULT_IDENTITY_LIST` | The same, from the environment. |

Every password is tried on every vaulted value, whatever its label. `vault_id_match` (`ANSIBLE_VAULT_ID_MATCH`) changes that: only the password under the value's own label is tried. As in ansible-core, any value but an empty one turns it on, `0` and `False` included.

A password given without a label, and a `1.1` header, are under the label in `vault_identity` (`ANSIBLE_VAULT_IDENTITY`), `default` unless set.

## What is decrypted

- Inline `!vault` values in a playbook or a vars file. They load as ciphertext and decrypt when a template reads them. A decrypted value keeps the trust ansible-core gives it.
- Whole vaulted files: `vars_files`, `include_vars`, `group_vars` and `host_vars` files. A vaulted file that cannot be read fails with ansible-core's message.
- The `vault` and `unvault` filters, the `vault_encrypted` and `vaulted_file` tests, and the `unvault` lookup.
- A vaulted `src` of `copy`, `template` and `script`, and a vaulted archive of `unarchive`. The run decrypts it into a private temporary directory before the plugin reads it. `decrypt: false` on `copy` or `unarchive` keeps the ciphertext.

A `!vault` value that no secret opens fails the task that uses its content, with the three blocks ansible-core prints. `debug: var=x` exits 2, with the cause at the line where the value is written. Reading it is not a use: `is vault_encrypted` is true and `type_debug` gives `VaultExceptionMarker`, for a variable of the current host and for one read through `hostvars`. As in ansible-core, the `unvault` filter still opens such a value with a secret of its own, and a secret that does not open it fails with `Unable to decrypt` and the cause at the value.

## Secrets stay on the controller

A vault password lives in memory in the controller process. It is never written to a command line, to the environment of a child process, to a log, to a result or to the agent link. The connection and escalation passwords follow the same rule, and [Connections](/docs/hosts/connections/#connection-types) says how the SSH password reaches `ssh`.

Filters, tests and lookups that run in Python never see the vault password. The vault ones run in the controller process for that reason. See [Filters, tests and lookups that need Python](/docs/variables/templating/#filters-tests-and-lookups-that-need-python).

A value that came back from a managed host is never decrypted with the run's secrets, and never templated again. See [Values from hosts are never templated](/docs/variables/templating/#values-from-hosts-are-never-templated).

## Secrets are masked in the output

Like ansible-core 2.22, Volant replaces every secret it knows with `$REDACTED$` in everything the run prints: task lines, warnings, errors, `-v` lines, the `log_path` file and the results callback plugins receive. A secret is masked wherever it appears, inside a longer word as well, whatever its length. Variables keep the real value: a registered result, a `when` or an `assert` sees it unchanged.

These values are secrets:

- the text of a `!vault` value once it is decrypted, and every string and number of a vaulted file (vars files, `include_vars`, tasks files);
- the vault passwords, the connection and escalation passwords (`-k`, `-K`, `ansible_password`, `ansible_become_password`), the answer to a private `vars_prompt` and to a `pause` with `echo: false`;
- the value given to the `register_secret` filter, the secret and the text of the `vault` and `unvault` filters, and what the `unvault` and `password` lookups return;
- the value of a module option marked `no_log`, once the module has run. The result keeps that value;
- the value of an option marked `no_log` in a role's `meta/argument_specs.yml`, once the role's arguments are checked;
- each string under `secrets` in the files that `_ANSIBLE_SECRETS_INPUT_FILES` lists, separated by commas. A file holds `{version: 1, secrets: [...]}` in YAML or JSON, and an executable file is run and its output read instead. `volant playbook`, `volant adhoc` and `volant console` read them before they print anything, and a file they cannot read ends the run with ansible-core's error, which never shows a value.

The `mask_secrets` filter masks the secrets in a text built by hand: `{{ message | mask_secrets }}`, or `mask_secrets(mask_placeholder='***')` for another placeholder.

A value is masked from the moment it becomes a secret: a task name that shows a `no_log` option before its module runs prints it. A value derived from a secret, such as its base64 form, a hash or a part of it, is not masked. A short or common secret masks every place it appears: a vaulted `yes` turns every `yes` in the output into `$REDACTED$`.

## Encrypting and viewing files

`volant vault encrypt`, `decrypt` and `view` work on the same files as `ansible-vault`: a file encrypted by one is read by the other, with the default id and with a label.

- `encrypt` replaces each file with its vault text and `decrypt` with its plaintext. Both leave the result at mode `0600` and print nothing; on a terminal they say `Encryption successful` or `Decryption successful` on standard error. A file without a final newline comes back without one.
- The header is `$ANSIBLE_VAULT;1.1;AES256` for the id `default` and `$ANSIBLE_VAULT;1.2;AES256;LABEL` for another. `--vault-id LABEL@SOURCE` sets the label, and `vault_identity` sets it for a password given none. With more than one `--vault-id`, `--encrypt-vault-id` (or `vault_encrypt_identity`, `ANSIBLE_VAULT_ENCRYPT_IDENTITY`) picks the one that encrypts; without it the command exits 5.
- `--output FILE` writes there and leaves the source alone, `--output -` writes to standard output, and no file name, or `-`, reads standard input.
- `view` prints each file's plaintext. On a terminal it goes through the pager: `PAGER`, else `ANSIBLE_PAGER`, else `[defaults] pager`, else `less`.
- Without any password source the command asks for it. `encrypt` asks twice, as `New Vault password: ` and `Confirm New Vault password: `.
- Each encryption draws a random salt. `vault_encrypt_salt` (`ANSIBLE_VAULT_ENCRYPT_SALT`) fixes it, for `edit`, `rekey`, `encrypt_string` and the `vault` filter too.
- `-v` prints the configuration file in use and `-vv` the version. The extra lines of `-vvvv` are not printed.

## Creating, editing and rekeying files

`volant vault create`, `edit` and `rekey` work on the same files as `ansible-vault`.

- `create` takes one file name. It refuses with exit code 5 unless standard output is a terminal or `--skip-tty-check` is given, and with exit code 1 when the file exists. A missing directory is created, with a warning. The editor can leave the file empty: the result is a valid vault file holding an empty text.
- `edit` decrypts each file, opens the editor and encrypts the result with the secret that opened the file and the label it had. When the text did not change, the file is not rewritten. A changed file keeps its mode.
- The editor is `EDITOR`, else `ANSIBLE_EDITOR`, else `[defaults] editor`, else `vi`, split into words as a shell would split it, with the file name added. Its exit status is not looked at, as in ansible-vault.
- The editor works on a copy with mode `0600` in a private directory under `ANSIBLE_LOCAL_TEMP` (`[defaults] local_tmp`, else `~/.ansible/tmp`). The copy is overwritten and removed on every way out, including a failing editor and SIGTERM or SIGHUP. Ctrl-C goes to the editor.
- `rekey` decrypts each file with the old secrets and writes it again with the new one, keeping its mode. The new secret comes from `--new-vault-password-file`, from `--new-vault-id LABEL@SOURCE`, or from the prompts `New Vault password: ` and `Confirm New Vault password: `. It prints `Rekey successful` on standard error, whatever standard output is.

## Encrypting strings

`volant vault encrypt_string` turns a value into a `!vault |` block for a vars file. Every line of the ciphertext is indented by ten spaces, and each block ends with a newline:

```yaml
mykey: !vault |
          $ANSIBLE_VAULT;1.1;AES256
          66313561363937653234366564623639...
```

- `-n NAME` names the string at the same place and `--stdin-name NAME` names standard input. Without a name the block starts with `!vault |`. `--vault-id LABEL@SOURCE` gives a `1.2` header with the label.
- With no string, or with `-`, the text is read from standard input to its end. Empty input exits 5.
- With more than one string, standard error carries one comment line per string, and a note when there are fewer names than strings. Standard output holds only the blocks.
- `-p` asks for a variable name, then the string, which is not echoed unless `--show-input` is given. It cannot be combined with reading standard input.
- On a terminal, `Encryption successful` goes to standard error before the blocks.
- `--output FILE` writes the blocks to the file, at mode `0600`.

## Known gaps

- The `wrap_object` argument of the `vault` filter is refused as not supported yet. Its `salt` argument works as in Ansible: the same salt always gives the same text.
- At `-vvvvv`, `vault view`, `decrypt` and `rekey` do not print ansible-core's trace of each secret they try (`Trying secret FileVaultSecret(...) for vault_id=...`). The secrets are tried in the same order.

The [command line page](/docs/reference/cli/#vault) has the options.
