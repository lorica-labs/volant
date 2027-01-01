#!/usr/bin/python
import os
import time

from ansible.module_utils.basic import AnsibleModule


def main():
    module = AnsibleModule(argument_spec=dict(under=dict(type="path"), sleep=dict(type="int", default=0)))
    path = module.tmpdir
    with open(os.path.join(path, "kept"), "w") as out:
        out.write("x")
    time.sleep(module.params["sleep"])
    module.exit_json(
        under=os.path.dirname(os.path.realpath(path)) == os.path.realpath(module.params["under"]),
        mode="%o" % (os.stat(path).st_mode & 0o7777),
    )


main()
