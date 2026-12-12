from __future__ import annotations

from ansible.plugins.action import ActionBase


class ActionModule(ActionBase):
    def run(self, tmp=None, task_vars=None):
        self._display.deprecated("old action", version="2.99")
        self._display.warning("careful")
        return dict(changed=False)
