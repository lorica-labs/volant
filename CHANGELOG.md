# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0-beta.7](https://github.com/lorica-labs/volant/compare/v0.1.0-beta.6...v0.1.0-beta.7) - 2027-01-02

### Added

- *(galaxy)* build a collection from its manifest directives ([#2167](https://github.com/lorica-labs/volant/pull/2167))
- *(galaxy)* write a role skeleton with role init ([#2165](https://github.com/lorica-labs/volant/pull/2165))

### Fixed

- keep the type of a date in set_fact ([#2203](https://github.com/lorica-labs/volant/pull/2203))
- refuse role dependencies that are not a list ([#2201](https://github.com/lorica-labs/volant/pull/2201))
- keep the vars of a block around an include below facts ([#2193](https://github.com/lorica-labs/volant/pull/2193))
- print an include's own result in minimal and oneline ([#2179](https://github.com/lorica-labs/volant/pull/2179))
- end a directory's name with a slash in a built collection ([#2197](https://github.com/lorica-labs/volant/pull/2197))
- pass --ignore-certs to the git clone of a role ([#2196](https://github.com/lorica-labs/volant/pull/2196))
- refuse the keywords an include does not take ([#2178](https://github.com/lorica-labs/volant/pull/2178))
- read past a vault value no secret opens ([#2191](https://github.com/lorica-labs/volant/pull/2191))
- give a role imported by a role its variables ([#2172](https://github.com/lorica-labs/volant/pull/2172))
- decrypt the vaulted files of a copied directory ([#2185](https://github.com/lorica-labs/volant/pull/2185))
- word a vaulted role meta file that cannot be read ([#2188](https://github.com/lorica-labs/volant/pull/2188))
- warn when a template reads a deprecated value ([#2190](https://github.com/lorica-labs/volant/pull/2190))
- name a copy's temporary source as ansible does ([#2183](https://github.com/lorica-labs/volant/pull/2183))
- keep TOML date types and show plugins earlier variables ([#2189](https://github.com/lorica-labs/volant/pull/2189))
- fail and configure modules when their task runs ([#2170](https://github.com/lorica-labs/volant/pull/2170))
- run an include once when its vars differ per host ([#2152](https://github.com/lorica-labs/volant/pull/2152))
- run a handler notified by a later one ([#2171](https://github.com/lorica-labs/volant/pull/2171))
- print the task path above a failed loop's summary ([#2169](https://github.com/lorica-labs/volant/pull/2169))
- match ansible-core on secrets read by templates ([#2176](https://github.com/lorica-labs/volant/pull/2176))
- report unreadable vault files as ansible does ([#2177](https://github.com/lorica-labs/volant/pull/2177))
- ask --step per host under free and redo with the edited arguments ([#2166](https://github.com/lorica-labs/volant/pull/2166))
- *(config)* read an empty environment variable as ansible-core does ([#2164](https://github.com/lorica-labs/volant/pull/2164))
- run the last handler of a role used twice ([#2149](https://github.com/lorica-labs/volant/pull/2149))
- let a role's handler answer to its prefixed topic ([#2124](https://github.com/lorica-labs/volant/pull/2124))
- *(galaxy)* print the version without a subcommand ([#2157](https://github.com/lorica-labs/volant/pull/2157))
- keep a module's temporary files under remote_tmp ([#2130](https://github.com/lorica-labs/volant/pull/2130))
- read file=x.yml in include_tasks and import_tasks ([#2110](https://github.com/lorica-labs/volant/pull/2110))
- check galaxy archive paths and names ([#2144](https://github.com/lorica-labs/volant/pull/2144))
- run every unnamed handler that listens for a topic ([#2109](https://github.com/lorica-labs/volant/pull/2109))
- give vault client scripts their vault id ([#2104](https://github.com/lorica-labs/volant/pull/2104))
- look for ansible.cfg where ANSIBLE_CONFIG says ([#2123](https://github.com/lorica-labs/volant/pull/2123))
- run the whole of a role used twice ([#2103](https://github.com/lorica-labs/volant/pull/2103))

## [0.1.0-beta.6](https://github.com/lorica-labs/volant/compare/v0.1.0-beta.5...v0.1.0-beta.6) - 2026-12-29

This release fixes differences with ansible-core 2.22.1 that were left in 0.1.0-beta.5.

### Breaking changes

- A task fails when its module returns text that is not UTF-8, such as a command that prints Latin-1, as under ansible-core. `failed_when: false` does not rescue it. Set `ANSIBLE_MODULE_STRICT_UTF8_RESPONSE=false` to let the task pass: each run of invalid bytes then reads `?` ([#2080](https://github.com/lorica-labs/volant/pull/2080))
- `auto_legacy` and `auto_legacy_silent` are read as the path of an interpreter, so a task that runs in Python fails with `The module interpreter 'auto_legacy' was not found.` Use `auto` or `auto_silent` ([#2079](https://github.com/lorica-labs/volant/pull/2079))
- The `vault` and `unvault` filters refuse `vaultid`, and any other keyword they do not take. Use `vault_id` ([#2079](https://github.com/lorica-labs/volant/pull/2079))

### Added

- run a collection's playbook by its name, as in `volant playbook acme.demo.site` or `import_playbook: acme.demo.site`. It comes before a local file of the same name ([#2084](https://github.com/lorica-labs/volant/pull/2084))

### Fixed

- give action plugins the password of `-k`, `-K`, their password files or the host's variables when they ask for the connection or become password. They got `None` ([#2075](https://github.com/lorica-labs/volant/pull/2075))
- let `changed_when`, `failed_when`, `until` and `break_when` read the variables that the task's own action plugin set with `register_host_variables`. Volant could say `ok` where ansible-core says `changed` ([#2073](https://github.com/lorica-labs/volant/pull/2073))
- list in a registered result the deprecation of a fact read as `ansible_<name>`, of `vars` and of `play_hosts`, and print the warning from every condition and from `assert` ([#2073](https://github.com/lorica-labs/volant/pull/2073))
- say `Unknown error.` when a failed task's `msg` is false, zero, empty or null ([#2074](https://github.com/lorica-labs/volant/pull/2074))
- show the shell's own message when a `become_exe` does not exist or cannot run over a local connection ([#2074](https://github.com/lorica-labs/volant/pull/2074))
- list the keys of a `command` result in ansible-core's order when the program cannot start or `chdir` cannot be entered ([#2076](https://github.com/lorica-labs/volant/pull/2076))
- leave the arguments of a refused `vault`, `unvault`, `register_secret` or `mask_secrets` call out of the masked secrets. Their text became `$REDACTED$` in the rest of the output ([#2079](https://github.com/lorica-labs/volant/pull/2079))
- look in the playbook's collection first for the short names of modules and roles, when the playbook is inside an installed collection ([#2084](https://github.com/lorica-labs/volant/pull/2084))
- run local Python modules when a shell wrapper named `ansible-playbook` comes first on `PATH`. They failed with `/bin/sh could not start a python server` ([#2082](https://github.com/lorica-labs/volant/pull/2082))

## [0.1.0-beta.5](https://github.com/lorica-labs/volant/compare/v0.1.0-beta.4...v0.1.0-beta.5) - 2026-12-19

Volant now follows ansible-core 2.22.1. Until 0.1.0-beta.4 it followed 2.19.12. A playbook that relies on what ansible-core 2.20, 2.21 or 2.22 changed behaves as it does under 2.22.1. The [compatibility page](https://volant.sh/docs/start/compatibility/) lists the known differences.

### Breaking changes

- Volant runs with ansible-core 2.22 only, which needs Python 3.13 or later on the controller. An interpreter of your own with another series stops the run before its first task. The managed runtime has both ([#1953](https://github.com/lorica-labs/volant/pull/1953), [#2022](https://github.com/lorica-labs/volant/pull/2022))
- Modules that run in Python need Python 3.9 or later on the host. ansible-core 2.19 accepted 3.8 ([#1953](https://github.com/lorica-labs/volant/pull/1953), [#2028](https://github.com/lorica-labs/volant/pull/2028))
- The `paramiko_ssh` connection is gone: ansible-core 2.21 removed it. A task that uses it fails with `the connection plugin 'paramiko_ssh' was not found`. Use `ssh`, and rename each `ansible_paramiko_<name>` variable to `ansible_ssh_<name>` ([#1990](https://github.com/lorica-labs/volant/pull/1990))
- `failed_when: false` no longer rescues an error the action raises, such as a `copy` whose source is missing or a template that does not render. Use `ignore_errors` or a `rescue`. A command that exits 1 is still judged by `failed_when` ([#2016](https://github.com/lorica-labs/volant/pull/2016))
- Results have no `invocation` key unless `inject_invocation` is on, and leave out keys that have no value, such as `"rc": null`. Tools that read the `json` callback or registered results may need a change ([#1978](https://github.com/lorica-labs/volant/pull/1978), [#2037](https://github.com/lorica-labs/volant/pull/2037))
- A result keeps the real value of a module's `no_log` option, where it had `VALUE_SPECIFIED_IN_NO_LOG_PARAMETER`. The output masks it, but a task that writes a registered result to a file writes the value ([#1968](https://github.com/lorica-labs/volant/pull/1968))
- A failed command's message is `The command exited with a non-zero return code.` Errors in `when`, `until`, `changed_when`, `failed_when` and `break_when` are worded differently too ([#1965](https://github.com/lorica-labs/volant/pull/1965))
- `tasks_from`, `vars_from`, `defaults_from` and `handlers_from` on an entry of `roles:` or `dependencies:` no longer choose a file, and the role runs `main`. If the role has no directory for the file they name, the role fails. `include_role` and `import_role` still choose the file ([#2025](https://github.com/lorica-labs/volant/pull/2025), [#2035](https://github.com/lorica-labs/volant/pull/2035))
- A templated `any_errors_fatal` is rendered, and the first host of the batch decides for every host. Volant took any template as true ([#2015](https://github.com/lorica-labs/volant/pull/2015))
- `volant galaxy` passes over a collection version whose `requires_ansible` excludes ansible-core 2.22.1. Set `COLLECTIONS_ON_ANSIBLE_VERSION_MISMATCH` to `ignore` to install it ([#1971](https://github.com/lorica-labs/volant/pull/1971))
- `volant pull -C <branch>` stops when the checkout has local commits the remote does not have. `--clean` drops them ([#2014](https://github.com/lorica-labs/volant/pull/2014))
- `volant lock --check` reports a difference for a `volant.lock` written by an earlier version until you write it again. To replay arguments with `volant shadow replay`, record with `ANSIBLE_INJECT_INVOCATION` on ([#2022](https://github.com/lorica-labs/volant/pull/2022))

### Added

- mask secrets as `$REDACTED$` in the output, the `log_path` file and the results callbacks receive ([#1960](https://github.com/lorica-labs/volant/pull/1960), [#1963](https://github.com/lorica-labs/volant/pull/1963), [#1966](https://github.com/lorica-labs/volant/pull/1966), [#1968](https://github.com/lorica-labs/volant/pull/1968))
- the `register_secret` and `mask_secrets` filters ([#1963](https://github.com/lorica-labs/volant/pull/1963))
- read more secrets to mask from the files in `_ANSIBLE_SECRETS_INPUT_FILES` ([#2037](https://github.com/lorica-labs/volant/pull/2037))
- `register` takes a mapping that gives each name an expression, and `_task` holds the running task's result ([#2003](https://github.com/lorica-labs/volant/pull/2003), [#2038](https://github.com/lorica-labs/volant/pull/2038), [#2046](https://github.com/lorica-labs/volant/pull/2046))
- check a play's variables with `validate_argspec` ([#1998](https://github.com/lorica-labs/volant/pull/1998), [#2034](https://github.com/lorica-labs/volant/pull/2034), [#2044](https://github.com/lorica-labs/volant/pull/2044))
- `rescuable` for `include_role` ([#1984](https://github.com/lorica-labs/volant/pull/1984))
- the callback options `display_included_hosts`, `callback_result_indentation` and `callback_result_yaml_line_width`, and the `ansible_display_skipped_hosts` variable ([#1983](https://github.com/lorica-labs/volant/pull/1983))
- action plugins can set variables on a host with `register_host_variables` ([#1985](https://github.com/lorica-labs/volant/pull/1985))
- pass `-e` variables to inventory plugins with `use_extra_vars` ([#2034](https://github.com/lorica-labs/volant/pull/2034), [#2043](https://github.com/lorica-labs/volant/pull/2043))
- the `inject_invocation` and `worker_session_isolation` settings, and `persist_metadata` for the `jsonfile` fact cache ([#2037](https://github.com/lorica-labs/volant/pull/2037), [#2050](https://github.com/lorica-labs/volant/pull/2050), [#2047](https://github.com/lorica-labs/volant/pull/2047))
- `encoding` for `lineinfile`, and `get_selinux_context` and `disk_usage_bytes` for `stat` ([#1976](https://github.com/lorica-labs/volant/pull/1976), [#1977](https://github.com/lorica-labs/volant/pull/1977))
- the `ansible_distribution_cpe_name` fact ([#1980](https://github.com/lorica-labs/volant/pull/1980))
- look for Python 3.14 and 3.15 on a host ([#2013](https://github.com/lorica-labs/volant/pull/2013))

### Changed

- answer a `dnf` task in the agent when its packages are installed and the repository metadata is fresh. On a Rocky Linux 9.8 container that takes 12 to 21 ms, where the Python module takes 2.2 to 3.0 s ([#2057](https://github.com/lorica-labs/volant/pull/2057))
- cut start-up work on inventory patterns and the runtime id ([#2040](https://github.com/lorica-labs/volant/pull/2040))
- warn when a template reads a gathered fact by its top-level name, such as `ansible_os_family`, while `inject_facts_as_vars` keeps its default. Read `ansible_facts.os_family` instead ([#1975](https://github.com/lorica-labs/volant/pull/1975))
- warn when a template reads the `vars` dictionary, which ansible-core 2.24 will remove. The `vars` lookup stays ([#1982](https://github.com/lorica-labs/volant/pull/1982))
- count the attempt about to start in a retry line, so `retries: 2` prints `(1 retries left)` then `(0 retries left)` ([#1981](https://github.com/lorica-labs/volant/pull/1981))
- warn and show the item when `loop_control.label` does not render, where the item used to fail ([#1981](https://github.com/lorica-labs/volant/pull/1981))
- ignore the failures of a loop as soon as one of its items has a true `ignore_errors` ([#2001](https://github.com/lorica-labs/volant/pull/2001))
- return the groups the account is in from every `user` task with `state: present` ([#1979](https://github.com/lorica-labs/volant/pull/1979))
- look in `vars/`, `templates/` or `files/` first when a task calls `lookup('first_found', ...)`, depending on its action ([#1987](https://github.com/lorica-labs/volant/pull/1987))
- merge `<<: [*x, *y]` in the order the list names the sources ([#1970](https://github.com/lorica-labs/volant/pull/1970))
- check the arguments of `debug`, `pause`, `assert`, `template`, `fetch`, `package` and `include_vars` more strictly ([#1974](https://github.com/lorica-labs/volant/pull/1974), [#2010](https://github.com/lorica-labs/volant/pull/2010))
- exit 1 instead of 4 when `include_role` or `import_role` names a file the role does not have ([#2012](https://github.com/lorica-labs/volant/pull/2012))
- start each command in a session of its own, so a local task cannot open the controller's terminal ([#2050](https://github.com/lorica-labs/volant/pull/2050))

### Fixed

- let a loop item read what the items before it registered, or the facts they returned ([#2017](https://github.com/lorica-labs/volant/pull/2017), [#2039](https://github.com/lorica-labs/volant/pull/2039))
- fail each loop item on its own when `become` is refused, so `ignore_errors` applies ([#2021](https://github.com/lorica-labs/volant/pull/2021))
- run the files a looped include did load when another one fails ([#2042](https://github.com/lorica-labs/volant/pull/2042))
- register the result of a host that becomes unreachable ([#2035](https://github.com/lorica-labs/volant/pull/2035))
- forgive an unreachable host that `clear_host_errors` clears in the last play ([#2063](https://github.com/lorica-labs/volant/pull/2063))
- let `failed_when` read the result as `changed_when` left it ([#2066](https://github.com/lorica-labs/volant/pull/2066))
- keep going on SIGUSR1, which used to end the run ([#2053](https://github.com/lorica-labs/volant/pull/2053))
- skip an `unarchive` task whose `creates` file exists before looking for its source ([#2006](https://github.com/lorica-labs/volant/pull/2006))
- run any module an action plugin names, where the host used to be marked unreachable ([#2032](https://github.com/lorica-labs/volant/pull/2032))
- log in to `network_cli` devices with ansible.netcommon 8.8.0 under ansible-core 2.22 ([#2009](https://github.com/lorica-labs/volant/pull/2009))
- place the error of a failing template inside a list or a mapping at that template ([#1993](https://github.com/lorica-labs/volant/pull/1993))
- word a syntax error in a template file as Jinja does, with the line and the source ([#2031](https://github.com/lorica-labs/volant/pull/2031))
- register the deprecation of a module in each task that runs it ([#2055](https://github.com/lorica-labs/volant/pull/2055))
- hand callback plugins the connection a task ran over ([#2064](https://github.com/lorica-labs/volant/pull/2064))
- accept `!unsafe` on a free-form task line ([#2034](https://github.com/lorica-labs/volant/pull/2034))
- place discovered interpreter facts as ansible-core does ([#2052](https://github.com/lorica-labs/volant/pull/2052))

### Removed

- the warnings about plugins of a collection that is not installed ([#1973](https://github.com/lorica-labs/volant/pull/1973))
- `include` and `include_args` from the result of an include ([#1978](https://github.com/lorica-labs/volant/pull/1978))
- the settings of the paramiko connection: `[paramiko_connection]` and `ANSIBLE_PARAMIKO_*` are ignored ([#1990](https://github.com/lorica-labs/volant/pull/1990))

### Security

- A module's `no_log` values, vault passwords and vaulted values, connection and become passwords, and private prompts are masked wherever they appear later in the output. See [what is masked](https://volant.sh/docs/variables/vault/) ([#1960](https://github.com/lorica-labs/volant/pull/1960), [#1966](https://github.com/lorica-labs/volant/pull/1966), [#1968](https://github.com/lorica-labs/volant/pull/1968))
- Hide the user and password of a URL that `unarchive` refuses. The error printed them in clear ([#2006](https://github.com/lorica-labs/volant/pull/2006))
- Hide the items of a skipped loop whose `no_log` is a template. Volant could print an item with its password ([#2002](https://github.com/lorica-labs/volant/pull/2002))
- Keep the arguments of a task whose `no_log` is a template out of callback plugins, `junit` names and the `display_args_to_stdout` banner ([#2024](https://github.com/lorica-labs/volant/pull/2024))
- Mask vaulted values in what `volant inventory` prints. A file written with `--output` still has them in clear ([#2004](https://github.com/lorica-labs/volant/pull/2004))

## [0.1.0-beta.4](https://github.com/lorica-labs/volant/compare/v0.1.0-beta.3...v0.1.0-beta.4) - 2026-12-18

### Added

- *(vars)* a value type that shares lists and mappings ([#1924](https://github.com/lorica-labs/volant/pull/1924))

### Changed

- *(vars)* share lists and mappings between copies of a value ([#1938](https://github.com/lorica-labs/volant/pull/1938))

### Fixed

- log in to network devices with ansible.netcommon 8.8.0 ([#2008](https://github.com/lorica-labs/volant/pull/2008))
- *(executor)* hand a task's arguments over sorted by name ([#1952](https://github.com/lorica-labs/volant/pull/1952))
- *(playbook)* keep a linked directory's path in playbook_dir ([#1950](https://github.com/lorica-labs/volant/pull/1950))
- *(executor)* warn when register names a reserved variable ([#1951](https://github.com/lorica-labs/volant/pull/1951))
- *(python)* print module deprecations on cached runs too ([#1946](https://github.com/lorica-labs/volant/pull/1946))
- *(executor)* keep play context variables out of the connection ([#1947](https://github.com/lorica-labs/volant/pull/1947))
- *(executor)* compare the connection as text after the value swap ([#1945](https://github.com/lorica-labs/volant/pull/1945))
- *(python)* stop at start under an ansible-core other than 2.19 ([#1942](https://github.com/lorica-labs/volant/pull/1942))
- *(vars)* define the connection variables the inventory leaves unset ([#1941](https://github.com/lorica-labs/volant/pull/1941))
- *(ssh)* keep ssh's connection notices off a run that connects ([#1944](https://github.com/lorica-labs/volant/pull/1944))
- *(bridge)* render nested playbook templates in an action's variables ([#1939](https://github.com/lorica-labs/volant/pull/1939))
- *(executor)* censor a skipped task whose no_log is a template ([#1937](https://github.com/lorica-labs/volant/pull/1937))
- *(callbacks)* give plugins the task's role and a variable manager ([#1911](https://github.com/lorica-labs/volant/pull/1911))
- *(agent)* hide a refused import-ahead from payload code ([#1943](https://github.com/lorica-labs/volant/pull/1943))

## [0.1.0-beta.3](https://github.com/lorica-labs/volant/compare/v0.1.0-beta.2...v0.1.0-beta.3) - 2026-12-13

### Fixed

- start a local agent without a shell in front of it ([#1900](https://github.com/lorica-labs/volant/pull/1900))

## [0.1.0-beta.2](https://github.com/lorica-labs/volant/compare/v0.1.0-beta.1...v0.1.0-beta.2) - 2026-12-13

These are the first release binaries since 0.1.0-alpha.13. 0.1.0-alpha.14 and 0.1.0-beta.1 reached crates.io, but their binary builds did not complete, so their changes ship here for the first time: see their sections in [CHANGELOG.md](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md).

### Fixed

- *(template)* key a held layer's mapping by the layer in the memo ([#1897](https://github.com/lorica-labs/volant/pull/1897))
- print a result line and its end in one write ([#1895](https://github.com/lorica-labs/volant/pull/1895))
- *(template)* convert a kept render once for every map it lands in ([#1896](https://github.com/lorica-labs/volant/pull/1896))
- *(tags)* find a mapping's child by its place during a walk ([#1893](https://github.com/lorica-labs/volant/pull/1893))

## [0.1.0-beta.1](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.14...v0.1.0-beta.1) - 2026-12-13

### Added

- *(runtime)* install extras and collections from a Windows controller ([#1700](https://github.com/lorica-labs/volant/pull/1700))
- unmask registered warnings and deprecations for protomatter ([#1696](https://github.com/lorica-labs/volant/pull/1696))
- *(runtime)* install and manage the runtime inside WSL on Windows ([#1695](https://github.com/lorica-labs/volant/pull/1695))
- *(python)* run the helper in WSL on a Windows controller ([#1692](https://github.com/lorica-labs/volant/pull/1692))
- add a PowerShell install script for Windows ([#1688](https://github.com/lorica-labs/volant/pull/1688))
- capture template errors for dump_object and true_type ([#1680](https://github.com/lorica-labs/volant/pull/1680))
- *(transport)* drive the Windows OpenSSH client in one ssh per link ([#1677](https://github.com/lorica-labs/volant/pull/1677))
- publish a Windows build of the controller ([#1676](https://github.com/lorica-labs/volant/pull/1676))
- run controller-side commands in WSL on Windows ([#1675](https://github.com/lorica-labs/volant/pull/1675))
- run connection local in WSL on a Windows controller ([#1669](https://github.com/lorica-labs/volant/pull/1669))
- hide prompts, protect private files and stop cleanly on Windows ([#1658](https://github.com/lorica-labs/volant/pull/1658))
- find home, cache and system files by platform on Windows ([#1654](https://github.com/lorica-labs/volant/pull/1654))
- run the action plugins of the Windows collections ([#1596](https://github.com/lorica-labs/volant/pull/1596))
- resolve PowerShell-only modules and word Windows module errors ([#1595](https://github.com/lorica-labs/volant/pull/1595))
- count the PowerShell modules of Windows collections as running ([#1592](https://github.com/lorica-labs/volant/pull/1592))
- escalate with runas over the winrm and psrp connections ([#1588](https://github.com/lorica-labs/volant/pull/1588))
- run hosts over ansible-core's psrp connection plugin ([#1568](https://github.com/lorica-labs/volant/pull/1568))
- render delegate_to for each loop item ([#1557](https://github.com/lorica-labs/volant/pull/1557))
- run hosts over ansible-core's winrm connection plugin ([#1554](https://github.com/lorica-labs/volant/pull/1554))

### Changed

- reuse compiled C# in a kept psrp runspace pool ([#1644](https://github.com/lorica-labs/volant/pull/1644))
- keep a host's psrp runspace pool for its next task ([#1633](https://github.com/lorica-labs/volant/pull/1633))
- keep a host's winrm connection for its next task ([#1622](https://github.com/lorica-labs/volant/pull/1622))
- *(template)* convert a layer's variable once for all its reads ([#1511](https://github.com/lorica-labs/volant/pull/1511))
- give freed memory back and copy results only where read ([#1516](https://github.com/lorica-labs/volant/pull/1516))
- *(template)* keep pure variable renders across hosts and tasks ([#1509](https://github.com/lorica-labs/volant/pull/1509))
- *(template)* share the variable map with each render ([#1506](https://github.com/lorica-labs/volant/pull/1506))
- *(template)* compile each template text once ([#1504](https://github.com/lorica-labs/volant/pull/1504))
- *(tags)* read tag sets from a per-thread copy ([#1508](https://github.com/lorica-labs/volant/pull/1508))
- *(vars)* read include_vars data after the map instead of copying it ([#1502](https://github.com/lorica-labs/volant/pull/1502))
- *(executor)* share steps and keep their marks across include splices ([#1493](https://github.com/lorica-labs/volant/pull/1493))
- *(tags)* find a mapping's tagged child by name without a scan ([#1486](https://github.com/lorica-labs/volant/pull/1486))
- *(vars)* copy hostvars by block of hosts, not by host ([#1488](https://github.com/lorica-labs/volant/pull/1488))
- *(executor)* keep the live lists and lowest frontier between reports ([#1487](https://github.com/lorica-labs/volant/pull/1487))
- *(vars)* share a variable layer's values until it is written ([#1485](https://github.com/lorica-labs/volant/pull/1485))
- *(tags)* find a list item's tags by binary search ([#1484](https://github.com/lorica-labs/volant/pull/1484))

### Fixed

- *(template)* keep a chain of templated variables in the render memo ([#1884](https://github.com/lorica-labs/volant/pull/1884))
- *(template)* bound the render memo in bytes and hash its key once ([#1880](https://github.com/lorica-labs/volant/pull/1880))
- *(ssh)* cut the become password at its first line end ([#1882](https://github.com/lorica-labs/volant/pull/1882))
- reserve read buffers and read staged files without blocking ([#1877](https://github.com/lorica-labs/volant/pull/1877))
- copy command results less and send a message in one write ([#1874](https://github.com/lorica-labs/volant/pull/1874))
- *(template)* compile and convert outside the locks every render takes ([#1873](https://github.com/lorica-labs/volant/pull/1873))
- *(vars)* build the shared and facts maps as ReadMap after a merge ([#1878](https://github.com/lorica-labs/volant/pull/1878))
- send staged files as bytes and skip deflate over a pipe ([#1866](https://github.com/lorica-labs/volant/pull/1866))
- *(vars)* drop returned facts from the gathered ones in one copy ([#1876](https://github.com/lorica-labs/volant/pull/1876))
- *(template)* keep the typed-key and saying tables small ([#1868](https://github.com/lorica-labs/volant/pull/1868))
- *(template)* convert shared lists and facts once per value ([#1862](https://github.com/lorica-labs/volant/pull/1862))
- build a play's constants once instead of per host and task ([#1871](https://github.com/lorica-labs/volant/pull/1871))
- *(ssh)* wait for a busy keeper pipe for up to 5 seconds ([#1870](https://github.com/lorica-labs/volant/pull/1870))
- warm a Python server only when needed and reap it at exit ([#1869](https://github.com/lorica-labs/volant/pull/1869))
- copy natively across file systems and stage local files under remote_tmp ([#1867](https://github.com/lorica-labs/volant/pull/1867))
- *(vars)* read a host's facts and results after a task's map ([#1865](https://github.com/lorica-labs/volant/pull/1865))
- *(ssh)* ask sudo for its password inside the one-call link ([#1864](https://github.com/lorica-labs/volant/pull/1864))
- *(ssh)* go the long way when an agent cannot be read ([#1859](https://github.com/lorica-labs/volant/pull/1859))
- *(ssh)* start the link keeper without inheriting handles ([#1858](https://github.com/lorica-labs/volant/pull/1858))
- stage a large rendered file without copying it ([#1833](https://github.com/lorica-labs/volant/pull/1833))
- *(ssh)* keep Windows links between runs in a keeper process ([#1823](https://github.com/lorica-labs/volant/pull/1823))
- carry a module result past 4 MiB and name the limit past a frame ([#1832](https://github.com/lorica-labs/volant/pull/1832))
- bound the blob frames kept for the process ([#1831](https://github.com/lorica-labs/volant/pull/1831))
- *(vars)* read a task's group variables where the store holds them ([#1830](https://github.com/lorica-labs/volant/pull/1830))
- greet a local agent once, not once per play ([#1829](https://github.com/lorica-labs/volant/pull/1829))
- ask WSL once before the first task on Windows ([#1826](https://github.com/lorica-labs/volant/pull/1826))
- print a result's line without copying its body ([#1828](https://github.com/lorica-labs/volant/pull/1828))
- *(inventory)* serialize the listing without copying it ([#1824](https://github.com/lorica-labs/volant/pull/1824))
- *(template)* bound the compiled template cache in bytes ([#1827](https://github.com/lorica-labs/volant/pull/1827))
- *(vars)* build a hostvars entry at its first read ([#1822](https://github.com/lorica-labs/volant/pull/1822))
- *(tags)* keep one copy of each tag set, shared by all threads ([#1821](https://github.com/lorica-labs/volant/pull/1821))
- make a private directory with its access list on Windows ([#1820](https://github.com/lorica-labs/volant/pull/1820))
- read an inventory source in time linear in its hosts ([#1817](https://github.com/lorica-labs/volant/pull/1817))
- *(roles)* share the variables the roles of a play lend each other ([#1818](https://github.com/lorica-labs/volant/pull/1818))
- *(inventory)* share group variables between hosts ([#1816](https://github.com/lorica-labs/volant/pull/1816))
- name the implicit localhost after the first spelling for the run ([#1806](https://github.com/lorica-labs/volant/pull/1806))
- bound what a file transfer holds on each side ([#1815](https://github.com/lorica-labs/volant/pull/1815))
- hold a looped include's expansions without spare room ([#1805](https://github.com/lorica-labs/volant/pull/1805))
- splice an include's steps without copying them ([#1785](https://github.com/lorica-labs/volant/pull/1785))
- *(template)* convert a shared variable once for concurrent renders ([#1783](https://github.com/lorica-labs/volant/pull/1783))
- give a skipped loop item its index_var and ansible_loop ([#1784](https://github.com/lorica-labs/volant/pull/1784))
- *(template)* read a method as a value through attr and a dot ([#1777](https://github.com/lorica-labs/volant/pull/1777))
- keep one copy of a loop's item results while its lines print ([#1782](https://github.com/lorica-labs/volant/pull/1782))
- put ansible_loop in each extended loop item's result ([#1781](https://github.com/lorica-labs/volant/pull/1781))
- *(galaxy)* say a missing role once in role list ([#1780](https://github.com/lorica-labs/volant/pull/1780))
- read the variables beside --playbook-dir in volant inventory ([#1761](https://github.com/lorica-labs/volant/pull/1761))
- *(output)* report module failures and warnings as the reference does ([#1768](https://github.com/lorica-labs/volant/pull/1768))
- make a cacheable set_fact a host fact in the same run ([#1765](https://github.com/lorica-labs/volant/pull/1765))
- *(inventory)* match add_host and group_by details ([#1755](https://github.com/lorica-labs/volant/pull/1755))
- show the loop keys on a skipped include item ([#1770](https://github.com/lorica-labs/volant/pull/1770))
- list a source's own children of all before parentless groups ([#1766](https://github.com/lorica-labs/volant/pull/1766))
- fail the task for an async or poll that is no number ([#1769](https://github.com/lorica-labs/volant/pull/1769))
- print no meta banner for a flush that runs under free ([#1762](https://github.com/lorica-labs/volant/pull/1762))
- honour deprecation_warnings in volant inventory ([#1763](https://github.com/lorica-labs/volant/pull/1763))
- *(vars)* warn about reserved names from the inventory and -e ([#1764](https://github.com/lorica-labs/volant/pull/1764))
- refuse a script inventory group under itself ([#1767](https://github.com/lorica-labs/volant/pull/1767))
- keep the implicit localhost out of a limit when hosts exist ([#1759](https://github.com/lorica-labs/volant/pull/1759))
- *(playbook)* word load errors as the reference does ([#1757](https://github.com/lorica-labs/volant/pull/1757))
- *(template)* match ansible-core on attribute reads, vault and % ([#1750](https://github.com/lorica-labs/volant/pull/1750))
- look for a run's own action plugins once per module name ([#1756](https://github.com/lorica-labs/volant/pull/1756))
- let a task's own notify win over its block's ([#1758](https://github.com/lorica-labs/volant/pull/1758))
- read every host's fact module names in one pass ([#1749](https://github.com/lorica-labs/volant/pull/1749))
- *(yaml)* read data files with template backslashes as written ([#1753](https://github.com/lorica-labs/volant/pull/1753))
- hold fewer copies of a list a looped set_fact grows ([#1752](https://github.com/lorica-labs/volant/pull/1752))
- let go of per-step state once the run is past it ([#1751](https://github.com/lorica-labs/volant/pull/1751))
- *(template)* write an empty file for a render that emits nothing ([#1747](https://github.com/lorica-labs/volant/pull/1747))
- *(output)* honor three default callback switches ([#1746](https://github.com/lorica-labs/volant/pull/1746))
- *(template)* share each hostvars entry across renders ([#1745](https://github.com/lorica-labs/volant/pull/1745))
- *(output)* fail assert, set_fact and unarchive as the reference does ([#1744](https://github.com/lorica-labs/volant/pull/1744))
- greet a local host's agent once per play ([#1743](https://github.com/lorica-labs/volant/pull/1743))
- *(actions)* refuse an unknown include_vars option when it runs ([#1742](https://github.com/lorica-labs/volant/pull/1742))
- *(config)* read every boolean spelling of the reference ([#1741](https://github.com/lorica-labs/volant/pull/1741))
- *(cli)* keep the last value of an option given twice ([#1740](https://github.com/lorica-labs/volant/pull/1740))
- render a member of a list or mapping variable when it is read ([#1699](https://github.com/lorica-labs/volant/pull/1699))
- *(runtime)* run volant doc and config in WSL on Windows ([#1704](https://github.com/lorica-labs/volant/pull/1704))
- warn about an uninstalled collection on include statements ([#1701](https://github.com/lorica-labs/volant/pull/1701))
- *(yaml)* read a stream that starts with a byte order mark ([#1698](https://github.com/lorica-labs/volant/pull/1698))
- match four templating target errors and an inline lookup dict ([#1694](https://github.com/lorica-labs/volant/pull/1694))
- *(transport)* keep concurrent process starts from sharing pipes ([#1693](https://github.com/lorica-labs/volant/pull/1693))
- wait for a host that is down and names its interpreter ([#1691](https://github.com/lorica-labs/volant/pull/1691))
- keep the ssh error out of a no_log task's registered result ([#1690](https://github.com/lorica-labs/volant/pull/1690))
- search a play's collections for short role names ([#1689](https://github.com/lorica-labs/volant/pull/1689))
- give the implicit localhost the Python of the program a link hides ([#1687](https://github.com/lorica-labs/volant/pull/1687))
- *(yaml)* keep template-literal backslashes as written in from_yaml ([#1686](https://github.com/lorica-labs/volant/pull/1686))
- *(vault)* print the version block at -vv and --version ([#1673](https://github.com/lorica-labs/volant/pull/1673))
- hide the roles of a collection that does not support this release ([#1674](https://github.com/lorica-labs/volant/pull/1674))
- name static imports in the reference's load order with -vv ([#1672](https://github.com/lorica-labs/volant/pull/1672))
- *(adhoc)* run a templated pattern when mismatches are errors ([#1671](https://github.com/lorica-labs/volant/pull/1671))
- *(bridge)* keep secrets in an owned action's registered result ([#1668](https://github.com/lorica-labs/volant/pull/1668))
- end the run when a run_once template does not render ([#1667](https://github.com/lorica-labs/volant/pull/1667))
- open an undecryptable vault value with unvault ([#1657](https://github.com/lorica-labs/volant/pull/1657))
- show a failed task's templated keywords as rendered ([#1656](https://github.com/lorica-labs/volant/pull/1656))
- ignore the failure of an ignore_errors that is no boolean ([#1655](https://github.com/lorica-labs/volant/pull/1655))
- check a boolean keyword number when the task runs ([#1653](https://github.com/lorica-labs/volant/pull/1653))
- show the error block of an include whose when fails ([#1650](https://github.com/lorica-labs/volant/pull/1650))
- give a failed loop's items their rendered label ([#1641](https://github.com/lorica-labs/volant/pull/1641))
- print the help line under a loop that is no list ([#1638](https://github.com/lorica-labs/volant/pull/1638))
- *(template)* warn when a result holds a Markup value ([#1637](https://github.com/lorica-labs/volant/pull/1637))
- keep the tags of a cached fact through the fact cache ([#1636](https://github.com/lorica-labs/volant/pull/1636))
- *(collections)* end a version mismatch as ansible-core does ([#1635](https://github.com/lorica-labs/volant/pull/1635))
- *(template)* show bytes that are not UTF-8 as ansible-core does ([#1634](https://github.com/lorica-labs/volant/pull/1634))
- check a when or until that is no expression when the task runs ([#1632](https://github.com/lorica-labs/volant/pull/1632))
- *(module)* pass the syslog and SELinux settings to Python modules ([#1631](https://github.com/lorica-labs/volant/pull/1631))
- *(template)* follow Python on + and -, sum and syntax errors ([#1630](https://github.com/lorica-labs/volant/pull/1630))
- *(config)* warn about every setting ansible-core deprecates ([#1627](https://github.com/lorica-labs/volant/pull/1627))
- *(output)* honor verbose_to_stderr and task_debugger_ignore_errors ([#1626](https://github.com/lorica-labs/volant/pull/1626))
- check a boolean keyword word when the task runs ([#1625](https://github.com/lorica-labs/volant/pull/1625))
- *(vars)* honor precedence and yaml_valid_extensions ([#1624](https://github.com/lorica-labs/volant/pull/1624))
- stop a run on SIGINT or SIGTERM while its ssh hangs ([#1621](https://github.com/lorica-labs/volant/pull/1621))
- *(vault)* honor vault_id_match, vault_identity and vault_encrypt_salt ([#1612](https://github.com/lorica-labs/volant/pull/1612))
- *(become)* skip the escalation to the user already logged in ([#1608](https://github.com/lorica-labs/volant/pull/1608))
- name an undefined read inside an included template ([#1601](https://github.com/lorica-labs/volant/pull/1601))
- *(config)* read [defaults] transport and ANSIBLE_TRANSPORT ([#1607](https://github.com/lorica-labs/volant/pull/1607))
- *(output)* warn about the deprecations ansible-core warns about ([#1605](https://github.com/lorica-labs/volant/pull/1605))
- *(output)* match ansible-core at -vv and on template refusals ([#1604](https://github.com/lorica-labs/volant/pull/1604))
- *(output)* name banners and delegated hosts like ansible-core ([#1586](https://github.com/lorica-labs/volant/pull/1586))
- forgive a force_handlers failure only for an earlier end ([#1600](https://github.com/lorica-labs/volant/pull/1600))
- *(template)* say why a value is undefined, as ansible-core does ([#1597](https://github.com/lorica-labs/volant/pull/1597))
- *(template)* match Jinja2 on autoescape, includes and line comments ([#1593](https://github.com/lorica-labs/volant/pull/1593))
- resolve module names in listings and tag-filtered runs ([#1590](https://github.com/lorica-labs/volant/pull/1590))
- *(template)* follow Python on filter, test and method edge cases ([#1591](https://github.com/lorica-labs/volant/pull/1591))
- *(template)* pass json.dumps keywords through to_json ([#1575](https://github.com/lorica-labs/volant/pull/1575))
- check become, changed_when and failed_when when the task runs ([#1587](https://github.com/lorica-labs/volant/pull/1587))
- *(modules)* report fetch md5sum and write shift_jis templates ([#1573](https://github.com/lorica-labs/volant/pull/1573))
- give ansible_failed_task the reference's defaults ([#1584](https://github.com/lorica-labs/volant/pull/1584))
- list play magic names like the reference ([#1572](https://github.com/lorica-labs/volant/pull/1572))
- *(template)* read dates as date and datetime values ([#1552](https://github.com/lorica-labs/volant/pull/1552))
- end a failed host's forced handlers with the play ([#1555](https://github.com/lorica-labs/volant/pull/1555))
- lose the batch when a rescue takes a fatal failure ([#1561](https://github.com/lorica-labs/volant/pull/1561))
- *(config)* read the run settings of ansible.cfg ([#1560](https://github.com/lorica-labs/volant/pull/1560))
- hide each loop item by its own no_log ([#1566](https://github.com/lorica-labs/volant/pull/1566))
- *(template)* keep the newline after a raw block's opening tag ([#1558](https://github.com/lorica-labs/volant/pull/1558))
- *(inventory)* match ansible-core on INI lists, loops and CLI options ([#1556](https://github.com/lorica-labs/volant/pull/1556))
- *(template)* keep omit out of text, loop items and JSON ([#1549](https://github.com/lorica-labs/volant/pull/1549))
- run inner always sections before an outer rescue ([#1553](https://github.com/lorica-labs/volant/pull/1553))
- *(config)* read the display settings of ansible.cfg ([#1551](https://github.com/lorica-labs/volant/pull/1551))
- *(vars)* read group_vars and host_vars directories like ansible ([#1550](https://github.com/lorica-labs/volant/pull/1550))
- *(inventory)* match a ~regex host pattern whole, never as a subscript ([#1547](https://github.com/lorica-labs/volant/pull/1547))
- warn when the upload makes a become user's remote_tmp ([#1517](https://github.com/lorica-labs/volant/pull/1517))
- *(deps)* update serde_json to 1.0.157 and keep NaN out of its numbers ([#1507](https://github.com/lorica-labs/volant/pull/1507))
- *(template)* warn on an untrusted template inside a read value ([#1496](https://github.com/lorica-labs/volant/pull/1496))
- *(inventory)* trust the group vars a generator config sets ([#1495](https://github.com/lorica-labs/volant/pull/1495))
- *(yaml)* compare the corpus on the tagged loader's values ([#1491](https://github.com/lorica-labs/volant/pull/1491))
- import the serialization profile in the module server ([#1875](https://github.com/lorica-labs/volant/pull/1875))
- stop syncing and re-reading staged files ([#1863](https://github.com/lorica-labs/volant/pull/1863))
- *(facts)* run ip once per address filter, not once per interface ([#1861](https://github.com/lorica-labs/volant/pull/1861))
- pass a large module result through the agent unparsed ([#1825](https://github.com/lorica-labs/volant/pull/1825))
- *(agent)* follow a task's TZ for command start and end ([#1640](https://github.com/lorica-labs/volant/pull/1640))
- *(agent)* report command start and end in host local time ([#1559](https://github.com/lorica-labs/volant/pull/1559))
- unroll MD5 and hash whole blocks in place ([#1872](https://github.com/lorica-labs/volant/pull/1872))

## [0.1.0-alpha.14](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.13...v0.1.0-alpha.14) - 2026-11-30

### Added

- run every vars plugin for constructed use_vars_plugins ([#1449](https://github.com/lorica-labs/volant/pull/1449))
- warn when a template reads a deprecated value ([#1439](https://github.com/lorica-labs/volant/pull/1439))
- run vars plugins through ansible-core ([#1438](https://github.com/lorica-labs/volant/pull/1438))
- follow plain includes in volant check ([#1429](https://github.com/lorica-labs/volant/pull/1429))
- add volant check, a verdict for every playbook ([#1426](https://github.com/lorica-labs/volant/pull/1426))
- keep tags through templates and add the protomatter plugins ([#1415](https://github.com/lorica-labs/volant/pull/1415))
- show tracebacks of a failed plugin and its modules ([#1416](https://github.com/lorica-labs/volant/pull/1416))
- run a strategy plugin that only renames a builtin one ([#1414](https://github.com/lorica-labs/volant/pull/1414))
- load Python cache plugins through the helper
- run Python callback plugins through ansible-core
- write a collection skeleton with galaxy collection init ([#1373](https://github.com/lorica-labs/volant/pull/1373))
- *(tags)* add the tag sets values will carry ([#1365](https://github.com/lorica-labs/volant/pull/1365))
- load playbook inventory plugins and name own plugin files ([#1204](https://github.com/lorica-labs/volant/pull/1204))
- write the run's lines to log_path as ansible-core does ([#1202](https://github.com/lorica-labs/volant/pull/1202))
- render module arguments given as one template ([#1186](https://github.com/lorica-labs/volant/pull/1186))
- run action plugins from adjacent action_plugins directories ([#1179](https://github.com/lorica-labs/volant/pull/1179))
- *(callbacks)* add the tree, timer and profile_tasks callbacks ([#1144](https://github.com/lorica-labs/volant/pull/1144))
- *(agent)* move files of any size to and from hosts in pieces ([#1142](https://github.com/lorica-labs/volant/pull/1142))
- *(network)* run network devices through ansible.netcommon ([#1141](https://github.com/lorica-labs/volant/pull/1141))
- *(lock)* record installed collections and roles in volant.lock ([#1138](https://github.com/lorica-labs/volant/pull/1138))
- *(helper)* start persistent connections for network hosts ([#1137](https://github.com/lorica-labs/volant/pull/1137))
- *(galaxy)* install runtime collections natively and match -v output ([#1136](https://github.com/lorica-labs/volant/pull/1136))
- *(compat)* install the carried volant.compat collection ([#1135](https://github.com/lorica-labs/volant/pull/1135))
- *(galaxy)* install, list and remove roles ([#1132](https://github.com/lorica-labs/volant/pull/1132))
- *(runtime)* add optional windows and network wheel sets ([#1128](https://github.com/lorica-labs/volant/pull/1128))
- *(galaxy)* list and verify installed collections ([#1129](https://github.com/lorica-labs/volant/pull/1129))
- *(galaxy)* install a collection from a git repository ([#1125](https://github.com/lorica-labs/volant/pull/1125))
- *(executor)* run a host only ansible-core reaches in the helper ([#1119](https://github.com/lorica-labs/volant/pull/1119))
- *(galaxy)* build collections and install them from a directory ([#1124](https://github.com/lorica-labs/volant/pull/1124))
- *(galaxy)* download collections for an offline install ([#1115](https://github.com/lorica-labs/volant/pull/1115))
- *(bridge)* run an action over a connection plugin the helper owns ([#1116](https://github.com/lorica-labs/volant/pull/1116))
- *(galaxy)* install collections from Galaxy with their dependencies ([#1109](https://github.com/lorica-labs/volant/pull/1109))
- *(galaxy)* read Galaxy servers, tokens, proxy, timeout and cache ([#1108](https://github.com/lorica-labs/volant/pull/1108))
- *(render)* print the run as one document through the json callback ([#1107](https://github.com/lorica-labs/volant/pull/1107))
- *(galaxy)* resolve collection dependencies with version ranges ([#1106](https://github.com/lorica-labs/volant/pull/1106))
- *(galaxy)* add a Galaxy API v3 client ([#1105](https://github.com/lorica-labs/volant/pull/1105))
- *(galaxy)* install a collection from a tarball ([#1102](https://github.com/lorica-labs/volant/pull/1102))
- *(render)* apply result_format and pretty_results to playbooks ([#1103](https://github.com/lorica-labs/volant/pull/1103))
- *(galaxy)* read requirements files for collections and roles ([#1079](https://github.com/lorica-labs/volant/pull/1079))
- *(render)* print through the minimal and oneline stdout callbacks ([#1076](https://github.com/lorica-labs/volant/pull/1076))
- *(cli)* parse volant galaxy natively and refuse what is not native ([#1077](https://github.com/lorica-labs/volant/pull/1077))
- *(transport)* run paramiko_ssh on the ssh transport ([#1053](https://github.com/lorica-labs/volant/pull/1053))

### Changed

- *(union-cache)* keep the working directory out of the key ([#1104](https://github.com/lorica-labs/volant/pull/1104))
- *(runtime)* remember the ansible-core probe between runs ([#1080](https://github.com/lorica-labs/volant/pull/1080))

### Fixed

- let a file included from a macro read the template's imports ([#1451](https://github.com/lorica-labs/volant/pull/1451))
- read a that list as its task vars write it ([#1448](https://github.com/lorica-labs/volant/pull/1448))
- drop a unary plus before the template compiles ([#1447](https://github.com/lorica-labs/volant/pull/1447))
- find a role handler's imported file in the role's tasks/ ([#1436](https://github.com/lorica-labs/volant/pull/1436))
- look for a role dependency beside its owning role ([#1435](https://github.com/lorica-labs/volant/pull/1435))
- read a hidden prompt's answer from the terminal ([#1430](https://github.com/lorica-labs/volant/pull/1430))
- hand the run's connection password to an action plugin ([#1431](https://github.com/lorica-labs/volant/pull/1431))
- name a role found through a link by its real path ([#1428](https://github.com/lorica-labs/volant/pull/1428))
- read interpreter_python from the configuration ([#1427](https://github.com/lorica-labs/volant/pull/1427))
- render a variable whose lookup is sent its template siblings ([#1425](https://github.com/lorica-labs/volant/pull/1425))
- keep a template's last newline and name a missing import first ([#1418](https://github.com/lorica-labs/volant/pull/1418))
- run a module from its wrapper when a host turns pipelining off ([#1412](https://github.com/lorica-labs/volant/pull/1412))
- wait for a meta's effect before a host's next step ([#1413](https://github.com/lorica-labs/volant/pull/1413))
- place an undefined interpreter setting where it was written ([#1411](https://github.com/lorica-labs/volant/pull/1411))
- run a module from its wrapper under keep_remote_files ([#1408](https://github.com/lorica-labs/volant/pull/1408))
- read interpreter settings that render to omit as not set ([#1405](https://github.com/lorica-labs/volant/pull/1405))
- refuse a task argument starting with _ansible_ ([#1401](https://github.com/lorica-labs/volant/pull/1401))
- replay async jobs as ansible-core ended them ([#1407](https://github.com/lorica-labs/volant/pull/1407))
- install every collection a git repository holds ([#1406](https://github.com/lorica-labs/volant/pull/1406))
- print a local link's connection lines and render ansible_become ([#1402](https://github.com/lorica-labs/volant/pull/1402))
- warn on malformed action group metadata ([#1399](https://github.com/lorica-labs/volant/pull/1399))
- talk to a local sudo through its prompt ([#1400](https://github.com/lorica-labs/volant/pull/1400))
- drop discovered interpreter facts a module returns ([#1398](https://github.com/lorica-labs/volant/pull/1398))
- hand forks out in the play's host order ([#1364](https://github.com/lorica-labs/volant/pull/1364))
- let ansible-core route ansible.builtin names it does not ship ([#1368](https://github.com/lorica-labs/volant/pull/1368))
- read a local sudo link up to a become success line ([#1370](https://github.com/lorica-labs/volant/pull/1370))
- pass galaxy init its extra vars once converted ([#1381](https://github.com/lorica-labs/volant/pull/1381))
- read galaxy init extra vars as tagged values ([#1379](https://github.com/lorica-labs/volant/pull/1379))
- probe a host's own interpreter fallback list ([#1377](https://github.com/lorica-labs/volant/pull/1377))
- hand galaxy collection init its extra vars without tags ([#1376](https://github.com/lorica-labs/volant/pull/1376))
- validate role arguments as ansible-core's spec validator does ([#1371](https://github.com/lorica-labs/volant/pull/1371))
- keep a connection plugin open across a task's loop items ([#1366](https://github.com/lorica-labs/volant/pull/1366))
- build the fact module a play's network OS names ([#1363](https://github.com/lorica-labs/volant/pull/1363))
- give macros and the template lookup native values ([#1359](https://github.com/lorica-labs/volant/pull/1359))
- keep raw params for an action plugin that supports them ([#1362](https://github.com/lorica-labs/volant/pull/1362))
- keep undefined values as markers in lookup arguments ([#1350](https://github.com/lorica-labs/volant/pull/1350))
- escalate a Python connection plugin as the task does ([#1356](https://github.com/lorica-labs/volant/pull/1356))
- replace an action result that cannot be pickled, as ansible-core ([#1354](https://github.com/lorica-labs/volant/pull/1354))
- install a collection from the server its source names ([#1352](https://github.com/lorica-labs/volant/pull/1352))
- resolve library modules when a template names the module ([#1347](https://github.com/lorica-labs/volant/pull/1347))
- warn about a strategy outside ansible.builtin before refusing it ([#1349](https://github.com/lorica-labs/volant/pull/1349))
- read sudo_chdir, a string su prompt list and an empty become user ([#1344](https://github.com/lorica-labs/volant/pull/1344))
- give a redirected action the defaults of the action it names ([#1346](https://github.com/lorica-labs/volant/pull/1346))
- read playbook_dir from ansible.cfg for ad hoc commands ([#1343](https://github.com/lorica-labs/volant/pull/1343))
- ask a become password again and honour ignore_errors on refusal ([#1331](https://github.com/lorica-labs/volant/pull/1331))
- port subelements and the items2dict errors from ansible-core ([#1325](https://github.com/lorica-labs/volant/pull/1325))
- warn about a variable that takes a reserved name ([#1329](https://github.com/lorica-labs/volant/pull/1329))
- salt the vault filter as ansible-core does ([#1328](https://github.com/lorica-labs/volant/pull/1328))
- check a role's arguments set to null and read meta/main specs ([#1327](https://github.com/lorica-labs/volant/pull/1327))
- word a varnames lookup's bad pattern as Python's re does ([#1326](https://github.com/lorica-labs/volant/pull/1326))
- render a loop label that reads the register after its item ([#1324](https://github.com/lorica-labs/volant/pull/1324))
- refuse an include with no file as its file loads ([#1323](https://github.com/lorica-labs/volant/pull/1323))
- clone a git role with its source after -- ([#1322](https://github.com/lorica-labs/volant/pull/1322))
- read ansible-galaxy with no kind as a role command ([#1321](https://github.com/lorica-labs/volant/pull/1321))
- close include and import gaps the include_import target found ([#1319](https://github.com/lorica-labs/volant/pull/1319))
- keep a variable whose sibling waits for its loop variable ([#1320](https://github.com/lorica-labs/volant/pull/1320))
- render a template inside a condition's constant string ([#1318](https://github.com/lorica-labs/volant/pull/1318))
- keep an async module's stderr and read role fact modules ([#1317](https://github.com/lorica-labs/volant/pull/1317))
- render a template's line statements as Jinja2 does ([#1316](https://github.com/lorica-labs/volant/pull/1316))
- rank group_vars/all above inventory group variables ([#1315](https://github.com/lorica-labs/volant/pull/1315))
- read a whole hostvars entry past a variable that fails ([#1314](https://github.com/lorica-labs/volant/pull/1314))
- register debug var warnings and refuse a non-text var ([#1306](https://github.com/lorica-labs/volant/pull/1306))
- refresh dynamic groups and default no_log as ansible-core ([#1313](https://github.com/lorica-labs/volant/pull/1313))
- check the locale as ansible-core does under its names ([#1308](https://github.com/lorica-labs/volant/pull/1308))
- name the attribute map(attribute=) finds missing ([#1311](https://github.com/lorica-labs/volant/pull/1311))
- read unsafe -e, console patterns and host ranges as ansible ([#1312](https://github.com/lorica-labs/volant/pull/1312))
- refuse a vars lookup term that is not text ([#1310](https://github.com/lorica-labs/volant/pull/1310))
- keep a host in the play after clear_host_errors in always ([#1309](https://github.com/lorica-labs/volant/pull/1309))
- run pipe lookups, junk-wrapped results and group names as ansible ([#1307](https://github.com/lorica-labs/volant/pull/1307))
- render combine, loop_var, hostvars and vaulted facts as ansible ([#1305](https://github.com/lorica-labs/volant/pull/1305))
- hand a plugin its task's module_defaults ([#1304](https://github.com/lorica-labs/volant/pull/1304))
- note an unresolved module as an exception under oneline ([#1303](https://github.com/lorica-labs/volant/pull/1303))
- run zero timeouts, plugin commands and script modules as ansible ([#1300](https://github.com/lorica-labs/volant/pull/1300))
- read empty patterns, the playbook dir and unsafe -e as ansible ([#1294](https://github.com/lorica-labs/volant/pull/1294))
- print warnings, meta lines, tags and no_log as ansible-core ([#1302](https://github.com/lorica-labs/volant/pull/1302))
- render filters, lookups and role names as ansible-core ([#1299](https://github.com/lorica-labs/volant/pull/1299))
- render an include variable when a task below reads it ([#1298](https://github.com/lorica-labs/volant/pull/1298))
- name an unknown test as ansible-core does ([#1296](https://github.com/lorica-labs/volant/pull/1296))
- load and refuse playbooks the way ansible-core does ([#1297](https://github.com/lorica-labs/volant/pull/1297))
- leave out an environment value that reads an undefined ansible_env ([#1295](https://github.com/lorica-labs/volant/pull/1295))
- build every builtin module when a template names the module ([#1293](https://github.com/lorica-labs/volant/pull/1293))
- fail a debug var whose member reads an undecryptable value ([#1292](https://github.com/lorica-labs/volant/pull/1292))
- take default, version and from_json arguments as ansible-core does ([#1280](https://github.com/lorica-labs/volant/pull/1280))
- send a NaN to the Python helper without ending the host ([#1279](https://github.com/lorica-labs/volant/pull/1279))
- leave a templated module name to the task that renders it ([#1278](https://github.com/lorica-labs/volant/pull/1278))
- render a templated action module for each host when it runs ([#1274](https://github.com/lorica-labs/volant/pull/1274))
- refuse an argument debug does not have ([#1277](https://github.com/lorica-labs/volant/pull/1277))
- start local agents without a hook between fork and exec ([#1276](https://github.com/lorica-labs/volant/pull/1276))
- resolve a role handler's paths in its role ([#1268](https://github.com/lorica-labs/volant/pull/1268))
- *(template)* name playbook strings _AnsibleTaggedStr in errors ([#1258](https://github.com/lorica-labs/volant/pull/1258))
- match ansible-core on four small output differences ([#1261](https://github.com/lorica-labs/volant/pull/1261))
- print an unreachable result a plugin returned as ansible-core does ([#1259](https://github.com/lorica-labs/volant/pull/1259))
- *(template)* word syntax errors as Jinja does ([#1262](https://github.com/lorica-labs/volant/pull/1262))
- start a bridged uri's job without running its commands as jobs ([#1260](https://github.com/lorica-labs/volant/pull/1260))
- resolve --limit again after refresh_inventory ([#1247](https://github.com/lorica-labs/volant/pull/1247))
- *(cli)* keep a redirected stderr when a password prompt writes to it ([#1256](https://github.com/lorica-labs/volant/pull/1256))
- *(inventory)* give a host's variables to the group it is named like ([#1245](https://github.com/lorica-labs/volant/pull/1245))
- colour the output with ansible-core's codes, line by line ([#1255](https://github.com/lorica-labs/volant/pull/1255))
- *(template)* name a failure inside a variable's template at it ([#1248](https://github.com/lorica-labs/volant/pull/1248))
- *(template)* slice, join and call methods on bytes as Python does ([#1246](https://github.com/lorica-labs/volant/pull/1246))
- report each loop item on a host that cannot be reached ([#1244](https://github.com/lorica-labs/volant/pull/1244))
- let an action plugin of your own override a builtin ([#1241](https://github.com/lorica-labs/volant/pull/1241))
- place a key=value argument at its line in errors ([#1243](https://github.com/lorica-labs/volant/pull/1243))
- *(template)* read lookup terms and env defaults as ansible-core does ([#1231](https://github.com/lorica-labs/volant/pull/1231))
- match ansible-core on unique, bool arg specs and plugin filters ([#1242](https://github.com/lorica-labs/volant/pull/1242))
- run loop items that escalate differently over their own links ([#1230](https://github.com/lorica-labs/volant/pull/1230))
- render a paced controller-side loop item when it runs ([#1229](https://github.com/lorica-labs/volant/pull/1229))
- *(deps)* update minijinja to 3.0.5 ([#1228](https://github.com/lorica-labs/volant/pull/1228))
- run an async task in check mode as ansible-core does ([#1224](https://github.com/lorica-labs/volant/pull/1224))
- render become from the loop item for each item ([#1227](https://github.com/lorica-labs/volant/pull/1227))
- print an ad hoc include's result and stop on end_play ([#1226](https://github.com/lorica-labs/volant/pull/1226))
- *(template)* refuse a comparison of literals Python cannot order ([#1225](https://github.com/lorica-labs/volant/pull/1225))
- fail controller-side tasks on a missing connection plugin ([#1223](https://github.com/lorica-labs/volant/pull/1223))
- grow ansible_play_hosts_all with add_host ([#1222](https://github.com/lorica-labs/volant/pull/1222))
- render a templated strategy and order when the play starts ([#1213](https://github.com/lorica-labs/volant/pull/1213))
- let changed_when see whether add_host changes the inventory ([#1221](https://github.com/lorica-labs/volant/pull/1221))
- give ansible_failed_task the six keys of ansible-core ([#1220](https://github.com/lorica-labs/volant/pull/1220))
- show debug var errors as ansible-core 2.19 error markers ([#1219](https://github.com/lorica-labs/volant/pull/1219))
- let library modules override builtins as ansible-core does ([#1217](https://github.com/lorica-labs/volant/pull/1217))
- show a loop_control conversion error at its value ([#1215](https://github.com/lorica-labs/volant/pull/1215))
- fail a task whose timeout is negative when it runs ([#1210](https://github.com/lorica-labs/volant/pull/1210))
- resolve action-statement modules when the task runs ([#1206](https://github.com/lorica-labs/volant/pull/1206))
- merge an environment list and leave omit out
- *(template)* word UTF-16 and UTF-32 decode errors as Python does ([#1212](https://github.com/lorica-labs/volant/pull/1212))
- *(template)* report a bad regex set range as Python does ([#1211](https://github.com/lorica-labs/volant/pull/1211))
- run an include_tasks handler as ansible-core does ([#1207](https://github.com/lorica-labs/volant/pull/1207))
- refuse expressions written under !unsafe ([#1197](https://github.com/lorica-labs/volant/pull/1197))
- run WANT_JSON modules and fail shell on expand_argument_vars ([#1194](https://github.com/lorica-labs/volant/pull/1194))
- keep a module's deprecations in its result and show them ([#1199](https://github.com/lorica-labs/volant/pull/1199))
- *(yaml)* load a !!binary value as bytes ([#1198](https://github.com/lorica-labs/volant/pull/1198))
- *(template)* run regex look-around and back references ([#1183](https://github.com/lorica-labs/volant/pull/1183))
- *(roles)* count a role as run once the host ran one of its tasks ([#1188](https://github.com/lorica-labs/volant/pull/1188))
- *(roles)* match ansible-core's roles target on includes and privacy ([#1184](https://github.com/lorica-labs/volant/pull/1184))
- *(handlers)* find a notified name in the last list of handlers first ([#1192](https://github.com/lorica-labs/volant/pull/1192))
- *(template)* keep the type of a YAML key that is no string ([#1193](https://github.com/lorica-labs/volant/pull/1193))
- fail on errors debug var and task vars used to swallow ([#1191](https://github.com/lorica-labs/volant/pull/1191))
- *(template)* name the plugin when a native filter or test fails ([#1189](https://github.com/lorica-labs/volant/pull/1189))
- *(inventory)* layer every host's groups in one walk ([#1158](https://github.com/lorica-labs/volant/pull/1158))
- *(template)* read a lone surrogate in from_json as ansible-core does ([#1182](https://github.com/lorica-labs/volant/pull/1182))
- *(inventory)* read vars plugins and group names as ansible-core ([#1187](https://github.com/lorica-labs/volant/pull/1187))
- *(cli)* read empty and @file parts of --limit as ansible-core does ([#1185](https://github.com/lorica-labs/volant/pull/1185))
- apply the module open file limit and word a missing interpreter ([#1177](https://github.com/lorica-labs/volant/pull/1177))
- *(inventory)* fail each plugin and the run on unreadable extra vars ([#1176](https://github.com/lorica-labs/volant/pull/1176))
- *(inventory)* read INI values as Python literals ([#1180](https://github.com/lorica-labs/volant/pull/1180))
- *(template)* take the missing filter and test arguments ([#1181](https://github.com/lorica-labs/volant/pull/1181))
- *(vars)* merge mappings across sources under hash_behaviour=merge ([#1178](https://github.com/lorica-labs/volant/pull/1178))
- *(compile)* read the handlers an import_tasks brings into handlers ([#1162](https://github.com/lorica-labs/volant/pull/1162))
- *(yaml)* warn about a key that overrides one a merge brought in ([#1171](https://github.com/lorica-labs/volant/pull/1171))
- *(template)* set the template host, owner and times of a file ([#1166](https://github.com/lorica-labs/volant/pull/1166))
- *(yaml)* keep backslashes as written in raw blocks and inventory ([#1172](https://github.com/lorica-labs/volant/pull/1172))
- *(compile)* render an import_tasks path while the play compiles ([#1160](https://github.com/lorica-labs/volant/pull/1160))
- tell a module run for a no_log task with _ansible_no_log ([#1175](https://github.com/lorica-labs/volant/pull/1175))
- print the play_hosts and inventory name deprecations ([#1173](https://github.com/lorica-labs/volant/pull/1173))
- *(yaml)* keep no line break a block scalar's text does not have ([#1169](https://github.com/lorica-labs/volant/pull/1169))
- *(lookup)* ignore keyword arguments a lookup does not take ([#1174](https://github.com/lorica-labs/volant/pull/1174))
- *(roles)* pass a dependency its parents' vars and parameters ([#1155](https://github.com/lorica-labs/volant/pull/1155))
- *(template)* subtract and add datetime and timedelta values ([#1164](https://github.com/lorica-labs/volant/pull/1164))
- *(vars)* define the run's magic variables and give them to hostvars ([#1159](https://github.com/lorica-labs/volant/pull/1159))
- *(cli)* print run-stopping errors as an [ERROR] block ([#1170](https://github.com/lorica-labs/volant/pull/1170))
- *(yaml)* load a quoted scalar continued after a tab ([#1168](https://github.com/lorica-labs/volant/pull/1168))
- *(template)* keep a NaN or an infinity from the float filter ([#1161](https://github.com/lorica-labs/volant/pull/1161))
- *(roles)* run a shared dependency once across role statements ([#1165](https://github.com/lorica-labs/volant/pull/1165))
- *(yaml)* load a flow collection closed at its key's column ([#1167](https://github.com/lorica-labs/volant/pull/1167))
- *(vars)* read the first existing file of a vars_files list ([#1163](https://github.com/lorica-labs/volant/pull/1163))
- *(vars)* split a free-form include_vars line into key=value options ([#1153](https://github.com/lorica-labs/volant/pull/1153))
- *(template)* find a substring with the contains test ([#1156](https://github.com/lorica-labs/volant/pull/1156))
- *(template)* load included and imported files from the search path ([#1154](https://github.com/lorica-labs/volant/pull/1154))
- *(vars)* rank include_vars under set_fact and registered values ([#1152](https://github.com/lorica-labs/volant/pull/1152))
- *(template)* keep the type after a set block that prints nothing ([#1149](https://github.com/lorica-labs/volant/pull/1149))
- *(vars)* share a play's vars_files between its hosts ([#1139](https://github.com/lorica-labs/volant/pull/1139))
- *(template)* refuse a block-closing expression without a panic ([#1140](https://github.com/lorica-labs/volant/pull/1140))
- *(executor)* share local agents between hosts instead of one per host ([#1126](https://github.com/lorica-labs/volant/pull/1126))
- *(yaml)* treat keys equal by value as one key ([#1045](https://github.com/lorica-labs/volant/pull/1045))
- *(yaml)* load a number, boolean or null mapping key ([#1044](https://github.com/lorica-labs/volant/pull/1044))
- *(yaml)* read a quoted scalar continued left of its parent ([#1020](https://github.com/lorica-labs/volant/pull/1020))

## [0.1.0-alpha.13](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.12...v0.1.0-alpha.13) - 2026-10-26

### Added

- *(transport)* run the agent over AWS Systems Manager sessions ([#1011](https://github.com/lorica-labs/volant/pull/1011))
- *(executor)* run the fact modules a play names ([#1005](https://github.com/lorica-labs/volant/pull/1005))
- *(cli)* run volant console natively, one ad hoc task per line ([#999](https://github.com/lorica-labs/volant/pull/999))
- *(cli)* run volant pull natively, with git and no Python ([#989](https://github.com/lorica-labs/volant/pull/989))
- *(transport)* run the agent in pods through kubectl ([#991](https://github.com/lorica-labs/volant/pull/991))
- *(transport)* drive the community.general.lxd and incus connections ([#982](https://github.com/lorica-labs/volant/pull/982))
- *(yaml)* warn about a mapping key written twice ([#977](https://github.com/lorica-labs/volant/pull/977))
- *(transport)* drive the containers.podman.buildah connection ([#973](https://github.com/lorica-labs/volant/pull/973))
- *(transport)* drive the community.general.chroot connection ([#965](https://github.com/lorica-labs/volant/pull/965))
- *(agent)* create a missing link natively in file ([#952](https://github.com/lorica-labs/volant/pull/952))
- *(transport)* drive the containers.podman.podman connection ([#962](https://github.com/lorica-labs/volant/pull/962))
- *(transport)* copy the agent into a target with no shell ([#954](https://github.com/lorica-labs/volant/pull/954))
- *(transport)* drive the community.docker.docker connection ([#946](https://github.com/lorica-labs/volant/pull/946))
- *(transport)* run the agent link over an exec command ([#944](https://github.com/lorica-labs/volant/pull/944))
- *(transport)* resolve connection names through ansible-core ([#942](https://github.com/lorica-labs/volant/pull/942))
- *(agent)* keep a private apt cache where the host turns it off ([#974](https://github.com/lorica-labs/volant/pull/974))
- *(agent)* run apt natively with policy_rc_d and apt-mark ([#947](https://github.com/lorica-labs/volant/pull/947))

### Fixed

- *(executor)* print a task's banner and retry lines as they happen ([#1010](https://github.com/lorica-labs/volant/pull/1010))
- *(executor)* render a loop item's fields when the loop reaches it ([#1008](https://github.com/lorica-labs/volant/pull/1008))
- *(agent)* hand shell and raw lines to /bin/sh as the reference does ([#1002](https://github.com/lorica-labs/volant/pull/1002))
- *(bridge)* give a bridged lookup the hostvars it reads ([#1000](https://github.com/lorica-labs/volant/pull/1000))
- *(bridge)* resolve action-only plugins and keep their deprecation ([#1004](https://github.com/lorica-labs/volant/pull/1004))
- *(bridge)* hand a lookup the variables that do not render ([#998](https://github.com/lorica-labs/volant/pull/998))
- *(executor)* keep the vault mark through a string filter in set_fact ([#997](https://github.com/lorica-labs/volant/pull/997))
- *(bridge)* give a plugin the action name the task wrote ([#990](https://github.com/lorica-labs/volant/pull/990))
- *(template)* report a missing src as the reference raises it ([#992](https://github.com/lorica-labs/volant/pull/992))
- *(vault)* point each undecryptable value's error at its own tag ([#993](https://github.com/lorica-labs/volant/pull/993))
- *(agent)* give stat's failure its errno cause ([#985](https://github.com/lorica-labs/volant/pull/985))
- *(bridge)* print a plugin's deprecation after its warnings ([#988](https://github.com/lorica-labs/volant/pull/988))
- *(copy)* word a source the controller cannot read as the reference ([#987](https://github.com/lorica-labs/volant/pull/987))
- *(agent)* return invocation from command and shell ([#983](https://github.com/lorica-labs/volant/pull/983))
- *(yaml)* keep escapes in template literals of YAML values ([#981](https://github.com/lorica-labs/volant/pull/981))
- *(executor)* keep the vault mark on a bare vaulted set_fact ([#980](https://github.com/lorica-labs/volant/pull/980))
- *(inventory)* list only the host named all when one exists ([#970](https://github.com/lorica-labs/volant/pull/970))
- *(playbook)* word a missing role or playbook as [ERROR] ([#976](https://github.com/lorica-labs/volant/pull/976))
- *(vars)* order and ungroup hosts that group_by moves ([#972](https://github.com/lorica-labs/volant/pull/972))
- *(playbook)* know a playbook's plugin directories before its imports ([#971](https://github.com/lorica-labs/volant/pull/971))
- *(vars)* keep the inventory's order in the keys of groups ([#969](https://github.com/lorica-labs/volant/pull/969))
- *(template)* fail a division by zero as Python does ([#967](https://github.com/lorica-labs/volant/pull/967))
- *(template)* render another host's variable in that host's context ([#966](https://github.com/lorica-labs/volant/pull/966))
- *(template)* answer the vars magic variable ([#963](https://github.com/lorica-labs/volant/pull/963))
- *(collection)* match module_defaults groups on the resolved name ([#961](https://github.com/lorica-labs/volant/pull/961))
- *(playbook)* print a task's load error as an [ERROR] block ([#960](https://github.com/lorica-labs/volant/pull/960))
- *(executor)* report include load failures and register includes ([#957](https://github.com/lorica-labs/volant/pull/957))
- *(executor)* register a task that fails before it runs ([#959](https://github.com/lorica-labs/volant/pull/959))
- *(agent)* fail the task when the agent dies under it ([#949](https://github.com/lorica-labs/volant/pull/949))
- *(executor)* end a loop at the item whose label raises ([#950](https://github.com/lorica-labs/volant/pull/950))
- *(transport)* make a missing remote_tmp as the login user ([#951](https://github.com/lorica-labs/volant/pull/951))
- *(agent)* ask apt-cache policy again only after a cache update ([#964](https://github.com/lorica-labs/volant/pull/964))
- *(agent)* read extended attribute names, not only their size ([#956](https://github.com/lorica-labs/volant/pull/956))
- *(agent)* write a plugin's put_file onto an existing file ([#953](https://github.com/lorica-labs/volant/pull/953))

## [0.1.0-alpha.12](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.11...v0.1.0-alpha.12) - 2026-10-25

### Added

- *(transport)* start a cached agent in the same ssh as the probe ([#923](https://github.com/lorica-labs/volant/pull/923))
- *(executor)* run the items of a copy or template loop side by side ([#919](https://github.com/lorica-labs/volant/pull/919))
- *(shadow)* keep a ledger and give a verdict per playbook ([#918](https://github.com/lorica-labs/volant/pull/918))
- *(agent)* send the copy plugin's stat and file in one trip ([#917](https://github.com/lorica-labs/volant/pull/917))
- *(shadow)* an unknown value for what changes between runs ([#916](https://github.com/lorica-labs/volant/pull/916))
- *(shadow)* report divergences by kind, with host, task and values ([#886](https://github.com/lorica-labs/volant/pull/886))
- *(agent)* start the Python server ahead of the first module ([#885](https://github.com/lorica-labs/volant/pull/885))
- *(shadow)* answer pause prompts and count skipped steps in a replay ([#882](https://github.com/lorica-labs/volant/pull/882))
- *(template)* run the dict, together, nested and subelements lookups ([#883](https://github.com/lorica-labs/volant/pull/883))
- *(shadow)* replay a recorded run without contacting a host ([#881](https://github.com/lorica-labs/volant/pull/881))
- *(agent)* run apt cache updates and installs natively ([#879](https://github.com/lorica-labs/volant/pull/879))
- *(shadow)* read recordings and check them against the checkout
- *(compat)* add the volant.compat collection with a record callback ([#877](https://github.com/lorica-labs/volant/pull/877))
- *(facts)* follow a template src from a loop item attribute ([#875](https://github.com/lorica-labs/volant/pull/875))
- *(facts)* follow first_found in include_vars ([#874](https://github.com/lorica-labs/volant/pull/874))
- *(agent)* answer file links, SELinux options and string booleans ([#880](https://github.com/lorica-labs/volant/pull/880))
- *(agent)* share a Python server across task environments ([#873](https://github.com/lorica-labs/volant/pull/873))

### Changed

- *(controller)* allocate with mimalloc ([#871](https://github.com/lorica-labs/volant/pull/871))

### Fixed

- *(python)* scan each module_utils file once per union build ([#941](https://github.com/lorica-labs/volant/pull/941))
- *(executor)* give items staging the same file separate rounds ([#925](https://github.com/lorica-labs/volant/pull/925))
- *(bridge)* start the helper before the first bridged loop ([#876](https://github.com/lorica-labs/volant/pull/876))

## [0.1.0-alpha.11](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.10...v0.1.0-alpha.11) - 2026-10-24

### Added

- *(inventory)* add toml output ([#865](https://github.com/lorica-labs/volant/pull/865))
- *(roles)* set the play's role name lists ([#862](https://github.com/lorica-labs/volant/pull/862))
- *(runtime)* add console and pull through the managed runtime ([#852](https://github.com/lorica-labs/volant/pull/852))
- *(adhoc)* add one-line and tree output ([#853](https://github.com/lorica-labs/volant/pull/853))
- *(agent)* keep the payload's compiled code beside it ([#849](https://github.com/lorica-labs/volant/pull/849))
- *(adhoc)* add check, diff, async and task timeout ([#848](https://github.com/lorica-labs/volant/pull/848))
- *(inventory)* add yaml output with anchors ([#851](https://github.com/lorica-labs/volant/pull/851))
- *(runtime)* add config and galaxy through the managed runtime ([#850](https://github.com/lorica-labs/volant/pull/850))
- *(runtime)* run ansible-doc through the managed runtime ([#843](https://github.com/lorica-labs/volant/pull/843))
- *(adhoc)* list hosts and report empty host sets ([#840](https://github.com/lorica-labs/volant/pull/840))
- *(profile)* count renders, layer copies, bridge calls and wire bytes ([#839](https://github.com/lorica-labs/volant/pull/839))
- *(vault)* add encrypt_string ([#837](https://github.com/lorica-labs/volant/pull/837))
- *(inventory)* add graph output ([#835](https://github.com/lorica-labs/volant/pull/835))
- *(vault)* add create, edit and rekey ([#829](https://github.com/lorica-labs/volant/pull/829))
- *(profile)* flamegraph recipe for the controller and the agent ([#830](https://github.com/lorica-labs/volant/pull/830))
- *(adhoc)* run one module against a host pattern ([#827](https://github.com/lorica-labs/volant/pull/827))
- *(inventory)* add the inventory command with list and host ([#826](https://github.com/lorica-labs/volant/pull/826))
- *(vault)* add encrypt, decrypt and view ([#825](https://github.com/lorica-labs/volant/pull/825))
- *(cli)* add shims install and remove ([#823](https://github.com/lorica-labs/volant/pull/823))
- *(cli)* dispatch on the program name ([#821](https://github.com/lorica-labs/volant/pull/821))

### Changed

- *(vars)* share the play's host lists instead of copying them ([#870](https://github.com/lorica-labs/volant/pull/870))
- *(vars)* share each host's view in the hostvars map ([#868](https://github.com/lorica-labs/volant/pull/868))
- *(executor)* publish batch progress only when it changes ([#866](https://github.com/lorica-labs/volant/pull/866))

### Fixed

- *(union-cache)* cap the cache size and cut two fixed run costs ([#869](https://github.com/lorica-labs/volant/pull/869))
- *(roles)* render a roles entry named by a template ([#860](https://github.com/lorica-labs/volant/pull/860))
- *(roles)* set role_name, ansible_role_name and the parent roles ([#859](https://github.com/lorica-labs/volant/pull/859))
- *(facts)* follow a file name built from part of a fact ([#846](https://github.com/lorica-labs/volant/pull/846))
- *(python)* keep the union cached for namespace module_utils packages ([#844](https://github.com/lorica-labs/volant/pull/844))
- *(agent)* keep the Python server when its directory is not searchable ([#847](https://github.com/lorica-labs/volant/pull/847))

## [0.1.0-alpha.10](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.9...v0.1.0-alpha.10) - 2026-10-23

### Added

- *(runtime)* print and check the SHA-256 of a packed runtime ([#769](https://github.com/lorica-labs/volant/pull/769))
- *(become)* run su over a local connection ([#755](https://github.com/lorica-labs/volant/pull/755))
- *(config)* read force_color, nocolor and deprecation_warnings ([#752](https://github.com/lorica-labs/volant/pull/752))
- *(ssh)* read usetty and ANSIBLE_SSH_USETTY ([#753](https://github.com/lorica-labs/volant/pull/753))

### Fixed

- *(copy)* print the hint line for a missing source ([#773](https://github.com/lorica-labs/volant/pull/773))
- *(bridge)* run plugin jobs in parallel and escalate only when asked ([#776](https://github.com/lorica-labs/volant/pull/776))
- *(vault)* fail on an undecryptable value as ansible-core does ([#774](https://github.com/lorica-labs/volant/pull/774))
- *(bridge)* give bridged lookups the play's variables ([#775](https://github.com/lorica-labs/volant/pull/775))
- *(template)* chain a raising filter, bridge import_playbook ([#770](https://github.com/lorica-labs/volant/pull/770))
- *(lookups)* chain a lookup failure in when or a template ([#768](https://github.com/lorica-labs/volant/pull/768))
- *(executor)* fail a bad meta, action or role task when reached ([#761](https://github.com/lorica-labs/volant/pull/761))
- *(render)* print skipped, no_log and add_host results as ansible-core ([#757](https://github.com/lorica-labs/volant/pull/757))
- *(lookups)* fail native lookups with their own message ([#764](https://github.com/lorica-labs/volant/pull/764))
- *(cli)* match the implicit Gathering Facts with --start-at-task ([#765](https://github.com/lorica-labs/volant/pull/765))
- *(inventory)* word constructed and generator errors as ansible-core ([#766](https://github.com/lorica-labs/volant/pull/766))
- *(preflight)* report a missing collection as ansible-core does ([#763](https://github.com/lorica-labs/volant/pull/763))
- *(template)* word and chain an undefined variable as ansible-core ([#754](https://github.com/lorica-labs/volant/pull/754))
- *(agent)* keep a replaced file's owner and bound PutFile ([#756](https://github.com/lorica-labs/volant/pull/756))
- *(inventory)* reject an invalid regex pattern as ansible-core does ([#759](https://github.com/lorica-labs/volant/pull/759))
- *(template)* hide volant_unsafe and accept !unsafe on a mapping key ([#758](https://github.com/lorica-labs/volant/pull/758))
- *(executor)* render a loop item's fields when the loop reaches it ([#760](https://github.com/lorica-labs/volant/pull/760))

## [0.1.0-alpha.9](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.8...v0.1.0-alpha.9) - 2026-10-21

### Added

- *(fetch)* write a dest a host named by default, protection opt-in ([#748](https://github.com/lorica-labs/volant/pull/748))
- *(template)* run dict.fromkeys and str.encode ([#702](https://github.com/lorica-labs/volant/pull/702))
- *(template)* define ansible_playbook_python ([#721](https://github.com/lorica-labs/volant/pull/721))
- *(render)* honour show_task_path_on_failure ([#723](https://github.com/lorica-labs/volant/pull/723))
- *(template)* format a text with the % operator as Python does ([#538](https://github.com/lorica-labs/volant/pull/538))
- *(fetch)* add host_named_dest_dirs for a dest a host named ([#692](https://github.com/lorica-labs/volant/pull/692))
- *(template)* run list and dict methods that change a value ([#535](https://github.com/lorica-labs/volant/pull/535))
- *(template)* add the now() and lipsum() globals ([#691](https://github.com/lorica-labs/volant/pull/691))
- *(template)* run Python str methods with their arguments and errors ([#528](https://github.com/lorica-labs/volant/pull/528))
- *(template)* read custom delimiters, a #jinja2: line and output_encoding ([#497](https://github.com/lorica-labs/volant/pull/497))
- *(include)* honor the options of include_role, include_tasks and import_role ([#468](https://github.com/lorica-labs/volant/pull/468))
- *(actions)* add host_named_paths for host-named sources ([#519](https://github.com/lorica-labs/volant/pull/519))
- *(executor)* read a directory with include_vars ([#480](https://github.com/lorica-labs/volant/pull/480))
- *(ssh)* read ansible_password and the legacy connection variables ([#469](https://github.com/lorica-labs/volant/pull/469))
- *(executor)* accept async where ansible does, fail it where not ([#449](https://github.com/lorica-labs/volant/pull/449))
- *(strategy)* run free and host_pinned plays the reference accepts ([#447](https://github.com/lorica-labs/volant/pull/447))
- *(debugger)* redo a task from the debugger prompt ([#442](https://github.com/lorica-labs/volant/pull/442))
- *(cli)* print every -vvvv line ansible prints ([#440](https://github.com/lorica-labs/volant/pull/440))
- *(runtime)* pack a runtime and install it offline ([#443](https://github.com/lorica-labs/volant/pull/443))
- *(runtime)* install collections into the runtime ([#441](https://github.com/lorica-labs/volant/pull/441))
- *(runtime)* use the managed runtime and install it on first need ([#439](https://github.com/lorica-labs/volant/pull/439))
- *(debugger)* answer every debugger command as ansible does ([#437](https://github.com/lorica-labs/volant/pull/437))
- *(runtime)* install and manage Volant's Python runtime ([#438](https://github.com/lorica-labs/volant/pull/438))
- *(executor)* template throttle and coerce it as ansible does ([#436](https://github.com/lorica-labs/volant/pull/436))
- *(runtime)* pin and fetch a verified Python build ([#434](https://github.com/lorica-labs/volant/pull/434))

### Fixed

- *(template)* keep braces a computation builds as text ([#741](https://github.com/lorica-labs/volant/pull/741))
- *(executor)* take a raised module's message from its exception ([#729](https://github.com/lorica-labs/volant/pull/729))
- *(template)* read base and default of int as ansible-core does ([#725](https://github.com/lorica-labs/volant/pull/725))
- *(roles)* make roles_path entries and the playbook directory absolute ([#714](https://github.com/lorica-labs/volant/pull/714))
- *(template)* render variables that read the inventory's names ([#730](https://github.com/lorica-labs/volant/pull/730))
- *(render)* drop invocation from result lines below -vvv ([#722](https://github.com/lorica-labs/volant/pull/722))
- *(vars)* keep inventory names that hold template syntax as data ([#724](https://github.com/lorica-labs/volant/pull/724))
- *(template)* keep integers of any width in results and templates ([#693](https://github.com/lorica-labs/volant/pull/693))
- *(test)* make the dangling link of with-filetree at run time ([#546](https://github.com/lorica-labs/volant/pull/546))
- *(actions)* turn each argv item of command into text ([#686](https://github.com/lorica-labs/volant/pull/686))
- *(executor)* let failed_when decide a task whose retries ran out ([#687](https://github.com/lorica-labs/volant/pull/687))
- *(template)* render statement blocks and comments in strings ([#532](https://github.com/lorica-labs/volant/pull/532))
- *(template)* follow Python re in the regex filters and tests ([#485](https://github.com/lorica-labs/volant/pull/485))
- *(executor)* render boolean and integer keywords written as templates ([#473](https://github.com/lorica-labs/volant/pull/473))
- *(yaml)* refuse deep nesting and large alias expansion ([#515](https://github.com/lorica-labs/volant/pull/515))
- *(executor)* render a play's hosts when the play starts ([#529](https://github.com/lorica-labs/volant/pull/529))
- *(template)* render a variable's template when a template reads it ([#483](https://github.com/lorica-labs/volant/pull/483))
- *(yaml)* load aliases and tags the way PyYAML does ([#496](https://github.com/lorica-labs/volant/pull/496))
- *(playbook)* run every with_ form whose lookup ansible-core has ([#484](https://github.com/lorica-labs/volant/pull/484))
- *(template)* build dict() from any iterable of pairs ([#527](https://github.com/lorica-labs/volant/pull/527))
- *(ssh)* accept an agent directory another link just made ([#543](https://github.com/lorica-labs/volant/pull/543))
- *(executor)* give a looped set_fact's facts to the next item ([#525](https://github.com/lorica-labs/volant/pull/525))
- *(playbook)* pass the when, tags and vars of an import_playbook on ([#533](https://github.com/lorica-labs/volant/pull/533))
- *(vars)* answer hostvars for the implicit localhost and its three names ([#489](https://github.com/lorica-labs/volant/pull/489))
- *(agent)* bound the values in one result frame from a host ([#512](https://github.com/lorica-labs/volant/pull/512))
- *(yaml)* merge the mappings a merge key names ([#481](https://github.com/lorica-labs/volant/pull/481))
- *(ssh)* refuse an agent directory another user can write ([#513](https://github.com/lorica-labs/volant/pull/513))
- *(roles)* keep role option files inside the role directory ([#508](https://github.com/lorica-labs/volant/pull/508))
- *(vars)* keep an add_host name that holds a template as data ([#514](https://github.com/lorica-labs/volant/pull/514))
- *(executor)* keep a delegate name that holds a template as data ([#506](https://github.com/lorica-labs/volant/pull/506))
- *(ssh)* keep the password file in a private directory ([#511](https://github.com/lorica-labs/volant/pull/511))
- *(config)* skip ./ansible.cfg in a world-writable directory ([#517](https://github.com/lorica-labs/volant/pull/517))
- *(template)* render a raw block's text once ([#499](https://github.com/lorica-labs/volant/pull/499))
- *(actions)* run ansible.posix.synchronize over ssh ([#495](https://github.com/lorica-labs/volant/pull/495))
- *(executor)* share the host's variables between the items of a loop ([#539](https://github.com/lorica-labs/volant/pull/539))
- *(compile)* give the play keywords to its own handlers ([#505](https://github.com/lorica-labs/volant/pull/505))
- *(executor)* read the options of a free-form command line ([#463](https://github.com/lorica-labs/volant/pull/463))
- *(executor)* resolve yum as the dnf action it redirects to ([#462](https://github.com/lorica-labs/volant/pull/462))
- *(ssh)* refuse an address that ssh would read as an option ([#471](https://github.com/lorica-labs/volant/pull/471))
- *(python)* keep the working directory off the interpreter module path ([#475](https://github.com/lorica-labs/volant/pull/475))
- *(yaml)* load a large vars file in linear time ([#490](https://github.com/lorica-labs/volant/pull/490))
- *(executor)* count a failure for the exit code when it arrives ([#461](https://github.com/lorica-labs/volant/pull/461))
- *(executor)* close the remaining deferred executor gaps ([#457](https://github.com/lorica-labs/volant/pull/457))
- *(strategy)* report a failure under free as soon as it happens ([#455](https://github.com/lorica-labs/volant/pull/455))
- *(inventory)* close the remaining deferred inventory and output gaps ([#453](https://github.com/lorica-labs/volant/pull/453))
- *(template)* close the deferred template, inventory and output gaps ([#451](https://github.com/lorica-labs/volant/pull/451))
- *(executor)* close the deferred executor output gaps ([#450](https://github.com/lorica-labs/volant/pull/450))
- *(actions)* close the deferred action and vault gaps ([#444](https://github.com/lorica-labs/volant/pull/444))
- *(inventory)* run the implicit localhost under the controller Python ([#448](https://github.com/lorica-labs/volant/pull/448))
- *(executor)* keep hosts forgiven by clear_host_errors in play ([#430](https://github.com/lorica-labs/volant/pull/430))
- *(agent)* import Instant only where the Linux tests use it ([#540](https://github.com/lorica-labs/volant/pull/540))
- *(agent)* count a huge async limit or timeout in one step ([#482](https://github.com/lorica-labs/volant/pull/482))

## [0.1.0-alpha.8](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.7...v0.1.0-alpha.8) - 2026-10-18

### Added

- *(inventory)* build constructed and generated inventories ([#372](https://github.com/lorica-labs/volant/pull/372))
- *(inventory)* load collection inventory plugins through the helper ([#371](https://github.com/lorica-labs/volant/pull/371))
- *(inventory)* read yaml and toml inventories and host ranges ([#370](https://github.com/lorica-labs/volant/pull/370))
- *(inventory)* run inventory scripts ([#368](https://github.com/lorica-labs/volant/pull/368))
- *(executor)* refresh every inventory source mid-run ([#369](https://github.com/lorica-labs/volant/pull/369))
- *(facts)* cache facts in json files and gather only when needed ([#366](https://github.com/lorica-labs/volant/pull/366))
- *(inventory)* read every source the way ansible does ([#367](https://github.com/lorica-labs/volant/pull/367))
- *(cli)* print the -vv to -vvvv lines and load modules from -M ([#360](https://github.com/lorica-labs/volant/pull/360))
- *(render)* print diffs as ansible-playbook does ([#361](https://github.com/lorica-labs/volant/pull/361))
- *(actions)* answer check mode the way each module does ([#358](https://github.com/lorica-labs/volant/pull/358))
- *(vault)* read vaulted values and files in playbooks ([#359](https://github.com/lorica-labs/volant/pull/359))
- *(ssh)* take connection and become passwords from a prompt or a file ([#356](https://github.com/lorica-labs/volant/pull/356))
- *(executor)* run plays in check and diff mode ([#355](https://github.com/lorica-labs/volant/pull/355))
- *(cli)* start at a task, step through tasks, print the version ([#352](https://github.com/lorica-labs/volant/pull/352))
- *(vault)* decrypt ansible-vault data ([#353](https://github.com/lorica-labs/volant/pull/353))
- *(ssh)* run raw and script commands on a terminal ([#351](https://github.com/lorica-labs/volant/pull/351))
- *(actions)* run collection action plugins on the bridge ([#347](https://github.com/lorica-labs/volant/pull/347))
- *(bridge)* run plugins that ignore options or wrap async ([#346](https://github.com/lorica-labs/volant/pull/346))
- *(executor)* run the remaining action plugins on the bridge ([#345](https://github.com/lorica-labs/volant/pull/345))
- *(executor)* prompt at a pause on a terminal ([#344](https://github.com/lorica-labs/volant/pull/344))
- *(bridge)* run action plugins in the Python helper ([#343](https://github.com/lorica-labs/volant/pull/343))
- *(executor)* apply add_host, group_by and set_stats results ([#342](https://github.com/lorica-labs/volant/pull/342))
- *(agent)* put a staged file at a path ([#340](https://github.com/lorica-labs/volant/pull/340))
- *(agent)* run async tasks and async_status ([#337](https://github.com/lorica-labs/volant/pull/337))
- *(executor)* run the free, host_pinned and debug strategies ([#338](https://github.com/lorica-labs/volant/pull/338))
- *(playbook)* run gather_subset and vars_prompt ([#336](https://github.com/lorica-labs/volant/pull/336))
- *(executor)* run every meta action ([#334](https://github.com/lorica-labs/volant/pull/334))
- *(become)* run su and the become_exe and become_flags keywords ([#333](https://github.com/lorica-labs/volant/pull/333))
- *(playbook)* run module_defaults and collections ([#332](https://github.com/lorica-labs/volant/pull/332))
- *(executor)* run any_errors_fatal and its sibling keywords ([#330](https://github.com/lorica-labs/volant/pull/330))
- *(handlers)* resolve templated notify names ([#331](https://github.com/lorica-labs/volant/pull/331))
- *(transport)* run the remote_user, port and connection keywords ([#329](https://github.com/lorica-labs/volant/pull/329))
- *(loops)* run index_var, extended, pause and break_when ([#328](https://github.com/lorica-labs/volant/pull/328))
- *(template)* send unknown filters, tests and lookups to the bridge ([#324](https://github.com/lorica-labs/volant/pull/324))
- *(loops)* run every with_ lookup loop ([#323](https://github.com/lorica-labs/volant/pull/323))
- *(yaml)* load !unsafe values as data ([#322](https://github.com/lorica-labs/volant/pull/322))
- *(bridge)* run filters, tests and lookups in the Python helper ([#321](https://github.com/lorica-labs/volant/pull/321))
- *(executor)* see cross-host reads under the batching opt-in ([#245](https://github.com/lorica-labs/volant/pull/245))
- *(cli)* add --profile and a switch for native modules ([#236](https://github.com/lorica-labs/volant/pull/236))
- *(agent)* run a native module and hand the task back to python ([#230](https://github.com/lorica-labs/volant/pull/230))
- *(template)* add the extract filter ([#222](https://github.com/lorica-labs/volant/pull/222))
- *(reboot)* reboot the host and wait for a new boot id ([#219](https://github.com/lorica-labs/volant/pull/219))
- loop with lookups, set the run tags, retry an action plugin ([#216](https://github.com/lorica-labs/volant/pull/216))
- *(fetch)* write a host's file under dest and nowhere else ([#215](https://github.com/lorica-labs/volant/pull/215))
- *(dnf)* run dnf through its action plugin ([#213](https://github.com/lorica-labs/volant/pull/213))
- *(python)* run modules from installed collections ([#211](https://github.com/lorica-labs/volant/pull/211))
- *(template)* add fileglob, ipwrap and the builtin aliases ([#210](https://github.com/lorica-labs/volant/pull/210))
- embed the agents in the release controller ([#206](https://github.com/lorica-labs/volant/pull/206))
- *(template)* add the remaining filters and two lookups ([#193](https://github.com/lorica-labs/volant/pull/193))
- *(actions)* unarchive a local or remote archive ([#194](https://github.com/lorica-labs/volant/pull/194))
- *(actions)* render a template on the controller and copy it ([#192](https://github.com/lorica-labs/volant/pull/192))
- *(actions)* copy a file, sending it only when it differs ([#190](https://github.com/lorica-labs/volant/pull/190))
- *(template)* add python methods, result and version tests ([#189](https://github.com/lorica-labs/volant/pull/189))
- *(template)* render a template file once, as the module does ([#188](https://github.com/lorica-labs/volant/pull/188))
- *(actions)* run package and service through their manager ([#186](https://github.com/lorica-labs/volant/pull/186))
- *(protocol)* stage files the agent hands to a module ([#183](https://github.com/lorica-labs/volant/pull/183))
- *(agent)* collect cpu, memory and routes natively ([#242](https://github.com/lorica-labs/volant/pull/242))
- *(agent)* collect the minimal facts natively ([#237](https://github.com/lorica-labs/volant/pull/237))

### Changed

- *(agent)* run user and group natively ([#254](https://github.com/lorica-labs/volant/pull/254))
- *(agent)* run the copy module natively ([#256](https://github.com/lorica-labs/volant/pull/256))
- *(protocol)* send blobs as compressed binary frames ([#253](https://github.com/lorica-labs/volant/pull/253))
- *(agent)* run package_facts and service_facts natively ([#250](https://github.com/lorica-labs/volant/pull/250))
- *(controller)* use the native setup when plays read only its keys ([#249](https://github.com/lorica-labs/volant/pull/249))
- *(vars)* read host variables through shared layers ([#239](https://github.com/lorica-labs/volant/pull/239))
- *(transport)* share one ssh connection per inventory host ([#238](https://github.com/lorica-labs/volant/pull/238))
- *(controller)* cache the python module union between runs ([#235](https://github.com/lorica-labs/volant/pull/235))
- *(agent)* run lineinfile natively ([#252](https://github.com/lorica-labs/volant/pull/252))
- *(agent)* run systemd natively ([#251](https://github.com/lorica-labs/volant/pull/251))
- *(agent)* answer an already satisfied apt task natively ([#248](https://github.com/lorica-labs/volant/pull/248))
- *(agent)* run stat and file natively ([#246](https://github.com/lorica-labs/volant/pull/246))
- *(agent)* import a module in the python server while its child runs ([#244](https://github.com/lorica-labs/volant/pull/244))

### Fixed

- *(template)* render containers, none and undefined as ansible does ([#365](https://github.com/lorica-labs/volant/pull/365))
- *(actions)* find role files from the bridged plugins ([#364](https://github.com/lorica-labs/volant/pull/364))
- *(actions)* match the reference on script, uri, wait_for_connection ([#348](https://github.com/lorica-labs/volant/pull/348))
- *(agent)* expand ~ and variables in chdir, creates and removes ([#341](https://github.com/lorica-labs/volant/pull/341))
- *(agent)* fail a missing program and expand arguments as command does ([#316](https://github.com/lorica-labs/volant/pull/316))
- *(executor)* report the discovered interpreter as a fact ([#315](https://github.com/lorica-labs/volant/pull/315))
- *(render)* print chained errors and origins as ansible-playbook does ([#319](https://github.com/lorica-labs/volant/pull/319))
- *(cli)* exit with the reference's code in the remaining cases ([#317](https://github.com/lorica-labs/volant/pull/317))
- *(executor)* report loop items and retries as ansible-playbook does ([#318](https://github.com/lorica-labs/volant/pull/318))
- *(render)* censor a no_log task's error block ([#308](https://github.com/lorica-labs/volant/pull/308))
- *(render)* print results and errors as ansible-playbook does ([#306](https://github.com/lorica-labs/volant/pull/306))
- *(yaml)* keep the last value of a key written twice ([#294](https://github.com/lorica-labs/volant/pull/294))
- *(executor)* match the reference in conditions and set_fact keys ([#293](https://github.com/lorica-labs/volant/pull/293))
- run library modules and print warnings like the reference ([#263](https://github.com/lorica-labs/volant/pull/263))
- *(executor)* match the reference in handlers, retries and batches ([#262](https://github.com/lorica-labs/volant/pull/262))
- *(agent)* survive a native panic and keep release builds honest ([#261](https://github.com/lorica-labs/volant/pull/261))
- *(template)* match the reference in more templating cases ([#260](https://github.com/lorica-labs/volant/pull/260))
- *(agent)* keep argument values out of hand-back reasons ([#258](https://github.com/lorica-labs/volant/pull/258))
- *(template)* fail a concatenation holding an undefined value ([#234](https://github.com/lorica-labs/volant/pull/234))
- *(template)* fail a text filter over a container holding undefined ([#229](https://github.com/lorica-labs/volant/pull/229))
- *(template)* propagate undefined through filters like ansible-core ([#228](https://github.com/lorica-labs/volant/pull/228))
- *(executor)* count a looped include whose items all skip ([#227](https://github.com/lorica-labs/volant/pull/227))
- *(executor)* read when before failing on an undefined loop ([#223](https://github.com/lorica-labs/volant/pull/223))
- *(transport)* reuse a cached agent only if it is the same binary ([#221](https://github.com/lorica-labs/volant/pull/221))
- *(render)* print a loop's skipping line when every item skipped ([#202](https://github.com/lorica-labs/volant/pull/202))
- *(executor)* set the search path before a task's own vars resolve ([#200](https://github.com/lorica-labs/volant/pull/200))
- *(include)* hand a role's keywords to the tasks it includes ([#199](https://github.com/lorica-labs/volant/pull/199))
- *(vars)* load an empty vars file and render ignore_errors late ([#196](https://github.com/lorica-labs/volant/pull/196))
- *(agent)* keep a staged file to the connection that sent it ([#191](https://github.com/lorica-labs/volant/pull/191))

### Added

- Answer common modules natively in the agent: `setup`, `stat`, `file`, `apt` (when nothing needs doing), `systemd` and `systemd_service`, `lineinfile`, `copy`, `package_facts`, `service_facts`, `user` and `group`. A native module gives the reference module's result, key for key, when a task's arguments stay within what it implements. Otherwise it hands the task to the Python module before it changes anything on the host. `dnf` and every other module still run in Python. ([#230](https://github.com/lorica-labs/volant/pull/230), [#246](https://github.com/lorica-labs/volant/pull/246), [#248](https://github.com/lorica-labs/volant/pull/248), [#250](https://github.com/lorica-labs/volant/pull/250), [#251](https://github.com/lorica-labs/volant/pull/251), [#252](https://github.com/lorica-labs/volant/pull/252), [#254](https://github.com/lorica-labs/volant/pull/254), [#256](https://github.com/lorica-labs/volant/pull/256))
- Gather facts natively on Debian and Ubuntu: the collectors of `gather_subset: min`, the processor and memory facts and the default routes and addresses. Volant uses the native collector only when every fact the run can read is one it produces, and ansible-core's `setup` otherwise. `--facts auto|python|native` overrides the choice. ([#237](https://github.com/lorica-labs/volant/pull/237), [#242](https://github.com/lorica-labs/volant/pull/242), [#249](https://github.com/lorica-labs/volant/pull/249))
- `--profile` prints where a run's time went after the recap, on standard error, with the path each module's tasks took and why a native module handed a task back. `VOLANT_PROFILE_JSON=<file>` writes the same data as JSON lines. ([#236](https://github.com/lorica-labs/volant/pull/236))
- `[volant] native_modules` (`VOLANT_NATIVE_MODULES`) and `[volant] ssh_control_master` (`VOLANT_SSH_CONTROL_MASTER`), both on by default, turn native modules and ssh connection sharing off. ([#236](https://github.com/lorica-labs/volant/pull/236), [#238](https://github.com/lorica-labs/volant/pull/238))
- Add the `extract` filter. ([#222](https://github.com/lorica-labs/volant/pull/222))
- Run `copy` as an action plugin: `stat` the destination, then `file` or a staged `copy`, sending nothing when the file already matches.
- Run `package` as an action plugin: pick the module from the host's package manager, gathered with a filtered `setup` when it is not already a fact.
- Run `service` as an action plugin: pick the module from the host's init system (`use:`, then a fact, then a filtered `setup`), falling back to the `service` module for a name none of the known backends carries rather than failing the task.
- Run `template` as an action plugin: render the file on the controller once, then hand it to the same path `copy` uses.
- Run `unarchive` as an action plugin: extract a controller archive or one already on the host, skipping the task when `creates:` already exists.
- Add the Jinja filters, tests, methods and lookups the template engine was missing: `b64decode`, `b64encode`, `comment`, `difference`, `intersect`, `union`, `flatten`, `from_yaml`, `to_yaml`, `to_nice_yaml`, `to_uuid`, `type_debug`, `quote` and `regex_escape`; the `changed`, `failed`, `succeeded`, `skipped` and `version` tests; a handful of Python methods on strings and mappings, through `minijinja-contrib`; and the `first_found` and `template` lookups.
- Run `reboot` as an action plugin: shut the host down, then reconnect until it answers with a new boot id and its test command succeeds.
- Run `with_first_found` and `with_fileglob` loops, set `ansible_run_tags` and `ansible_skip_tags` from `--tags` and `--skip-tags`, and retry a task backed by an action plugin under `until`, running its whole sequence of sub-tasks again on each attempt. `retries: R` is now up to R + 1 runs, as in the reference. ([#216](https://github.com/lorica-labs/volant/pull/216))
- Run `fetch` as an action plugin, writing a host's file onto the controller under `dest` and nowhere else, refusing a path that would land outside it. ([#215](https://github.com/lorica-labs/volant/pull/215))
- Run `dnf` as an action plugin, picking the `dnf` or `dnf5` module from the host's package manager. ([#213](https://github.com/lorica-labs/volant/pull/213))
- Run modules from installed collections, such as `ansible.posix.sysctl` or `community.general.ufw`, on the warm Python path. The controller's ansible-core says what each name is, and a missing collection, a collection's action plugin or a module that cannot be built is refused before the first connection. Volant never installs a collection. ([#211](https://github.com/lorica-labs/volant/pull/211))
- Add the `fileglob` lookup and the `ansible.utils.ipwrap` filter, and answer every filter and test under its `ansible.builtin.*` name too. ([#210](https://github.com/lorica-labs/volant/pull/210))
- An install script: `curl -fsSL https://volant.sh/install.sh | sh` installs the newest release, controller and agents together, after checking its checksum.
- The release controller carries its agents. `cargo binstall volant`, the shell installer and the release archives give a `volant` that runs local and SSH tasks with nothing else installed. On first use the agents are extracted to `~/.cache/volant/agents/<version>`, or under `$XDG_CACHE_HOME`.

### Changed

- Share one OpenSSH connection per inventory host (`ControlMaster`, a `ControlPath` of Volant's own, `ControlPersist=30s`), unless your ssh configuration or `ansible_ssh_*_args` already set up sharing. At startup Volant raises its soft limit on open files up to the hard limit. ([#238](https://github.com/lorica-labs/volant/pull/238))
- Cache the union of Python modules on the controller between runs, under `$XDG_CACHE_HOME/volant/unions/`. It is rebuilt whenever a source file of ansible-core or a collection, the interpreter, `ansible.cfg` or the `ANSIBLE_*` environment changes. ([#235](https://github.com/lorica-labs/volant/pull/235))
- Protocol version 6 sends module blobs and staged files as raw bytes, compressed with deflate, instead of base64 inside JSON. A controller and an agent of different versions refuse each other, as before. ([#253](https://github.com/lorica-labs/volant/pull/253))
- The Python server on the host imports a module while that module's first child runs, so later tasks of the same module start with it loaded. ([#244](https://github.com/lorica-labs/volant/pull/244))
- Host variables are read through shared layers instead of being merged and copied for every task. ([#239](https://github.com/lorica-labs/volant/pull/239))
- Under the `batching` opt-in, a host also waits in front of a task that reads another host through a template body, a variable's definition or `delegate_to`. Batching stays off by default. ([#245](https://github.com/lorica-labs/volant/pull/245))
- A filter given an undefined value now lets it through as ansible-core does, so `nope | dict2items | default('x')` gives `x`. `join`, `string`, `quote`, `sum` and the `~` operator now fail when their input holds an undefined value anywhere inside, as the reference does, where they used to render a partial value and report the task green. ([#228](https://github.com/lorica-labs/volant/pull/228), [#229](https://github.com/lorica-labs/volant/pull/229), [#234](https://github.com/lorica-labs/volant/pull/234))
- A registered result no longer carries the module's top-level `invocation`, as in the reference. The items of a loop keep theirs. ([#236](https://github.com/lorica-labs/volant/pull/236))
- Agents are looked up in `VOLANT_AGENT_DIR` first, then among the agents built into the controller, then beside the executable.
- Release archives no longer contain the agents. They are still published on their own, in the `volant-agent-*` archives.
- A `copy`, `template` or `unarchive` task whose `src` was named by a managed host is now rejected before the file is looked up, rather than sent the way the reference sends it: a host that controls a command's output or a fact could otherwise have any file the operator can read copied to it.
- The [documentation site](https://volant.sh/) moves to volant.sh and is rebuilt with sections, search and diagrams. It adds pages on installation, compatibility, the command line, configuration, inventories and exit codes.

### Fixed

- A task whose loop names an undefined variable reads its `when` first, and is skipped when it is false, as in the reference. ([#223](https://github.com/lorica-labs/volant/pull/223))
- A looped `include_tasks` or `include_role` whose items all skip prints its `skipping:` line and counts the host as skipped. ([#227](https://github.com/lorica-labs/volant/pull/227))
- A cached agent on a host is reused only if it is the exact binary the controller would upload. A different build that reported the same version used to be run as the agent. Reusing a cached agent now needs an agent for the host's architecture on the controller; the release controller embeds both.
- A controller started through a symbolic link finds its agents next to the file the link points at. On macOS it used to look in the directory of the link.
- A file staged for a module belongs to the connection that sent it. Two links to one host no longer consume each other's files, and a staged file left by a cancelled batch, a lost link or a killed agent is cleaned up. ([#191](https://github.com/lorica-labs/volant/pull/191))
- A vars file holding only `---` and a comment loads as an empty mapping, a templated `ignore_errors` is rendered when the task runs, `ansible_search_path` is set for every task and `role_path` for a role's, and Python module results get `stdout_lines` and `stderr_lines`. ([#196](https://github.com/lorica-labs/volant/pull/196))
- Tasks brought in by `include_tasks` or `include_role` inherit the tags and other keywords of the play, role and blocks around the statement. Under `--tags`, a tagged role's included files used to run nothing while the run exited 0. The Python union also carries the modules of every file of the roles in play, and a failed module's `exception` no longer shows as a raw object. ([#199](https://github.com/lorica-labs/volant/pull/199))
- A task's own `vars:` built from a lookup that needs the role's search path, such as `lookup('template')`, now resolve. ([#200](https://github.com/lorica-labs/volant/pull/200))
- A loop whose every item was skipped prints the task's own `skipping:` line after the item lines, as ansible-core does. ([#202](https://github.com/lorica-labs/volant/pull/202))
- A `notify` naming no handler in a dynamically included file ends the run with exit code 1, as ansible-core does. `fatal:` lines no longer show `"failed": true`, module warnings are printed as `[WARNING]:` lines, and an interrupted `pause` ends the run without counting a failure. ([#204](https://github.com/lorica-labs/volant/pull/204))

## [0.1.0-alpha.7](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.6...v0.1.0-alpha.7) - 2026-09-22

### Security

- A managed host can no longer set its own connection settings through the facts a module returns. Until this release, a fact module's `ansible_facts` reached the host's variables unfiltered, so a host could change the address, user and ssh arguments of its own next task, including `-oProxyCommand`, which runs a command on the controller. It could also pick the Python interpreter its next module ran under, switch the connection to `local` to move its next task onto the controller, and move `ansible_remote_tmp` so that a planted agent ran as root on the next `become` task. Volant now strips the names ansible-core's `clean_facts()` strips, plus `ansible_remote_tmp`, which ansible-core does not use this way, and prints the same warning. ([#181](https://github.com/lorica-labs/volant/pull/181))

### Added

- Run ansible-core's Python modules on managed hosts. The controller builds one content-addressed zip of the modules a run needs and their `module_utils`, and sends it to each host once. A Python server in the agent loads it once and forks a child per task, so running a module costs tens of milliseconds rather than starting a new interpreter for each one. The host needs a Python interpreter but not ansible-core; the controller needs ansible-core. Modules the reference runs through an action plugin, such as `copy`, `template`, `service` and `package`, are still refused before the first connection. ([#158](https://github.com/lorica-labs/volant/pull/158), [#159](https://github.com/lorica-labs/volant/pull/159), [#163](https://github.com/lorica-labs/volant/pull/163), [#166](https://github.com/lorica-labs/volant/pull/166), [#171](https://github.com/lorica-labs/volant/pull/171))
- Gather facts with ansible-core's own `setup` module when a play asks for them. Gathered facts are data from the host and are never rendered as templates. ([#173](https://github.com/lorica-labs/volant/pull/173))
- Run `assert`, `fail` and `pause` on the controller. ([#179](https://github.com/lorica-labs/volant/pull/179))

### Changed

- A play that does not write `gather_facts: false` now gathers facts, so it needs ansible-core on the controller and is refused before the first connection without it. ([#173](https://github.com/lorica-labs/volant/pull/173))
- Gathered facts now rank above the inventory and below the play's, role's and task's own variables, as in ansible-core. A playbook that sets a variable with the same name as a gathered fact now reads its own value. ([#181](https://github.com/lorica-labs/volant/pull/181))
- An escalated connection is kept for the whole play instead of being rebuilt at every task. On a thirty-five task playbook against one host this took the run from 872 ms to 226 ms per task. A run can now hold two connections per host, so a controller limited to 1024 open files reaches that limit at about 169 escalating hosts. ([#178](https://github.com/lorica-labs/volant/pull/178))

### Fixed

- `ansible_facts[...]` uses the same keys as ansible-core, without an `ansible_` prefix, and a fact a module returns without the prefix keeps its name. ([#181](https://github.com/lorica-labs/volant/pull/181))
- A command skipped because of `creates:` or `removes:` is reported as `ok`, as in ansible-core, rather than as skipped. ([#181](https://github.com/lorica-labs/volant/pull/181))
- A registered result carries `changed` and `failed` the way ansible-core's does, and a result such as `rc: "2"` counts as a failure as it does there. ([#181](https://github.com/lorica-labs/volant/pull/181))
- The `timeout:` keyword applies to tasks that run on the controller. ([#179](https://github.com/lorica-labs/volant/pull/179))

## [0.1.0-alpha.6](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.5...v0.1.0-alpha.6) - 2026-09-20

### Added

- Every release archive now carries the two Linux agents, so one download is enough for a first run over SSH. ([#147](https://github.com/lorica-labs/volant/pull/147))
- The documentation lists which arguments each native module reads, and the pre-flight refuses the ones it does not. ([#145](https://github.com/lorica-labs/volant/pull/145))

### Changed

- Hosts now meet in front of every task, as Ansible's `linear` strategy promises. The previous behavior, where each host ran ahead through tasks that did not read another host's state, is available behind the `[volant] batching` option. ([#140](https://github.com/lorica-labs/volant/pull/140))
- Resolving variables on large inventories is faster: inventory-wide values are built once per batch and shared across hosts. ([#134](https://github.com/lorica-labs/volant/pull/134))

### Fixed

- A module result is data and is never rendered again as a template on the controller. ([#139](https://github.com/lorica-labs/volant/pull/139))
- The connection settings come from a host's effective variables, including `group_vars`, task `vars`, `set_fact` and `--extra-vars`, not only from the inventory. ([#141](https://github.com/lorica-labs/volant/pull/141))
- `creates` and `removes` are resolved in the directory the command runs in. ([#142](https://github.com/lorica-labs/volant/pull/142))
- A task's timeout covers the child process, its output streams and the write to its standard input. ([#144](https://github.com/lorica-labs/volant/pull/144)), ([#154](https://github.com/lorica-labs/volant/pull/154))
- A `remote_tmp` whose `~` part is not a user name is refused. ([#146](https://github.com/lorica-labs/volant/pull/146))
- Every event a task produces is shown, through the same output renderer as the rest of the run. ([#143](https://github.com/lorica-labs/volant/pull/143))
- What a dynamic include brings in is checked by the pre-flight before it runs. ([#155](https://github.com/lorica-labs/volant/pull/155))

## [0.1.0-alpha.5](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.4...v0.1.0-alpha.5) - 2026-09-16

### Added

- The whole ansible-core 2.19 grammar loads, and whatever this release cannot run is refused by name before the first connection. ([#98](https://github.com/lorica-labs/volant/pull/98))
- Plays compile into a flat list of steps, with blocks kept as spans. ([#101](https://github.com/lorica-labs/volant/pull/101))
- Roles load from the standard paths, with dependencies, argument specs and `import_tasks`. ([#102](https://github.com/lorica-labs/volant/pull/102))
- `--tags`, `--skip-tags` and the listing commands, with output identical to Ansible's. ([#103](https://github.com/lorica-labs/volant/pull/103))
- Blocks with `rescue` and `always`, and the `ansible_failed_task` and `ansible_failed_result` facts. ([#104](https://github.com/lorica-labs/volant/pull/104))
- Handlers, run at every flush point. ([#105](https://github.com/lorica-labs/volant/pull/105))
- `until`, `retries` and `delay`, `no_log`, and `environment`. ([#107](https://github.com/lorica-labs/volant/pull/107))
- `serial` batches, with the run stopping when a batch loses every host. ([#108](https://github.com/lorica-labs/volant/pull/108))
- `include_tasks`, `include_role` and `include_vars`, resolved while the play runs. ([#109](https://github.com/lorica-labs/volant/pull/109))
- `run_once` and `delegate_to`, with the delegated task running over the delegate's own connection. ([#115](https://github.com/lorica-labs/volant/pull/115))

### Changed

- Every host reads one shared `hostvars` map instead of its own copy. ([#116](https://github.com/lorica-labs/volant/pull/116))

### Fixed

- The host that runs a `run_once` task is elected once for the whole batch. ([#118](https://github.com/lorica-labs/volant/pull/118))

## [0.1.0-alpha.4](https://github.com/lorica-labs/volant/compare/v0.1.0-alpha.3...v0.1.0-alpha.4) - 2026-09-09

### Added

- The full host-pattern grammar: wildcards, `!` exclusions and `&` intersections. ([#78](https://github.com/lorica-labs/volant/pull/78))
- The `ssh` connection, with the agent uploaded once and cached on each host. ([#79](https://github.com/lorica-labs/volant/pull/79))
- Agent connections are kept across plays, and `forks` limits how many hosts run at once. ([#82](https://github.com/lorica-labs/volant/pull/82))
- `become` through `sudo`, from keywords and host variables. ([#83](https://github.com/lorica-labs/volant/pull/83))
- A task that reads `hostvars` waits for the other hosts to reach it. ([#85](https://github.com/lorica-labs/volant/pull/85))

### Fixed

- Loop failures, empty loops, and one recap per playbook. ([#86](https://github.com/lorica-labs/volant/pull/86))
- Key order, `omit` in nested structures, and YAML 1.1 integers. ([#87](https://github.com/lorica-labs/volant/pull/87))
- Escalation to any user, a bound on open connections, and exit codes that match Ansible's. ([#90](https://github.com/lorica-labs/volant/pull/90))

## [0.1.0-alpha.3](https://github.com/lorica-labs/volant/releases/tag/v0.1.0-alpha.3) - 2026-09-08

This entry covers the first three pre-releases.

### Added

- `volant playbook` and `volant-playbook`: run playbooks made of `command`, `shell` and `raw` tasks, with ansible-playbook's output, recap and exit codes.
- Static INI inventories with groups, children and group variables; implicit `localhost`.
- The agent binary, running task batches with fail-fast and cancellation.
- Variables from inventories, `group_vars/` and `host_vars/` directories, play `vars` and `vars_files`, task `vars`, `--extra-vars`, `register` and `set_fact`, with Ansible's precedence.
- Jinja2 templating in strict mode, with the common Ansible filters, tests and lookups, checked against ansible-core.
- Task keywords `when`, `loop`, `with_items`, `loop_control`, `register`, `changed_when`, `failed_when`, `timeout`; controller-side `set_fact` and `debug`.
- `--limit`, `ansible.cfg` inventory and timeout, `ansible_version` and `volant_version` variables.
- The `ssh` connection: the agent is uploaded once per host, cached under `remote_tmp` per version, and reused by every later run. Space is checked before the write and the upload is atomic.
- `become` through `sudo`, as a play or task keyword and as `ansible_become*` host variables, with the escalation password read from `-K` or from a variable and never written anywhere. The agent an escalated task runs is cached under the target user's own home, so escalating to an account other than `root` works on a host whose home directories are private.
- `forks`, bounding how many hosts a play works on at once, readable as `ansible_forks`.
- One agent link per host and target user. The host's own link is held for the whole run across plays, with a single reconnect when a link dies between plays; an escalated link lasts as long as the batch that needs it, so `forks` bounds the connections open as well as the hosts working.
- The full host-pattern grammar: wildcards inside names, `!` exclusions, `&` intersections and `[N]`, `[N:M]`, `[N-M]` subscripts.
- New flags `-u`, `--private-key`, `-f`, `-b`, `--become-user`, `--become-method` and `-K`, and the `ansible.cfg` keys `remote_user`, `private_key_file`, `host_key_checking`, `remote_tmp`, `forks` and the `[privilege_escalation]` section.
- Run-level refusals exit with the code the reference gives them: 4 for a playbook that does not parse and for a `vars_files` value of the wrong type, 1 for a playbook file that is not there and for a pattern that leaves no hosts, 2 for a setting that is refused.
- A `--limit` pattern that matches no host warns and narrows the run to what it did match, instead of narrowing it silently.
- A configuration file that is there and cannot be read stops the run instead of falling back to the defaults.

### Changed

- `raw` no longer reports `cmd`, `start`, `end` or `delta`, matching Ansible.
- A host whose connection type is unknown is reported unreachable; the run continues.
- Hosts that fail or become unreachable are left out of the following plays.
- A host reading another host's variables now waits for the others to reach the same task, so `hostvars` holds what the reference would show there.
- `ansible_play_hosts` and its aliases shrink as hosts fail during a play, instead of listing the play's original hosts.
- Each playbook on the command line prints its own recap.
- Mapping keys keep the order the playbook wrote them, in results and in rendered output.

### Fixed

- Interrupting a run now cancels running tasks on every host and kills their whole process group; `SIGTERM` is handled like Ctrl-C.
- A program killed by a signal reports the negative signal number as its return code.
- Banner widths count characters, not bytes.
- A failing loop item now reports its own message and the recap counts it as failed, not as changed; an empty loop skips with `skipped_reason` and an empty `results` list.
- `omit` is removed from lists as well as from dictionaries, at any depth.
- Integers are typed as YAML 1.1 does, so `0o755`, `0x1f` and `1_000` read the way the reference reads them, and the `bool` filter accepts only the spellings Ansible accepts.
- An inventory name that is both a host and a group resolves to the host and warns once per run, as the reference does.
- A group listed as its own descendant no longer drops hosts from `all`, which had made `!web`, `&web` and an empty pattern select the wrong set.
