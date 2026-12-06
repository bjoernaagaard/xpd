"""Sample fixtures for the built-in `optimize` rule pack."""


def repeated_work(compute, value):
    first = compute(value)  # xpd: repeated-call
    second = compute(value)
    return first + second


def repeated_filter(frame):
    low = frame[frame["a"] > 1]["b"].sum()  # xpd: repeated-mask
    high = frame[frame["a"] > 1]["c"].sum()
    return low + high


def smallest_via_sort(items):
    return sorted(items)[0]  # xpd: materialized-for-one


def loop_work(rows, lookup, compute, base):
    seen = []
    allowed = list(lookup)
    for row in rows:
        factor = compute(base)  # xpd: loop-invariant-call
        if row in allowed:  # xpd: linear-scan-in-loop
            seen.append(row * factor)
    return seen
