from requests.exceptions import ConnectionError

from pypsrp.exceptions import AuthenticationError, WinRMError


class PowerShell:
    def __init__(self, runspace):
        pass


class RunspacePool:
    """Refuses to open with what `WSMan` was given."""

    def __init__(self, connection, host=None, configuration_name=None):
        self.connection = connection
        self.configuration_name = configuration_name
        self.state = None

    def open(self):
        given = self.connection.given
        if given["username"] == "rejected":
            raise AuthenticationError("Failed to authenticate the user rejected with negotiate")
        if given["username"] == "broken":
            raise WinRMError("the service refused the shell")
        shown = ", ".join("%s=%r" % (k, given[k]) for k in sorted(given))
        raise ConnectionError("refused %s (configuration=%s, %s)" % (
            self.connection.transport.endpoint, self.configuration_name, shown))
