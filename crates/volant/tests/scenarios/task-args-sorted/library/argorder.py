#!/usr/bin/python
from ansible.module_utils.basic import AnsibleModule

module = AnsibleModule(argument_spec=dict(zeta=dict(type='raw'), alpha=dict(type='raw'), mid=dict(type='raw')))
module.exit_json(order=[k for k in module.params], nested=list(module.params['zeta']))
