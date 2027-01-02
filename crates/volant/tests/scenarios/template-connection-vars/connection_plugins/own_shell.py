# SPDX-License-Identifier: GPL-3.0-or-later
from ansible.plugins.connection.local import Connection as Local

DOCUMENTATION = """
    name: own_shell
    short_description: local with a shell of its own
    description:
        - The local connection, which loads the cmd shell unless a variable names another.
    author: volant
    options:
        become_success_timeout:
            description: As local.
            type: int
            default: 10
        become_strip_preamble:
            description: As local.
            type: bool
            default: true
    extends_documentation_fragment:
        - connection_pipelining
"""


class Connection(Local):
    transport = "own_shell"

    def __init__(self, *args, **kwargs):
        self._shell_type = "cmd"
        super().__init__(*args, **kwargs)
