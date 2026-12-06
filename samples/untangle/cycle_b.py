"""Second module in a type-annotation-only import cycle."""

from cycle_a import CycleA


class CycleB:
    def label(self) -> str:
        return "b"


def make_a() -> CycleA:
    return CycleA()
