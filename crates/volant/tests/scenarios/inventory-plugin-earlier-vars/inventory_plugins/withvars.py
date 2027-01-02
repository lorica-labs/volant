# SPDX-License-Identifier: GPL-3.0-or-later
DOCUMENTATION = """
name: withvars
options: {plugin: {description: name}}
extends_documentation_fragment: [constructed]
"""
from ansible.plugins.inventory import BaseInventoryPlugin, Constructable


class InventoryModule(BaseInventoryPlugin, Constructable):
    NAME = "withvars"

    def parse(self, inventory, loader, path, cache=True):
        super().parse(inventory, loader, path, cache)
        self._read_config_data(path)
        for host in inventory.hosts:
            variables = inventory.get_host(host).get_vars()
            self._set_composite_vars(self.get_option("compose"), variables, host)
            self._add_host_to_composed_groups(self.get_option("groups"), {}, host, fetch_hostvars=True)
            self._add_host_to_keyed_groups(self.get_option("keyed_groups"), {}, host, fetch_hostvars=True)
