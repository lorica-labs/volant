from ansible.parsing.dataloader import DataLoader
from ansible.plugins.callback import CallbackBase
from ansible.template import Templar


class CallbackModule(CallbackBase):
    CALLBACK_VERSION = 2.0
    CALLBACK_TYPE = "aggregate"
    CALLBACK_NAME = "probe"
    CALLBACK_NEEDS_ENABLED = True

    def v2_playbook_on_play_start(self, play):
        self._play = play
        manager = play.get_variable_manager()
        batch = manager.get_vars(play=play)["vars"]["ansible_play_batch"]
        self._display.display("PROBE play batch=%s first_block=%d extra=%s" % (
            batch, len(play.get_tasks()[0]), manager.extra_vars))

    def v2_playbook_on_task_start(self, task, is_conditional):
        self._display.display("PROBE task %s name=%s role=%s" % (task.get_name(), task.name, task._role))

    def v2_runner_on_ok(self, result):
        values = self._play.get_variable_manager().get_vars(
            play=self._play, host=result._host, task=result._task)
        rendered = Templar(loader=DataLoader(), variables=values).template(values["greeting"])
        self._display.display("PROBE ok %s color=%s port=%s greeting=%s" % (
            result._host.get_name(), values["color"], values.get("web_port"), rendered))
