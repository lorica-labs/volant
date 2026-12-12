class _Transport:
    def __init__(self, endpoint):
        self.endpoint = endpoint


class WSMan:
    """Keeps what the plugin gave it, the password replaced by whether there was one."""

    def __init__(self, **kwargs):
        self.given = dict(kwargs)
        if self.given.get("password") is not None:
            self.given["password"] = "<given>"
        scheme = "https" if kwargs["ssl"] else "http"
        self.transport = _Transport("%s://%s:%s/%s" % (scheme, kwargs["server"], kwargs["port"], kwargs["path"]))
