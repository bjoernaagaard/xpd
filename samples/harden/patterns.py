"""Sample fixtures for the built-in `harden` rule pack."""

import time


def poll_once(check):
    if not check():
        time.sleep(0.2)  # xpd: sleep-or-retry
    return check()
