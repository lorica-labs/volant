# SPDX-License-Identifier: GPL-3.0-or-later
"""Records the goldens with the reference ansible-core: `generate.py [kind...]`, every kind when
none is named; `windows`, which needs a Windows host, only when named. `module:<case or group>` records only those module cases, `windows:<connection>` only that connection. The interpreter comes from the ansible-core tool environment, which has PyYAML.
"""
import sys

from reference import command_names, galaxy, inventory, module, scenario, shadow, template, windows
from reference.run import Failed, check_reference

# In this order when all run: `module` last, as the only kind that creates an account and a group
# on the machine.
KINDS = {
    "template": template,
    "inventory": inventory,
    "scenario": scenario,
    "command-names": command_names,
    "shadow": shadow,
    "galaxy": galaxy,
    "module": module,
}
# Recorded only when named: it needs a Windows host and its passwords.
ON_REQUEST = {"windows": windows}


def main(names) -> int:
    asked = {}
    for name in names:
        kind, _, only = name.partition(":")
        asked.setdefault(kind, [])
        if only:
            asked[kind].append(only)
    unknown = [kind for kind in asked if kind not in KINDS and kind not in ON_REQUEST]
    if unknown:
        print(f"no golden kind named {', '.join(unknown)}: the kinds are {', '.join([*KINDS, *ON_REQUEST])}", file=sys.stderr)
        return 2
    only_kinds = [kind for kind, only in asked.items() if only and kind not in ("module", "windows")]
    if only_kinds:
        print(f"only the module and windows kinds record single cases, not {', '.join(only_kinds)}", file=sys.stderr)
        return 2
    try:
        check_reference()
        for name, kind in KINDS.items():
            if not asked or name in asked:
                kind.record(*([asked[name]] if asked.get(name) else []))
        for name, kind in ON_REQUEST.items():
            if name in asked:
                kind.record(*([asked[name]] if asked[name] else []))
    except Failed as e:
        print(e, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
