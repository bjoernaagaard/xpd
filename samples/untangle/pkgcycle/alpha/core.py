"""Alpha depends on beta at import time."""

from pkgcycle.beta import B  # xpd: package-cycle


class A:
    base = B
