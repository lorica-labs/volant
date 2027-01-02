# SPDX-License-Identifier: GPL-3.0-or-later
from ansible.plugins.action import ActionBase


class ActionModule(ActionBase):
    def run(self, tmp=None, task_vars=None):
        names = ("ansible_shell_type", "ansible_ssh_timeout", "ansible_password")
        seen = {name: str(task_vars.get(name)) for name in names}
        return dict(seen=seen, loaded=self._connection._shell._load_name)
