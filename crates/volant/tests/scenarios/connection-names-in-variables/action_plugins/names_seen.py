# SPDX-License-Identifier: GPL-3.0-or-later
from ansible.plugins.action import ActionBase


class ActionModule(ActionBase):
    def run(self, tmp=None, task_vars=None):
        result = super().run(tmp, task_vars)
        result["msg"] = self._templar.template(task_vars["in_play"])
        result["given"] = self._task.args["given"]
        return result
