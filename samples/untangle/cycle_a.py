"""First module in a type-annotation-only import cycle."""

from cycle_b import CycleB


class CycleA:
    def label(self) -> str:
        return "a"


def describe_b(item: CycleB) -> str:
    return f"b:{item}"
