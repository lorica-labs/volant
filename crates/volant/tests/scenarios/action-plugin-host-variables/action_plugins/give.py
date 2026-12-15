# SPDX-License-Identifier: GPL-3.0-or-later
from ansible._internal._task import VariableLayer
from ansible.plugins.action import ActionBase


class ActionModule(ActionBase):
    def run(self, tmp=None, task_vars=None):
        super().run(tmp, task_vars)
        for layer, variables in self._task.args.items():
            if layer == "REGISTER_VARS":
                self.register_host_variables(variables)
            elif layer not in ("fail", "ansible_facts"):
                self.register_host_variables(variables, VariableLayer[layer])
        result = {"changed": False, "failed": "fail" in self._task.args, "msg": "given"}
        if "ansible_facts" in self._task.args:
            result["ansible_facts"] = self._task.args["ansible_facts"]
        return result
