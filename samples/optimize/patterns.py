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


def same_line_repeated_call(compute, value):
    return compute(value) + compute(value)  # xpd: repeated-call


def long_repeated_call(compute_weighted_series, primary_input_vector, secondary_weight_vector):
    first = compute_weighted_series(primary_input_vector, secondary_weight_vector, normalize=True)  # xpd: repeated-call
    second = compute_weighted_series(primary_input_vector, secondary_weight_vector, normalize=True)
    return first + second


def multiline_loop_invariant_call(rows, compute_weighted_series, primary_input_vector, secondary_weight_vector):
    total = 0
    for row in rows:
        weight = compute_weighted_series(  # xpd: loop-invariant-call
            primary_input_vector,
            secondary_weight_vector,
            normalize=True,
        )
        total += row * weight
    return total


def cross_block_repeated_call(compute, value, flag):
    out = 0
    if flag:
        out += compute(value)  # xpd: repeated-call
    out += compute(value)
    return out


def loop_unhashable_list_literal(rows, first, second, third, fourth):
    hits = 0
    for row in rows:
        if row in [first, second, third, fourth]:  # xpd: linear-scan-in-loop
            hits += 1
    return hits


def fixture_listing(bin_dir):
    return sorted(path.name for path in bin_dir.iterdir())


def selftest_rogue_file(bin_dir):
    clean = fixture_listing(bin_dir)
    (bin_dir / "rogue").write_text("")
    dirty = fixture_listing(bin_dir)
    return clean, dirty


def selftest_each_file(bin_dir, names):
    listings = []
    for name in names:
        (bin_dir / name).write_text("")
        listings.append(fixture_listing(bin_dir))
    return listings
