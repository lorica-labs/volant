#!/usr/bin/python
# SPDX-License-Identifier: GPL-3.0-or-later
"""Takes a `no_log` option and answers with it, and with whatever it masks itself."""
from ansible.module_utils.basic import AnsibleModule


def main():
    module = AnsibleModule(
        argument_spec={"token": {"type": "str", "no_log": True}, "plain": {"type": "str"}}
    )
    token, plain = module.params["token"], module.params["plain"]
    try:
        from ansible.module_utils.secrets import mask_secrets

        inside = mask_secrets("inside %s" % plain)
    except ImportError:
        inside = "no masking"
    module.exit_json(changed=False, echoed="token %s" % token, plain=plain, inside=inside)


if __name__ == "__main__":
    main()
