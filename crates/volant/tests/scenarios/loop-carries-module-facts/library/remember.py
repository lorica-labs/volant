from ansible.module_utils.basic import AnsibleModule


def main():
    module = AnsibleModule(argument_spec=dict(key=dict(type='str'), value=dict(type='str')))
    module.exit_json(ansible_facts={module.params['key']: module.params['value']})


if __name__ == '__main__':
    main()
