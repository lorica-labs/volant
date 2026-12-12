# SPDX-License-Identifier: GPL-3.0-or-later
"""The `windows` kind: the play of `windows/` run by `ansible-playbook` against a Windows host over
`winrm` with `ntlm` on 5985, `winrm` with `ssl` on 5986 and `psrp` with `negotiate` on 5985, each
run's exit code and stdout recorded in `windows/expected.json` for `windows_hosts.rs`.

The host is the one this machine reaches at `VOLANT_WIN_ADDRESS` (`localhost` when unset), with
both WinRM listeners and two local accounts: `volanttest`, an administrator whose password is
`VOLANT_WIN_PASSWORD`, and `volantrunas`, whose password is `VOLANT_WIN_RUNAS_PASSWORD`. The
interpreter needs `pywinrm` and `pypsrp` beside ansible-core, and the collections pinned in
`windows/COLLECTIONS`. The generator serves `windows/files` on port 18989 for `win_get_url`, which
the host fetches from its own `localhost`. The play removes what it creates on the host and never
reboots it. The play's directory reads `<golden-windows>` in the output, and the rules of
`windows/normalise.json` apply to the output before it is written, and
`windows_hosts.rs` applies them to Volant's. `windows:<connection>` records that connection
alone and keeps the others' recordings.
"""
import functools
import http.server
import json
import os
import re
import threading

from . import GOLDEN
from .run import Failed, _read_pins, collection_mismatches, run, write_json

WINDOWS = os.path.join(GOLDEN, "windows")
CONNECTIONS = ("winrm-ntlm", "winrm-ssl", "psrp")
SECRETS = ("VOLANT_WIN_PASSWORD", "VOLANT_WIN_RUNAS_PASSWORD")
PORT = 18989


class _Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def normalise(text):
    with open(os.path.join(WINDOWS, "normalise.json"), encoding="utf-8") as f:
        for pattern, replacement in json.load(f):
            text = re.sub(pattern, lambda _: replacement, text)
    return text


def record(only=None):
    unknown = sorted(set(only or ()) - set(CONNECTIONS))
    if unknown:
        raise Failed(f"windows: no connection named {', '.join(unknown)}: they are {', '.join(CONNECTIONS)}")
    missing = [name for name in SECRETS if not os.environ.get(name)]
    if missing:
        raise Failed(f"windows: {', '.join(missing)} is not set")
    mismatched = collection_mismatches(_read_pins(os.path.join("windows", "COLLECTIONS")))
    if mismatched:
        raise Failed("windows: collections do not match windows/COLLECTIONS: " + "; ".join(mismatched))
    handler = functools.partial(_Quiet, directory=os.path.join(WINDOWS, "files"))
    server = http.server.ThreadingHTTPServer(("0.0.0.0", PORT), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    forward = ("ANSIBLE_COLLECTIONS_PATH", "ANSIBLE_COLLECTIONS_PATHS")
    extra = {name: os.environ.get(name, "") for name in (*SECRETS, "VOLANT_WIN_ADDRESS")}
    path = os.path.join(WINDOWS, "expected.json")
    results = {}
    if only and os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            results = json.load(f)
    try:
        for name in only or CONNECTIONS:
            argv = ["ansible-playbook", "-i", f"inventories/{name}.yml", "site.yml", "--forks", "1"]
            result = run(argv, cwd=WINDOWS, extra_env=extra, forward=forward)
            stdout = normalise(result.stdout.replace(WINDOWS + "/", "<golden-windows>/"))
            if any(os.environ[secret] in stdout for secret in SECRETS):
                raise Failed(f"windows, {name}: a password is in the output")
            results[name] = {"code": result.returncode, "stdout": stdout}
    finally:
        server.shutdown()
    write_json(path, results)
    print(f"windows goldens: {len(only or CONNECTIONS)} connections recorded")
