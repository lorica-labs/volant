#!/usr/bin/python
from ansible.module_utils.basic import AnsibleModule


def main():
    module = AnsibleModule(argument_spec={})
    module.exit_json(
        facility=module._syslog_facility,
        no_log=module.no_log,
        special_fs=module._selinux_special_fs,
    )


if __name__ == "__main__":
    main()
