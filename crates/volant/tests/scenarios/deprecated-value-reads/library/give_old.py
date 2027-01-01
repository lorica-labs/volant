#!/usr/bin/python
# SPDX-License-Identifier: GPL-3.0-or-later
from __future__ import annotations

from ansible.module_utils.basic import AnsibleModule
from ansible.module_utils.datatag import deprecate_value


def main():
    module = AnsibleModule(argument_spec={"help": {"type": "str"}})
    old = deprecate_value(
        "an old thing",
        "`old` is deprecated.",
        version="9.9999",
        help_text=module.params["help"],
    )
    module.exit_json(changed=False, old=old, other="new", held={"deep": [old, 1]})


if __name__ == "__main__":
    main()
