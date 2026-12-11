import inspect


class Protocol:
    """pywinrm 0.5.0's signature; every connection is refused with what it was given."""

    def __init__(self, endpoint, transport="plaintext", username=None, password=None, realm=None,
                 service="HTTP", keytab=None, ca_trust_path="legacy_requests", cert_pem=None,
                 cert_key_pem=None, server_cert_validation="validate", kerberos_delegation=False,
                 read_timeout_sec=30, operation_timeout_sec=20, kerberos_hostname_override=None,
                 message_encryption="auto", credssp_disable_tlsv1_2=False, send_cbt=True,
                 proxy="legacy_requests"):
        given = dict(locals())
        if username == "rejected":
            raise Exception("Bad HTTP response returned from server. Code 401")
        if username == "slow":
            raise Exception("Operation timed out")
        shown = []
        for name, param in inspect.signature(Protocol.__init__).parameters.items():
            if name in ("self", "endpoint", "transport"):
                continue
            value = given[name]
            if name == "password" and value is not None:
                value = "<given>"
            if name in ("username", "password") or value != param.default:
                shown.append("%s=%r" % (name, value))
        raise Exception("refused %s %s (%s)" % (endpoint, transport, ", ".join(shown)))
