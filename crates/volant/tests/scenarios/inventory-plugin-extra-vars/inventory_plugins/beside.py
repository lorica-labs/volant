# SPDX-License-Identifier: GPL-3.0-or-later
DOCUMENTATION = """
name: beside
short_description: A host named by an extra variable
extends_documentation_fragment:
  - constructed
options:
  plugin:
    description: This plugin
    required: true
"""

from ansible.plugins.inventory import BaseInventoryPlugin, Constructable
from ansible.template import trust_as_template


class InventoryModule(BaseInventoryPlugin, Constructable):
    NAME = "beside"

    def parse(self, inventory, loader, path, cache=True):
        super().parse(inventory, loader, path, cache)
        self._read_config_data(path)
        inventory.add_host("beside_" + self._compose(trust_as_template("region | default('none')"), {}))
