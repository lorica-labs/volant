class WinRMError(Exception):
    pass


class WinRMTransportError(Exception):
    pass


class WinRMOperationTimeoutError(Exception):
    pass


class WSManFaultError(WinRMError):
    pass
