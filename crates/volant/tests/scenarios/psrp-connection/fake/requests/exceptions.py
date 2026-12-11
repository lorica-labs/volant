class ConnectionError(Exception):
    pass


class ConnectTimeout(ConnectionError):
    pass


class ReadTimeout(Exception):
    pass
