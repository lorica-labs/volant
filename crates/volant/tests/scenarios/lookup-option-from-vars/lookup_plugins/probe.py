from __future__ import annotations

DOCUMENTATION = """
    name: probe
    short_description: return options read from variables
    options:
      word:
        type: str
        vars:
          - name: probe_word
      hidden:
        type: str
        secret: true
        vars:
          - name: probe_hidden
"""

from ansible.plugins.lookup import LookupBase


class LookupModule(LookupBase):

    def run(self, terms, variables=None, **kwargs):
        self.set_options(var_options=variables, direct=kwargs)
        return [self.get_option(name) for name in terms]
