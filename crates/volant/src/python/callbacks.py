"""Python callback plugins for one run of the controller, which sends each event as a frame.

Standard output and standard error are the run's own, so what a plugin prints lands where it
lands under ansible-playbook. The frames travel over the socket given as standard input. Loading
and dispatch are ansible-core's own `TaskQueueManager`, built without what it needs to run tasks.
"""

import copy
import json
import os
import socket
import struct
import sys
import threading
import types

TQM = []
PLAYBOOK = []
TASKS = {}
HOSTS = {}
ROLES = {}
CHANNEL = []


def read_frame(stream):
    header = stream.read(4)
    if len(header) < 4:
        return None
    payload = stream.read(struct.unpack(">I", header)[0])
    return json.loads(payload)


def write_frame(stream, message):
    payload = json.dumps(message).encode()
    stream.write(struct.pack(">I", len(payload)))
    stream.write(payload)
    stream.flush()


def load(request):
    """The run's callbacks, as `TaskQueueManager.load_callbacks` chooses them. The count is what
    the controller keeps the helper for: `stdout` is empty when the controller prints stdout."""
    from ansible import constants as C, context
    from ansible.executor.task_queue_manager import TaskQueueManager
    from ansible.module_utils.common.collections import ImmutableDict
    from ansible.parsing.dataloader import DataLoader
    from ansible.plugins.loader import add_all_plugin_dirs, init_plugin_loader
    from ansible.utils.collection_loader import AnsibleCollectionConfig
    from ansible.utils.display import Display

    context.CLIARGS = ImmutableDict({"connection": C.DEFAULT_TRANSPORT, **request["cliargs"]})
    Display().verbosity = request["cliargs"]["verbosity"]
    init_plugin_loader()
    for directory in request["dirs"]:
        add_all_plugin_dirs(directory)
    AnsibleCollectionConfig.playbook_paths = list(request["dirs"])
    C.CALLBACKS_ENABLED = request["enabled"]
    tqm = TaskQueueManager.__new__(TaskQueueManager)
    tqm._stdout_callback_name = request["stdout"] or "default"
    tqm._run_additional_callbacks = request["additional"]
    tqm._run_tree = False
    tqm._callback_plugins = []
    tqm._callback_lock = threading.Lock()
    # What `load_callbacks` templates the callbacks' documented variables with: no extra vars here.
    tqm._loader = DataLoader()
    tqm._variable_manager = types.SimpleNamespace(_extra_vars={})
    tqm.load_callbacks()
    if not request["stdout"]:
        tqm._callback_plugins.pop(0)
    TQM.append(tqm)
    return len(tqm._callback_plugins)


def host(name):
    from ansible.inventory.host import Host

    return HOSTS.setdefault(name, Host(name))


def trusted(value):
    """`value` as the reference loads it from a playbook: its text trusted as templates."""
    from ansible.template import trust_as_template

    if isinstance(value, str):
        return trust_as_template(value)
    if isinstance(value, dict):
        return {key: trusted(item) for key, item in value.items()}
    if isinstance(value, list):
        return [trusted(item) for item in value]
    return value


def ask(query):
    """The variables the controller answers `query` with, asked while a plugin waits for them.
    Only what came from the playbook or the inventory is trusted as templates."""
    requests, frames = CHANNEL
    write_frame(frames, {"ask": query})
    answer = read_frame(requests)["vars"]
    untrusted = set(answer["untrusted"])
    return {name: value if name in untrusted else trusted(value) for name, value in answer["vars"].items()}


class Variables:
    """The play's variable manager as a plugin reads it: each read asks the controller, which
    answers with the variables the engine holds for that host and task."""

    @property
    def extra_vars(self):
        return ask({"extra": True})

    def get_vars(self, play=None, host=None, task=None, **_):
        variables = ask({"host": host.get_name() if host else None, "task": getattr(task, "_uuid", None)})
        variables["vars"] = dict(variables)
        return variables


def role(fields):
    """The role a task belongs to, one object per role as the reference shares it."""
    from ansible.playbook.role import Role

    key = (fields["name"], fields.get("collection"), fields["path"])
    if key not in ROLES:
        ROLES[key] = Role()
        ROLES[key]._role_name, ROLES[key]._role_collection, ROLES[key]._role_path = key
    return ROLES[key]


def task_class(fields):
    """The class the reference loads a task as: an include statement is not a plain task."""
    from ansible import constants as C
    from ansible.playbook.handler import Handler
    from ansible.playbook.role_include import IncludeRole
    from ansible.playbook.task import Task
    from ansible.playbook.task_include import TaskInclude

    if fields.pop("handler", False):
        return Handler
    if fields.get("action") in C._ACTION_INCLUDE_ROLE:
        return IncludeRole
    if fields.get("action") in C._ACTION_INCLUDE_TASKS:
        return TaskInclude
    return Task


def make_task(fields):
    """A task as a callback reads it. The fields it has no value for keep their defaults."""
    task = task_class(fields)()
    task._uuid = fields.pop("uuid")
    path = fields.pop("path", None) or ""
    task.get_path = lambda: path
    owner = fields.pop("role", None)
    if owner:
        task._role = role(owner)
    for key, value in fields.items():
        setattr(task, key, value)
    TASKS[task._uuid] = task
    return task


def summaries(data):
    """A result's notes as the objects `CallbackBase._handle_warnings` and `_handle_exception`
    display: the controller keeps them as text."""
    from ansible.module_utils._internal import _messages

    if isinstance(data.get("exception"), str):
        data["exception"] = _messages.ErrorSummary(event=_messages.Event(msg=data["exception"]))
    if data.get("warnings"):
        data["warnings"] = [
            _messages.WarningSummary(event=_messages.Event(msg=str(text))) for text in data["warnings"]
        ]
    if data.get("deprecations"):
        data["deprecations"] = [
            _messages.DeprecationSummary(
                event=_messages.Event(msg=str(note.get("msg"))), version=note.get("version")
            )
            if isinstance(note, dict)
            else _messages.DeprecationSummary(event=_messages.Event(msg=str(note)))
            for note in data["deprecations"]
        ]
    return data


def task_result(request):
    from ansible._internal._task import HostTaskResult, UnifiedTaskResult

    task = TASKS[request["task"]]
    no_log = request.get("no_log")
    if no_log is not None and no_log != task.no_log:
        # The value this result's own task rendered, where the one that started has a template.
        task = copy.copy(task)
        task.no_log = no_log
    connection = request.get("connection")
    if connection and connection != task.connection:
        # The plugin the host ran the task over, as the reference's executor writes it.
        task = copy.copy(task)
        task.connection = connection
    data = request["data"]
    items = data.pop("_volant_items", None)
    utr = UnifiedTaskResult.from_action_result_dict(summaries(data))
    if items is not None:
        utr.loop_results = [UnifiedTaskResult.from_action_result_dict(item) for item in items]
    return HostTaskResult(host=host(request["host"]), task=task, utr=utr)


def playbook_start(request):
    from ansible.parsing.dataloader import DataLoader
    from ansible.playbook import Playbook

    playbook = Playbook(DataLoader())
    playbook._file_name = request["file"]
    playbook._basedir = os.path.dirname(os.path.abspath(request["file"]))
    PLAYBOOK[:] = [playbook]
    return ("v2_playbook_on_start", (playbook,), {})


def play_start(request):
    from ansible.playbook.play import Play
    from ansible.playbook.play_context import PlayContext

    play = Play()
    # `Play.get_tasks`: one list per block of the play's own task lists, which is all a plugin
    # counts in it.
    blocks = [[None] * size for size in request["fields"].pop("blocks", [])]
    play.get_tasks = lambda: blocks
    play._variable_manager = Variables()
    for key, value in request["fields"].items():
        setattr(play, key, value)
    if PLAYBOOK:
        PLAYBOOK[0]._entries.append(play)
    context = PlayContext(play=play)
    for plugin in TQM[0]._callback_plugins:
        plugin.set_play_context(context)
    return ("v2_playbook_on_play_start", (play,), {})


def task_start(request):
    task = make_task(request["fields"])
    from ansible.playbook.handler import Handler

    if isinstance(task, Handler):
        return ("v2_playbook_on_handler_task_start", (task,), {})
    return ("v2_playbook_on_task_start", (task,), {"is_conditional": False})


def notify(request):
    from ansible.playbook.handler import Handler

    handler = Handler()
    handler.name = request["handler"]
    return ("v2_playbook_on_notify", (handler, host(request["host"])), {})


def included(request):
    from ansible.playbook.included_file import IncludedFile

    task = TASKS[request["task"]]
    file = IncludedFile(request["file"], {}, {}, task, is_role=request["role"])
    file._hosts = [host(name) for name in request["hosts"]]
    return ("v2_playbook_on_include", (file,), {})


def stats(request):
    from ansible.executor.stats import AggregateStats

    aggregate = AggregateStats()
    for name, counts in request["hosts"].items():
        aggregate.processed[name] = 1
        for field, count in counts.items():
            getattr(aggregate, field)[name] = count
    aggregate.custom = request["custom"]
    return ("v2_playbook_on_stats", (aggregate,), {})


def vars_prompt(request):
    return ("v2_playbook_on_vars_prompt", (), request["fields"])


EVENTS = {
    "playbook": playbook_start,
    "play": play_start,
    "task": task_start,
    "notify": notify,
    "included": included,
    "stats": stats,
    "vars_prompt": vars_prompt,
    "no_hosts_matched": lambda request: ("v2_playbook_on_no_hosts_matched", (), {}),
    "no_hosts_remaining": lambda request: ("v2_playbook_on_no_hosts_remaining", (), {}),
    "runner_start": lambda request: (
        "v2_runner_on_start",
        (host(request["host"]), TASKS[request["task"]]),
        {},
    ),
    "result": lambda request: (request["method"], (task_result(request),), request.get("kwargs", {})),
}


def answer(request):
    if request.get("secrets"):
        from ansible.module_utils.secrets import register_secrets

        register_secrets(request["secrets"])
    if "load" in request:
        try:
            return {"loaded": load(request["load"])}
        except Exception as failure:
            return {"error": str(failure)}
    method, args, kwargs = EVENTS[request["event"]](request)
    TQM[0].send_callback(method, *args, **kwargs)
    return {}


def main():
    channel = socket.socket(fileno=os.dup(0))
    requests = channel.makefile("rb")
    frames = channel.makefile("wb")
    CHANNEL[:] = [requests, frames]
    null = os.open(os.devnull, os.O_RDONLY)
    os.dup2(null, 0)
    os.close(null)
    sys.stdin = open(os.devnull)
    sys.path[:] = [entry for entry in sys.path if entry]
    while True:
        request = read_frame(requests)
        if request is None:
            return
        try:
            reply = answer(request)
        except Exception as failure:
            reply = {"error": "%s: %s" % (type(failure).__name__, failure)}
        sys.stdout.flush()
        sys.stderr.flush()
        write_frame(frames, reply)


main()
