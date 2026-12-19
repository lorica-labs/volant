import json

from ansible.plugins.callback import CallbackBase


class CallbackModule(CallbackBase):
    CALLBACK_VERSION = 2.0
    CALLBACK_TYPE = "aggregate"
    CALLBACK_NAME = "seen"
    CALLBACK_NEEDS_ENABLED = True

    def say(self, kind, result):
        shown = {
            key: value
            for key, value in result.result.items()
            if key in ("_ansible_no_log", "_ansible_item_label", "censored", "msg", "results")
        }
        text = json.dumps(shown, sort_keys=True, default=str)
        self._display.display("SEEN %s %s" % (kind, text))

    def v2_runner_on_ok(self, result):
        self.say("ok", result)

    def v2_runner_on_skipped(self, result):
        self.say("skipped", result)

    def v2_runner_item_on_ok(self, result):
        self.say("item ok", result)

    def v2_runner_item_on_skipped(self, result):
        self.say("item skipped", result)
